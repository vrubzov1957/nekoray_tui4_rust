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
| `docs/adr/ADR-0036-*` | **the virtual `Zapret` group: a view in the navigation order, not a `groups` row** — written from S5 |
| `docs/adr/ADR-0037-*` | **the raw tier's UI must not claim a state it is not in** — written from S6; amends ADR-0036 decision 2 (the entry's presence now follows the plane) and ADR-0033 decision 3 (the TUI's own quit path now tears every plane down) |
| `docs/adr/ADR-0039-*` | **a plane switch is decided on the *held* plane, confirmed, and never awaited** — written from S7; amends ADR-0034 decision 2 (its trigger was narrower than the rule it implements, so the modal was missing in exactly the window it exists for) and extends ADR-0037 decision 3 |
| `docs/zapret-dev-runbook.md` | how to drive the raw tier on a dev machine |

---

> **Where the strategy work lives now — read this before the CLI docs.** As of 2026-09-28 the primary
> surface for working with strategies is the **TUI**: `z` at the top, the virtual `Zapret` group,
> `Enter` to activate / switch / stop, `l` to sweep-test from the cursor down. `nekotui zapret …` and
> the `just zapret-*` recipes are **no longer the product's strategy workflow**; they are the
> **bootstrap and service tier** — they *initialise* the engine and the strategy set (import,
> install, the first enable) and *service-check or stop* it (`status`, `list`, `capture`, `test`,
> `stop`/teardown). A capability that exists only in the CLI and not in the TUI is a **gap, not a
> feature**: `zapret-open-work.md` §4 is the spec the TUI is measured against, and the CLI is not.
> When reading the Z-docs below, keep that split in mind — their exit criteria were written when the
> CLI *was* the product's only reachable surface, and several of them still say so.

---

## 1. The user's asks (verbatim, then restated)

1. «Проблема в том что сейчас реализовали и мы не можем запустить tun, когда включаем tun то
   zapretd все перехватывает. just zapret-stop не помогает»
   → Enabling TUN while zapret is live leaves zapretd steering packets; `just zapret-dev-stop` does not
   clear it.
2. «zapretd когда активен — бывает зависает, ложит всю сеть макос когда появляется нагрузка»
   → Under load the running zapretd wedges and takes the whole macOS network down.
3. «just zapret-stop — демон zapretd остается работать»
   → `just zapret-dev-stop` stops the *datapath* at best, and the `zapretd` **daemon/job keeps running**.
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

`zapret: Option<ZapretEngineSlot<HostEngine>>` is **in-memory, per-process**. `just zapret-dev-stop`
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
  embed mode. **Done:** `AppService::service_action(Install)` now also runs
  `RuntimeHandle::zapret_install_jobs` → `ZapretdEngine::install_jobs`, which writes both job
  **definitions** and loads nothing (see S3 remainder below).
- In embed mode the `zapret_daemon` launchd code is not used at all; `uninstall_steps` stays so that
  `stop`/teardown can remove a job left by an older build or a previous service install.
- **Resolved (this detail was open until S3 remainder):** a `SIGKILL`ed TUI cannot run its drop
  handler, so an embedded `zapretd` child can be orphaned with its pf rules loaded. Linux has
  `PR_SET_PDEATHSIG`; macOS does not. **The answer taken:** embed mode has no guard *job* (a launchd
  job is exactly what embed refuses), so the dead-man's switch is a one-shot `zapretd guard` run at
  embed start — `elevation::zapretd_guard_command` → `ZapretdEngine::flush_orphaned_anchor`,
  best-effort, riding the sudo lease the spawn already bought. The **service** keeps launchd's
  periodic guard job. What is still *not* covered: a live orphan (a child that outlived a killed TUI
  and is still steering) — upstream's `guard` deliberately does nothing while it holds the instance
  lock, so the next embed start fails on the lock. That is reported rather than hidden: the child's
  stderr is drained for the whole life of the process and folded into the bring-up error, which
  names upstream's reason (and its pid) plus the manual remedy.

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
      **⇒ (a), (b), (c) done — see S3a below; ADR-0033 decision 5 covers (a).**
- [x] **S4 — header control.** → ADR-0035 (control + interim pick), ADR-0034 decision 2 (the modal). `z` next to `TUN` (`Action::Zapret`, `ControlKind::Zapret`, purple
      when live), `input.rs` binding (`z`/`я`), `state.zapret_active()` + `active_zapret_selector()`,`
      and the `ModalState::PlaneSwitch` confirm/cancel modal for the TUN⇄zapret switch (D2).
      **Interim:** the toggle picks the persisted active strategy, else the first in the catalog;
      S5 replaces that with the group's own selection.
- [x] **S3a — S3 remainder: service installs both, the orphan guard, and `status` says which.**
      (a) `Command::ZapretInstallJobs` / `RuntimeHandle::zapret_install_jobs` /
      `ZapretdEngine::install_jobs` (split from `job_install_steps` so "what would this authorize?"
      is answerable without authorizing), called from `AppService::service_action(Install)` after
      `neko_platform::service::perform` — writes both job definitions, **never** bootstraps, and a
      failure is folded into `ServiceSnapshot.message` rather than failing an install that already
      worked. (b) the embed orphan guard: `elevation::zapretd_guard_command` + a one-shot
      `zapretd guard --data <app-owned> --anchor nekotui-zapret-embed` run at embed start while the
      lease is fresh, best effort, plus the child's stderr drained for its whole life so a spawn that
      dies says *why* instead of timing out on the socket. (c) `status` prints a `placement` line:
      service / embedded / none, from the socket liveness of both placements (`placement_label`).
      Tests: `neko-platform` 49, `neko-runtime` 215, `nekotui` 7, all green.
- [x] **S5 — virtual `Zapret` group.** → ADR-0036. Per `zapret-open-work.md` §4.2. The navigation order
      became `GroupRef::{Zapret, Real(usize)}` (`group_count`/`group_ref_at`/`group_ref_position`/
      `current_group_ref`, derived so the virtual member cannot drift out of `groups`), and the group
      itself is a **view flag** — `UiState::zapret_view` plus its own `zapret_cursor` and
      `zapret_viewport_start` — that never touches `status.current_group_id` and never writes a row.
      `table::zapret_table` is a sibling of `server_table` (same viewport/cursor/selection contract,
      columns `> * # strategy platforms tier test`), the group bar keeps its `G:Zapret  i/n` shape and
      swaps subscription/traffic for `engine: <status>`, the header counts the table it is showing, and
      the reducer's `row_count()` gives both tables one set of bindings while `is_server_row_action`
      makes server-row actions inert (and announced) inside the view. `Enter` → `zapret_row_select`
      activates, switches or stops, stopping **only** when the cursor row is the strategy already
      running; the cursor now wins in `active_zapret_selector()` while the view is current (ADR-0035
      decision 4's interim rule, superseded where the group exists).
      **Two deliberate departures from §4, recorded rather than silently taken:** the entry is always
      in the order (presence is not conditioned on liveness, so `[`/`]`, the bar's `i/n` and the header
      cannot move under the user), and `z`-off therefore does not make the group disappear or hand off
      focus. Still not built: the group-list badge, a strategy details modal, and the §13.3 SSE event
      (the TUI polls the two read routes).
- [x] **S6 — the four reports from a real session.** → ADR-0037 (which amends ADR-0036 decision 2 and
      ADR-0033 decision 3). The quit path tears down every plane the embedded runtime owns; the `*`
      marker and the bar's `engine:` field read the engine rather than the catalog; the engine's state
      is pushed as `Event::ZapretEngineChanged` (defined since the domain types landed and never
      emitted); and the virtual entry's presence follows the plane, which reverses ADR-0036 decision 2.
      See the progress log below.
- [x] **S7 — three reports from the next session.** → ADR-0039 (which amends ADR-0034 decision 2 and
      extends ADR-0037 decision 3).
      («1/75 хотя реальных групп 74») the virtual entry was numbered as a position in `groups`; it
      is *named* now (`G:Zapret  Z/74`), and the denominator is the count `[`/`]` actually walks.
      («лаги интерфейса существенные») `zapret_enable`/`zapret_disable`/`toggle_tun` and the
      confirmed exchange ran through `rt.block_on` **inside the event loop**; a plane transition is
      now a spawned task behind a polled handle (`PendingWork`, `PlaneIntent`, `run_plane_intent`,
      `apply_pending_plane`), with the catalog re-read inside the task so the render thread does no
      I/O on that path either.
      («модалка уже есть но не тогда когда надо появляется, так как состояние неверно система
      отслеживает») **the real defect, and the reason this slice exists:** ADR-0034 decision 2
      asserted that "the modal appears exactly when the backend would have refused", and that was
      never true — the backend refuses on a *held* slot, the TUI decided on an *observed-ready* one,
      and `runtime_slot_ready` needs a health tick to become true. The window between a plane's apply
      and its first observation is exactly the window the user acts in, so the modal was skipped
      where it was required and the user got a refusal instead. `UiState::tun_plane_held()` /
      `zapret_plane_held()` are the exclusion's own predicates (wider than the header's; `Idle` and
      `Failed` do not hold the path), and every entry point plus the confirm handler uses them.
      See the progress log below.
- [x] **S8 — the strategy sweep and the remembered choice.** → ADR-0040. The tester of §9.4 was
      complete and unreachable: no `Client::zapret_test`, no route, no binding. `l` in the virtual
      group now walks the catalog from the cursor down (`ZapretService::sweep_step` → activate → probe
      → re-resolve), because a probe is an ordinary HTTPS request and measures *whatever datapath is
      steering* — testing a strategy without activating it would report the incumbent's result under
      the candidate's name. It is an `OperationKind::ZapretTest` on the scope `zapret:sweep` (progress,
      cancellation, `TestBusy`), it always restores the pre-sweep datapath (`restored` / `left
      stopped` / `untouched`), and the first failure ends the walk rather than measuring the rest
      against a datapath that step never established. The measurement is persisted as a **degree**
      (`test_answered`/`test_total`/`test_clear_groups`, migration `0006`) and pushed per step through
      `Event::ZapretStrategyChanged` — the strategy-row half of §13.3, defined since the domain types
      landed and never emitted until now. Separately, `zapret_engine_state.last_strategy_id`
      (migration `0007`) remembers the chosen strategy: written by `zapret_set_active` (the only place
      a strategy is chosen), deliberately *not* cleared by a stop, read back into the engine event by
      the bridge, and preferred over the catalog's `active` flag by `active_zapret_selector`. The
      engines cannot start without a strategy, so `z` still activates one — the user accepted that
      («тогда приемлемо»); what changed is that it is now the one they last chose.

