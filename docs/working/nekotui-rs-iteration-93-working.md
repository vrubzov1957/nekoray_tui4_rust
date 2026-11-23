# Iteration 93 — the group row and the sweep tell the truth

**Started:** 2026-11-23 · **Version:** 0.1.93 · **Base:** `02eec32`

## 1. The task, restated

Seven items, from the maintainer's report against the running `just run-package` bundle (0.1.88):

1. **A clipped table cell ends in `…`** — the last visible character of a truncated cell becomes
   the ellipsis, instead of the row simply stopping at the edge.
2. **The virtual `Zapret` row's strategy count is yellow**, like every other group's `srv` count is.
3. **A subscription remembers how many valid servers its last refresh produced**, and the group list
   shows it: `Subscription (325)`. This is the denominator a reader compares the surviving count
   against, to judge which subscriptions are worth keeping.
4. **A group that was tested and not opened since wears a yellow dot** after the measured-at date.
   Cheap and compact: a timestamp on the group row, written on a coarse debounce.
5. **The `a` modal has a body** — it is empty in an ordinary group today and reads like a bug. The
   input already goes through the one import/normalize/parse path; only the empty-looking body is
   missing.
6. **A snapshot restore's footer strip does not print `light 0 · full 0`.** It reuses the sweep
   strip, and a restore has no light/full measurement to report.
7. **The red `error` rows after a group latency sweep** (`ShadowSocks.txt` 390, `mix` 18) — find the
   cause in the live database and fix it. The maintainer's hypothesis: a protocol is passed to the
   engine wrongly, or the sweep's concurrency is wrong.

## 2. Reconnaissance

### 2.1 Item 7 — the live database

`~/Library/Application Support/NekoTUI/catalog-v1.sqlite3`, opened read-only. 424 error rows; all
are `runtime_backend = xray | sing_box_lx`. The Nov-23 sweep (14:24–14:57) produced 390 of them in
`ShadowSocks.txt` and 18 in `mix`. Their transport mix: `xhttp` 224, `tcp_http_header` 134, `tcp` 30,
`web_socket` 15, `http_upgrade` 4, `http` 3. Every error row has `measured_via_chain = 0`,
`latency_ms IS NULL`, and `updated_at == last_test_at`, i.e. the error was written **by the sweep
itself**, not carried over by a refresh.

Tracing the writer: `AppService::probe_latency_row` writes `TestStatus::Error` in exactly three
places — row vanished, database read failed, and the **compatibility pre-check**. A fourth path
exists that the reading above first missed: `ensure_sidecar_for` (the per-node engine start) maps
almost every error through `verdict_after_a_sidecar_failure`, and every `xray`/`sing_box_lx` row
takes that path — `sidecar_job_for` wraps both (`RequiredBackend::SingBoxLx => Lx`,
`RequiredBackend::Xray if !is_primary => Xray`). A failed engine start is therefore painted as a
**node** error.

Two distinct causes, both real:

- **The unsupported pre-check** (`RuntimeCompatibility::Unsupported`) writes a red `error` for a row
  that the interface *already* badges `!`. Of the 424, 110 rows are exactly that
  (`xray_transport_requires_vless_security`). A sweep must skip a row it cannot measure, not blame
  the node.
- **The sidecar lifecycle.** `start_latency_rows` keeps every per-node engine alive until the whole
  sweep ends (`retain_warp_sidecars` is called once, after the last row). A sweep over 1829 rows
  leaves up to 390 `xray`/`sing-box-lx` processes running at once. Under that pressure a start
  fails, and `ExternalProcessFailed`/`Timeout` is mapped to `error` — a verdict, for a probe that
  never sent a packet. The remaining 314 rows are this.
- A third, smaller defect found in the engine logs: `FATAL … xhttp: parse sc_max_each_post_bytes:
  strconv.Atoi: parsing "1000000.0": invalid syntax`. The corpus stores the XHTTP string options as
  JSON numbers; `json_as_string` renders a float `1000000.0` as `"1000000.0"`, and the engine
  refuses the config. One row carries it today, and any future import with a float extra would too.

### 2.2 Items 1–6

| Item | Where it lives today |
|---|---|
| 1 | `crates/neko-tui/src/table.rs` — `Table` with `Cell`s; the address column is a fixed `Length`, the name `Min`, and ratatui clips both silently |
| 2 | `crates/neko-tui/src/modal/mod.rs` — `group_manager_rows`, the virtual row pushes its count with `muted` |
| 3 | `crates/neko-store/migrations/`, `actor.rs` (`GROUP_SELECT`, `replace_subscription`), `neko-domain::GroupSummary` |
| 4 | same table; `set_current_group` already writes `app_state` on every switch |
| 5 | `ModalState::AddServers` — the body is `input.as_str()` and nothing else |
| 6 | `crates/neko-tui/src/render.rs` — the strip special-cases `ZapretTest` but not `LayerRestore` |
| 7 | `crates/neko-control/src/app.rs` (`probe_latency_row`, `start_latency_rows`), `crates/neko-runtime/src/singbox/compiler.rs` (`json_as_string`) |

