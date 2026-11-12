# Working document: iteration 71 — `shift+o` points the system proxy at a row's AUX channel

**Iteration:** 71 · **Base:** `main` @ `2515057` (iteration 70) · **Date:** 2026-11-12
**Brief (maintainer):** the TUN already has a per-row gesture (`shift+t`, `ADR-0169`): plain `t` puts
the TUN on the Primary, `shift+t` puts it on the server under the cursor's AUX channel, and it refuses
with a modal when that server has no channel. Build the **same pattern for the system proxy**: plain
`o` keeps dialling the Primary, `shift+o` dials the cursor's AUX channel, with the same modals —
except the text says "system proxy", not "TUN". And when the proxy is already on, **both** keys turn
it off.

## 1. Task

1. `shift+o` → point the OS proxy at the server under the cursor's AUX channel.
2. Same modal family as `shift+t`: confirmation before the move, refusal when the row has no channel,
   with the connect first / then press again wording.
3. `o` and `shift+o` both **disable** when the system proxy is enabled.
4. Keep the wire honest: the client sends a `ServerId`, the service resolves the port.
5. Iteration paperwork: ADR, CHANGELOG, working doc, report, workspace version.

## 2. Initial repository state

- `main` @ `2515057`, clean tree, workspace version `0.1.70` (`Cargo.toml:25`), toolchain pinned to
  `1.99.1`.
- `docs/adr/ADR-0169-*` is the model for this iteration; `be040d5` ("iteration 65 — AUX TUN channel and
  a channel-counting header") is the commit that introduced `shift+t`.
- `project.json` is stale (it still describes iteration 30) — the workspace version is the counter that
  is actually maintained ("chore(version): the workspace number counts finished iterations", `636fcda`).

## 3. Code map — the `shift+t` path, and the `o` path beside it

| Layer | `shift+t` | `o` / `shift+o` |
|---|---|---|
| key → action | `input.rs::map_key` `Char('T')` → `Action::TunAux`; registry in `action.rs` | `Char('o')` → `SystemProxy`; `Char('O')` → new `SystemProxyAux` |
| reducer | `app.rs` `Action::TunAux`: zapret view → modal, no cursor → notice, TUN already on → `TunToggle`, no port → refusal modal, else confirm modal | same shape; "already on" → `client.set_system_proxy(false)`; no port → refusal modal; else confirm modal |
| modal | `ModalState::TunAuxConfirm` / `TunAuxNeedsAux` / `TunAuxZapret` → `modal/mod.rs` (74×50, shared render arm) | `ModalState::SystemProxyAuxConfirm` / `SystemProxyAuxNeedsAux`, same arm |
| client | `Client::toggle_tun_aux(ServerId)` → `TUN_AUX_PATH` | `Client::set_system_proxy_aux(ServerId)` → `SYSTEM_PROXY_AUX_PATH` |
| wire | `TUN_AUX_PATH`, `TunAuxAction { server_id }` | `SYSTEM_PROXY_AUX_PATH`, `SystemProxyAuxAction { server_id }` |
| route | `server.rs` `post(toggle_tun_aux)` | `post(set_system_proxy_aux)` |
| service | `AppService::toggle_tun_aux` | `AppService::set_system_proxy_aux` |
| machine | `apply_runtime` + `tun_aux_port` | `enable_system_proxy_on_endpoint` (the journal/apply/announce half, extracted) |

## 4. Decisions, and what they deliberately do not do

1. **One enable implementation.** `enable_system_proxy_on_applied_primary` was rewritten into
   "resolve the Primary's endpoint, then call `enable_system_proxy_on_endpoint`". The AUX path resolves
   its own endpoint and calls the same function. Two copies would be two places to forget the OS
   snapshot/journal/rollback.
2. **`set_system_proxy_aux` decides enable vs. disable itself**, from `system_proxy_status()`. The TUI
   also checks (it must, to know whether to show a modal at all), but the service is the one that
   decides — a second press from a stale TUI cannot re-point a live proxy by accident.
3. **The AUX slot must be observed ready.** `runtime_slot_is_ready(runtime, RuntimeSlot::Aux)`: the
   header can say "running" while nothing has been observed accepting on that port, and the OS proxy is
   the one dial where a wrong answer is inherited by every application at once.
4. **Zapret view is refused as a notice, not as a modal.** `shift+t`'s zapret modal exists because the
   *combination* is a topology loop (`ADR-0169` decision 7). For the proxy there is no loop — a
   strategy row is simply not a channel — so the answer is a one-line notice rather than a window.
5. **No layer schema change.** The layer saves the plan (Primary, AUX set, TUN slot); the proxy is
   machine state restored from the journal, and `ADR-0008`/`SP-3` deliberately restore it at the
   Primary. An AUX proxy therefore does not survive a restore; recorded in `ADR-0200` decision 7 rather
   than silently added to the schema.
6. **The modal texts name the plane.** A modal that said "TUN" while the OS proxy moved would be worse
   than none, so the two gestures have separate `ModalState` variants even though their shape is
   identical.

## 5. Verification log

| Check | Result |
|---|---|
| `cargo check -p neko-tui -p neko-api -p neko-control --all-targets` | exit 0 |
| `cargo test --locked -p neko-tui -p neko-api -p neko-control` | **616 passed / 0 failed** |
| new tests | `client_parity_system_proxy_aux`, `shift_o_is_the_aux_proxy_and_o_stays_the_primary`, `the_system_proxy_confirmation_names_the_channel_and_the_keys`, `the_system_proxy_refusal_names_the_keys_that_fix_it` — all ok |
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy --no-deps -p neko-tui -p neko-api -p neko-control --all-targets -- -D warnings` | red **only** on pre-existing diagnostics in `neko-control` (e.g. `doc_markdown` on the `WireGuard` doc comment at `app.rs:225`, which exists at `HEAD`); `neko-tui` and `neko-api` produce none |
| `just lint` (`--workspace --all-features -- -D warnings`) | red on `HEAD` too: the first failures are in `neko-runtime`/`neko-control` files this iteration does not touch (`zapret/carrier.rs`, `coordinator.rs`, `neko-control/src/app.rs:225`) |

## 6. Limits

- **Not exercised live.** The OS proxy write goes through `NativeSystemProxy`; only the non-OS half is
  covered here. A live check needs a machine with at least one AUX channel and a proxy to break.
- **No remote-daemon run.** The route and the client arm are wired and the parity test pins them, but
  no HTTP call was made in this session.
- **Not restorable from a layer** (decision 5). A restore re-points the proxy at the Primary.