## 6. Verification

- `cargo fmt` + `cargo clippy --workspace --all-targets` (workspace lints are `unsafe_code=forbid`,
  clippy all+pedantic; `missing_errors_doc`/`too_many_lines` allowed).
- `cargo test -p neko-control --test zapret_slice` and the `neko-runtime`/`neko-platform` zapret unit
  tests (they deliberately never touch a live daemon — keep that property).
- **State at the end of S5:** `cargo fmt --check` clean; `cargo check --workspace --all-targets
  --locked` clean; `cargo test --workspace` **551 passed / 0 failed / 1 ignored** (`neko-tui` 50, up
  from 34 — the S5 cursor, order, bar and table tests; `neko-runtime` 215, `neko-platform` 49,
  `nekotui` 7, `zapret_slice` 3); `scripts/verify-static.py` 79 passed with its one pre-existing
  build-cache failure; clippy warning counts unchanged by this work (every finding is in code the
  slices did not touch).
- Manual (macOS, privileged): `just zapret-dev-enable '<s>'`, then `just zapret-dev-stop` **must** leave the
  datapath down *and* (in the embed/no-service case) no `zapretd` process / no loaded job;
  `nekotui zapret status` must say which of the two it is (`placement` line).
  `d` → Install service must install `nekotuid` **and** write both zapretd plists, and **not** load
  the job (loading happens on the first daemon-mode enable).
- `cargo run -p nekotui` (TUI): `z` next to `t`; enabling TUN while zapret is live must not leave a
  rooted packet filter steering.

## 8. Progress log (keep this current)

