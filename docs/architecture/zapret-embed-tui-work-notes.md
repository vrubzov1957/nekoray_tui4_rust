# zapretd ↔ TUN teardown, embed lifecycle, and the TUI control — WORKING NOTES

> **TEMPORARY.** This file is a scratch pad for the current work item. It is **not** an ADR, not
> normative, and it must be deleted (or folded into `zapret-open-work.md` / an ADR) before this work
> is called done. Where it disagrees with `docs/architecture/zaprs-implementation-foundation-handbook-v1.md`
> or an ADR, those win.

Companion documents:

| Document | Role |
|---|---|
| `docs/architecture/zapret-open-work.md` | measured findings on the raw tier; §4 is the TUI spec |
| `docs/architecture/zapret-bootstrap-z4.md` | the macOS slice |
| `docs/architecture/zapret-bootstrap-z5.md` | the CLI/service slice |
| `docs/adr/ADR-0029-zapret-macos-daemon.md` | why zapretd is a **system LaunchDaemon** today (this work partly reverses it) |
| `docs/adr/ADR-0030-*` | TUN ⇄ raw tier exclusion |
| `docs/adr/ADR-0033-*` | **the placement/lifecycle decision** (embed by default, service on request; `stop` = teardown) — written from S1/S3 |
| `docs/adr/ADR-0034-*` | **the exclusion's liveness + the confirmed switch** — written from S2/D2 |
| `docs/adr/ADR-0035-*` | **the header control + its interim strategy pick** — written from S4 |
| `docs/zapret-dev-runbook.md` | how to drive the raw tier on a dev machine |

---

## 1. The user's asks (verbatim, then restated)

1. «Проблема в том что сейчас реализовали и мы не можем запустить tun, когда включаем tun то
   zapretd все перехватывает. just zapret-stop не помогает»
   → Enabling TUN while zapret is live leaves zapretd steering packets; `just zapret-stop` does not
   clear it.
2. «zapretd когда активен — бывает зависает, ложит всю сеть макос когда появляется нагрузка»
   → Under load the running zapretd wedges and takes the whole macOS network down.
3. «just zapret-stop — демон zapretd остается работать»
   → `just zapret-stop` stops the *datapath* at best, and the `zapretd` **daemon/job keeps running**.
4. «организовать жизненный цикл service/embed как у нас реализовано с nekotuid — по умолчанию
   никакой демон не ставится, работаем с zapretd как с embed; если TUI закроется, он тоже должен
   закрыться; никаких автозапусков после перезапуска машины; но когда в интерфейсе жмём "установить
   сервис" — устанавливается и nekotuid, и zapretd»
   → Default = **no system daemon at all**; zapretd is an embedded child that dies with the TUI.
   System service (both `nekotuid` and `zapretd`) only on explicit "Install service".
5. «нужно доделать чтобы была кнопка включения zapret захвата вверху рядом с tun»
   → A zapret/capture toggle in the header control row, next to `TUN`.

---

## 2. Root causes found by reading the code (evidence, not guesses)

### RC-1 — `stop` never reaches the daemon from a fresh process (explains asks 1 and 3)

`crates/neko-runtime/src/coordinator.rs`, `Command::ZapretStop`:

```rust
let outcome = match zapret.as_mut() {
    Some(slot) => slot.stop().await,
    None => Ok(()),            // <-- no-op
};
```

`zapret: Option<ZapretEngineSlot<HostEngine>>` is **in-memory, per-process**. `just zapret-stop`
spawns a brand-new runtime, so `zapret == None`, the arm returns `Ok(())`, and **no `stop` is ever
sent on the control socket**. The daemon keeps its datapath — exactly what the user sees.

