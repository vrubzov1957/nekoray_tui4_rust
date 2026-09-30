# nekotui-rs — iteration 17 working notes

**Purpose of this file.** It is the working memory for iteration 17, written so that the work survives a
context compaction: the task statement, the code fields each task touches, the diagnosis, the planned
change, and what is already done. The *deliverable* is
`docs/iteration_reports/nekotui-rs-iteration-17-report.md`; this file is scratch and is not a report.

**Base commit:** `08123cc` (iteration 16 is uncommitted on top of it, in the working tree).
**Iteration:** 17. **Project id:** `nekotui-rs`.

**Environment.** `export PATH="/opt/homebrew/bin:$PATH"`; toolchain 1.98.1; Python at
`/Users/user/.workbuddy-ai/binaries/python/versions/3.13.12/bin/python3`. No Docker, no root, no `ps` in
this shell, so anything that needs a container runtime or a TTY cannot be executed here — those checks are
recorded as `not-run` with the exact command.

---

## 0. The task, verbatim in intent

Six reports from one session. (1)–(5) came in the first message, (6) was added in the second.

1. When Xray is being latency-tested, or sing-box runs more than ~3 groups, starting sing-box does not
   fully work — it writes a lot of open-port noise.
2. Some system actions (`d` — install/change the service) corrupt the interface: rows shift and duplicate,
   stray text such as `Could not find service app.nekotui.nekotuid in domain for user gui: 501` appears,
   the header/hotkey bar is lost and the server list ends up where the header was. The service itself
   installs/stops correctly; only the TUI is wrecked, and only a full restart of the TUI fixes it.
3. Deleting the real-but-apparently-empty `zapret` group (the one the `zapret-ctr-setup` recipe creates)
   makes every strategy vanish from the virtual `Zapret` group. Desync must go: there must not be a group
   that reads as empty, and deleting an empty group must not delete strategies.
4. `ss://` share links carrying a SIP003 plugin (`simple-obfs`, `v2ray-plugin`) are reported as
   `sing-box • unsupported • shadowsocks_sip003_plugin • SIP003 plugin '…' is preserved for export but is
   not supported by the pinned sing-box runtime`. Find the real cause and fix it; bumping the pinned
   sing-box (1.14) is allowed **only if** 1.14 has something 1.13.21 lacks.
5. Recent iterations tried to make TUN need root **once** (following `Throne`). Instead the system now asks
   for the sudo password *more* often, and can ask it randomly in the background while nothing is being
   changed. Make it one real request, and never prompt from a background path.
6. `shift+<n>` on a server row correctly replaces *another server* already on port 208N, but when a
   **zapret strategy's exit** publishes on 208N it refuses with "busy by a foreign process" and does
   nothing. The AUX pool is supposed to be **one** pool: the action should take the slot, whichever kind of
   occupant is on it (a host connection or a zapret exit).

---

## 1. Diagnosis (what the code actually does)

### Issue 2 — every child process of the application inherits the TUI's terminal

`std::process::Command::status()` / `tokio::process::Command::status()` inherit **stdout and stderr**.
The TUI runs on the alternate screen with raw mode on, so any byte a child writes lands inside the
rendered frame: the frame scrolls, ratatui's diff repaint then draws against a shifted buffer, and the
layout comes apart exactly as reported.

The reported string is `launchctl`'s own error, and it is produced by **polling**:

* `crates/neko-platform/src/service.rs:39` — `status()` runs `/bin/launchctl print gui/<uid>/app.nekotui.nekotuid`
  with `.status()`. When the job is not loaded this prints
  `Could not find service "app.nekotui.nekotuid" in domain for user gui: 501` to **stderr**.
  `status()` is called by `snapshot()`, which `AppService::service_status()` calls, which the TUI calls on
  `Action::Service`, `Action::Engine`, `Action::Autostart` — and by the periodic status refresh.
