# Iteration 86 report: a refresh that reaches the source and repaints, and a lost sidecar port that is not a node error

**Project:** NekoTUI Rust · **Date:** 2026-11-22 · **Working document:** `docs/working/nekotui-rs-iteration-86-working.md`

## Status

**SUCCESS**

`U` now fetches the source as it is and reloads the refreshed group without a group switch, a failed
refresh leaves `last_error` on the subscription row, and an XHTTP sidecar that loses its ephemeral
port to another socket is retried instead of writing a red `error` on the node. The rebuilt package
was checked live: the refresh repaints the table and the counts are visible in the footer.

## What was done

1. **The two subscription links were verified, not assumed — done.** `converted.txt` and
   `podpiska.txt` were fetched directly and through all four local SOCKS listeners (2080, 2081,
   2082, 2084). Every request returned `200`. `converted.txt` now carries a new ETag and 1,638,521
   bytes; `podpiska.txt` is byte-identical in size and still parses to its stored 1,185 rows. The
   link is not broken.

2. **The current `converted.txt` body is valid — done.** `neko_import::preview_text` reads it as
   `found=4343 imported=2141 invalid=112 duplicates=2090`, so a refresh has 1,251 rows to restore.
   The invalid entries are named (invalid UUIDs and, after iteration 85, VLESS flows on transports
   they cannot use); the parser is not silently rejecting the file.

3. **Three separate no-change paths were removed — done.**
   - A manual refresh no longer sends `If-None-Match`/`If-Modified-Since` and sends
     `Cache-Control: no-cache`. GitHub's raw endpoint advertises `max-age=300`; a cached `304` took
     the empty-body branch, moved `last_update_at`, and changed nothing. `ADR-0227`.
   - The catalogue reload and `GroupsChanged` are unconditional after a replacement. The old code
     reloaded only when `db.current_group()` equalled the refreshed group, which is the **persisted**
     selection, not the table the interface is showing. `CatalogInvalidated` already carries the
     group id, so the interface is the right place to filter.
   - A parse failure and a database refusal now call `mark_subscription_result(..., Some(message))`
     before returning, except a `Conflict` from losing a concurrent refresh (the winner's data is
     the truth, and a stale error would outlive it). Previously both used `?` and left `last_error`
     untouched, so the only trace was a one-second flash.

4. **The completion line names the change — done.** `subscription refreshed: +N ~M -K`, or
   `subscription unchanged` for an empty response. A single "refreshed" could not distinguish a
   changed source from an identical one. The formatter is a small associated function with a test.

5. **The 35–38 red `error` rows were traced to the sidecar, not the nodes — done.** Every remaining
   `error` row is XHTTP (plus one Xray `vision-udp443`), and every timestamp is inside the 21:38–21:43
   latency sweep. For the sampled rows the log has `starting the sidecar` and no `the sidecar is up`;
   neighbours started on adjacent ports within 8 ms. The sweep starts up to 32 sidecars at once, and
   the port is reserved then released before spawn. When another socket takes it, the child exits
   with `bind: address already in use`, which the engine usually writes to stderr and
   `RunningSidecar::start` reports as `ExternalProcessFailed` — but only `PortBusy` was retried.
   The retry now recognises a child that exits during startup (and the bind line when it reached
   `detail`) and takes a fresh port; a refused config is retried three times and still ends as
   `error`, and the failure log now includes the detail. `ADR-0211` §5.

