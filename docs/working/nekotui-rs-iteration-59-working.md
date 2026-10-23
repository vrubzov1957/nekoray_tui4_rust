# Iteration 59 — one owner for the console, no blocking on the render thread, and a LAN share that reaches the network

Living document for iteration 59. Started from `HEAD` `d93dc49` (iteration 58, already pushed); the
working tree was clean at the start, so there was nothing to commit before beginning.

> **Numbering.** Completed reports end at **58**, so this work is **59**. Two decisions are taken:
> `ADR-0158` (the console reader owns the session's input mode) and `ADR-0159` (a LAN-shared exit is
> published to the host network by the product, not assumed to be). Next free ADR number is **0160**.

## 1. The assignment

The maintainer's report, verbatim in substance:

1. The iteration-58 key fix still **stutters**: navigation occasionally lags, an arrow sometimes fires
   the action of a character in the sequence (Up → Autostart), and a second later it works again.
   The interception is not architecturally right yet; finish it properly.
2. Enabling the zapret container **freezes the interface for ~10 s** (Windows), while macOS showed an
   instant footer notice before iteration 56. The same freeze on `shift+-` (LAN share). Find and remove
   the synchronous work behind it, and any other place with the same pattern.
3. A LAN-shared zapret exit says it is shared (`=` in the table) but other devices cannot use YouTube
   through `socks5://<lan-ip>:2081`, while `127.0.0.1:2081` works on the same machine. Make sharing
   actually reach the network.
4. After the exit starts, the footer sometimes says `docker inspect … failed` although the exit then
   works.
5. No firewall prompt appeared when the share was enabled (reported as an observation, not a demand).
6. Commit/push anything uncommitted first (nothing was uncommitted).

| # | Task | Done when |
| --- | --- | --- |
| 1 | One owner for console input for the whole session | a reader thread owns the console mode, the render loop only consumes events, an ANSI sequence still decodes to the intended key, and a lone `Esc` still closes a modal |
| 2 | A child process cannot poison the TUI's console | every runtime/CLI child the product spawns is started without our console |
| 3 | No backend call blocks the render thread on the zapret exit path | `+`/`shift+<n>`/`shift+-` paint a notice immediately and land later; no `block_on` of an exit read/write remains in those handlers |
| 4 | A shared exit is reachable from the LAN | on Windows/WSL the product publishes the exit on the host's LAN address(es) and reports the endpoint; the marker reflects reachability, not intent |
| 5 | A transient `inspect` right after `run` no longer fails the start | the settle poll retries an unanswerable inspect instead of tearing the container down |
| 6 | The iteration leaves its artefacts | working doc, two ADRs, CHANGELOG, docs that disagree with the code, report |

## 2. Starting state and diagnosis

### 2.1 The key stutter (task 1)

Iteration 58 clears `ENABLE_VIRTUAL_TERMINAL_INPUT` (0x0200) on entry and again immediately before
`event::poll`/`event::read` in the render loop (`crates/neko-tui/src/app.rs`). Two problems remain:

* **The window is only as small as the render cadence.** The loop clears, then waits up to 25 ms for a
  key *and* redraws the frame in between; a child that sets the flag after the clear leaves the console
  in VT mode for a whole frame, and a key pressed in that window arrives as `ESC [ A`. That is exactly
  the "occasionally, then it recovers" report.
* **Nothing prevents a child from setting it.** The carrier spawns `wsl.exe` → `docker` for every exit
  operation (`carrier.rs::output_streams_owned`), and those children inherit this console. A console
  application that enables VT input for its own output/input leaves the flag set on a console it shares
  with us.

Evidence from the code: `TerminalGuard` owns `InputModeGuard` and the loop calls `keep_key_events()`
twice per iteration; `crates/neko-runtime/src/zapret/carrier.rs:1629` is `Command::new(&program).args(..).output()`
with no `creation_flags` and no `console_hiding_flags()` — `neko_platform::process` already provides both,
and the DNS endpoint path uses them, the carrier path does not.

### 2.2 The ten-second freeze (tasks 3, 4)

The reported keystrokes are `shift+1` (start the exit on slot 1) and `shift+-` (share it). Both run on the
render thread:

| Handler | Line | What it does inline |
| --- | --- | --- |
| `zapret_aux_toggle` | `app.rs:2164` | `rt.block_on(client.zapret_exits())` — a `docker ps` through `wsl.exe`; then, for a move, `rt.block_on(client.zapret_exit_down(..))` |
| `zapret_lan_toggle` | `app.rs:2311` | `rt.block_on(client.zapret_exits())`, then `rt.block_on(client.zapret_exit_lan(..))` — which **re-creates the container** (`ZapretService::exit_share` → `exit_up_with`) |

In embedded mode those futures execute their body on the caller's thread until the first suspension, so
the render thread is inside `docker run` — the 10 s. The *start* itself already goes through
`request_plane`/`PendingPlane` (non-blocking), which is why the freeze correlates with the two keys that
first re-read the exit list, not with the plane machinery. The same pattern is what
`PendingZapret`/`PendingRouter`/`PendingFlows` were introduced to remove elsewhere; the exit path was
missed.

### 2.3 Why the LAN share does not reach the network (task 4)

Measured on the maintainer's machine (Windows 11, Docker Desktop integrated into WSL2 Ubuntu, carrier =
native `dockerd` inside that distribution, `invocation()` = `wsl -d <distro> -u root -- docker …`):

```
> docker ps -a (nekotui exits)                     # nothing nekotui-owned at the time
> wsl -d Ubuntu -- ss -ltnp | grep 2081            LISTEN 0 4096 0.0.0.0:2081 0.0.0.0:*
> netstat -ano | grep 2081 (Windows)               TCP 127.0.0.1:2081 LISTENING 2644
> Get-Process -Id 2644                              wslrelay   C:\Program Files\WSL\wslrelay.exe
```

The container really is published on `0.0.0.0` **inside the WSL2 VM**, and Windows sees it only through
WSL's *localhost forwarding* relay, which binds `127.0.0.1` on the host — by design. The LAN address
(`192.168.3.60`) has **no listener at all**, so another device gets a refused connection no matter what
the container label says. Random control: the same experiment with a plain listener
(`python3` bound to `0.0.0.0:29999` inside WSL) mirrored the port to `127.0.0.1:29999` only, which rules
out anything nekotui-specific.

The `nekotui.zapret.lan=1` label describes the *container's* publish address; the UI renders it as "shared
to the network", which is the claim `ADR-0037` forbids when it is not true. Nothing in the product ever
created a host-side listener, which also explains the missing firewall prompt: no process on Windows
bound a non-loopback socket.

Measured constraint for the fix: binding a specific host address (`192.168.3.60:29998`) and the wildcard
(`0.0.0.0:29998`) both succeed **while** `wslrelay` holds `127.0.0.1:29998`, so a host-side forwarder can
be started without fighting the relay.

### 2.4 `docker inspect … failed` after a successful start (task 5)

`Carrier::confirm_running` polls `inspect -f {{.State.Status}}` and returns the error on the **first**
unanswerable poll (`carrier.rs:1561`), and `Carrier::run` then removes the container. Right after
`docker run -d` through `wsl.exe`, the daemon can be briefly unanswerable, so a healthy start is torn
down and reported as a failure. The exit usually comes up on the next keypress, which is what the
maintainer saw. A transient inspect answer must be retried inside the settle window; only an error that
outlives the window is the runtime's answer.

## 3. Code map

| File | Role | Change |
| --- | --- | --- |
| `crates/neko-tui/src/console.rs` | new: session input reader + ANSI decoder | reader thread owns `InputModeGuard`, decodes `ESC [ …` sequences, sends events |
| `crates/neko-tui/src/lib.rs` | module map | `pub mod console` (crate-internal) |
| `crates/neko-tui/src/app.rs` | TUI lifecycle and event loop | consumes the reader; `PendingExit` slot for the two exit keys; no `block_on` there |
| `crates/neko-platform/src/terminal.rs` | console-mode wrapper | unchanged API, doc updated to name the reader as the owner |
| `crates/neko-runtime/src/zapret/carrier.rs` | container runtime adapter | children spawned without our console; `needs_host_relay()`; settle retry |
| `crates/neko-runtime/src/zapret/lan_relay.rs` | new: host-side forwarder | listen on each LAN IPv4, forward to the exit's loopback port |
| `crates/neko-runtime/src/zapret/mod.rs` | module map | `pub mod lan_relay` |
| `crates/neko-control/src/app.rs` | service | owns `LanPublisher`; reconciles it on exit reads/writes |
| `crates/neko-control/src/zapret.rs` | exit DTOs and service | row fields `lan_endpoint`/`lan_error`; status carries whether a relay is required |
| `crates/neko-tui/src/state.rs` | markers | `=` only when the exit is reachable from the network |
| `crates/neko-tui/src/render.rs` | flash/tables | endpoint in the share notice |
| `docs/adr/ADR-0158-…` | decision | the console reader owns input for the session |
| `docs/adr/ADR-0159-…` | decision | a LAN-shared exit is published by the product across the VM boundary |
| `CHANGELOG.md`, architecture docs, this file, report | artefacts | updated |

