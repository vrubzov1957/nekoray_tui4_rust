# Iteration 71 — `shift+o`: the system proxy dials a row, not only the Primary

**Iteration:** 71 · **Base:** `main` @ `2515057` (iteration 70) · **Date:** 2026-11-12
**Working document:** `docs/working/nekotui-rs-iteration-71-working.md`
**ADR:** `ADR-0200`

## 1. What was asked

The maintainer's brief, in one paragraph: the TUN got a per-row gesture in iteration 65 — plain `t`
puts it on the Primary, `shift+t` puts it on the server under the cursor's AUX channel, refusing with
a modal when the row has no channel and confirming before the move. **Build exactly that for the
system proxy**: `o` keeps dialling the Primary, `shift+o` dials the cursor's AUX channel with the same
modals ("system proxy on this server", or "connect the server first"), and when the proxy is already
enabled, **either** key turns it off.

## 2. What was built

1. **`shift+o` = `Action::SystemProxyAux`** — registered in the runtime hotkey context beside `o`,
   mapped from `Char('O')` (and from the Russian layout's `Щ`, which `normalize_russian_layout`
   already folds to `O`), and listed in the action gate so it reaches the reducer instead of being
   dropped as a local-only key.
2. **The reducer mirrors `shift+t`** (`crates/neko-tui/src/app.rs`): zapret view → notice, no row →
   notice, **proxy already on → `set_system_proxy(false)`**, no AUX channel → refusal modal, otherwise
   → confirmation modal carrying the row and its port.
3. **Two new modal states** (`ModalState::SystemProxyAuxConfirm`, `…NeedsAux`) in the same 74×50 box
   and the same render arm as the TUN trio: verdict in the border title, prose in the body, keys on a
   pinned footer. `Enter` applies, `Esc` cancels; the refusal is `Esc`-only and names `+`/`shift+<n>`.
4. **One wire addition**: `POST /v1/runtime/system-proxy/aux` with `SystemProxyAuxAction { server_id }`,
   a handler that adds nothing, and `Client::set_system_proxy_aux` with the same two arms as every
   other method (embedded + HTTP), guarded by `client_parity_system_proxy_aux`.
5. **One service method**: `AppService::set_system_proxy_aux(server_id)` — disables when the proxy is
   on; otherwise resolves the server's AUX connection from the applied snapshot, proves
   `RuntimeSlot::Aux` is observed ready, and applies. It shares the journal/rollback/announce half with
   the Primary path through the extracted `enable_system_proxy_on_endpoint(runtime, endpoint)`.

## 3. Decisions worth reading before the next iteration

- **The enable path is one function.** `enable_system_proxy_on_applied_primary` now resolves the
  Primary's `socks_addr` and delegates; the AUX path resolves the channel's and delegates to the same
  place. A copy would be a second place to forget the OS snapshot, the journal entry, the rollback or
  the `SystemProxyChanged` event — and a proxy a user cannot get rid of is the exact failure the
  journal exists to prevent (`ADR-0008`).
- **The service owns enable-vs-disable**, not the TUI. The TUI checks only to decide whether to show a
  modal; a stale TUI therefore cannot move a live proxy without saying so.
- **Refusal when the channel is applied but not observed ready** (`RuntimeConflict`). The OS proxy is
  the one dial whose failure every application on the machine inherits at once.
- **Zapret view is a notice here, a modal for the TUN.** `shift+t`'s modal exists because pointing the
  TUN at a container exit closes a loop; for the proxy there is no loop, only "this row is not a
  channel".
- **No layer schema change.** The layer describes the plan; the proxy is machine state restored from
  the journal, and it still restores at the Primary (`ADR-0200` decision 7). A user who wants the AUX
  target after a restore presses `shift+o` again — recorded, not hidden.

## 4. Files

| File | Change |
|---|---|
| `crates/neko-api/src/wire.rs` | `SYSTEM_PROXY_AUX_PATH`, `SystemProxyAuxAction` |
| `crates/neko-api/src/server.rs` | route + `set_system_proxy_aux` handler |
| `crates/neko-api/src/client.rs` | `set_system_proxy_aux` (embedded + remote) + parity test |
| `crates/neko-control/src/app.rs` | `AppService::set_system_proxy_aux`; `enable_system_proxy_on_endpoint` extracted |
| `crates/neko-tui/src/action.rs` | `Action::SystemProxyAux`, `shift+o` bind |
| `crates/neko-tui/src/input.rs` | `Char('O')` mapping + `shift_o_is_the_aux_proxy_and_o_stays_the_primary` |
| `crates/neko-tui/src/state.rs` | the two modal variants |
| `crates/neko-tui/src/app.rs` | dispatch arm, modal builders, confirm/refusal arms, two prompt tests |
| `crates/neko-tui/src/modal/mod.rs` | size + render arms for the new variants |
| `Cargo.toml`, `Cargo.lock` | workspace version `0.1.70` → `0.1.71` |
| `CHANGELOG.md`, `docs/adr/ADR-0200-*`, this report, the working doc | paperwork |

## 5. Checks

| Command | Result |
|---|---|
| `cargo check -p neko-tui -p neko-api -p neko-control --all-targets` | exit 0 |
| `cargo test --locked -p neko-tui -p neko-api -p neko-control` | **616 passed / 0 failed**; the four new tests included and green |
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy --no-deps -p neko-tui -p neko-api -p neko-control --all-targets -- -D warnings` | `neko-tui`/`neko-api` clean; the remaining errors are pre-existing `neko-control` diagnostics that are present at `HEAD` (first: `doc_markdown` on the `WireGuard` doc comment, `app.rs:225`) |
| `just lint` (workspace, all features, `-D warnings`) | red at `HEAD` as well; its first failures are in `neko-runtime`/`neko-control` files untouched here |

The lint gate being red before this iteration is **not** fixed here and not hidden: it is a separate
cleanup with its own iteration, and none of the diagnostics reported by clippy point at code this
iteration added.

## 6. Not done

- **No live run.** The OS write goes through `NativeSystemProxy`; this session never had an AUX channel
  up and did not want to break the machine's own proxy. The TUI half is covered by the reducer tests,
  the service half by the code path shared with the Primary dial.
- **No remote-daemon call.** The route, the payload and the client arm are pinned by the parity test;
  an end-to-end HTTP call was not made.
- **Restore still targets the Primary** (decision 5 / `ADR-0200` decision 7). Turning that into a saved
  choice means a layer schema change and its own ADR.

## 7. What the next iteration should look at

1. If the maintainer wants the AUX proxy to survive a restore, `RuntimeLayer` needs a proxy slot in the
   shape `ADR-0169` gave the TUN (`tun_slot: Option<u16>`), plus the "legacy layer means Primary"
   interpretation. That is a schema iteration, not a keystroke.
2. The pre-existing clippy backlog (`-D warnings` red at `HEAD`) deserves one pass; every iteration
   after this one pays for it again in "is this mine?" triage.
3. A live check of `shift+o` — and of its interaction with `shift+t` on the same channel — needs one
   machine with two AUX channels.