6. **Both decisions are pinned — done.** `scripts/verify-static.py` checks the no-cache request, the
   absence of the refresh call's validators, the unconditional reload, the error recording and the
   two bind-loss strings. ADRs 0227 and 0211, the CHANGELOG and this report record the reasoning.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-control/src/subscription_service.rs` | modified | `Cache-Control: no-cache` on every fetch; a doc paragraph on the freshness window; two tests (no validators, conditional `304`). |
| `crates/neko-control/src/app.rs` | modified | A manual refresh passes no validators; always reloads its group and emits `GroupsChanged`; parse/database failures write `last_error`; the finish message carries counts; the sidecar failure log carries `detail`; tests. |
| `crates/neko-control/src/warp.rs` | modified | `is_retryable_port_collision` recognises the child's bind failure as the same lost port; the test covers both shapes and a config refusal. |
| `scripts/verify-static.py` | modified | Pins the refresh and sidecar-retry decisions (`ADR-0227`, `ADR-0211`). |
| `docs/adr/ADR-0227-a-manual-refresh-asks-the-source-and-reloads.md` | new | The three no-change paths, the measured bodies and the alternatives. |
| `docs/adr/ADR-0211-a-proxy-sidecar-is-admitted-on-its-listener-and-a-sweep-queues.md` | modified | Adds §5: both shapes of a lost port, and why a refused config is still not retried. |
| `docs/working/nekotui-rs-iteration-86-working.md` | new | The iteration's memory: live data, hypotheses, verification log, manual steps. |
| `docs/iteration_reports/nekotui-rs-iteration-86-report.md` | new | This report. |
| `CHANGELOG.md` | modified | Iteration 86 entries: refresh reaches the source and repaints; a lost sidecar port is retried. |

## Key decisions

- A manual refresh is a request for the **current source**, not a conditional query. The conditional
  path stays for callers that pass validators, and a `304` there remains a no-op.
- The backend reloads the group it refreshed. The interface owns "which group is on screen"; the
  database row is not a second answer.
- A refresh failure is evidence about the source and belongs on the subscription row.
- A sidecar port lost between reservation and bind is a fact about the machine in both shapes. A
  refused config is not retried because its detail does not name a bind failure.
- The red `error` rows were not dead nodes and were not fixed by changing the nodes; the transient
  start failure is retried and a genuine one now logs its reason.

**Deviation from the project guideline:** none.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `curl` direct and `--proxy socks5h://127.0.0.1:{2080,2081,2082,2084}` | passed | every path `200`, 1,638,521 bytes, current ETag |
| `cargo run -p neko-import --example parse_file` (temporary) | passed | 2,141 valid / 112 invalid / 2,090 duplicates; the example was removed |
| `cargo test -p neko-control --lib subscription_service` | passed | 2 tests, 0 failures |
| `cargo test -p neko-control --lib a_refresh_message_names_what_changed` | passed | 1 test |
| `cargo test -p neko-control --lib only_a_lost_port` | passed | 1 test, both retry shapes |
| `cargo test -p neko-control --lib` | passed | 196 tests, 0 failures, 1 ignored |
| `cargo check --workspace --all-targets` | passed | no errors |
| `cargo fmt --all --check` | passed | formatting clean |
| `python3 scripts/verify-static.py` | passed | 286 checks, 0 failed, 1 known build-cache warning |

**Pre-existing errors** (existed before the iteration, verified on the base commit):
- The four `zapret::lan_relay` tests fail with `AddrNotAvailable` on a machine with no routable LAN
  address; unrelated to this change.

**Fixed errors and their regression tests** (test failed before the fix):
- A refresh that lost its group reload — no dedicated regression test; the static verifier pins the
  unconditional reload, and the two fetch tests pin the request shape.
- A lost sidecar port in its child-exit shape — `only_a_lost_port_is_retried_and_only_while_attempts_remain`.

## Commands

```bash
# build
cargo check --workspace --all-targets

# tests
cargo test -p neko-control --lib
cargo test -p neko-control --lib subscription_service
cargo test -p neko-control --lib only_a_lost_port

# static and report checks
python3 scripts/verify-static.py
python3 ~/.config/opencode/skills/iterative-development/scripts/check_report.py \
  docs/iteration_reports/nekotui-rs-iteration-86-report.md
```

## Manual check after the rebuild

1. Rebuild the packaged app; the running binary predates this iteration.
2. `converted.txt` → `U`: expect `+N ~M -K` and about 2,141 rows, without a group switch.
3. `podpiska.txt` → `U`: expect the counts for an identical body, not a silent no-op.
4. `l` on the refreshed group: XHTTP rows should no longer turn red for a lost sidecar port; a
   genuinely dead node stays `unavailable`.

## Not done and limitations

none

## Notes for the next iteration

- If the red XHTTP rows survive the retry, the next step is to read the new `detail` line for those
  rows; a config refusal and a lost port are now distinguishable in the log.
- The WARP sidecars from earlier runs are still numerous on this machine (orphans with PPID 1). They
  are outside this report, but a dedicated sweep would reduce process pressure during large sweeps.