- **2026-09-28 — ADRs written.** Four ADRs record the decisions this work took, so the reversal of
  ADR-0029 and the amendment of ADR-0030 are documented rather than silent:
  `ADR-0033` (placement/lifecycle + `stop` = teardown, amends ADR-0029),
  `ADR-0034` (exclusion liveness + the confirmed switch, amends ADR-0030),
  `ADR-0035` (the header control + the interim strategy selection, extends ADR-0031),
  `ADR-0036` (the virtual `Zapret` group as a view in the navigation order, extends ADR-0035).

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
- **2026-09-28 — S3a done (the S3 remainder).** (a) "Install service" installs both agents:
  `service_action(Install)` → `RuntimeHandle::zapret_install_jobs` → `ZapretdEngine::install_jobs`,
  which renders both plists, compares, and copies — and stops there, because the job can only be
  bootstrapped once a strategy document exists (ADR-0033 decision 5). It is split into
  `job_install_steps()` so the "no authorization when current / embed installs nothing" properties
  are unit-testable without a password prompt. (b) The embed orphan guard: `zapretd_guard_command` +
  `flush_orphaned_anchor` at embed start (upstream's dead-man's switch, one shot, on the lease the
  spawn already took), and the child's stderr is now drained continuously (`drain_child_stderr`,
  4 KB cap) so `describe_embed_failure` reports upstream's own reason instead of a socket timeout.
  (c) `status` gained a `placement` line — service / embedded / none — from both placements'
  socket liveness, and the "not installed (installed on the first enable)" line now names the two
  ways a job actually gets installed. **Verified:** `cargo test --workspace` green (platform 49,
  runtime 215, nekotui 7), clippy warning counts unchanged, `cargo fmt --check` clean,
  `scripts/verify-static.py` 79 passed (the 1 failure is the pre-existing build-cache check).
- **2026-09-28 — S5 done (the last slice of this file's scope).** The virtual `Zapret` group is built
  and recorded in `ADR-0036`. Navigation: `GroupRef::{Zapret, Real(usize)}` with a *derived*
  `[Zapret] + groups` order behind `group_count`/`group_ref_at`/`group_ref_position`/
  `current_group_ref`, so `[`/`]`, the group bar's `i/n` and the header's counter all read one order
  and none of them indexes `groups` directly any more. The group itself is a view flag
  (`UiState::zapret_view`) with its own cursor and viewport: entering it makes no API call, leaving
  it restores the server catalog with no round trip, `status.current_group_id` is never touched and
  nothing is written to `groups` — which is the "must not be a `groups` row" rule from §4.2 held in
  code rather than in a comment. `table::zapret_table` is a sibling of `server_table` (same viewport
  window, cursor/marker columns and selection rule), the group bar keeps its shape and swaps
  subscription/traffic for `engine: <status>`, `header_line` counts the table it is showing, and
  `reducer::row_count()` gives both tables one set of bindings while `is_server_row_action` makes
  server-row actions inert **and announced** inside the view — acting on an invisible server row is
  the same class of lie the rest of this work exists to prevent. `Enter` → `zapret_row_select`
  activates, switches (one `ZapretEngineSlot::start`, never stop-then-start) or stops, and stops only
  when the cursor row *is* the strategy already running. `active_zapret_selector()` now prefers the
  view's cursor while the view is current, superseding ADR-0035 decision 4 exactly where the group
  supplies the selection; a stale cursor (a re-import mints a fresh id) falls back instead of being
  offered to the engine. **Two deliberate departures from `zapret-open-work.md` §4, both recorded in
  ADR-0036 rather than taken quietly:** the entry is *always* in the order — presence is not
  conditioned on liveness, because a group that vanishes when the plane stops moves `[`/`]`, the
  bar's `i/n` and the header counter under the user — and therefore `z`-off does **not** make the
  group disappear or hand focus to a neighbour. Tests: `neko-tui` 50 (was 34).
- **2026-09-28 — S6 done: the four reports from a real session, fixed at their causes.** The build
  was complete and still wrong in the way the notes' own thesis predicts — the UI claimed states the
  machine was not in. The reports and the causes:
  («при закрытии nekotui не закрывается zapretd в embed режиме») `run_blocking`'s quit handler gated
  the `QuitRuntime` modal — the only path that *awaits* `stop_runtime()` → `Command::Stop` →
  `stop_all` — on `effective_connection_count() > 0`, which counts **proxy** connections; the raw
  tier owns none, so the exit fell through to `break` and the actor's own teardown is a task nothing
  awaits. Fixed with `UiState::runtime_owns_live_plane()` (= connections ‖ `tun_active()` ‖
  `zapret_active()`) and a modal body that names the planes.
  («звездочка … а написано внизу что отключено», «нажатие на стратегию отключает сиреневую кнопку»)
  `table::zapret_table` drew `*`/green from `ZapretStrategySummary::active` — a **database column**
  the TUI re-reads only on request — so after a disable the star survived on a stopped strategy while
  the bar said `engine: off`. The marker, the style and `zapret_row_select`'s "is this the row already
  running?" now use `UiState::zapret_running_strategy()` (engine status `Running` **and** a named
  strategy), and `toggle_zapret` re-reads the catalog afterwards via the new
  `refresh_zapret_catalog`. Root of the staleness: **`Event::ZapretEngineChanged` existed and had
  never been emitted** — `AppService::spawn_zapret_event_bridge` now reads the watch channel that was
  already there (`RuntimeHandle::subscribe_zapret`) and emits it, the TUI handles it, and
  `zapret_engine_label` takes the whole snapshot so a `Running` engine with a `last_error` reads
  `degraded` rather than "running". `run_blocking` also reads the zapret state once **before the
  first frame**, because the bootstrap carries only what the coordinator knows — nothing, on a fresh
  process — while the raw tier can be live from a previous session.
  («виртуальная группа видна даже когда мы не включили zapret подсистему») presence now follows the
  plane: `zapret_entry_present()` = `zapret_active()` gates the four order readers, and
  `reconcile_zapret_view()` (once per loop iteration, where every source of the change converges)
  leaves the view when the entry goes — which *is* §4's focus handoff, since the view never touched
  `status.current_group_id`. `switch_group_position` now switches on the `GroupRef` instead of
  re-deriving a real index by subtracting a constant, which the conditional offset would have made
  wrong the moment the plane stopped. **This reverses ADR-0036 decision 2** and is recorded in
  `ADR-0037`; the consequence that the empty strategy list is no longer reachable inside the group is
  recorded there too rather than hidden.
  **Verified:** `cargo test --workspace` 555 passed / 0 failed / 1 ignored (`neko-tui` 54, was 50);
  `cargo check --workspace --all-targets --all-features --locked` clean; `cargo fmt --check` clean;
  `scripts/verify-static.py` 79 passed with its one pre-existing build-cache failure; clippy's
  warning count unchanged. The macOS embed spawn/reap path is still **unexecuted** here — decision 1
  is what a privileged run would exercise end to end.
