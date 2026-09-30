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

Ten reports from one session. (1)–(5) came in the first message, (6) was added in the second, (7) came
**after the first six were reported done** — it is a correction to (3)'s fix, and it is the one this
document's §1.7 exists for. (8)–(10) came in the third message, after (7) was reported done; they are a
**second batch on the same iteration** and are diagnosed in §1.8–§1.10.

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
7. **The correction to (3), which (3)'s fix did not settle.** "Finish this inside the same iteration — you
   did not finish the zapret strategies. The zapret group is **again** added by the zapret ecosystem
   install script into the list of groups as an ordinary group, it is empty, although the list says it has
   22 strategies. The point is that the zapret group must **not** appear in the list of ordinary groups! It
   is a special **virtual** group which sits next to `default` and is virtual. Work this out properly,
   architecturally, and implement the correct addition and display."
   Note the shape of the failure: (3) was fixed by making the stored row *readable*, and the readable row
   is what (7) reports. The bug was the row's **existence**, not its contents.
8. **Bug — AUX with no Primary promotes the server to Primary.** "If the primary is not connected and we
   enable aux, then instead of enabling aux the selected server is set as primary. Think about how to do
   this properly, architecturally, for us — and what the header should look like when there is aux but no
   primary (we thought a slightly lighter grey — i.e. yet another header colour state)."
9. **Centralize the base port.** "We currently have base port 2080 and the first aux is 2081. Find all the
   places where the distribution ports are set and centralize that base-port variable in the code, with all
   the other ports derived from it. So: right now it is 2080 and the first aux will be 2081, but if we set
   3055 as primary in the code, the first aux (whether for a server or zapret) will be 3056. And implement
   the binary accepting an environment variable that sets the base starting port before the command runs —
   you can even make a recipe that runs the packaged version with a port specified (2080 by default in the
   recipe and omittable, but if a number is written, pass the base port correctly)."
10. **The virtual `Zapret` group takes >500 ms to open.** "A small detail — when we switch to the virtual
    zapret group, for some reason the interface switch is delayed by more than half a second, which looks
    suspicious and says something is not optimal, since switching between ordinary groups is under 100 ms.
    Check and fix."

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

### Issue 7 — the raw tier's storage partition is listed as an ordinary group (ADR-0062)

**The row is required, and that is the part that takes a second look.**

* `zapret_strategies.group_id TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE`
  (`crates/neko-store/migrations/0004_zapret.sql:54`) — the strategies need a parent row. So
  `ZapretService::ensure_group` (`crates/neko-control/src/zapret.rs:816`) creates one on import, and it
  **must** keep doing so. That row is the raw tier's **storage partition**; it is not a group.
* The user's surface for those strategies is the **virtual `Zapret` entry** (ADR-0036), which
  `zapret-open-work.md` §4 specifies as *"first in the group list, next to `default`"* — and which is
  already implemented: `UiState::zapret_entry_present` / `group_ref_at` put it at position 0, ahead of the
  pinned `Default`. So the ordering is **right** and must not change.
* What was wrong is that `AppService::groups` (`app.rs:357`) and `AppService::bootstrap` (`app.rs:303`)
  returned `db.list_groups()` **verbatim**, so the `G` modal listed the partition *as well as* the virtual
  entry. `group_manager_rows` (`crates/neko-tui/src/modal/mod.rs:33`) reads `state.groups`, so the
  partition became a row. Before (3)'s fix it read `0 srv`; after it, `22 strategies` — which is what the
  user saw and reported.

**Planned change — a boundary, not a renderer.**

1. `GroupKind::is_user_group()` = `Manual | Subscription` — one `const fn` in `neko-domain` answering "is
   this a group a user manages?".
2. `crates/neko-control/src/groups.rs` (new): `user_groups(Vec<GroupSummary>) -> Vec<GroupSummary>` and
   `complete_group_reorder(visible, stored)`. The second exists because `neko-store::reorder_groups`
   insists on *every* group exactly once and the caller can only see the user's.
3. `AppService::groups` **and `AppService::bootstrap`** filter through it. The bootstrap is the load-bearing
   one: it is the TUI's **first** list, so a partition left there is a row the modal renders before any
   reload can remove it.
