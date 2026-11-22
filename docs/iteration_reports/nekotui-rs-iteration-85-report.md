# Iteration 85 report: the interface stays attached, and an unusable VLESS flow is refused at import

**Project:** NekoTUI Rust · **Date:** 2026-11-22 · **Working document:** `docs/working/nekotui-rs-iteration-85-working.md`

## Status

**SUCCESS**

The embedded event bridge no longer treats a slow consumer as a closed stream, and a VLESS link
whose `flow` its transport cannot carry is now refused at import instead of being stored as a row
that can never connect.

## What was done

1. **The cause was found in the embedded event bridge — done.** `Client::events` forwarded the
   event hub with `while let Ok(env) = sub.recv().await`. `broadcast::Receiver::recv` returns
   `Err(RecvError::Lagged)` for a consumer that falls behind the 512-message ring; the loop treated
   that exactly like `Closed`, ended, and dropped its sender. From then on the TUI had no events.
   Evidence: `crates/neko-api/src/client.rs`, `crates/neko-control/src/event_hub.rs`,
   `ADR-0225`.
2. **The trigger is a normal chain sweep — done.** A latency/speed test emits a `ServerPatched`
   event for `Running` and another for the result on every row, plus log batches. While a frame is
   inside a `block_on` (catalogue reload, connect), the forwarder's `mpsc` send blocks, the broadcast
   ring wraps, and the next `recv` is `Lagged`. This one mechanism explains all four symptoms: no
   yellow rows, no results, `U` doing nothing, and the footer keeping the last operation. Evidence:
   live database timestamps advanced while the screen did not; `ADR-0225` §Context.
3. **The fix is the remote arm's existing answer — done.** A new `forward_embedded_events` handles
   all three outcomes: forward `Ok`, send `Event::ResyncRequired` on `Lagged` and continue, stop on
   `Closed`. The TUI's existing `ResyncRequired` arm rebuilds the interface from a fresh bootstrap,
   including the current group's catalogue, so the screen catches up and later events are delivered
   normally. Evidence: `crates/neko-api/src/client.rs`.
4. **The invariant is tested and pinned — done.** The regression test fills a capacity-1 broadcast
   ring with three messages and asserts that the first forwarded event is `ResyncRequired` and the
   second is the oldest retained message. It fails on the old loop.
   `scripts/verify-static.py` pins the helper, the `Lagged` arm and the reason.
5. **A VLESS flow is refused at import when its transport cannot carry it — done.** `sing-box-lx`
   registers only its own `*CommonConn` with Vision, stock sing-box registers TLS/uTLS, and Xray
   returns `XTLS only supports TLS and REALITY directly for now`; none of them can run
   `xtls-rprx-vision` over a WebSocket/gRPC/HTTP/HTTPUpgrade/XHTTP wrapper. `normalize_for_sing_box`
   now requires `Transport::Tcp` **and** TLS/REALITY for either vision flow, and returns a
   one-sentence error naming the actual transport otherwise; the import counts the link as skipped.
   Three tests cover xhttp/gRPC/HTTP refusal, cleartext TCP refusal, and TLS/REALITY TCP acceptance.
   Evidence: `crates/neko-import/src/normalize.rs`, `ADR-0226`.