- **2026-09-28 — S7 done: the switch is decided on the held plane, and it is no longer awaited.**
  Three reports, and the third was the substantive one.
  («сейчас при переключении на группу например пишет 1/75 хотя в обычном состоянии реальных групп 74
  и пишет 1/74 … для виртуальной zapret группы нужно писать или 0/74 когда на ней или лучше даже
  Z/74») `render::zapret_group_text` computed `position = group_ref_position(..) + 1` over
  `group_count()`, and `group_count()` adds the virtual entry — so the bar claimed `1/75` on a
  machine whose last real group is `74/74`, a total no `]` walk reaches. The entry is **named**, not
  numbered (`G:Zapret  Z/74`), and the denominator is `groups.len()`. The entry stays *in* the order;
  only the counter stops numbering it, and the test asserts both halves so a later change cannot make
  the denominator hide a real entry.
  («при включении/отключении движка zapret, включении/отключении стратегии лаги интерфейса
  существенные — синхронно выполняется влиянии на интерфейс») Every plane transition went through
  `rt.block_on` **inside the event loop**: `toggle_zapret`'s `zapret_disable`/`zapret_enable` and
  `Action::Tun`/the `PlaneSwitch` confirm's `toggle_tun`. Bringing the raw tier up spawns a
  privileged process and waits for its control socket, so input and repaint stopped for the whole
  duration. Transitions are now spawned tasks behind a polled handle — the `PendingImport` idiom —
  collected by `is_finished()` + `rt.block_on(finished_handle)` (which returns at once) and applied
  by `apply_pending_plane`. The two slots live in one `PendingWork`; `PlaneIntent` names the five
  transitions (the two confirmed exchanges are *sequences*, because the intermediate state is not a
  state the user asked for); `PlaneOutcome` carries the runtime snapshot, the engine snapshot and the
  catalog, and **the catalog re-read happens inside the task**, so the render thread does no I/O on
  this path at all. `apply_pending_plane` writes all three from the one outcome — the convergence is
  the point, because the reported confusion was three readers updated at three different moments. A
  second plane control is refused while one is in flight (they are *flips*; `toggle_tun` inverts the
  current request, so a second press would cancel the first), and the refusal is announced.
  («во время включения tun … кнопка сиреневая и виртуальная группа отключается, но когда жмём `z` то
  только тогда написано отключено … модалка уже есть но не тогда когда надо появляется, так как
  состояние неверно система отслеживает. Без модалки строго не должно переключаться с zapret на tun
  и наоборот») **This is the defect the slice exists for.** ADR-0034 decision 2 asserted the property
  that makes the modal trustworthy — "the modal appears exactly when the backend would have
  refused" — and **it was never true in the code**. The two sides asked different questions: the
  backend refuses on a *held* plane (`tun.is_some()`, `raw_tier_is_live()`), while the TUI decided on
  `tun_active()`/`zapret_active()`, which are built on `runtime_slot_ready()` =
  `applied == Running && observed.ready`, with `tun_active()` additionally requiring a ready primary
  connection. The health observation arrives on a tick, so from a plane's apply until its first
  observation the TUI said "not live" while the backend would have refused — and that interval is
  precisely the one in which a user who has just watched the button change presses the other key. The
  modal was skipped exactly where it was required, and the user got a backend refusal
  (`ZapretMutualExclusionTun`) or a no-op instead of the confirmation. `UiState::tun_plane_held()` and
  `UiState::zapret_plane_held()` are now the exclusion's own predicates: wider than the header's (a
  plane that is starting, stopping or degraded still holds the path — `desired` is consulted too,
  because the toggle flips the request before any apply reports back), narrower than "the engine
  exists" (`Idle`/`Failed` hold nothing, so they do not raise a modal). All three entry points and the
  confirm handler use them, and the engine's own snapshot is re-read immediately before the decision
  (`refresh_zapret_engine`, split out of `refresh_zapret_state`) because it is the only reader that
  survives a process boundary. `Esc` still leaves both planes exactly as they were; the backend still
  refuses coexistence as defence in depth. One client-shape consequence is carried in the intent
  rather than re-derived: `Client` has `toggle_tun`, not `set_tun(bool)`, so a TUN that is already
  going down (`applied` running, `desired` off) still holds the path but must **not** be flipped —
  `PlaneIntent::SwitchToZapret` carries `stop_tun`, decided once from the state the modal was raised
  on. **Verified:** `cargo test --workspace` 560 passed / 0 failed / 1 ignored (`neko-tui` 59, up
  from 54 — the five new `plane_exclusion_tests`, each written as a pair that pins the *width* of the
  predicate against `tun_active`/`zapret_active`); `cargo check --workspace --all-targets
  --all-features --locked` clean; `cargo fmt --all -- --check` clean; clippy adds no finding in
  `app.rs`/`state.rs`/`render.rs`; `scripts/verify-static.py` 79 passed with its one pre-existing
  build-cache failure. `ADR-0039` records the four decisions.