### 2.3 Audit against the 2026-11 protocol-coverage report

`tmp/protocol-coverage-2026-11/research-report.md` (dated the same day, against an older tree) was
read line by line and checked against this tree and the engine sources:

| Report claim | Current tree | Evidence |
|---|---|---|
| `ss://` carrying VMess JSON is refused | already repaired | `parse_ss` → `parse_vmess_object`, `an_ss_envelope_carrying_a_vmess_profile_is_parsed_as_vmess` |
| `ss://<uuid>@host` is refused | already repaired | `repair_mislabeled_scheme` → VLESS, `vmess_scheme_carrying_vless_fields_is_reparsed` |
| VMess query/percent/space envelope | already repaired | `parse_vmess_payload`, `repair_vmess_payload_envelope` |
| Country/channel scheme prefixes | already repaired | `prefixed_scheme`, `provider_prefixes_are_repaired_through_the_explicit_table` |
| VLESS `encryption` dropped | already implemented (`lx`) | `VlessSpec.encryption`, `required_backend`, `ADR-0231` |
| ECH parsed but not rendered | already rendered | `TlsOptions.ech`, `ech_configs_pem`, `warn_ech_invalid` |
| Hysteria v1 / HTTP(S) proxy absent | already implemented | `ServerSpec::Hysteria`, `ServerSpec::Http` |
| Hysteria2 `mport` ignored | already mapped | `parse_server_ports` → `server_ports` |
| Truncated fingerprint, duplicate flow suffix, `obfs=none`, VMess security allowlist | already repaired | `canonical_truncated_fingerprint`, `repair_flow_duplicate_suffix`, `repair_hysteria2_obfs_none`, `repair_vmess_security` |
| Xray refuses no-TLS VLESS *"even for a domain"* | **we were wrong** | the engine's refusal is about its private set: `cdn.example.com` and `a.b` are refused, `localhost`/`myserver`/`foo.local` are accepted |
| no-TLS TCP-HTTP-header rows are unrenderable | now dropped at import | `mark_unrenderable_xray_transport` |

