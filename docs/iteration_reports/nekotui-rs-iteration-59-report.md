# Iteration 59 — one owner for the console, no blocking on the render thread, and a LAN share that reaches the network

**Status:** `SUCCESS`
**Base:** `d93dc49` (iteration 58, already committed and pushed; the tree was clean, so there was
nothing to commit before starting).
**Branch:** `feat/interface-lan-stabilize-20261023` (pushed at the end of the iteration).
**Working document:** `docs/working/nekotui-rs-iteration-59-working.md`
**Records:** `ADR-0158` (the console reader owns the session), `ADR-0159` (a LAN-shared exit is
published by the product).
**Artifact:** `dist/windows-amd64/nekotui.exe` rebuilt and staged from this iteration's sources
(`59d40dbb…`, equal to `target/release/nekotui.exe` at packaging time) — that is the binary the
maintainer's live run used. A later formatting-only `cargo fmt` pass rebuilt `target/release`
(`e79045aa…`); re-staging it was blocked because the running interface holds the staged file, so
`dist` still carries `59d40dbb…`. The difference between the two builds is one comment's line wrap.

---

## 1. The assignment, and where it ended

| # | Task | State |
| --- | --- | --- |
| 1 | One owner for console input for the whole session | **done** — a reader thread owns the mode and is the only console reader; an ANSI sequence still decodes to its key; a lone `Esc` still closes a modal |
| 2 | A child process cannot poison the TUI's console | **done** — every carrier `wsl.exe`/`docker` child is spawned without our console |
| 3 | No backend call blocks the render thread on the zapret exit path | **done** — `+`/`shift+<n>`/`shift+-` go through a `PendingExit` slot; no `block_on` of an exit read/write remains in those handlers |
| 4 | A shared exit is reachable from the LAN | **done** — the product publishes the port on the host's LAN addresses; the marker and the `m` window report reachability, not intent |
| 5 | A transient `inspect` right after `run` no longer fails the start | **done** — the settle poll retries inside its window |
| 6 | The iteration leaves its artefacts | **done** — working document, two ADRs, CHANGELOG, handbook correction, this report |

There is no unimplemented assignment item. The limits are in §8.

The maintainer's live run on the staged bundle after the implementation: *"the interface is snappier,
and it shares to the network correctly"* — the two symptoms the iteration was opened for.

---

## 2. The four defects that were fixed

### 2.1 The key stutter (`ADR-0158`)

Iteration 58 cleared `ENABLE_VIRTUAL_TERMINAL_INPUT` (`0x0200`) on entry and again before every
`event::poll`/`event::read` **in the render loop**. Two problems remained:

* the loop cleared the flag, then **drew a frame**, then waited up to 25 ms — a key pressed in that
  window is translated by the mode in force at press time, so the race window was one frame long;
* nothing prevented a child from setting the flag: the carrier ran `wsl.exe` → `docker` with inherited
  stdio and no creation flags, although `neko_platform::process::console_hiding_flags()` already
  existed.

The fix has three parts:

1. **`neko_tui::console::ConsoleInput`** — a thread that takes `InputModeGuard`, re-asserts the mode
   immediately before every read, reads crossterm events and forwards them over a channel. The render
   loop only consumes events. A child that flips the flag now costs one 15 ms slice, not a frame.
2. **`VtDecoder`** — a pure state machine that turns an ANSI byte stream back into keys: `ESC [ A..D`,
   `H`/`F`, the SS3 form, the `~` family (PageUp/PageDown/Home/End/Delete/Insert), modified arrows
   (`ESC [ 1 ; n A`) and `ESC [ Z`. A lone `ESC` is delivered after 30 ms, or immediately *before* the
   next key when one arrives first. An unknown sequence is **replayed** as `Esc` plus its characters,
   so no keystroke can vanish.
3. **Children no longer share the console** — every carrier subcommand is spawned with
   `CREATE_NO_WINDOW`, so it can neither set the input mode nor read the user's keys.

The key table was not patched; `ADR-0157`'s reason for rejecting that still holds, and `ADR-0158`
explains why decoding at the event source is a different decision.

### 2.2 The ten-second freeze on the exit keys

The two keys that act on a zapret exit ran their reads — and, for `shift+-`, the whole container
re-creation — **on the render thread**:

| Handler | Inline work |
| --- | --- |
| `zapret_aux_toggle` (`+`, `shift+<n>`) | `rt.block_on(client.zapret_exits())` — a `docker ps` through `wsl.exe`, then a `exit down` for a move |
| `zapret_lan_toggle` (`shift+-`) | the same read, then `client.zapret_exit_lan(..)` → `exit_up_with` → `docker run` |

Both now hand an `ExitIntent` to the Tokio runtime through a new `PendingExit` slot. The task re-reads
the exits, decides (`exit_plan`, a pure function), acts, and returns an `ExitOutcome`;
`apply_pending_exit` lands it, and a start hands over to the existing `PlaneIntent::ZapretOn`. The
notice appears in the first frame after the keypress, which is the macOS behaviour the maintainer
contrasted with Windows. A second press while one is in flight is refused with a notice, like the plane
keys.

### 2.3 The LAN share that did not reach the network (`ADR-0159`)

The container really was published on `0.0.0.0` — **inside the WSL2 VM**, where that is the VM's
wildcard. Windows mirrors a VM listener onto the host only through `wslrelay.exe`, which binds
`127.0.0.1`. Measured on the maintainer's machine, with the exit running:

```text
wsl -d Ubuntu -- ss -ltnp        LISTEN 0 4096 0.0.0.0:2081
netstat -ano | grep 2081         TCP 127.0.0.1:2081  LISTENING 2644   (wslrelay.exe)
```

So the LAN address had no listener at all, the phone's connection was refused, and no firewall prompt
appeared because nothing ever bound a non-loopback socket. A control experiment (`python3` on
`0.0.0.0:29999` inside the distribution → `127.0.0.1:29999` on Windows) ruled out anything
nekotui-specific.

`neko_runtime::zapret::lan_relay` now publishes the port on the host: one forwarder per LAN IPv4 per
shared exit, forwarding to the exit's loopback port. The wildcard is deliberately not used — `127.0.0.1`
belongs to `wslrelay`, and a wildcard beside it could win the loopback connection and feed itself.
Whether a forwarder is *needed* is discovered from the sockets: a bind that fails while the address
answers means the runtime published it (Linux, Docker Desktop, Podman), and no second listener is
started.

The publication is **derived state**: `AppService::zapret_exits` reconciles it on every read, so a
daemon restart, a network change and a stopped container all heal on the next read, and no shutdown path
has to remember to close a socket.

The **reporting** defect was fixed with it. `ZapretExitRow` gained `lan_endpoint` and `lan_error`
(both `#[serde(default)]`, additive); the `C` column draws `=` only when an endpoint exists, the `m`
window prints the published address (`dial_endpoint` prefers it), and `shift+-`'s footer says
"shared to the network · `<endpoint>`" or says the share was not published **and why**.

### 2.4 `docker inspect … failed` after a successful start

`Carrier::confirm_running` returned the error on the **first** unanswerable poll and `run` then removed
the container. Right after `docker run -d` through `wsl.exe` the daemon can be briefly unanswerable, so a
healthy exit was torn down and reported as a failure — the maintainer saw the message beside an exit
that then worked. The settle poll now keeps the last error and retries; only an error that outlives the
window is returned.

---

## 3. Changed and new files

| Path | What changed and why |
| --- | --- |
| `crates/neko-tui/src/console.rs` | **new** — `ConsoleInput` (session reader + mode ownership) and `VtDecoder` (ANSI input decoding), with 12 tests |
| `crates/neko-tui/src/lib.rs` | exports `console` |
| `crates/neko-tui/src/app.rs` | the loop consumes the reader; `TerminalGuard` no longer owns the mode; new `PendingExit`/`ExitIntent`/`ExitOutcome`/`exit_plan`/`share_flash`/`request_exit`/`run_exit_intent`/`apply_pending_exit`; `exit_in_flight` refusal; six new tests |
| `crates/neko-runtime/src/zapret/carrier.rs` | carrier children spawned with `CREATE_NO_WINDOW`; `confirm_running` retries an unanswerable inspect |
| `crates/neko-runtime/src/zapret/lan_relay.rs` | **new** — `LanRelay` (one forwarder) and `LanPublisher` (per-port reconcile, discovery of an external publish), with 9 tests |
| `crates/neko-runtime/src/zapret/mod.rs` | `pub mod lan_relay` and its re-exports |
| `crates/neko-control/src/app.rs` | `Inner::exit_lan`; `publish_exit_ports` called from `zapret_exits` |
| `crates/neko-control/src/zapret.rs` | `ZapretExitRow::{lan_endpoint, lan_error}`; `dial_endpoint` prefers the published endpoint |
| `crates/neko-tui/src/state.rs` | the `C` marker follows reachability, not the container label |
| `crates/neko-tui/src/modal/mod.rs` | the `m` window test now pins the published address and the failed-share case |
| `docs/adr/ADR-0158-the-console-reader-owns-the-session.md` | **new** — decision, consequences, rejected alternatives |
| `docs/adr/ADR-0159-a-lan-shared-exit-is-published-by-the-product.md` | **new** — same, for the publication |
| `docs/architecture/zapret-container-router-handbook.md` | §5.3 now says `0.0.0.0` on Windows is the VM's wildcard, and how the product publishes |
| `CHANGELOG.md` | iteration 59 block |
| `docs/working/nekotui-rs-iteration-59-working.md` | the living document |
| `docs/iteration_reports/nekotui-rs-iteration-59-report.md` | this report |