- **Still open after S6/S7** (stated so it is not implied to be done): the wedge watchdog of D4; the
  group-list **badge**, a strategy **details** modal, and the §13.3 SSE event for zapret changes
  (`ZapretEngineChanged` is now emitted, so the engine half of §13.3 is done; the strategy-row half —
  `ZapretStrategyChanged` — is still never emitted, and the TUI still polls
  `GET /v1/zapret/catalog`); the capture-window exposure of `zapret-open-work.md` §5.2 (no fix
  chosen, by design); and **one privileged run on a real machine** for the macOS embed
  spawn/reap/install path, which is code-complete and unexecuted here. S7 changes *where* that path
  runs (a spawned task rather than the render loop) and does not exercise it.
  **S8 closes the §13.3 strategy-row half** (`ZapretStrategyChanged` is now emitted by the sweep, and
  the TUI patches the row from it); the remaining readers that still poll are the ones that want a
  full catalog rather than a row, which is a different question.
  **This paragraph is the S6/S7-era subset. §8.2 is the full, verified list** — the four real holes
  and the six open questions, each checked against the tree, with the two audit claims that did not
  survive the check marked **[corrected]**.

- **2026-09-28 — S8 done.** Two asks from one session, one substantive.
  («в виртуальной группе при нажатии `l` должно последовательно от выбранной стратегии и ниже
  проводить тесты zapret специальные наши … сколько из скольки эндпоинтов … и/или метки `Y+D` … и
  запоминать в бд … чтобы потом видеть результаты к стратегии») **Reconnaissance first, and it
  changed the shape of the answer:** the tester of §9.4 was already complete — `ZapretService::test`,
  the fixed endpoint set, the 60 s per-strategy rate limit, a persisted verdict — and what was missing
  was every way to *reach* it (no `Client::zapret_test`, no `/v1/zapret/test`, no binding). That is
  why the feature read as absent. **Then the physical constraint decided the design:** the probe is an
  ordinary HTTPS GET through the OS stack, so it measures whatever datapath is steering at that
  moment — there is no way to address a strategy. A "test this strategy" that did not activate it
  would report the *incumbent's* result under the candidate's name, which is worse than reporting
  nothing. So `l` is a **sweep**: `ZapretService::sweep_step` does `enable` → `test(refresh = false)`
  → re-`resolve`, and `run_zapret_sweep` walks from the cursor to the end of the catalog. `refresh =
  false` because the rate limit exists to stop a *process* re-probing inside a minute, and a 74-row
  walk whose second half was answered from the first half's cache would be measuring nothing. The
  first failure **ends** the walk (continuing would measure the rest against a datapath the failed
  step never established), the pre-sweep datapath is restored on every exit path including
  cancellation, and the restore's own outcome is part of the closing message (`restored` / `left
  stopped` / `untouched`) because "it worked" and "the machine is where you left it" are different
  facts. It runs as an `OperationKind::ZapretTest` on the scope `zapret:sweep`, so progress,
  cancellation and `TestBusy` all come from the registry that already does those. The TUI finds it to
  cancel by **kind**, not through `operation_matches_action`, because `l` means a server latency test
  everywhere else and one action naming both operations would let the two cancel paths reach for each
  other's work. **The degree.** `x/y` alone cannot distinguish "all of YouTube missed" from "one
  endpoint of each of four services missed", so `ZapretTestReport::degree()` computes
  `ZapretTestDegree { answered, total, clear_groups }` while the runtime still holds the probe results,
  and the row stores it in the same statement as the verdict (`test_answered`/`test_total`/
  `test_clear_groups`, migration `0006`). `clear_groups` names only groups where **every** endpoint
  answered — that is the report's `Y+D` — and it is stored as a comma-separated run of names rather
  than a bitmask so the target set is not duplicated; the runtime's own test pins that the group names
  are distinct, start with distinct letters and contain no comma, which is what makes the encoding
  safe and is the reason that test exists. `Event::ZapretStrategyChanged` — defined when the domain
  types landed, never emitted — now carries the pair per step, and the TUI patches the one row under
  the same `update_rev` guard `ServerPatched` uses; that is the strategy-row half of §13.3, and it is
  what makes a minutes-long sweep readable while it runs instead of only at the end. The cell's colour
  follows the **verdict**, not the ratio: a strategy the engine calls unreachable while some endpoints
  answered is still one that does not work, and green on the strength of `7/9` would be the row
  arguing with its own verdict.
  («при включении zapret `z` сразу активируется стратегия первая … если можно сделать чтобы не
  включалась стратегия первая … но возможно без включения стратегии никак не запустить — тогда
  приемлемо», then «нужно чтобы хотя бы запоминало последнюю … по умолчанию первую включаем, но если
  пользователь ранее когда-либо включал другую — то при следующей активации активироваться эта
  должна, а не первая») **The report answers itself and the code confirms it:** `zapretd`/`nfqws`/
  `winws` are configured *from* a strategy document (`Daemon.Run` loads it before binding the socket,
  and the daemon's own default is not ours), so a strategy-less "zapret mode" does not exist to
  enable; the user accepted that. The unacceptable half was the *choice*, and the cause was structural
  rather than a missing default: `disable` clears the catalog's `active` column, so the fallback chain
  ended at `strategies.first()` — the memory had nowhere to live. `zapret_engine_state.last_strategy_id`
  (migration `0007`) is that place. It is written by `zapret_set_active(Some(id))` — the only place a
  strategy is chosen, so choosing *is* remembering and no caller can forget — as an upsert, because it
  must not depend on the engine-state row already existing; it is **not** cleared by
  `zapret_set_active(None)`, because surviving a stop is the whole point; `zapret_save_engine_state`
  omits the column on purpose and that omission is load-bearing (it is the write a `disable` performs,
  and a "completed" column list there would erase the memory on every stop); and the FK is
  `ON DELETE SET NULL`, so a deleted strategy does not leave a dangling id. A store test pins both
  halves — survives a stop, cleared by a delete. **One hole found while wiring the reader:** the
  engine event bridge forwards the *runtime's* snapshot, and the runtime owns no preference — it
  answers `last_strategy_id: None`, because the column belongs to the store. Forwarding that unchanged
  would erase the remembered choice on every transition, *including the stop that must not erase it*,
  and every subscriber would inherit the erasure; the bridge now completes the snapshot from the store
  before emitting, at the one place all readers pass through, rather than leaving each reader to patch
  it. `UiState::active_zapret_selector()` is the reader, ordered cursor → remembered (validated
  against the catalog, since the row can be gone) → the catalog's `active` row → the first; the
  catalog's flag stays as the rung below rather than being dropped, because it is what carries an
  upgrade forward from a database written before `0007`.
  **Refusals, said out loud:** `l` is refused while a plane transition is in flight (a second
  transition would cancel the first) and while TUN holds the packet path — the latter because every
  step would be measuring TUN and the backend refuses the activation for exactly that reason, so the
  choice is a sentence that explains it versus an operation the user watches fail on step one.
  **Verified:** `cargo test --workspace` **575 passed / 0 failed / 1 ignored** (`neko-tui` 66, up from
  59 — the sweep lookup, the state patch, the remembered selector and the degree cell; `neko-api` 5;
  `neko-runtime` 217; `neko-control` 39 + 1 ignored; `neko-store` 23); `cargo check --workspace
  --all-targets --all-features --locked` clean; `cargo fmt --all -- --check` clean;
  `scripts/verify-static.py` 79 passed with its one pre-existing build-cache failure. Clippy: the
  sweep initially added three findings in `neko-control/src/app.rs` (two `single_match_else`, one
  `redundant_closure`) — all three rewritten rather than allowed — and one in `neko-tui/src/app.rs`
  (`match_wildcard_for_single_variants`, because adding the `ZapretStrategyChanged` arm left the `_`
  covering only `BackendReady`), fixed by **naming** the variant instead of widening the allow, so the
  match is now exhaustive and a future event cannot be dropped from the repaint path by accident.
  `neko-tui` is at 26 lib warnings (baseline 27), `neko-control` 8 (was 11), no new lint category
  anywhere. `ADR-0040` records the four decisions.

### 8.1 Skeleton for the remaining slices (so the groundwork is recorded, not re-derived)

> **Every slice of this file is now built** (S1, S2, S3 + S3a, S4, S5, S6, S7, S8 — see §5 and the
> progress log above; ADR-0033/0034/0035/0036/0037/0039/0040 record the decisions). The skeletons
> below are kept as the design record of how they were planned, not as a to-do list.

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

**S5 — virtual `Zapret` group (skeleton, from `zapret-open-work.md` §4.2). → built, see ADR-0036.**
- Replace index-only group navigation with `enum GroupRef { Zapret, Real(GroupId) }` and derive
  `[Zapret] + groups`; never fabricate a `GroupSummary`/`groups` row.
  **As built:** `Real(usize)` — an index into `groups`, not a `GroupId`, because every call site this
  replaced was already index-based and the virtual arm carries no id at all.
- `table.rs::server_table` renders strategies (from `zapret_catalog`) while `Zapret` is current;
  `Action::SelectConnect` branches to activate/deactivate/switch.
  **As built:** a *sibling* `table::zapret_table` rather than branches inside `server_table` — the
  two rows are different types with different columns, and what they share (viewport, cursor/marker
  columns, selection rule) is a contract, not code.
- Focus move on `z`-off when the virtual group held focus.
  **Not built** in S5, deliberately: the entry stayed in the order when the plane stopped, so there
  was no neighbour to hand focus to without moving the user off a table they were looking at.
  **Built in S6** (ADR-0037 decision 2): the entry now leaves the order with the plane, so
  `reconcile_zapret_view()` *is* the handoff — the view never touched `status.current_group_id`, so
  the bar and the table return to the real group that was already selected.

### 8.2 What is left — the residue, verified against the tree (2026-09-28)

> **This is the authoritative "what is not done" list.** It exists because an audit of the whole
> subsystem read the docs, not the code, and the docs are of three different ages — so its summary
> was partly wrong in both directions. Every claim below was re-checked against the working tree
> before being written here; the two that did **not** survive the check are marked **[corrected]**
> rather than dropped, because a wrong list is worse than none and the correction is itself a
> finding. Nothing here is a decision; it is the residue.

**At a glance.** Four real holes, six open questions — of which **O2 and O3 are now closed** (ADR-0050,
ADR-0051; see the entries below), leaving four. Of the four holes, **one is the product's own
surface** (the TUI tails, O5) and three are *bootstrap/service-tier* work — which is the right
priority order now that the strategy workflow lives in the TUI (see the note above §1).

#### The four real holes

| # | Hole | Marker | Evidence (verified in the tree) |
|---|---|---|---|
| **H1** | **No `winws` supervisor.** Windows has a compile target and vendored pins but no engine that can start. | not done | `crates/neko-runtime/src/zapret/engines/` holds `mod.rs`, `nfqws.rs`, `zapretd.rs` — **no `winws.rs`**. `host.rs` exports `pending::HostEngine` for `#[cfg(not(any(target_os = "linux", target_os = "macos")))]`, and its test `the_host_engine_refuses_where_the_backend_is_a_later_step` asserts `ErrorCode::ZapretEngineUnavailable`. This is Z5 §1 item 2, still `partially`. |
| **H2** | **The proxy tier (Mode A) is a compiling stub.** Reachable, does nothing. | not done | `crates/neko-runtime/src/zapret/proxy.rs`: `ProxyEngineSupervisor::start` returns `ErrorCode::ZapretEngineUnavailable` / `"proxy-tier engine is not implemented yet"`; `stop` is `Ok(())`, `health` is `Stopped`, `pid` is `None`, `privileged` is `false`, all under `#[allow(clippy::unused_async, clippy::unused_async_trait_impl)]`. Post-MVP by intent. |
| **H3** | **Z6 is not started.** | not started | `docs/architecture/` has `zapret-bootstrap-z0…z5.md` and **no `z6`**. |
| **H4** | **No exit criterion has been executed on a live machine** — and one record contradicts itself about it. | not executed | Z3 (`zapret-bootstrap-z3.md` §1) and Z5 (`…z5.md` §1) say so in their own status lines. **Z4 disagrees with itself:** `zapret-bootstrap-z4.md`'s status line still reads "the exit criterion is **not executed**", while `zapret-open-work.md` §1 records the demonstration — "a real `zapretd` (v0.2.0) was installed, bootstrapped, and activated `general-alt9`", YouTube unblocked, 2026-09-27. One of the two is stale; the z4 status line was not updated after the demonstration. **[corrected]** The audit's "Z4 executed 2026-09-27" comes from `zapret-open-work.md` §1, **not** from the Z4 record — the Z4 record claims the opposite, so treat "Z4's criterion is discharged" as *unreconciled* until the z4 status line is fixed. Z3 needs a Linux runner with `CAP_NET_ADMIN`; the macOS embed spawn/reap/install path (ADR-0033) is code-complete and unexecuted here. |