## 4. Decisions

* **The console reader owns the mode for the whole session.** One thread owns `InputModeGuard`, clears
  and re-reads the mode between reads, and is the only reader of crossterm events. The render loop's
  cadence stops mattering.
* **Sequences are decoded, not hoped away.** If the flag is ever set by something outside our control,
  `ESC [ A` becomes `KeyCode::Up` again. A lone `Esc` is decided by a short timeout so a real Escape is
  still an Escape.
* **Children never share our console.** `CREATE_NO_WINDOW` on the carrier's `wsl.exe`/`docker` children
  removes the cause; the decoder removes the consequence.
* **Exit keys defer like every other backend key.** A `PendingExit` slot decides nothing on the render
  thread; the task re-reads the exits, decides, acts, and returns the outcome (`apply_pending_exit`).
* **A LAN-shared exit is published by the product.** The container publishes inside the VM; the product
  publishes on the host. Binding each LAN IPv4 (not the wildcard) keeps `127.0.0.1` with `wslrelay` and
  forbids a self-connection loop.
* **The publisher discovers whether it is needed instead of asking the carrier.** A bind that fails
  while the address answers means the runtime published the port itself (Linux, Docker Desktop,
  Podman); a bind that succeeds means the forwarder is the publication. The alternative — a
  `Carrier::needs_host_relay()` flag in the DTO — was drafted and dropped: it puts a table of "which
  runtime publishes where" in the code, and it is wrong the day a new runtime or a mirrored-network
  WSL appears. The sockets are the fact, and the discovery costs one `bind` per shared port per read.
* **A shared port whose loopback half does not answer is an error, not a success.** This is the check
  that would have made the reported defect visible: the container label said `lan=1` while nothing was
  reachable.
* **`dial_endpoint` prefers the published endpoint over the machine's address.** The `m` window used to
  print `<lan_ip>:<port>` from the container's `share_lan` flag, which is the same intent-as-fact
  substitution the table made.
* **The marker is reachability, not intent.** `=` only when the endpoint exists; otherwise the row stays
  `-` and the notice says why.
* **A transient inspect is not a verdict.** The settle window retries; only an error at the end of the
  window fails the start.

## 5. Plan and state

- [x] recon: worktree clean, nothing to commit or push (iteration 58 was already committed and pushed)
- [x] recon: five reports reproduced or explained against the code and the live machine
- [x] console reader + ANSI decoder, wired into the loop (`neko-tui/src/console.rs`, `app.rs`)
- [x] carrier children detached from the console (`carrier.rs::output_streams_owned`)
- [x] `PendingExit` slot; the two exit keys stop blocking; `exit_plan`/`share_flash` factored out
- [x] host-side LAN publisher (`neko-runtime/src/zapret/lan_relay.rs`) + `AppService` reconcile +
      row fields + marker/flash/`m`-window endpoint
- [x] settle retry for `inspect` (`carrier.rs::confirm_running`)
- [x] tests: decoder (12), relay and publisher (9), exit plan/notice/marker (6)
- [x] checks: fmt, workspace check, workspace tests, static verifier, release package
- [x] ADRs 0158/0159, CHANGELOG, container-router handbook §5.3, this document, report
- [x] maintainer's live run after the release bundle: "the interface is snappier, and it shares to the
      network correctly"

## 6. Risks and what must not break