**Not changed:** the key table (deliberately — see `ADR-0158`), `neko-platform::terminal`'s guard (its
API was right; the owner changed), the database schema, the exit image, the preparation recipes, and the
macOS/Linux terminal and carrier paths.

---

## 4. Important decisions

`ADR-0158` and `ADR-0159` record them in full. The short version:

1. **The console reader owns the mode for the session**, because the render loop's cadence is the wrong
   clock for a flag that a child can change.
2. **A sequence is decoded at the event source**, not in the key table: it is the only place where the
   bytes are known to be a sequence, and the fix must hold even if the flag is set by something outside
   the process.
3. **Children never share this console.** `CREATE_NO_WINDOW` removes the cause; the decoder handles the
   consequence.
4. **The exit keys defer like every other backend key**, and a second press is refused rather than
   queued: the operation is a read-decide-write, and two interleaved could publish one strategy twice.
5. **The product publishes a LAN-shared exit on the host's LAN addresses**, never on the wildcard, and
   discovers whether it has to by trying to bind.
6. **The marker is reachability, not intent** (`ADR-0037`): `=` only when a device can dial the exit.
7. **A transient `inspect` is not a verdict**: the settle window retries; a strategy fault and a runtime
   fault stay distinct.

---

## 5. Checks

All commands were run from the repository root on Windows.

| Command | Result |
| --- | --- |
| `git status --short --untracked-files=all` (at the start) | **clean**, `git log @{u}..HEAD` empty — nothing to commit or push before the work |
| `wsl -d Ubuntu -- ss -ltnp` / `netstat -ano` / `Get-Process 2644` | **root cause confirmed** — `0.0.0.0:2081` in the VM, `127.0.0.1:2081` owned by `wslrelay.exe` on the host |
| WSL listener on `0.0.0.0:29999` vs Windows `netstat` | **confirms it is WSL's relay**: `127.0.0.1:29999` only |
| Windows bind of `0.0.0.0:29998` and `192.168.3.60:29998` while the VM held the port | both **bind** |
| Windows bind of `192.168.3.60:2081` with the live exit running | **binds** — the production case |
| `cargo test -p neko-tui --lib console` | **pass** — 12 decoder tests |
| `cargo test -p neko-runtime --lib lan_relay` | **pass** — 9 relay/publisher tests, including the real-interface end-to-end one |
| `cargo test -p neko-tui --lib exit_key_tests` | **pass** — 6 tests |
| `cargo test --workspace --lib` | **pass** — 13/155/123/201/105/452/46/329, 0 failed |
| `cargo test --workspace` (all targets) | **pass** — every integration target, including `neko-control/tests/layer_slice.rs` |
| `cargo check --workspace --all-targets` | **pass** |
| `cargo fmt --all -- --check` | **pass** |
| `cargo clippy -p neko-runtime -p neko-control -p neko-tui --lib --tests` | **the new files are clean**; pre-existing `neko-domain`/`neko-platform`/`neko-import` warnings remain, so `-D warnings` is still not a clean gate in this tree |
| `python scripts/verify-static.py` | **pass** — 234 passed, 0 failed, 1 standing warning about repository build caches |
| `just package-windows` | **pass** — release rebuilt, bundle staged, staged `nekotui.exe` SHA-256 equalled `target/release/nekotui.exe` (`59d40dbb…`). A second run after the final `cargo fmt` failed with `Access denied (os error 5)` because `nekotui.exe` (PID 21656) was running; the reflow it formats is the only difference |
| `nekotui zapret exit status` (staged binary) | **pass** — normal output with a running exit; the two new row fields serialize and deserialize |
| `192.168.3.60:2081` bind while the live exit served `127.0.0.1:2081` | **binds** — the publication has an address to take on this machine |
| Maintainer's live run on the staged bundle | **pass** — "the interface is snappier, and it shares to the network correctly" |