#### The six further open questions

- **O1 — the §5.2 capture-window exposure** (`zapret-open-work.md` §5.2). The test that pins it is
  `crates/neko-runtime/src/zapret/capture.rs`, `a_window_that_reaches_the_ephemeral_range_steers_our_own_replies`
  (~line 485) — it **pins the exposure, not a fix**, and says so in a comment. The corpus UDP window
  `50000-50100` sits inside the ephemeral range on both targets, so a UDP reply this host sends to a
  local client can be handed to `nfqws`; enabling the game filter widens the window to `1024-65535`
  (every TCP packet this host sends). Five options are tabled in §5.2 and none is chosen; the
  "obvious" one (`ct state new`) is wrong, because the desync acts on the ClientHello, not the SYN.
  **Not unfinished work — an open question.**
- **O2 — the §3.1 rustls divergence. CLOSED (ADR-0050).** On the *desynced* path the probe
  (reqwest + rustls) timed out on YouTube hosts where `curl` (LibreSSL) and `python ssl` (OpenSSL)
  succeeded; off the desynced path all three agreed. The probe was measuring the **rustls** path, not a
  browser's. A user's report supplied the second observation that made the choice for us: their Windows
  box running `general-alt9` answered all nine endpoints to `curl` *and* to our own exit, while the
  product's probe through that exit reported 6/9 with exactly the three YouTube SNIs cut, and
  `sing-box`'s log showed the connection starting and no server bytes coming back. `reqwest` is now
  built with `native-tls` (SecureTransport / SChannel / OpenSSL — what `curl` uses); the same exit
  scores 9/9 in twelve runs out of thirteen. The `l` caveat below is closed with it. The companion
  change is **ADR-0051** (retry an endpoint that did not answer; do not follow redirects), and the
  row-level half of the same "do not claim a state you are not in" principle is **ADR-0052**.