| Risk | Guard |
| --- | --- |
| a real `Esc` is swallowed while the decoder waits for a sequence | the decoder flushes a pending `ESC` on any following key and after a short timeout; unit tests pin both |
| macOS/Linux input changes | the decoder is inert there (crossterm already delivers `KeyCode::Esc`), `InputModeGuard` is a no-op, and no non-Windows path is edited |
| the reader thread panics or dies | the channel closes; the loop treats a closed channel as "no more input" and does not spin |
| a relay binds a port the runtime wants | it binds only the exit's own AUX partition, only when the exit is already published there, and only on the LAN addresses |
| a relay is left behind after the exit stops | the publisher reconciles against the exit list on every read and stops anything whose port is no longer shared |
| the wildcard/LAN bind conflicts with `wslrelay` | measured: both coexist; the relay deliberately never binds `0.0.0.0` or `127.0.0.1` |
| the DTO change breaks an older client | new row fields are `#[serde(default)]` and additive; no field is removed or renamed |
| a deferred exit action races a second press | `PendingWork::exit_in_flight` refuses the second press with a notice, like the plane slot |

## 7. Check log

| Command | Result |
| --- | --- |
| `git status --short --untracked-files=all` | **clean**; `git log @{u}..HEAD` empty — iteration 58 was already committed and pushed |
| `wsl -d Ubuntu -- ss -ltnp` / `netstat -ano` / `Get-Process 2644` | **LAN share root cause confirmed**: `0.0.0.0:2081` in the VM, `127.0.0.1:2081` on Windows, owner `wslrelay` |
| WSL listener on `0.0.0.0:29999` vs Windows `netstat` | **confirms it is WSL's relay**, not nekotui: `127.0.0.1:29999` only |
| Windows bind test on `0.0.0.0:29998` and `192.168.3.60:29998` while the VM held `29998` | both **bind** — a host-side forwarder is possible next to `wslrelay` |
| `192.168.3.60:2081` bind with the live exit running (its port on `127.0.0.1:2081`) | **bound** — the production case, not just an ephemeral port |
| `cargo test -p neko-tui --lib console` | **pass** — 12 tests: every arrow, SS3, the `~` family, modified arrows, lone/held/leading `Esc`, unknown sequence replay, release handling, resize flush |
| `cargo test -p neko-runtime --lib lan_relay` | **pass** — 9 tests: forwarding, closing, coverage, target, reachable endpoint, external publish recognised, no-answer is an error, no LAN address, and the real-interface end-to-end test |
| `cargo test -p neko-tui --lib exit_key_tests` | **pass** — 6 tests: `exit_plan` (unpinned/pinned/move), the three share notices, the marker follows the publication |
| `cargo test --workspace --lib` | **pass** — 8 crates, 0 failed (13/155/123/201/105/452/46/329) |
| `cargo test --workspace` (all targets) | **pass** — every integration target green, including `neko-control/tests/layer_slice.rs` |
| `cargo check --workspace --all-targets` | **pass** |
| `cargo fmt --all -- --check` | **pass** |
| `cargo clippy -p neko-runtime -p neko-control -p neko-tui --lib --tests` | **new files clean**; the tree's pre-existing `neko-domain`/`neko-platform`/`neko-import` warnings remain, so `-D warnings` is still not a clean gate |
| `python scripts/verify-static.py` | **pass** — 234 passed, 0 failed, 1 standing warning about repository caches |
| `just package-windows` | **pass** — release rebuilt and the full bundle staged; `dist/windows-amd64/nekotui.exe` SHA-256 equalled `target/release/nekotui.exe` (`59d40db…`). A second run after the final `cargo fmt` was refused with `Access denied (os error 5)` because the running interface holds the staged file; the reflow it formats is the only difference |
| `nekotui zapret exit status` (staged binary) | **pass** — runtime/daemon/image lines and the running exit row, no deserialization or type error from the two new row fields |
| Maintainer's live run on the staged bundle | **pass** — "the interface is snappier", "it shares to the network correctly" |

**Not run:** a connection from a second physical device. The host-side path was measured here
(`192.168.3.60:<port>` accepts a connection and forwards to the exit's loopback port, including on the
live exit's own port 2081), but a phone's connection also passes the Windows firewall, which is the
user's to allow and was not exercised from another machine.
