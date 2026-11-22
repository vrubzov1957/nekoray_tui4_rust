# Working document: iteration 86 — a refresh that reaches the source and repaints, and a lost sidecar port that is not a node error

> Document status: done
> Started: 2026-11-22 · Last updated: 2026-11-22 22:20

## 1. Task

| # | Item | Expected result | Status | Evidence |
|---|---|---|---|---|
| 1 | Find why `U` in `converted.txt` and `podpiska.txt` finishes with no visible change after the rebuild | One mechanism (or a named set of paths) explains the finished operation and the unchanged table | done | Three paths found; §3 and `ADR-0227` |
| 2 | Make a manual refresh fetch the current source and repaint without a group switch | `U` on a changed source restores its rows; the table and the sidebar count follow | done | `refresh_subscription_inner`, `subscription_service::fetch_cancellable`, `ADR-0227` |
| 3 | A refresh failure must leave a reason, not a one-second flash | Parse and database refusals write `subscriptions.last_error`; the completion message carries counts | done | `mark_subscription_result` on both error paths; `subscription_refresh_message` |
| 4 | Explain the 35–38 red `error` rows on the same group and stop producing them for a transient cause | A sidecar port lost between reservation and bind is retried in both shapes; a genuine failure logs its detail | done | `is_retryable_port_collision`, `ADR-0211` §5 |
| 5 | Verify the links directly and through the local proxies | The source is reachable and changed; the stored ETag is stale | done | `curl` direct + SOCKS 2080/2081/2082/2084, all `200` |
| 6 | Pin the decisions, test them, run the stack checks | ADR, CHANGELOG, tests, `verify-static.py`, workspace check | done | §8 |

## 2. Initial repository state

- `HEAD` is `2c439ac` (iteration 84). Iteration 85 is uncommitted in the working tree:
  `ADR-0225`, `ADR-0226`, the `!` plugin exception, and the import flow rule.
- The running application is `dist/darwin-arm64/nekotui`, rebuilt at 21:27, so it contains the
  iteration 85 fixes (all source edits predate 21:27).
- Live catalogue: `~/Library/Application Support/NekoTUI/catalog-v1.sqlite3` (273 MB, WAL active).
- The app is embedded; its only listeners are the LAN proxies on 2082 and 2084. Ports 2080/2081
  belong to sing-box sidecars (the primary and the AUX).

## 3. Recon: what the live data said

### The refresh did run, and the source changed after it

| Fact | Value |
|---|---|
| `converted.txt` group | `01a0dcbb-44d3-7693-b506-6b933f873144`, revision 18, 890 rows |
| its subscription row | `last_update_at` 21:55:28, `last_error` NULL, ETag `W/"7762c0d3…"` |
| `podpiska.txt` group | `01a11732-2abe-74f2-9b08-032d446a6816`, revision 8, 1,185 rows |
| its subscription row | `last_update_at` 21:55:34, `last_error` NULL, ETag `W/"dd8eaf2d…"` |
| persisted current group | `podpiska.txt` at 21:55:36 |

`converted.txt` had 2,156 rows at the 21:38–21:43 latency sweep; the 890 rows are the result of a
`drop unavailable` at 21:51 (2,156 − 1,266 = 890), not of a refresh. The refresh at 21:55 then found
the source unchanged *at that moment* and finished as a no-op.

### The source now answers with a different body

`curl` (direct and through every local SOCKS listener) returned `200`, 1,638,521 bytes and
`etag: "03a91127…"` — not the stored weak ETag. The importer reads the file as:

```
format=Base64 found=4343 imported=2141 invalid=112 duplicates=2090 warnings=775
```

So a current refresh has 1,251 rows to restore. `podpiska.txt` still parses to 1,185 rows, identical
to the stored group: its content did not change, only its ETag did.

### Three ways the table can stay unchanged after a finished refresh