- **O3 — the tester-vs-reference gaps** (`zapret-open-work.md` §3, seven concrete defects). **Five
  closed:** the budget is spent once (the body drains inside what is left of it), there is no separate
  connect budget (deliberate — see `PROBE_TIMEOUT`), the probes run in parallel
  (`default_max_parallel`), the DPI signature is reported (`ProbeFailureKind`, and the stored `detail`
  carries `source()` through `error_chain`), and the budget is the reference's 5 s. **Two are
  deliberate divergences rather than open work:** `--connect-timeout` is not mirrored, and the endpoint
  set is the nine-endpoint MVP rather than all of `targets.txt`. The reference's ranged POST is still
  not mirrored — `docs/architecture/zapret-tester-ctl-ref.md` records why.
- **O4 — the D4 wedge watchdog** (this file §4 / D4). **Verified absent:** there is no `watchdog` or
  `wedge` token anywhere under `crates/neko-runtime/src/`. The *embed* half of D4 is done
  (ADR-0033); the watchdog — stop the engine when the datapath has stayed `!running`/`Degraded` for a
  bounded number of consecutive 500 ms health ticks — is **not built**.
- **O5 — the UI tails.** (a) the group-list **badge** — Z5's exit criterion names it ("the catalog
  shows it in its own group **with a badge**"); (b) a strategy **details** modal; (c) **no Share
  binding** — **verified:** `Share`/`share` does not appear in `input.rs`, `action.rs` or
  `bins/nekotui/src/zapret.rs` at all, while the codec *does* exist (`neko-import/src/export.rs:260`,
  `zapret_share_uri`, the `zapret://` link of handbook §14.5). So the **last clause of Z5's exit
  criterion has no UI path** — the codec is done, the key is not bound. **This is the TUI-owned hole
  and therefore the priority one.**
- **O6 — stale metadata.** Two records still assert the TUI/API do not exist, which the code
  contradicts. Neither is wrong about the *code*; each is wrong about its own age:
  - `project.json.activeSlice` — its `title` and `exitCriterion` still say "the TUI is not written,
    so the criterion's own precondition — 'reachable from the TUI' — is unmet by construction" (Z5,
    `in-progress`). The S8 edit touched `done` / `remaining` / `record` / `exitCriterionEvidence` /
    `touchedCrates` / `workingTree` / `headCommit` but **not** `activeSlice`.
  - `zapret-bootstrap-z5.md` — status line "the TUI and API halves are unbuilt"; §1 item 4 "`neko-api`
    contains no reference to zapret at all" (now **five** routes, named once as
    `wire::ZAPRET_*_PATH`); §1 item 5 "`neko-tui` render, hotkeys, modals — not started" (now S4–S8);
    §8.5 "`neko-api` `/v1/zapret/*` and the SSE event — untouched" and "the header control —
    designed, not built".
  Both should be synchronised. This is the cheapest item on the list and the one most likely to
  mislead the next reader.

#### Where the remaining work sits, given the shift of surface

- **TUI-owned — the product's own surface, and therefore the priority:** **O5** (badge, details
  modal, Share binding) and the macOS embed run in **H4** — that run *is* what the TUI's `z`
  exercises. (O2's `l`-sweep caveat was the third item here and is closed by ADR-0050.)
- **Bootstrap/service tier — kept for initialisation and service only:** **H1** (`winws` supervisor —
  Windows bring-up), the **Z3** Linux exit criterion, and keeping
  `nekotui zapret {status,list,capture,test}` runtime-free and lock-free. These are *how the engine
  and the strategy set get initialised and checked*, not how a user works with strategies.
- **Neither — blocked on a decision rather than on code:** **O1** (§5.2 window). **O2** (§3.1
  rustls) used to sit here and is now closed by ADR-0050 — the decision was made on measurement, which
  is what "a choice, not a build" was waiting for.
- **Cheap and worth doing first:** **O6** — sync `project.json.activeSlice` and
  `zapret-bootstrap-z5.md` (status line, §1 items 4–5, §8.5) so the next reader is not told the TUI
  does not exist.

## 7. Orienting notes / traps

- **S6's own trap, and the one to remember when touching this UI:** three separate readers of the
  raw tier's state existed — the catalog's persisted `active` column, `UiState::zapret`, and
  `RuntimeSnapshot::applied.slots.zapret` — and they can all disagree. The rule ADR-0037 settles is
  that **the engine's snapshot is the authority for "what is running"** (marker, bar, `Enter`'s
  stop-vs-switch decision) and the catalog is only the *fallback selector* for a bare `z`. A new
  surface that reads the catalog's `active` flag to decide something about the machine reintroduces
  the exact defect S6 removed.