The one live divergence was the address rule. Our first version treated every non-IP host as
runnable; `xray run -test` with `security=none&type=tcp&headerType=http` refuses `cdn.example.com`
exactly as it refuses `203.0.113.10`. The predicate now mirrors
`Xray-core/common/geodata/consts.go`'s private-domain matcher and `infra/conf/xray.go`'s IP rules,
and the same rule is applied to Trojan (Xray's `validateOutboundTransportSecurity` covers both).
The report's other §6.1 repairs were already in this tree, so no further parser work was taken.

## 3. Design

### 3.1 A sweep releases each engine before the next row finishes

`start_latency_rows` shares an in-flight set of server ids. A probe inserts its id before it touches
an engine and removes it after; on each completion the sweep calls `retain(plan ∪ in-flight)`. The
number of live sidecars is therefore bounded by the probe parallelism (32), not by the group size.
The same release is applied to the speed sweep.

### 3.2 No probe, no verdict

`verdict_after_a_sidecar_failure` learns the difference between "the engine started and the tunnel
carried nothing" (`SidecarUnreachable → unavailable`), "no probe ran" (`RuntimeBusy`,
`ExternalProcessFailed`, `Timeout`, `IoError → None` — keep the row's last verdict) and "this build
cannot render the node" (a configuration refusal → `error`). The unsupported pre-check stops writing
anything at all: the `!` badge already says why, and the row keeps its mark.

### 3.3 The xhttp string options are rendered as integers

`json_as_string` renders an integral float as an integer (`1000000.0 → "1000000"`) and a
non-integral one as before. Pinned by a unit test plus a render assertion.

### 3.4 The group row carries two new facts

Migration `0032`: `subscriptions.valid_count` (written by every refresh: the number of servers the
import kept after deduplication and rejection) and `groups.last_opened_at` (written by
`set_current_group`, at most once per 30 s for the same group). `GroupSummary` gains both as
`Option`s, so a database that predates the columns reads as "unknown" rather than as `0`.

The group list prints `Subscription (325)` (kind muted, count yellow — the same yellow as `srv`), and
a yellow `•` after the measured-at date when `last_test_at > last_opened_at`.

### 3.5 The table fits its cells

A `fit_cell` helper truncates to a display width and replaces the last character with `…`. The
ellipsis width is computed from the **same** constraint vector the table is built with (fixed
`Length` columns are known; the flexible `Min` column gets the remainder of the inner width after
borders and column spacing), so the two cannot disagree about where the edge is.

### 3.6 The footer strip renders what the operation has

The light/full pair is printed only when the operation carries `test_progress`. Every other kind
(zapret sweep, snapshot restore, anything future) prints its own `message`. `LayerRestore` therefore
reads `snapshot 3/6 · applied` and never a zeroed measurement.

### 3.7 The add modal has a body

`AddServers` renders a hint block while its input is empty: the accepted URI schemes, the "one node
or a list" rule, and the two keys. No new mechanism — `request_import` is unchanged.

## 4. Plan

1. Migration `0032` + store reads/writes + `GroupSummary` fields + store tests.
2. Group list row (items 2, 3, 4), with rendered-row tests.
3. Table `fit_cell` (item 1), with unit tests for wide and narrow layouts.
4. Footer strip (item 6), with a rendered-buffer test.
5. Add modal body (item 5), with a rendered-buffer test.
6. Sweep lifecycle + verdict policy + `json_as_string` (item 7), with unit tests and an ignored live
   check where it is cheap.
7. ADRs, CHANGELOG, version `0.1.93`, static checks, report.

## 5. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-23 | (recon) read-only SQLite queries | done | 424 error rows; see §2.1 |
| 2026-11-23 | `cargo test -p neko-tui --lib` | passed | 447 tests, 0 failed |
| 2026-11-23 | `cargo test -p neko-control --lib` | passed | 203 tests, 0 failed, 1 ignored |
| 2026-11-23 | `cargo test -p neko-store` | passed | 63 tests, 0 failed |
| 2026-11-23 | `cargo test -p neko-import` | passed | 273 tests, 0 failed |
| 2026-11-23 | `cargo test -p neko-runtime --test chain_golden` | passed | 15 tests, 0 failed |
| 2026-11-23 | `cargo test -p neko-runtime --lib` | 526 passed, 4 failed | the four pre-existing `zapret::lan_relay` failures (`127.0.0.2`, `os error 49`) |
| 2026-11-23 | `cargo test --workspace --exclude neko-runtime` | passed | every test binary, 0 failures |
| 2026-11-23 | `cargo test -p neko-runtime --test xhttp_check_live -- --ignored` | passed | the reported float row renders and the real `sing-box-lx check` accepts it |
| 2026-11-23 | `cargo fmt --all -- --check` | passed | |
| 2026-11-23 | `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 pre-existing warning (build caches) |
| 2026-11-23 | `cargo clippy -p neko-{tui,import,control,store} --all-targets` | baseline red | existing warnings in these crates remain; no new warning on a line added here after the `unused_mut` fix |

**Not run:** the 1829-row live sweep itself. It needs the maintainer's engine set and the network,
and it would write to the live catalogue the iteration may not touch. The compiler fix is proved
against the real engine (`xhttp_check_live`), and the sweep's new lifecycle is pinned by
`a_release_keeps_the_plan_and_every_probe_still_running` plus the static invariant above.

## 6. Step log

- 2026-11-23 — Reconnaissance and design settled; working document created.
- 2026-11-23 — Migration `0032`, store reads/writes, `GroupSummary` fields, store tests.
- 2026-11-23 — Group list (yellow Zapret count, `Subscription (N)`, unread dot) with four tests.
- 2026-11-23 — Import policy: Xray-only VLESS/Trojan is runnable only inside Xray's private set;
  everything outside it is dropped. Naive droppable fields are removed, REALITY/pin dropped; unknown
  SIP003 dropped.
- 2026-11-23 — Audit of `tmp/protocol-coverage-2026-11/research-report.md` against this tree and the
  engine sources; the address rule was corrected to Xray's private matcher (see §2.3), Trojan was
  covered by the same rule, and an old sweep's stale `error` on an `Unsupported` row is now cleared
  without claiming a measurement.
- 2026-11-23 — `json_as_string` renders integral floats as integers.
- 2026-11-23 — Sweep lifecycle: `TestInFlight`, `release_test_sidecars`, `sidecar_keep_set`;
  verdict policy and the unsupported pre-check.
- 2026-11-23 — Footer strip prints its pair only with `test_progress`; two rendered tests.
- 2026-11-23 — `fit_cell`/`table_columns` with six tests, including two rendered rows.
- 2026-11-23 — The `a` modal's empty body with two rendered tests.
- 2026-11-23 — Store migration rewinds updated for `0032`; `subscriptions` added to the
  later-step column set.
- 2026-11-23 — Live engine check of the reported xhttp row; docs, static invariants, report.