This directly contradicts the doc comment on `ZapretdEngine::stop_inner` ("Always sent, even when
`active` is `None`") — that guarantee only holds once a slot has been built, which the stop path
never does. `neko-control::ZapretService::disable` → `RuntimeHandle::zapret_stop` is the only path
`nekotui zapret stop` / the TUI `z`-off use.

### RC-2 — the launchd job is never removed (explains ask 3)

`crates/neko-platform/src/zapret_daemon.rs::uninstall_steps` exists and is tested, but **nothing in
product code calls it** (only tests and docs reference it). So:

- `dev.nekotui.zapretd.plist` has `RunAtLoad true` + `KeepAlive{SuccessfulExit:false}` → the daemon
  is re-loaded/restarted across sessions and boot.
- `dev.nekotui.zapretd.guard.plist` runs `zapretd guard` every **5 s** (flushes the pf anchor when no
  daemon owns it).
- The daemon's plist bakes `--strategy nekotui-active`, so a restart resumes the last strategy.
  Net effect: "stop" leaves a rooted packet filter one restart away from being live again.
- `install_steps` + `bootstrap_steps` are called from `ZapretdEngine::ensure_daemon`; nothing
  schedules the reverse.

### RC-3 — the TUN exclusion reads the wrong liveness (explains ask 1)

`crates/neko-runtime/src/coordinator.rs`:

- TUN side (§1 п.11) at ~line 793:
  `mutual_exclusion_error(tun_and_raw_tier_are_mutually_exclusive(), desired.tun_enabled, plane.health.is_alive())`
- raw side at ~line 614: `..., tun.is_some(), true`

Both `plane.health` and `tun` are **in-memory, per-process**. Because `zapretd` outlives the
process (it is a system LaunchDaemon, RC-2), a *fresh* TUI/CLI sees `plane = idle` while the daemon
is really steering. Enabling TUN then proceeds and you get "zapretd перехватывает всё". The policy
value (`tun_and_raw_tier_are_mutually_exclusive() == true`) is right; the **liveness input is
wrong on macOS**. The fix is to consult the daemon's real state (`ZapretCtlClient::status`) for the
raw side on macOS, and to have TUN enable **actively take the daemon down** (embed) or **refuse
with the daemon named** (service).

### RC-4 — zapretd is a persistent root service by design, with no embed mode (ask 4)

`ZapretdEngine::new`/`ensure_daemon` (`crates/neko-runtime/src/zapret/engines/zapretd.rs`) only ever
install+load a system `LaunchDaemon` via `elevation::zapret_daemon_commands`. There is no path that
runs `zapretd` as a child of the TUI. `BackendMode::{Embedded,Daemon}` in `neko-domain` today
describes the **sing-box/proxy** runtime only (`bins/nekotui/src/main.rs`, `neko-control::AppService`);
zapret has no equivalent.

### RC-5 — no zapret surface in the TUI at all (ask 5)

`crates/neko-tui/src` has no `zapret` state and no `Action::Zapret`. Header controls live in
`render.rs::runtime_buttons` (`o` System SOCKS, `t` TUN, `d` Service, `b` Engine). `z` is currently
unbound (`input.rs`). The backend the button must call is already done:
`Client::{zapret_catalog, zapret_engine, zapret_enable, zapret_disable}`
(`crates/neko-api/src/client.rs:974+`, both arms; routes in `server.rs:140`).

### RC-6 — hang under load (ask 2)

Upstream `zapretd` behaviour, not ours to fix. Mitigations available to us:
(a) don't leave it running when the TUI is gone (embed lifecycle, RC-4);
(b) a watchdog that detects a wedged/!running datapath and stops it;
(c) the guard job already flushes a dead daemon's anchor.
Needs a decision — see §4.

---

## 2.5 Cross-platform lifecycle — the unified design (user note, 2026-09-28)

The user's note: **`zapret-for-mac`'s daemon is a macOS-only thing.** On Linux and Windows this
product does not use it at all — it drives the raw-tier binaries directly (`nfqws` on Linux, with its
`nftables` capture rule; `winws.exe` on Windows, with WinDivert). That is what makes a single
lifecycle model possible:

> **The raw tier is owned by whatever process owns the runtime.** Embedded mode ⇒ the TUI process;
daemon mode ⇒ `nekotuid`. Nothing about the engine needs a separate service.

| Platform | Engine | Embedded (default, no service installed) | Daemon (`nekotuid` installed + zapret enabled) |
|---|---|---|---|
| Linux | `nfqws` + `nft` (direct binary) | child of the TUI's `RuntimeManager`; killed on exit | child of `nekotuid`; survives the TUI |
| Windows | `winws.exe` (direct binary, WinDivert) | child of the TUI runtime (via `nekotui-win-helper`) | child of `nekotuid` |
| macOS | `zapretd` (root) | child of the TUI runtime: `zapretd --foreground`, elevated once, killed on exit | **⇒ make it the same**: a child of `nekotuid`, **not** a system LaunchDaemon |

What this means concretely:

- On Linux and Windows the lifecycle **already matches** — `nfqws`/`winws` are children of the
  `RuntimeManager`, so embedded dies with the TUI and daemon is owned by `nekotuid`. No change needed
  beyond making sure the TUI's exit path reaps the zapret plane (it already stops every plane in
  `stop_all`, and the actor's drop runs it).
- macOS is the outlier. **Embed mode** replaces the always-on system `LaunchDaemon` with
  `zapretd --foreground` as a **child of the owning runtime** (TUI or `nekotuid`) with app-owned
  `--data`/`--socket`/`--anchor`, reaped on exit. **Service mode** keeps the root `LaunchDaemon`,
  because `nekotuid` is a user agent and cannot spawn a root packet interceptor headlessly — there
  is no other way to have the raw tier up while no TUI runs. See the correction below.
- **Correction to an earlier draft of this section.** I first wrote "no system LaunchDaemon ever;
  daemon mode = child of `nekotuid`". That is wrong on macOS: `zapretd` needs root (pf/utun/BPF),
  and `nekotuid` runs as the user, so a headless daemon-owned `zapretd` would need an interactive
  authorization it cannot get. So macOS keeps the `LaunchDaemon` **for service mode only**, and
  embed mode is the TUI's `--foreground` child. Linux/Windows have no such constraint, which is
  exactly why they need no daemon at all.
- "Install service" therefore installs `nekotuid` **and, on macOS, the zapretd launchd job**
  (`install_steps` + `bootstrap_steps`, as today) — which is the user's own phrasing: "устанавливается
  и nekotuid, и zapretd". Installing is an explicit action; nothing installs it on first enable in
  embed mode.
- In embed mode the `zapret_daemon` launchd code is not used at all; `uninstall_steps` stays so that
  `stop`/teardown can remove a job left by an older build or a previous service install.
- **Open detail:** a `SIGKILL`ed TUI cannot run its drop handler, so an embedded `zapretd` child can
  be orphaned with its pf rules loaded. Linux has `PR_SET_PDEATHSIG`; macOS does not. So embed mode
  still needs *something* that flushes the anchor when the owner dies — either a lightweight guard
  check on startup, or `launchd`'s guard job kept **only** for service mode. To resolve in S3.

---

## 3. Terrain map — where each change goes

| Concern | File | What is there today | What to change |
|---|---|---|---|
| Stop actually stops | `crates/neko-runtime/src/coordinator.rs` (`Command::ZapretStop`, `zapret_apply`) | `None => Ok(())` skip | Send `stop` even with no slot; build a transient engine or call the ctl client directly. Add a "tear down the daemon too" command/flag. |
| Daemon teardown | `crates/neko-platform/src/zapret_daemon.rs` (`uninstall_steps`, `bootstrap_steps`, `status`) | plan exists, never called | Add a runtime/control path that runs `uninstall_steps` (bootout + rm plists) for "stop + remove daemon". Needs elevation. |
| Engine control socket | `crates/neko-runtime/src/zapret/ctl.rs` | `status/start/stop/use/caps/version` | Add `stop` reachable without a slot; maybe `status`-based liveness helper. |
| Engine supervisor | `crates/neko-runtime/src/zapret/engines/zapretd.rs` | system-daemon only | Split into **embed** (spawn child, own socket/anchor/run-dir, kill on drop) and **service** (current launchd path). |
| Engine spawn/resolve | `crates/neko-runtime/src/zapret/supervisor.rs`, `engines/mod.rs`, `host.rs` | `HostEngine` picks engine by platform | Needs a mode (embed/service) plumbed in. |
| TUN ⇄ raw exclusion | `coordinator.rs` (`mutual_exclusion_error`, ~614/793/1544) | in-memory liveness | Use real daemon liveness on macOS; make TUN enable tear the daemon down. |
| Runtime slots/journal | `crates/neko-domain/src/runtime.rs` (`RuntimeSlot::Zapret`, `SlotStates::zapret`, `ZapretEngineSnapshot`) | exists | Maybe carry "mode: embed|service" and "daemon installed" in the snapshot. |
| Control service | `crates/neko-control/src/zapret.rs` (`enable`/`disable`/`capture`) and `app.rs` (`zapret_*`, ~3536) | done for enable/disable/catalog/engine | Add `zapret_stop` semantics (teardown) + service/embed lifecycle calls. |
| HTTP API | `crates/neko-api/src/{wire,server,client}.rs` | 4 zapret routes | Add lifecycle routes if the TUI needs them; extend snapshots. |
| CLI | `bins/nekotui/src/zapret.rs` (`status/list/import/enable/stop/test/capture`) | runtime-owned session per mutating cmd | `stop` must stop the datapath **and** (optionally) remove the daemon; `status` should show embed vs service. |
| justfile | `justfile` `zapret-*` | recipes | Add a recipe that removes the daemon (product step plan, not a second source of truth). |
| TUI state | `crates/neko-tui/src/state.rs` | `UiState`, `ModalState`, `runtime_slot_ready` | Add zapret snapshot/catalog + `zapret_active()`. |
| TUI action/input | `action.rs`, `input.rs` | `Action::Tun` on `t`; `z` unbound | Add `Action::Zapret` on `z`; add to `is_backend_action`. |
| TUI header | `render.rs::runtime_buttons` + `header_mode`/`ControlKind` | `o/t/d/b` | Add `z` control, `ControlKind::Toggle`, active colour `theme::PURPLE`. |
| TUI handlers | `app.rs::perform_action` | `Action::Tun` at ~488 | Add `Action::Zapret` → `client.zapret_enable/disable`; handle `ZapretMutualExclusionTun`. |
| Virtual group | `state.rs` (`groups: Vec<GroupSummary>`), `table.rs::server_table`, `reducer.rs`, `render.rs` | index-based group nav | §4 of open-work: `GroupRef::{Zapret, Real(GroupId)}`. **Larger, separate slice.** |

---

## 4. Decisions (taken — user delegated the calls, 2026-09-28)

> **These decisions are now normative — see `docs/adr/ADR-0033` (D1/D4 placement + stop semantics),
> `ADR-0034` (D2), and `ADR-0035` (the S4 control and its interim selection). This section is the
> reasoning; the ADRs are the record. ADR-0029 is **amended** (not deleted) by ADR-0033, and
> ADR-0030 is **amended** (in its liveness input and interaction, not its conclusion) by ADR-0034.

### D1 — Embed privilege: mirror the macOS TUN sidecar. **(decided → ADR-0033)**

The user delegated this one ("выбери сам наиболее оптимальный вариант … корректируясь с иной
архитектурной нашей, включая включение tun"). Decision, grounded in the upstream checkout
(`/Users/user/Dev/zapret-for-mac`, v0.2.0) and in our own code:

- Upstream: root is **mandatory** for real interception (`main.go` `exitNotRoot`; "no unprivileged
  fallback on macOS: no divert socket, no NetworkExtension entitlement, no helper tool"),
  `--foreground` allows running as an ordinary child, `SIGINT/SIGTERM` run a clean rollback, and an
  `flock` instance lock stops two daemons.
- Ours: macOS **TUN already runs as a privileged child of the TUI** via `sudo -n -- …`, with
  `ElevatedCommand.process_privileged: true` (`elevation.rs::tun_command`), and recovery already
  knows how to signal a privileged owned process (`recovery.rs::privileged_kill_command`).

So **embed mode = the same shape as TUN**: spawn `zapretd --foreground` as a child owned by the
runtime, elevated once with the existing `authorize_macos_sudo` path, with **app-owned** locations
(socket/anchor/`--data` under `AppPaths`, *not* `/Library/...` or `/var/run/...`). The supervisor
owns the `Child`; stop/exit sends `stop` on the socket and then kills the child through the
privileged path. No launchd job, no autostart. This satisfies ask 4 with **no new elevation
mechanism**.
**Service mode** stays the current system `LaunchDaemon` (`install_steps` + `bootstrap_steps`), and
is installed only by the TUI's "Install service" action, together with `nekotuid`.

### D2 — TUN ⇄ zapret: modal, confirm, then switch. **(decided → ADR-0034)**

The user's rule: pressing `t` while zapret is live (or `z` while TUN is live) shows a **modal
describing the switch**; confirm ⇒ the old plane is stopped and the new one starts; `Esc`/cancel ⇒
nothing happens. Symmetric in both directions. The backend keeps refusing coexistence as defence in
depth — but the liveness it consults must be the **daemon's real state**, not an in-process slot
(RC-3).

### D3 — Scope: everything; virtual group may start as a skeleton. **(decided; the control half is ADR-0035)**

Header `z` control **with** the confirmation modal, the lifecycle fixes, and the virtual `Zapret`
group. If the virtual group is too large for one pass, land the **skeleton** (nav model +
`GroupRef`) and record it here.

### D4 — Hang under load: embed teardown + a wedge watchdog. **(decided, after reading upstream; the embed half is ADR-0033, the watchdog is still pending)**

Upstream's own safety net is the guard job ("the recovery path for the worst failure mode this
project has", `docs/known-issues.md` §2.5) and the manual escape `sudo pfctl -a <anchor> -F all`.
Since embed mode means nothing is left rooted after the TUI exits, the remaining risk is a daemon
that is alive but **not running** its datapath. Decision: add a watchdog in the coordinator's
existing 500 ms health tick that stops the engine when the datapath has stayed `!running`/
`Degraded` for a bounded number of consecutive polls. Keep the guard job for service mode.

---

## 5. Proposed slice order (adjust after decisions)

- [x] **S0** this notes file.
- [x] **S1 — stop really stops.** → ADR-0033 decision 4. `Command::ZapretStop` sends `stop` from a fresh process; added
      `ZapretTeardown`/`ZapretService::teardown` running `uninstall_steps`; `nekotui zapret stop`
      uses it. (Reporting daemon installed/running + embed-vs-service in `status` still open —
      belongs with S3.)
- [x] **S2 — TUN safety (backend).** Raw-side liveness for the exclusion is the *daemon's real
      state* on macOS. The TUI modal half is S4. → ADR-0034 decision 1.
- [x] **S3 — embed lifecycle** (§2.5 design; D1 → ADR-0033). `ZapretPlacement::{Embed,Service}` threaded from
      `RuntimeManager::spawn` → `HostEngine::new` → `ZapretdEngine`; embed mode spawns
      `zapretd --foreground` as an owned child on app-owned paths
      (`ZapretSystemPaths::embedded_in`, `AppPaths::zapret_embed_dir/socket`, anchor
      `nekotui-zapret-embed`) via `elevation::zapretd_foreground_command`, and `stop` signals the
      root daemon and reaps the child. The **TUI embedded runtime and the CLI now default to embed**
      (`--no-wait` selects the service, since only a service survives the command); `nekotuid` uses
      the service. Linux/Windows ignore the placement (engine is already a runtime-owned child).
      **Remaining within S3:** (a) the TUI "Install service" action should cover **both** `nekotuid`
      and (macOS) the zapretd launchd job. **Constraint that shapes (a):** `zapretd` cannot start
      without a strategy (`Daemon.Run` loads it before binding the socket, and its default
      `cloud-gaming` is not ours), so the *plists* can be written at service-install time but the job
      can only be **bootstrapped** once a strategy document exists — i.e. on the first enable in
      daemon mode. The write/load split is exactly why `install_steps` and `bootstrap_steps` are
      separate. So the honest form of "install both" is: install `nekotuid` + render/write the zapretd
      plists now, bootstrap the job on first daemon-mode enable. (b) the `SIGKILL`-orphan guard for an
      embedded child; (c) `status` should say embed vs service. The macOS runtime path is
      code-complete but **not executed here** — it needs one privileged run on a real machine.
- [x] **S4 — header control.** → ADR-0035 (control + interim pick), ADR-0034 decision 2 (the modal). `z` next to `TUN` (`Action::Zapret`, `ControlKind::Zapret`, purple
      when live), `input.rs` binding (`z`/`я`), `state.zapret_active()` + `active_zapret_selector()`,`
      and the `ModalState::PlaneSwitch` confirm/cancel modal for the TUN⇄zapret switch (D2).
      **Interim:** the toggle picks the persisted active strategy, else the first in the catalog;
      S5 replaces that with the group's own selection.
- [ ] **S5 — virtual `Zapret` group.** Per `zapret-open-work.md` §4.2.

## 6. Verification

- `cargo fmt` + `cargo clippy --workspace --all-targets` (workspace lints are `unsafe_code=forbid`,
  clippy all+pedantic; `missing_errors_doc`/`too_many_lines` allowed).
- `cargo test -p neko-control --test zapret_slice` and the `neko-runtime`/`neko-platform` zapret unit
  tests (they deliberately never touch a live daemon — keep that property).
- Manual (macOS, privileged): `just zapret-enable '<s>'`, then `just zapret-stop` **must** leave the
  datapath down *and* (in the embed/no-service case) no `zapretd` process / no loaded job;
  `nekotui zapret status` must say which of the two it is.
- `cargo run -p nekotui` (TUI): `z` next to `t`; enabling TUN while zapret is live must not leave a
  rooted packet filter steering.

## 8. Progress log (keep this current)

- **2026-09-28 — ADRs written.** Three ADRs record the decisions this work took, so the reversal of
  ADR-0029 and the amendment of ADR-0030 are documented rather than silent:
  `ADR-0033` (placement/lifecycle + `stop` = teardown, amends ADR-0029),
  `ADR-0034` (exclusion liveness + the confirmed switch, amends ADR-0030),
  `ADR-0035` (the header control + the interim strategy selection, extends ADR-0031).

- **2026-09-28** — notes created; six root causes identified (RC-1…RC-6); decisions D1–D4 taken.
- **2026-09-28 — S1 done.** `Command::ZapretStop` no longer treats "no in-memory slot" as "nothing to
  stop": it sends `stop` to the daemon (`stop_orphan_daemon`), so `nekotui zapret stop` works from a
  fresh process. Added `Command::ZapretTeardown` / `RuntimeHandle::zapret_teardown` /
  `ZapretService::teardown`, which also runs `zapret_daemon::uninstall_steps` (booting the job out and
  removing both plists) — `uninstall_steps` had no production caller at all before this. `nekotui
  zapret stop` now calls `teardown`. Files: `coordinator.rs`, `neko-control/src/zapret.rs`,
  `bins/nekotui/src/zapret.rs`.
- **2026-09-28 — S2 (backend half) done.** The TUN side of the exclusion now asks the **daemon's real
  state** (`raw_tier_is_live` → `status.running`) instead of trusting the per-process plane, so a TUN
  apply cannot start on top of a still-steering daemon left by a previous process.
- **2026-09-28 — S4 done.** The `z` control exists: a purple `Zapret` toggle next to `TUN` in
  `render::runtime_buttons` (`ControlKind::Zapret`), bound in `action.rs`/`input.rs`, with
  `state.zapret_active()` derived from the observed slot **and** the engine snapshot (so a daemon left
  live by a previous session lights it). `ModalState::PlaneSwitch` implements D2: pressing `t` with
  zapret live (or `z` with TUN live) asks first, confirm stops the other plane and starts this one,
  `Esc` does nothing. `neko-tui` gained a `neko-control` dependency to name `ZapretCatalog` (allowed
  by the dependency direction).
- **Verified:** `cargo test --workspace` green (including 34 neko-tui and 3 zapret_slice), `cargo
  clippy` added no new warnings, `cargo fmt --check` clean.
- **2026-09-28 — S3 groundwork.** Added `elevation::zapretd_foreground_command` (macOS) + pure
  `zapretd_foreground_args`, with tests, so embed mode has a real command to spawn. Also recorded
  §2.5: the unified cross-platform lifecycle (only macOS has the daemon; Linux/Windows run
  `nfqws`/`winws` directly, already as runtime-owned children). Default is **unchanged** — this is
  additive groundwork, not a behaviour flip.
- **2026-09-28 — S3 wired.** `ZapretPlacement` + embed engine + app-owned paths + mode plumbing;
  TUI embedded runtime and CLI default to embed, `nekotuid` to service. Tests: `neko-platform` 47,
  `neko-runtime` 212 (incl. a new `the_macos_embed_engine_drives_an_app_owned_socket_not_the_system_one`);
  `cargo test --workspace` green, clippy no new warnings, fmt clean. **Caveat:** the macOS
  spawn/reap path cannot be exercised on this host without a privileged daemon run.
- **TODO** — S3 remainder (Install service installs both; SIGKILL-orphan guard; status embed vs
  service) and S5 virtual `Zapret` group (skeleton below).

### 8.1 Skeleton for the remaining slices (so the groundwork is recorded, not re-derived)

**S3 — embed lifecycle (D1).** Mirror the macOS TUN sidecar exactly.
- New: `ZapretdEngine` gains an **embed** construction that spawns `zapretd --foreground` as an owned
  child through `elevation` (new `zapretd_run_command(binary, argv, runtime_dir) -> ElevatedCommand`,
  shaped like `tun_command`'s macOS branch: `sudo -n -- …`, `process_privileged: true`, one
  `authorize_macos_sudo`). App-owned `--data`/`--socket`/`--anchor` under `AppPaths` (add e.g.
  `paths.zapret_embed_dir()`), **not** `/Library/...` or `/var/run/...`.
- `stop` = socket `stop` **then** kill the child through `recovery::privileged_kill_command`; drop the
  `Child` on TUI exit (the supervisor already owns `RunningSlot` children).
- Service mode stays `install_steps`+`bootstrap_steps`; the TUI "Install service" must call it for
  **both** `nekotuid` (`neko_platform::service::perform(Install)`) and `zapretd`.
- Where to branch: `HostEngine::new` (macOS arm) currently always uses `ZapretSystemPaths::resolve()`;
  it needs a mode parameter threaded from `RuntimeManager::spawn`/`AppServiceConfig`.

**S4 — `z` control + switch modal.**
- `state.rs`: add `zapret: ZapretEngineSnapshot` (or reuse `runtime.applied.slots.zapret`) +
  `pub fn zapret_active(&self) -> bool` next to `tun_active`; add `ModalState::PlaneSwitch { from, to }`.
- `action.rs`: `Action::Zapret`; `input.rs`: `KeyCode::Char('z') => Some(Action::Zapret)`.
- `render.rs::runtime_buttons`: fourth entry `("z", "Zapret", zapret_active, ControlKind::Toggle)`;
  `ControlKind::Toggle` already exists — add a purple active colour (see `theme.rs`; the spec in
  `zapret-open-work.md` §4 says `theme::PURPLE`).
- `app.rs::perform_action`: `Action::Zapret` fetches `client.zapret_engine()`; if enabling would
  conflict with live TUN (or vice versa) set `ModalState::PlaneSwitch`, else call
  `client.zapret_enable`/`zapret_disable`. `handle_modal_key` confirm ⇒ stop the other plane then
  start this one; `Esc` ⇒ nothing.

**S5 — virtual `Zapret` group (skeleton, from `zapret-open-work.md` §4.2).**
- Replace index-only group navigation with `enum GroupRef { Zapret, Real(GroupId) }` and derive
  `[Zapret] + groups`; never fabricate a `GroupSummary`/`groups` row.
- `table.rs::server_table` renders strategies (from `zapret_catalog`) while `Zapret` is current;
  `Action::SelectConnect` branches to activate/deactivate/switch.
- Focus move on `z`-off when the virtual group held focus.

## 7. Orienting notes / traps

- `project.json` currently says `neko-tui` is the only untouched crate and iteration 12. Update it
  (and `CHANGELOG.md`) when slices land.
- ADR-0029 chose the system LaunchDaemon **on purpose** (root + pf + outlives the session). Changing
  to embed reverses a documented decision → needs a new/amended ADR, not a silent code change.
- The `run_elevated` path runs one-shot commands; a long-lived elevated child (decision 1A) is a new
  elevation mechanism — check `neko-platform/src/elevation.rs` before assuming reuse.
- Keep read-only diagnostics (`status`, `list`, `capture`, `test`) runtime-free and lock-free — that
  is what lets them run beside a TUI.
- `no_proxy()` on probes is intentional; don't "fix" it.