- `Event::ZapretEngineChanged` is emitted by `AppService::spawn_zapret_event_bridge` from
  `RuntimeHandle::subscribe_zapret()`, and **the bridge completes the snapshot from the store before
  emitting** — the runtime answers `last_strategy_id: None` because the column belongs to the store,
  and forwarding that unchanged erased the remembered choice on every transition. A new field that
  lives in `zapret_engine_state` but not in the supervisor's own state has to be read back there, at
  the one place every subscriber passes through, rather than patched by each reader.
  `Event::ZapretStrategyChanged` is emitted by the sweep (`emit_zapret_step`) — the strategy-row half
  of §13.3. A test outcome changed by *another* process is still only seen by the next catalog read,
  which is why the TUI re-reads the catalog when a `ZapretTest` operation finishes.
- **S8's own trap, and the one to check before "just adding a test button":** the probe is an ordinary
  HTTPS request through the OS stack, so it measures **whatever datapath is currently steering** — it
  cannot address a strategy. Any surface that claims to test a strategy without activating it is
  reporting the incumbent's result under the candidate's name. The same constraint is why a sweep
  restarts the engine once per step, why the first failure has to *end* the walk (the remaining rows
  would be measured against a datapath the failed step never established), and why `l` is refused
  while TUN holds the path rather than started and failed.
- **Two sources of truth about a strategy, answering two questions.** The catalog's `active` column is
  "what is switched on" and `disable` clears it; `zapret_engine_state.last_strategy_id` is "what was
  chosen" and a stop deliberately does not clear it. `active_zapret_selector()` reads them in that
  order (remembered, then active, then first) and validates the remembered id against the catalog,
  because the row can have been deleted since. Conflating the two reintroduces «сразу активируется
  стратегия первая».
- The virtual `Zapret` entry is present **iff** `zapret_active()`. Anything that changes that
  predicate (a new plane state, a new liveness source) must go through `reconcile_zapret_view()` in
  the TUI loop, or the view can be left current with no entry behind it.
- **`l` means two things, and which one is decided by `state.zapret_view` before the
  "acts on a server row" guard runs.** In the view it is the sweep; everywhere else it is a server
  latency test. The two operations are found by different lookups on purpose — the sweep by
  `OperationKind::ZapretTest` (`active_zapret_sweep`), the latency test through
  `operation_matches_action` — because routing both through one action would let `l` on a server group
  cancel a sweep running behind it. The footer's `l` binding still reads `latency` inside the view;
  the entry notice is what says otherwise, and the binding table is not context-sensitive.
- `project.json` and `CHANGELOG.md` are updated with each commit. The S5 commit (eb50689) emptied
  `untouchedCrates` (`neko-tui` moved to `touchedCrates`), added two `done[]` entries for S1–S4 + S3a
  and S5, and rewrote the three `remaining[]` entries that said the TUI half, the header control and
  the §15 surface were unbuilt. **S6 adds a `done[]` entry for itself, moves `headCommit` to `2b9b3b7`
  (the commit it sits on), and narrows the two `remaining[]` entries and the `exitCriterionEvidence`
  that spoke of the §13.3 SSE event as entirely missing** — the engine half is now emitted, the
  strategy-row half is not. `record` now names ADR-0033…0037 and this file. **S7 adds a `done[]` entry
  for itself, moves `headCommit` to `42dad63` (the commit it sits on), and names ADR-0039 in
  `record`.** **S8 adds a `done[]` entry for itself, moves `headCommit` to `267bb0a` (the commit it
  sits on — the S7 commit), and names ADR-0040 in `record`.**
- **S7's own trap, and the one to check before touching any plane control:** there are now **two
  widths** of "the plane is live", and using the wrong one is silent. `tun_active()`/`zapret_active()`
  are the *header's* predicates — "is this plane steering this session's traffic", which needs an
  observed-ready slot (and, for TUN, a ready primary connection). `tun_plane_held()`/
  `zapret_plane_held()` are the *exclusion's* — "does this plane have the packet path", which is true
  for a plane that is starting, stopping or degraded. The backend refuses coexistence on the *held*
  question, so a decision made from the header's predicate skips the confirmation modal for the whole
  transition window, which is exactly when the user presses the key. Any new surface that gates on
  the conflict must use the held pair; any new surface that *paints* must use the active pair.
- **A plane control is a *flip*, and the render thread must never await one.** `toggle_tun` inverts
  the current request rather than setting a value, so (a) two controls issued before the first lands
  cancel each other out — hence the in-flight refusal — and (b) "stop TUN" is only the same call as
  "flip TUN" while TUN is *wanted*. A plane transition is a spawned task (`PlaneIntent` →
  `PlaneOutcome`) polled from the loop; putting an `rt.block_on` back around any of these re-freezes
  the interface for the length of a privileged process spawn.
- ADR-0029 chose the system LaunchDaemon **on purpose** (root + pf + outlives the session). Changing
  to embed reverses a documented decision → needs a new/amended ADR, not a silent code change.
  **Done: `ADR-0033` amends it** (with `ADR-0034` amending ADR-0030 and `ADR-0035` extending
  ADR-0031).
- The `run_elevated` path runs one-shot commands; a long-lived elevated child (decision 1A) is a new
  elevation mechanism — check `neko-platform/src/elevation.rs` before assuming reuse.
- Keep read-only diagnostics (`status`, `list`, `capture`, `test`) runtime-free and lock-free — that
  is what lets them run beside a TUI.
- `no_proxy()` on probes is intentional; don't "fix" it.