1. **A cached answer.** `Cache-Control: max-age=300` on the raw endpoint; the request carried the
   stored `If-None-Match`. A `304` takes the empty-body branch, writes `last_update_at`, and does
   nothing else. This is indistinguishable from "the source did not change".
2. **A reload gated on the wrong selection.** `refresh_subscription_inner` reloaded only when
   `db.current_group()` equalled the refreshed group. A selection and a refresh can straddle the same
   moment, and `R` walks groups the database does not have selected. When they differed, the rows
   were replaced and no `CatalogInvalidated` was emitted; only a group switch re-read them.
3. **A failure with no record.** `parse_import_body(...).await?` and
   `replace_subscription(...).await?` ended the operation without writing `last_error`.

### The red rows were sidecar start failures, not dead nodes

- All 35 remaining `error` rows are `vless` + XHTTP (+ one Xray `vision-udp443`); no other transport
  produced a single `error`.
- Every error row's timestamp is inside the 21:38–21:43 latency sweep.
- For the sampled ids, the log has `starting the sidecar` and **no** `the sidecar is up`; the
  neighbours started in the same 8 ms on adjacent ports.
- The sweep starts up to 32 sidecars at once (`LATENCY_TEST_PARALLELISM = 32`). The port is reserved
  with `bind(0)`, released before spawn, and the child can lose it. When the child loses it, the
  engine exits with `bind: address already in use`; `RunningSidecar::start` reports
  `ExternalProcessFailed`, and `is_retryable_port_collision` retried only `PortBusy`. The row was
  then written `error` by `verdict_after_a_sidecar_failure`.

This is not the node's configuration: the same rows start their sidecar successfully outside the
burst (for example `01a2045e-…-ad3166e29db9` at 21:49 and 21:50).

## 4. Hypotheses and checks

| # | Hypothesis | Check | Result |
|---|---|---|---|
| H1 | The URL is dead or blocked by the provider | `curl` direct and through 2080/2081/2082/2084 | rejected: all `200`, 1.6 MB |
| H2 | The refresh never fetched | subscription timestamps and ETag | partially: it fetched at 21:55 and got no new body; later presses left no new timestamp |
| H3 | A cached `304` hides a changed source | stored ETag vs current; request headers | confirmed as one path: `max-age=300` and conditional request |
| H4 | The reload is skipped because the persisted current group differs | code + `app_state.current_group_id` | confirmed as a second path; `podpiska.txt` was persisted while the report was about both groups |
| H5 | A parse or DB failure is swallowed | `refresh_subscription_inner` error paths | confirmed as a third path: both used `?` without `mark_subscription_result` |
| H6 | The XHTTP errors are broken nodes | sidecar log per row id + error code path | rejected: sidecars never reached `up`; the failure is the reserved port |
| H7 | Retrying only `PortBusy` is enough | read `is_retryable_port_collision` and `RunningSidecar::start` | rejected: the child's bind failure is `ExternalProcessFailed` |

## 5. Work plan

- [x] Step 1 — read the live subscription rows, group state and the app's selection.
- [x] Step 2 — fetch the two sources directly and through the four local SOCKS listeners.
- [x] Step 3 — parse the fetched bodies through `neko-import` and compare with the stored groups.
- [x] Step 4 — trace the refresh path: fetch → parse → replace → reload → events.
- [x] Step 5 — make a manual refresh unconditional and non-cacheable.
- [x] Step 6 — always reload the refreshed group and emit `CatalogInvalidated` + `GroupsChanged`.
- [x] Step 7 — record parse and database failures on the subscription row.
- [x] Step 8 — carry the counts in the completion message and test it.
- [x] Step 9 — trace the XHTTP `error` rows to the sidecar start and retry the child's bind loss.
- [x] Step 10 — pin both decisions in `verify-static.py`, ADRs, CHANGELOG and the report.

## 6. Decisions, risks, must-not-break