6. **The `!` mark was audited against every protocol and combination — done.** All 4,521 live rows
   were read read-only and their stored `unencrypted` bit compared with `ServerSpec::is_encrypted()`:
   **0 mismatches**. The unmarked set is exactly what the predicate says (VLESS without TLS 751,
   SOCKS 15, everything else encrypted). Enumerating the live combinations found no Shadowsocks
   `none`/plugin row, VMess `none` always behind TLS, and HY2/TUIC/Naive/AnyTLS all on TLS. The one
   uncosted case was Shadowsocks method `none` behind `v2ray-plugin;tls`: that plugin adds a real TLS
   layer, so `plugin_provides_tls` now keeps the `!` off it, while `obfs-local` and `tls=false` change
   nothing. The domain test covers all five TLS-only protocols with TLS on and off, both vision
   tunnels, and the plugin variants; `ADR-0214` and the static verifier record the exception.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-api/src/client.rs` | modified | Adds `forward_embedded_events`; the embedded arm uses it. A lag now resyncs and the subscription continues. Adds the regression test. |
| `crates/neko-import/src/normalize.rs` | modified | Refuses a VLESS `flow` unless the transport is TCP with TLS or REALITY; three tests. |
| `crates/neko-domain/src/server.rs` | modified | Adds `plugin_provides_tls`; the Shadowsocks arm of `is_encrypted` reads it. The mark test now covers every protocol with TLS on/off, AWG, and the plugin cases. |
| `scripts/verify-static.py` | modified | Pins the lag handler and the resync reason (`ADR-0225`), the flow rule (`ADR-0226`), and the plugin exception (`ADR-0214`). |
| `docs/adr/ADR-0225-a-lagging-embedded-event-consumer-resyncs.md` | new | The decision, the mechanism, the four symptoms and the alternatives. |
| `docs/adr/ADR-0226-a-vless-flow-needs-raw-tcp-with-tls.md` | new | The three-engine evidence and the import refusal. |
| `docs/adr/ADR-0214-the-table-marks-a-node-with-no-encryption.md` | modified | Records the Shadowsocks TLS-plugin exception and `plugin_provides_tls`. |
| `docs/working/nekotui-rs-iteration-85-working.md` | new | The iteration's memory: hypotheses, code map, verification log. |
| `docs/iteration_reports/nekotui-rs-iteration-85-report.md` | new | This report. |
| `CHANGELOG.md` | modified | Iteration 85 entries: the lag resync, the refused flow, and the `!` audit. |

## Key decisions

- A lag is a **request to reload**, not the end of the stream. `ADR-0225`:
  `docs/adr/ADR-0225-a-lagging-embedded-event-consumer-resyncs.md`.
- A VLESS `flow` is only valid on raw TCP with TLS/REALITY. The importer refuses the link, naming the
  transport, instead of storing a row that fails at dial time. `ADR-0226`:
  `docs/adr/ADR-0226-a-vless-flow-needs-raw-tcp-with-tls.md`.
- The ring capacity is not raised: a finite ring can always be outrun, and the resync is correct at
  any capacity. The remote SSE arm already used exactly this answer, so the embedded arm now matches
  it.
- The `!` mark still means "no encryption at all", so a TLS-providing plugin is part of the answer:
  Shadowsocks-`none` behind `v2ray-plugin;tls` is encrypted and unmarked, while `obfs-local` and
  `tls=false` are not. The exception is in the predicate, not in the badge. `ADR-0214`.
- The regression test drives the real helper with a deliberately tiny ring rather than mocking the
  hub; that is the behaviour the forwarder owns.

**Deviation from the project guideline:** none.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test -p neko-api --lib an_embedded_event_lag_resyncs_instead_of_ending_the_stream` | passed | 1 test; `ResyncRequired` first, then the oldest retained event |
| `cargo test -p neko-api --lib` | passed | 17 tests, 0 failures |
| `cargo test -p neko-tui --lib` | passed | 403 tests, 0 failures |
| `cargo test -p neko-control --lib` | passed | 193 tests, 0 failures, 1 ignored |
| `cargo test -p neko-domain --lib` | passed | 169 tests, 0 failures; the mark matrix covers every protocol |
| `cargo test -p neko-import --lib normalize::tests` | passed | 18 tests, 0 failures; three for the flow rule |
| `cargo check --workspace --all-targets` | passed | no errors |
| `cargo fmt --all --check` | passed | formatting clean |
| `python3 scripts/verify-static.py` | passed | 284 checks, 0 failed, 1 known build-cache warning |
| `sqlite3 -readonly catalog-v1.sqlite3` audit of all stored rows | passed | 4,521 rows, 0 mismatches between the stored bit and the predicate |

**Pre-existing errors** (existed before the iteration, verified on the base commit):
- The four `zapret::lan_relay` tests fail with `AddrNotAvailable` on a machine with no routable LAN
  address; unrelated to this change.

**Fixed errors and their regression tests** (test failed before the fix):
- The embedded event stream ended on `RecvError::Lagged` — test
  `an_embedded_event_lag_resyncs_instead_of_ending_the_stream`,
  `crates/neko-api/src/client.rs`.

## Commands

```bash
# build
cargo check --workspace --all-targets

# tests
cargo test -p neko-api --lib
cargo test -p neko-api --lib an_embedded_event_lag_resyncs_instead_of_ending_the_stream

# static invariants
python3 scripts/verify-static.py

# report check
python3 ~/.config/opencode/skills/iterative-development/scripts/check_report.py \
  docs/iteration_reports/nekotui-rs-iteration-85-report.md
```

**Manual verification:**
1. Start the packaged build and select a group whose rows can chain to a WARP primary.
2. Press `l` (or `s`) in chain mode. Rows should turn yellow as they are measured, then show their
   result, and the footer's progress should advance and finish.
3. Press `U` on a subscription group. The new nodes should appear without switching groups.
4. Force a burst (a full-group chain test on a large group) and confirm the interface recovers on
   its own instead of freezing with the old footer and no row changes.

## Not done and limitations

none

## Notes for the next iteration

- The live catalogue before its refresh contained several VLESS rows with
  `flow=xtls-rprx-vision` on a non-TCP transport (`grpc`, `http`, `http_upgrade`, `xhttp`). Both
  pinned engines accept the JSON at `check`, but Xray and sing-box only define that flow for raw
  TCP. The refresh replaced most of them; one row (`haven4.fars-remen.ir:33410`, `http`, TLS
  disabled) remains in `vless_iran.txt`. A later iteration should either clear the flow with an
  import warning or refuse the combination, so a catalogue entry cannot carry a field its transport
  cannot use.
- A resync rebuilds `UiState` from the bootstrap, which resets the sort order and cursor to their
  bootstrap values. That is the same cost the remote arm pays on a replay gap; if it becomes
  noticeable, preserve them across `ResyncRequired` the way the traffic graph and flash are
  preserved.