No pre-existing test failure was observed. The static verifier's single warning is the standing
"repository has generated build caches" note, not a failure. No check failed at any point of the final
state.

---

## 6. Commands for building, running and manual verification

```sh
# build the bundle the packaged flow runs
just package-windows

# run it
just run-package
```

Manual checks (on Windows, which is where both defects were reported):

1. **Keys.** Press `Up`/`Down` on the main screen (the cursor moves; no group switch, no Autostart
   error), open `G` and hold an arrow (the cursor keeps moving), press `Esc` (the modal closes), press
   `Left` in `G` (no Delete dialog), and confirm the physical `х`/`ъ` keys still switch groups.
2. **No freeze on an exit.** In the `Zapret` group press `shift+1` (or `+`). The footer says
   `<strategy> · reading its exit…` in the same frame, then `starting the zapret raw tier…`, and the
   arrow keys keep working while the container starts.
3. **A real LAN share.** With an exit running, press `shift+-`. The footer says
   `shared to the network · <lan-ip>:<port>`; `netstat -ano | findstr :<port>` now shows a
   `0.0.0.0`/LAN-address listener owned by `nekotui.exe` beside `wslrelay`; the table shows `=`; and a
   phone using `socks5://<lan-ip>:<port>` reaches YouTube. If Windows Firewall prompts, allow
   `nekotui.exe` — that prompt is the proof that nothing was listening before.
4. **The honest failure.** If the share cannot be published, the table stays `-` and the footer names
   the reason instead of printing the machine's address.
5. **The `m` window.** It prints the published endpoint for a shared exit and `127.0.0.1:<port>` when
   the share failed.

---

## 7. Limits and what was not done

* **A connection from a second physical device was exercised by the maintainer, not by this session.**
  The host-side path was measured here (`192.168.3.60:<port>` accepts and forwards, including on the
  live exit's own port 2081); the phone test is the maintainer's and passed.
* **The Windows firewall was not changed and is not changed by the product.** The first LAN share may
  prompt for `nekotui.exe`; if the user declines, the footer says the publication failed. This is the
  handbook's existing rule ("the code does not open or change the firewall"), applied to the new
  listener.
* **Forwarders live in the process that owns the exits.** In embedded mode they end with the TUI while
  the container keeps running; the next read (a daemon, or the TUI on its next start) puts them back.
  The one-shot CLI `nekotui zapret exit status` therefore does not publish anything and prints loopback.
* **SOCKS5 UDP ASSOCIATE is not forwarded.** The exit image's contract is TCP; a UDP association would
  need a second relay and a decision.
* **`cargo clippy -D warnings` is not a clean gate in this tree** — it fails on pre-existing
  `neko-domain`/`neko-platform`/`neko-import` warnings. The files changed here produce none.
* **The decoder does not implement the full terminal grammar.** It covers what a Windows console can
  emit for the keys the interface binds; anything else is replayed as bytes rather than guessed at.
* **The console-mode A/B harness from iteration 58 was not re-run.** It lives on the maintainer's
  machine and depends on the staged bundle; the decoder half is covered by unit tests, and the
  maintainer's live run is the end-to-end confirmation.

---

## 8. What matters for the next iteration

1. `ConsoleInput` is the only console reader; do not add `event::poll`/`event::read` back into the
   render loop, and do not map sequence characters in the key table.
2. Any new child process spawned by the product on Windows must go through
   `neko_platform::process::console_hiding_flags()` — a console child can change the console mode and
   read keys.
3. A backend call belongs in a `Pending*` slot, never in a key handler: `PendingExit` is the newest
   example, and the rule is now uniform across the zapret paths.
4. The LAN publication is reconciled in `AppService::zapret_exits`. A new surface that needs the
   reachability fact should read `ZapretExitRow::lan_endpoint` rather than `share_lan`.
5. `share_lan` is the **container's** publish address and must never be rendered as reachability.
6. The publisher's discovery rule ("bind fails but the address answers ⇒ someone else published it") is
   what keeps Linux and Docker Desktop working; do not replace it with a carrier table.
7. Next free ADR number: **0160**.