- **Decision:** a manual refresh asks for the current body; the conditional path stays for callers
  that pass validators. `ADR-0227`.
- **Decision:** the backend reloads the group it refreshed; the interface filters events by the group
  it is painting. A second, database-side notion of "current" is not a reload condition.
- **Decision:** a port lost between reservation and bind is the same fact in both shapes and is
  retried. A refused config is not retried because its detail does not name a bind failure.
  `ADR-0211` §5.
- **Risk:** every `U` now downloads the full body (1.6 MB here) and rewrites the rows. The body is
  bounded by the existing 32/64 MiB limits, and the operation is explicit; the alternative is a
  wrong "unchanged".
- **Must not break:** a `304` from a caller that does pass validators is still a no-op with the
  stored metadata, not an empty subscription.
- **Must not break:** a successful replacement keeps the rows' observed telemetry
  (`preserve_observed_server_state`).
- **Must not break:** an ordinary non-XHTTP node is never routed through a sidecar start by the
  retry change.

## 7. Open questions

- Question: should a refresh that parses the same body still rewrite every row? → cautious option:
  yes for now. `replace_subscription` preserves telemetry and emits one invalidate; skipping
  identical rows would be a second identity rule and is not needed to fix the report.
- Question: should the sidebar count update from `GroupsChanged` or from `CatalogInvalidated`? →
  both: the group row's count is a group fact, the table's rows are the catalogue's.

## 8. Verification log

| When | Command | Result | Notes |
|---|---|---|---|
| 2026-11-22 21:59 | `curl` direct + `--proxy socks5h` on 2080/2081/2082/2084 | passed | `200`, 1,638,521 bytes, new ETag from every path |
| 2026-11-22 22:05 | `cargo run -p neko-import --example parse_file` on the fetched bodies | passed | 2,141 valid / 112 invalid / 2,090 duplicates; `podpiska` 1,185 |
| 2026-11-22 22:12 | `cargo test -p neko-control --lib subscription_service` | passed | 2 tests: no-cache request, conditional 304 keeps validators |
| 2026-11-22 22:13 | `cargo test -p neko-control --lib a_refresh_message_names_what_changed` | passed | counts and the empty-body wording |
| 2026-11-22 22:14 | `cargo test -p neko-control --lib only_a_lost_port` | passed | both retry shapes, bounded attempts, config refusal not retried |
| 2026-11-22 22:15 | `cargo test -p neko-control --lib` | passed | 196 tests, 1 ignored |
| 2026-11-22 22:16 | `cargo check --workspace --all-targets` | passed | no errors |
| 2026-11-22 22:17 | `cargo fmt --all --check` | passed | — |
| 2026-11-22 22:18 | `python3 scripts/verify-static.py` | passed | 286 checks, 0 failed, 1 known build-cache warning |

## 9. Step log

- 21:55 — the last recorded refresh of both groups returned no new body; the persisted selection is
  `podpiska.txt`.
- 21:59 — the source now returns a new ETag and 1.6 MB; every local proxy agrees.
- 22:05 — parsing proves the body is valid and yields 2,141 nodes.
- 22:08 — the refresh path has three independent no-change paths; all three are removed.
- 22:14 — the XHTTP errors are sidecar start failures under a 32-wide sweep, and the child's bind
  loss was not retried.

## 10. Manual check after the rebuild

1. `just package` (or the project's package command) and restart `dist/darwin-arm64/nekotui`.
2. Select `converted.txt`, press `U`. Expect a footer that names `+N ~M -K`, and the table growing
   from 890 rows to about 2,141 without a group switch.
3. Select `podpiska.txt`, press `U`. Expect `subscription refreshed: +0 ~1185 -0` (the body is
   identical), not an unchanged table with no message.
4. Run `l` on the refreshed `converted.txt`. XHTTP rows should no longer show red `error` for a lost
   sidecar port; a genuinely dead node stays `unavailable`.