* `crates/neko-platform/src/service.rs:22` — `systemctl --user is-active` (Linux) — same shape.
* `crates/neko-platform/src/service.rs:366` — `systemctl --user is-enabled` in `autostart_enabled()`.
* `crates/neko-platform/src/service.rs:449` — `command()`, used by `install`/`start`/`stop`/`uninstall`/`set_autostart`.
  This is the one the `d` keystroke reaches: `launchctl bootout`/`bootstrap`/`kickstart` chatter goes
  straight into the frame.

Other inheriting sites found in the same sweep (same class of defect, fix them together):

* `crates/neko-platform/src/elevation.rs:161` (`sudo -n -v` probe in `tun_command`),
* `crates/neko-platform/src/elevation.rs:888` (`sudo -n -v` probe in the Linux `pkexec`/`sudo` path),
* `crates/neko-platform/src/elevation.rs:1071` (`pkexec setcap` — interactive, but still),
* `crates/neko-platform/src/elevation.rs:1352` (`authorize_macos_sudo`'s `sudo -n -v` probe),
* `crates/neko-platform/src/elevation.rs:1373` (`sudo -A -v` askpass),
* `crates/neko-platform/src/elevation.rs:1395` (**the keepalive thread's `sudo -n -v`, every 60 s, forever**),
* `crates/neko-platform/src/system_proxy.rs:103` (`gsettings set`, Linux),
* `crates/neko-platform/src/identity.rs:70` (Windows `cmd /C exit 0`),
* `crates/neko-runtime/src/xray/mod.rs:225` (`/bin/kill`),
* `crates/neko-runtime/src/supervisor.rs:290` (`term_command(...).status()`),
* `crates/neko-runtime/src/recovery.rs:239,243` (`/bin/kill`, privileged kill).

**Planned change.** Add one helper in `neko-platform::process` that never inherits:
`run_quiet(program, args) -> Result<Output, PublicError>` with `stdin(null)`/`stdout(piped)`/`stderr(piped)`,
and route every site above through it. `service::command()` keeps its `Result<(), PublicError>` contract but
reports the child's trimmed stderr in the error detail. The interactive `sudo -A -v` also moves to
`Output` — the password dialog is `osascript`, not the terminal, so nothing user-facing is lost.

### Issue 5 — the reconcile asks for authorization before it knows whether it has work, and a background thread writes to the terminal

Two distinct defects, both in the macOS privilege path:

* **`sync_container_bypass` authorizes before deciding** (`crates/neko-runtime/src/coordinator.rs:1697`).
  It calls `neko_platform::elevation::tun_bypass_commands(...)` — and `tun_bypass_commands` calls
  `authorize_macos_sudo(runtime_dir, "route the container traffic directly")` at
  `crates/neko-platform/src/elevation.rs:546` — **before** it consults
  `bypass::packet_filter_document()`. So a TUN with no container router to keep out of it (the common case)
  raises an askpass dialog and then does nothing. The `!tun_running` branch likewise authorizes in order to
  run a `pfctl -F` flush that has nothing to flush. And `sync_container_bypass` is called from the runtime
  **health tick** (`coordinator.rs:346`), so the prompt can appear while the user is doing nothing — the
  router set changes whenever containers come and go.
* **The sudo lease keepalive inherits the terminal** (`elevation.rs:1395`). When the lease is not live,
  `sudo -n -v` prints `sudo: a password is required` to stderr **every 60 seconds, forever**, into whatever
  terminal the process has — which in embedded mode is the TUI. That is the "randomly, in the background"
  half of the report, and it is also an instance of issue 2.

**Planned change.**

1. `sync_container_bypass`: decide first, authorize second.
   * `!tun_running` **and** no rule recorded as installed by this run → return `Ok(())`, touch nothing.
   * `tun_running` but `packet_filter_document()` is `None` → return `Ok(())` before building commands.
2. A non-interactive form of the bypass commands for the background reconcile: it may spend an
   authorization that is **already live** (`sudo -n`, or the setuid helper) and must never open a dialog.
   The user-initiated TUN apply keeps the interactive form. This is the change that makes "one real
   request" true.
3. Every sudo invocation in `elevation.rs` stops inheriting stdio (issue 2's helper).

### Issue 3 — a `GroupKind::Zapret` group reads as empty and its deletion cascades into the catalog

* `zapret_strategies.group_id TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE`
  (`crates/neko-store/migrations/0004_zapret.sql:54`).
* `GroupSummary::server_count` is 0 for a zapret group **by construction** (it holds strategies, not
  servers — `crates/neko-domain/src/group.rs:9-11`); the row already carries
  `zapret_strategy_count` (`group.rs:21-23`), which the group modal does not read.
* `crates/neko-tui/src/modal/mod.rs:66` renders every stored group as
  `"{name} · {kind:?} · {server_count} srv · rev {revision}"` → a zapret group **always** prints `0 srv`,
  i.e. the UI tells the user it is empty.
* `crates/neko-store/src/actor.rs:1801` `delete_group` deletes the row unconditionally (apart from the
  last-group guard), so the cascade takes every strategy with it, and the virtual `Zapret` view — which is
  a view over the catalog — goes empty.
* Precedent for the guard already exists two functions away: `update_group` refuses a kind change while
  the losing side is non-empty (`actor.rs:1719-1734`).

**Planned change.** (a) The group modal prints the strategy count for a zapret group, so it can never read
as empty. (b) `delete_group` refuses to delete a zapret group that still holds strategies, with a
`Conflict` naming the count — a genuinely empty zapret group still deletes cleanly and touches no strategy.

### Issue 4 — the SIP003 plugin name is not canonicalized, and the plugin value is not split after decoding

Two independent causes, both in `crates/neko-import`:

* **Aliases.** `known_sing_box_shadowsocks_plugin` (`crates/neko-import/src/normalize.rs:623`) accepts only
  `obfs-local` and `v2ray-plugin`. `simple-obfs` is the *project* name of the plugin whose SIP003 binary is
  `obfs-local`; `obfs` is Clash's name for the same thing. Both are emitted in the wild and both are the
  same plugin sing-box already supports — so the fix is to **canonicalize the alias**, not to call the
  server unsupported. `crates/neko-runtime/src/singbox/compiler.rs:502` has the same two-name allowlist and
  the same problem.
* **Splitting before decoding.** `parse_ss` (`crates/neko-import/src/protocols/uri.rs:543`) splits the
  `plugin` query value on the first `;`. `url::form_urlencoded::parse` decodes once, so a value that is
  percent-encoded *twice* (common when a subscription re-encodes the whole URI) arrives with `%3b` as its
  separator: the split finds no `;`, the entire option string becomes the plugin name, and the allowlist
  rejects it. That is exactly the reported message, where the "plugin name" is
  `v2ray-plugin%3bmode%3dwebsocket%3bpath%3d…`. Fix: decode the plugin value before splitting, in
  `normalize` (the one place every import path passes through), and normalize the alias there too.

**On the version pin.** The pinned runtime is `1.13.21` (`upstream/sing-box.toml`), latest is `v1.14.2`.
The shadowsocks `plugin` / `plugin_opts` outbound fields with the `obfs-local` and `v2ray-plugin` values are
already what the compiler emits and there is a passing test for it
(`compiler.rs:779 shadowsocks_sip003_plugin_maps_to_sing_box_fields`), so nothing here needs 1.14 — the
failure is ours. **No bump.** (Re-verified against upstream docs before writing this down; see the report.)

### Issues 1 and 6 — one defect seen from two sides: the 208x pool has two writers and no single owner

* The pool is `2081..=2096`: `exit::HOST_PORT_BASE = 2081`, `HOST_PORT_SPAN = 15`
  (`crates/neko-runtime/src/zapret/exit.rs:150-152`), and `exit_slot_port(slot) = 2081 + slot - 1` for
  `slot` in `1..=16` (`crates/neko-control/src/zapret.rs:1911`). The runtime's own SOCKS base is 2080
  (`exit.rs:975`), so its AUX connections live at 2081, 2082, … — **the same ports**.
* `exit_port_reservations` (`zapret.rs:1932`) unions the runtime's *applied* and *desired* ports into the
  reserved set, so the **exit** allocator avoids the runtime. ✔
* The **runtime** allocator does not return the favour: `find_available_port`
  (`crates/neko-runtime/src/coordinator.rs:1536`) only checks the ports the runtime already owns plus
  `ports::is_free`, and it searches **128 ports upward from `primary+1`** — i.e. out of the pool and into
  2208. A *running* exit is caught by `is_free`, but a *planned* one (a pinned slot the user has just
  asked for, or one being re-pointed) is not, and neither is a port that a removed container has not
  released yet. The result is a race between the two writers:
  * issue 6: the runtime plans an AUX on 208N while an exit is (or is about to be) published there →
    `PortBusy: port 208N is busy by a foreign process`, the action does nothing;
  * issue 1: the exit publishes first, then the AUX sing-box slot tries to bind 2081…2096, one inbound per
    connection. Every colliding inbound logs `bind: address already in use`, the slot never becomes ready,
    and the more connections there are the likelier the overlap — which is the reported ">3 groups" and
    "writes a lot of open ports". The Xray latency test's sidecar adds transient holders on the same
    machine at the same time.
* `Action::ToggleAuxPinned` computes `port = primary + digit` in the TUI (`crates/neko-tui/src/app.rs:1275`)
  and `AppService::toggle_aux` (`crates/neko-control/src/app.rs:1369`) evicts a **connection** on that port
  but has no idea a container can hold it. So "replace whatever is there" is only half implemented.
* `Action::ConnectionLimit`-style ceiling: `conns.len() >= 16` (`app.rs:1465`) and 16 exit slots, but the
  pool has 16 ports total — so the two ceilings together oversubscribe the pool by 2×.

**Planned change.** Give the pool **one owner in the layer that can see both occupants** — `neko-control`,
which already reaches the runtime handle and the container carrier.

1. A single allocator in `neko-control`: the lowest free slot in `2081..=2096` that is neither held by a
   runtime connection (applied or desired) nor published by a running **transport** exit, verified with
   `ports::is_free`. `AppService::toggle_aux` fills `socks_port` from it instead of leaving `None` for the
   coordinator's own search, so the coordinator's allocator stops being a second authority.
2. A pinned slot is an **eviction**: whatever holds 208N — a connection or a transport exit — is stopped
   first, then the new occupant starts. Same rule in both directions:
   * server → slot (`Action::ToggleAuxPinned`): stop the exit publishing there, then apply;
   * strategy → slot (`zapret_aux_toggle`): stop the connection on that port, then start the exit.
3. The coordinator's fallback search is bounded to the pool so it cannot invent a port outside it; a full
   pool is `PortBusy`/`ConnectionLimit` rather than a bind failure inside sing-box.

---

## 2. Order of work and status

| # | Item | Status |
|---|---|---|
| 1 | `process::run_quiet` + route all inheriting child spawns through it (issue 2, part of 5) | done |
| 2 | `service.rs` stops inheriting; `launchctl`/`systemctl` stderr goes into the error detail | done |
| 3 | `elevation.rs` stops inheriting (probes, askpass, keepalive) | done |
| 4 | `sync_container_bypass` decides before authorizing; non-interactive reconcile | done |
| 5 | `delete_group` refuses a non-empty zapret group; modal prints the strategy count | done |
| 6 | SIP003 alias canonicalization + decode-then-split | done |
| 7 | unified AUX pool allocator + pinned-slot eviction in both directions | done |
| 8 | tests, gates (`fmt`/`check`/`test`/`verify-static.py`/clippy) | done |
| 9 | ADRs, CHANGELOG, `project.json`, iteration 17 report | done |

**Final gate numbers (after the last edit):** `fmt` clean · `cargo check --workspace --all-targets
--all-features --locked` zero warnings · `cargo test --workspace --locked --no-fail-fast` **654 passed /
0 failed / 1 ignored** · `verify-static.py` **79 passed / 1 failed** (the pre-existing archive-hygiene
check) · clippy **zero new warnings** in every touched crate, with `neko-runtime` one *below* baseline
(32→31) because the `sync_container_bypass` rewrite removed an `unnecessary_not`.

**Two traps met while finishing, worth keeping:**
* `grep -c "^warning:"` over clippy's output counts clippy's own `generated N warnings` summary line, so
  it reads one high. Use the summary line's number, or subtract one.
* A group's `revision` is bumped by every write to its contents, so a store test that writes and then
  deletes must re-read the revision between the two — `delete_group` is revision-checked *before* it looks
  at the contents, and a stale revision answers `StaleRevision` instead of the refusal under test.
* The SIP003 static-verifier invariant had to be **repointed** at `canonical_sip003_plugin`'s new home in
  `neko-domain`; leaving it pointing at the deleted `known_sing_box_shadowsocks_plugin` would have failed
  the gate for the very defect the ADR fixes.

**ADRs written:** ADR-0057 (a child of the TUI never inherits the terminal), ADR-0058 (a background
reconcile never asks for a password), ADR-0059 (the AUX pool is one pool, occupants displace each other),
ADR-0060 (a zapret group is deleted only when it holds no strategies), ADR-0061 (a SIP003 plugin is
judged by its canonical name). Five, not the four this doc first planned: issue 2's "never inherit the
terminal" rule is its own decision with fifteen call sites and deserves its own record.

## 3. Files touched (kept current as the work proceeds)

* `crates/neko-platform/src/process.rs` — `run_quiet`, `run_quiet_async`, `run_quiet_at`.
* `crates/neko-platform/src/service.rs` — all four `Command` sites.
* `crates/neko-platform/src/elevation.rs` — six `Command` sites + `tun_bypass_commands` gains the
  interactive/non-interactive split.
* `crates/neko-platform/src/system_proxy.rs`, `identity.rs` — one site each.
* `crates/neko-runtime/src/xray/mod.rs`, `supervisor.rs`, `recovery.rs` — kill sites.
* `crates/neko-runtime/src/coordinator.rs` — `sync_container_bypass` ordering + non-interactive flag;
  bounded `find_available_port`.
* `crates/neko-store/src/actor.rs` — `delete_group` guard.
* `crates/neko-tui/src/modal/mod.rs` — zapret group row.
* `crates/neko-import/src/normalize.rs` — plugin canonicalization + decode.
* `crates/neko-runtime/src/singbox/compiler.rs` — same allowlist, kept in agreement.
* `crates/neko-control/src/zapret.rs` — pool reservation from the exit side (already present) + eviction helper.
* `crates/neko-control/src/app.rs` — `toggle_aux` pool allocation and pinned-slot eviction.
* `crates/neko-tui/src/app.rs` — strategy→slot direction evicts the connection.
* `docs/adr/ADR-0057…0061`, `CHANGELOG.md`, `project.json`, `docs/iteration_reports/…-17-report.md`.

## 4. Notes for whoever resumes

* Do not bump the sing-box pin for issue 4 — the defect is ours (see §1).
* `is_free` probes `127.0.0.1` only; that is sufficient because a wildcard holder makes a specific-address
  bind fail, so it is **not** changed.
* The store's schema does **not** change in this iteration: no new migration, no `CURRENT_SCHEMA_VERSION`
  bump. Issue 3 is a guard plus a rendering fix.
* Every check that needs a container runtime, root, or a TTY is `not-run` here and must say so.