4. `require_user_group` + `not_a_user_group`; `create_group`/`update_group` refuse a non-user `kind`;
   `rename_group`/`update_group`/`delete_group` refuse a non-user target; `reorder_groups` completes the
   permutation.
5. `UiState::set_groups` becomes the single funnel for `UiState::groups` (the field is documented as
   holding only managed groups), and `from_bootstrap` fills the field empty and calls it. Five assignment
   sites in `neko-tui/src/app.rs` become `state.set_groups(…)`.
6. `group_manager_rows`' `match` on the kind is **deleted** — with the invariant stated, the branch is
   dead, and a "safety net" that renders a violation legibly is how this defect survived an iteration.

**Do not** filter in `neko-store` (`ZapretService::catalog`/`ensure_group` need partitions, and
`export_json_v1`/`legacy_backup` need them to be lossless) and **do not** filter in a view (the modal's
cursor, `[`/`]` and the bar's `i/n` must read one permutation). The boundary is `AppService` because that
is what the TUI, the CLI and `/v1/groups` / `/v1/bootstrap` all read.

### Issue 8 — `toggle_aux` delegates to `connect_primary`, and the plan model has no "no Primary" state

Two halves, and only the first is the obvious one.

**The action.** `AppService::toggle_aux` (`crates/neko-control/src/app.rs:1457`) opens with

```rust
if current.applied.connections.is_empty() {
    return self.connect_primary(server_id).await;
}
```

so with nothing applied, `+` / `shift+<n>` on a server row **promotes it to Primary on 2080** instead of
putting it on an AUX slot. The shortcut reads as a convenience ("the first connection is the Primary"), and
it is wrong for a key that names a slot: `shift+1` means port 2081, and the user gets 2080.

**The model.** Removing the shortcut is not enough, because the plan model cannot *express* the state it
would produce. `DesiredRuntime::normalize` (`crates/neko-domain/src/runtime.rs:44`) **forces** index 0 to
be the Primary:

```rust
let primary_pos = self.connections.iter().position(|c| c.primary).unwrap_or(0);
self.connections.swap(0, primary_pos);
for (index, conn) in self.connections.iter_mut().enumerate() {
    conn.primary = index == 0;
}
```

and `toggle_aux`'s own final loop repeats the same rule (`app.rs:1572`). Downstream the conflation is
assumed everywhere: `compile_plan` reads `desired.connections[0]` as the Primary
(`crates/neko-runtime/src/singbox/compiler.rs:51`), `compile_aux` iterates `.skip(1)`
(`compiler.rs:200`), `preserve_role_ports`/`assign_missing_ports` treat `connections[0]` as the role port
(`crates/neko-runtime/src/coordinator.rs:1491,1552`), and `apply_runtime` writes
`primary: idx == 0` (`coordinator.rs:1359`). So an AUX-only set is not representable, and the shortcut is
what hides that.

**The correct model.** The `primary` flag is already a *role* — `connect_primary`'s own doc says so
("The Primary port is a role, not an identity", `app.rs:1389`). A set of channels may therefore hold the
role **zero or one** times, and `normalize` must preserve the role instead of inventing it. The list order
stays "Primary first when there is one", because that is what every reader assumes; what changes is that
"there is one" becomes a question rather than an axiom.

Consequences to handle:
* TUN is carried by the Primary's config (`single_config(..., tun_bridge_port)`, `compiler.rs:67-86`) and
  the system proxy dials the Primary's port (`app.rs:1715`), so both need a Primary. `toggle_tun` must
  refuse an AUX-only set with a message rather than build a plan whose bridge has no listener.
* The connection ceiling is "16 total, one of which is the Primary" — with no Primary the honest ceiling is
  the **pool** (15), which is also what the bounded allocator enforces.

**The header.** `header_mode` (`crates/neko-tui/src/render.rs:276`) has five states keyed by
`primary_active()` / `system_proxy_active()` / `tun_active()` / `selected_id`. An AUX-only runtime has
`primary_active() == false`, so it currently falls through to `SERVER SELECTED` (blue) or `RUNTIME OFF`
(muted) — the screen says nothing is running while a listener is up. The requested state is a **sixth**:
a slightly lighter grey than the idle surface, its own label (`AUX`), and `neutral: true` so the runtime
controls keep their neutral palette.

### Issue 9 — the base port is written down four times, and only two of them derive

The distribution ports are one block — `base`, `base+1 … base+15` — but they are spelled in four places,
and two of them are literals that cannot follow the base:

| where | what it says | derived? |
|---|---|---|
| `neko-platform/src/config.rs:30,44` | `socks_port: u16`, default **2080** | **the source** |
| `neko-runtime/src/coordinator.rs:1557-1563` | AUX search starts at `primary_port + 1`, span `AUX_POOL_SPAN` | ✔ derived |
| `neko-runtime/src/zapret/exit.rs:150` | `HOST_PORT_BASE = 2081` | ✘ literal |
| `neko-control/src/zapret.rs:1915-1920` | `exit_slot_port(slot) = HOST_PORT_BASE + slot - 1` | ✘ derived from a literal |

So the runtime's AUX pool follows a configured `socks_port` while the zapret exit pool does not: set
`socks_port = 3055` and the AUX listeners move to 3056+ while the exits stay on 2081. `AUX_POOL_SPAN` is
already tied to `exit::HOST_PORT_SPAN` (`coordinator.rs:1524`) — the *span* is centralized, the *base* is
not. `neko-tui/src/app.rs:1279` is a fifth spelling: `.map_or(2080, …)` for the digit→port computation
behind `ToggleAuxPinned`.

**Planned change.** One module owns the block; everything else asks it.

1. `crates/neko-domain/src/ports.rs` (new, pure): `DEFAULT_BASE_PORT`, `AUX_SLOTS`, `AUX_SPAN`,
   `aux_port(base, slot)`, `aux_range(base)`, `BASE_PORT_ENV`, `parse_base_port`.
2. `AppConfig::socks_port` is documented as **the base port**, defaulted from `DEFAULT_BASE_PORT`, and
   `load_or_create` applies the environment override to it — in memory, not written back, so
   `NEKOTUI_BASE_PORT=3055 nekotui` moves the block for one run and leaves the config alone.
3. `exit.rs` loses `HOST_PORT_BASE`; the exit allocator and `exit_slot_port` take the base.
4. The TUI must not invent the base: it reads it from the owner (`InfoSnapshot`), which is also the honest
   answer in remote mode, where the TUI has no local config at all.
5. A `just` recipe runs the packaged bundle with the port passed through.

### Issue 10 — opening the virtual group does two blocking API round trips on the keystroke

`enter_zapret_view` (`crates/neko-tui/src/app.rs:1841`) calls `refresh_zapret_state` **synchronously**
before flipping `zapret_view`:

```rust
refresh_zapret_state(client, rt, state);          // -> rt.block_on(zapret_catalog()) + rt.block_on(zapret_engine())
request_router_check(client, rt, pending, true);  // async, correct
if !state.zapret_view { state.zapret_view = true; … }
```

`refresh_zapret_catalog` / `refresh_zapret_engine` (`app.rs:507,519`) each do `rt.block_on(client.…)`, so
the keystroke waits for two full round trips — and the catalog read is a store query plus a catalog read,
which is where the half second goes. The comment two functions away already states the rule this violates:
the router check is async precisely because "opening the `Zapret` view must not wait for that"
(`app.rs:72`).

**Planned change.** Flip the view first and land the reads asynchronously, the way `PendingRouter` and
`PendingPlane` already do: a `PendingZapret` in `PendingWork`, polled in the event loop, whose result fills
`zapret_catalog` + `zapret` and places the cursor if the catalog arrived after the view opened. An
ordinary group switch (`switch_group_index`) is a single `set_current_group` call, which is why it is
under 100 ms — that is the budget this path has to meet.

---

## 2. Order of work and status

| # | Item | Status |
|---|---|---|
| 1 | `process::run_quiet` + route all inheriting child spawns through it (issue 2, part of 5) | done |
| 2 | `service.rs` stops inheriting; `launchctl`/`systemctl` stderr goes into the error detail | done |
| 3 | `elevation.rs` stops inheriting (probes, askpass, keepalive) | done |
| 4 | `sync_container_bypass` decides before authorizing; non-interactive reconcile | done |
| 5 | `delete_group` refuses a non-empty zapret group; modal prints the strategy count | done (the modal half **superseded** by #10) |
| 6 | SIP003 alias canonicalization + decode-then-split | done |
| 7 | unified AUX pool allocator + pinned-slot eviction in both directions | done |
| 8 | tests, gates (`fmt`/`check`/`test`/`verify-static.py`/clippy) | done |
| 9 | ADRs, CHANGELOG, `project.json`, iteration 17 report | done |
| 10 | **issue 7** — the group boundary: `is_user_group`, `neko-control::groups`, both filtered readers, the mutation refusals, `UiState::set_groups`, the modal branch deleted | done |
| 11 | re-run every gate after #10; extend the ADR/CHANGELOG/report/`project.json` records | done |
| 12 | **issue 8** — the role is a role: `DesiredRuntime` may hold no Primary (`normalize`, `primary()`/`aux()`, compiler, coordinator) | done |
| 13 | **issue 8** — `toggle_aux` stops promoting; the ceiling follows the pool; `toggle_tun` refuses an AUX-only set | done |
| 14 | **issue 8** — the sixth header state (`AUX`, a lighter grey surface) + tests | done |
| 15 | **issue 9** — `neko-domain::ports`; `AppConfig` base port + `NEKOTUI_BASE_PORT`; the exit pool derives; `InfoSnapshot.base_port` reaches the TUI | done |
| 16 | **issue 9** — the `just` recipe that runs the packaged bundle with the port passed through | done |
| 17 | **issue 10** — `PendingZapret`: opening the virtual group stops blocking on the catalog and the engine | done |
| 18 | re-run every gate after #12–#17; extend ADRs/CHANGELOG/report/`project.json`/this doc | done |

**Batch 2 is finished.** ADRs written: **ADR-0063** (the block has one base port), **ADR-0064** (the
Primary is a role the plan may hold zero times), **ADR-0065** (opening the virtual group is a read, not
a wait). Final batch-2 gate numbers: `fmt` clean · `cargo check --workspace --all-targets --locked` zero
warnings · `cargo test --workspace --locked --no-fail-fast` **675 passed / 0 failed / 1 ignored** ·
`scripts/verify-static.py` **83 passed / 1 failed** (the pre-existing archive-hygiene check; three
invariants added and the header one extended) · clippy identical to baseline in every touched crate.

**Final gate numbers (after the last edit, i.e. after #10):** `fmt` clean · `cargo check --workspace
--all-targets --all-features --locked` zero warnings · `cargo test --workspace --locked --no-fail-fast`
**663 passed / 0 failed / 1 ignored** · `verify-static.py` **80 passed / 1 failed** (the pre-existing
archive-hygiene check) · clippy **zero new warnings** in every touched crate, with `neko-runtime` one
*below* baseline (32→31) because the `sync_container_bypass` rewrite removed an `unnecessary_not`, and
`neko-domain`/`neko-control`/`neko-tui` identical to baseline after the boundary work (1 / 9 / 28).

**Two traps met while finishing, worth keeping:**
* `grep -c "^warning:"` over clippy's output counts clippy's own `generated N warnings` summary line, so
  it reads one high. Use the summary line's number, or subtract one.
* A group's `revision` is bumped by every write to its contents, so a store test that writes and then
  deletes must re-read the revision between the two — `delete_group` is revision-checked *before* it looks
  at the contents, and a stale revision answers `StaleRevision` instead of the refusal under test.
* The SIP003 static-verifier invariant had to be **repointed** at `canonical_sip003_plugin`'s new home in
  `neko-domain`; leaving it pointing at the deleted `known_sing_box_shadowsocks_plugin` would have failed
  the gate for the very defect the ADR fixes.
* A `GroupSummary` does **not** derive `PartialEq`, so a "did this list change?" comparison has to be on
  `(id, revision)` or not exist at all. `set_groups` returns `()`, and the one caller that needs a
  `changed` flag (`Event::GroupsChanged`) already sets it after a successful read.
* Removing `GroupKind` from `groups.rs`'s top-level `use` breaks the **test module**, which reaches it via
  `use super::*` — the doc links need the explicit-path form
  (`[`GroupKind::is_user_group`](neko_domain::GroupKind::is_user_group)`) instead.

**ADRs written:** ADR-0057 (a child of the TUI never inherits the terminal), ADR-0058 (a background
reconcile never asks for a password), ADR-0059 (the AUX pool is one pool, occupants displace each other),
ADR-0060 (a zapret group is deleted only when it holds no strategies — **decision 1 superseded by
ADR-0062**), ADR-0061 (a SIP003 plugin is judged by its canonical name), ADR-0062 (the raw tier's storage
partition is not a group the user manages). Six, not the four this doc first planned: issue 2's "never
inherit the terminal" rule is its own decision with fifteen call sites, and issue 7 turned out to be a
correction to issue 3's fix rather than a separate bug — which is itself worth an ADR, because the reason
the first fix failed is the reason the second one deletes code instead of adding a branch.

## 3. Files touched (kept current as the work proceeds)

### Batch 2 — issues 8, 9, 10 (this is the list to keep current now)

* `crates/neko-domain/src/runtime.rs` — `normalize` preserves the role; `primary()`, `aux()`, `has_primary()`.
* `crates/neko-domain/src/ports.rs` — **new**: the base port and every derivation from it.
* `crates/neko-domain/src/dto.rs` — `InfoSnapshot.base_port` (serde-defaulted).
* `crates/neko-platform/src/config.rs` — the base port is the documented source; the env override.
* `crates/neko-runtime/src/singbox/compiler.rs` — Primary optional, AUX from the role.
* `crates/neko-runtime/src/coordinator.rs` — role-aware port preservation/allocation; `AppliedConnection.primary`.
* `crates/neko-runtime/src/zapret/exit.rs` — `HOST_PORT_BASE` **removed**; the span derives from `ports`.
* `crates/neko-control/src/zapret.rs` — `exit_slot_port(base, slot)`, the allocator and the range check take the base.
* `crates/neko-control/src/app.rs` — `toggle_aux` (no promotion, pool-sized ceiling), `toggle_tun` refusal, `info()`.
* `crates/neko-tui/src/state.rs` — `base_port`; the header predicate for AUX-only.
* `crates/neko-tui/src/render.rs` + `theme.rs` — the sixth header state.
* `crates/neko-tui/src/app.rs` — `exit_slot_port(state.base_port, slot)`; `PendingZapret` and its poll.
* `justfile` — the packaged-with-a-port recipe.
* `scripts/verify-static.py` — invariants for the role, the base port and the non-blocking view entry.

### Batch 1 — issues 1–7 (done)

* `crates/neko-platform/src/process.rs` — `run_quiet`, `run_quiet_async`, `run_quiet_at`.
* `crates/neko-platform/src/service.rs` — all four `Command` sites.
* `crates/neko-platform/src/elevation.rs` — six `Command` sites + `tun_bypass_commands` gains the
  interactive/non-interactive split.
* `crates/neko-platform/src/system_proxy.rs`, `identity.rs` — one site each.
* `crates/neko-runtime/src/xray/mod.rs`, `supervisor.rs`, `recovery.rs` — kill sites.
* `crates/neko-runtime/src/coordinator.rs` — `sync_container_bypass` ordering + non-interactive flag;
  bounded `find_available_port`.
* `crates/neko-store/src/actor.rs` — `delete_group` guard.
* `crates/neko-domain/src/group.rs` — `GroupKind::is_user_group` + the variant doc that says a `Zapret`
  row is storage, not a group.
* `crates/neko-control/src/groups.rs` — **new**: the boundary (`user_groups`, `complete_group_reorder`).
* `crates/neko-control/src/app.rs` — the two filtered readers, `require_user_group`/`not_a_user_group`, the
  mutation refusals, `reorder_groups`; plus `release_aux_exit` / `toggle_aux` / `zapret_enable_at`.
* `crates/neko-control/src/lib.rs` — `pub mod groups;` + re-exports.
* `crates/neko-tui/src/state.rs` — the `groups` invariant, `set_groups`, `from_bootstrap`, tests.
* `crates/neko-tui/src/app.rs` — five `state.groups = …` → `state.set_groups(…)`; the strategy→slot
  direction evicts the connection.
* `crates/neko-tui/src/modal/mod.rs` — the kind branch **deleted**; the row test replaced.
* `crates/neko-import/src/normalize.rs` — plugin canonicalization + decode.
* `crates/neko-runtime/src/singbox/compiler.rs` — same allowlist, kept in agreement.
* `crates/neko-control/src/zapret.rs` — pool reservation from the exit side + eviction helper.
* `scripts/verify-static.py` — the repointed SIP003 invariant + the new group-boundary invariant.
* `docs/adr/ADR-0057…0062`, `CHANGELOG.md`, `project.json`, `docs/iteration_reports/…-17-report.md`.

## 4. Notes for whoever resumes

* Do not bump the sing-box pin for issue 4 — the defect is ours (see §1).
* `is_free` probes `127.0.0.1` only; that is sufficient because a wildcard holder makes a specific-address
  bind fail, so it is **not** changed.
* The store's schema does **not** change in this iteration: no new migration, no `CURRENT_SCHEMA_VERSION`
  bump. Issue 3 is a guard, and issue 7 is a read boundary — neither touches a column.
* **The `zapret` group must never come back into the ordinary group list.** If a future change makes it
  appear, the first question is not "why is it rendering" but "which reader stopped filtering" — the
  predicate is `GroupKind::is_user_group`, and there are exactly two readers that must apply it
  (`AppService::groups`, `AppService::bootstrap`) plus the TUI's `set_groups` funnel as the second half.
  `scripts/verify-static.py` asserts all three, so a regression fails the gate rather than the user.
* `nekotui zapret catalog` and `nekotui doctor` read the store **directly** and still see partitions. That
  is correct for the first (the raw tier's own surface) and a known cosmetic inconsistency for the second.
* Every check that needs a container runtime, root, or a TTY is `not-run` here and must say so.

### Decisions already settled for batch 2 (do not re-litigate)

* **The Primary is a role, and a set may hold it zero times.** The list order stays "Primary first when
  there is one"; `normalize` stops *inventing* the role. Everything that reads `connections[0]` becomes a
  question about `primary()` instead.* **`tun_enabled` requires a Primary** (its bridge inbound lives in the Primary's config) and so does
  the system proxy (it dials the Primary's port). Both **resolve** one rather than refuse: `ensure_primary`
  picks the persisted selection (`profile.selected_server_id`, remembered across a restart), promoting it
  if it is already in the set and adding it if not, else promotes the first connection already up, else the
  action says "select a server". This restores the pre-AUX-only behaviour where enabling `t`/`o` with
  nothing connected started the last-working server. `compile_plan` keeps a hard refusal because it cannot
  read a selection.
* **The header's sixth state is a *lighter* grey than `HEADER_IDLE_SURFACE`**, with `neutral: true` — the
  state means "a channel is up and the Primary role is not", which is neither "off" nor "selected".
* **The base port has exactly one definition** (`neko-domain::ports::DEFAULT_BASE_PORT`) and one runtime
  value (`AppConfig::socks_port`, which the environment may override). `exit::HOST_PORT_BASE` is deleted
  rather than re-pointed: a second literal is the defect, not its value.
* **The env override is not persisted.** `NEKOTUI_BASE_PORT` moves the block for one run of one process;
  writing it back would make a launcher flag a permanent configuration change.
* **The TUI never invents a port.** It gets the base from the owner over `InfoSnapshot`, because in remote
  mode it has no local config and the daemon's block is the one that is actually in use.
* **`enter_zapret_view` flips the view first.** The catalog and the engine snapshot are reads, not
  decisions, and the existing `PendingRouter`/`PendingPlane` pattern is the shape to copy.
