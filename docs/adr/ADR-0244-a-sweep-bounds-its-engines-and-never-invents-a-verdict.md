# ADR-0244 — A sweep bounds its engines, never invents a verdict, and a node no engine can run is dropped at import

**Status:** Accepted (iteration 93). Amends `ADR-0233` (the no-TLS public-IP subset is now dropped
instead of kept `unsupported`) and `ADR-0061` (an unknown SIP003 plugin is dropped instead of
preserved).
**Date:** 2026-11-23
**Related:** `ADR-0118` (a sidecar lives for its measurement), `ADR-0212` (XHTTP on lx),
`ADR-0230` (engine order), `ADR-0231` (VLESS encryption),
`crates/neko-control/src/app.rs::{start_latency_rows,release_test_sidecars,verdict_after_a_sidecar_failure}`,
`crates/neko-import/src/normalize.rs::mark_unrenderable_xray_transport`,
`crates/neko-runtime/src/singbox/compiler.rs::json_as_string`.

---

## Context

A latency sweep over `ShadowSocks.txt` (1829 rows) left **390 red `error` rows** in the live
database, and a `mix` group left 18 more. Every one was written by the sweep itself — the row's
`updated_at` equalled `last_test_at`, `latency_ms` was `NULL`, and the row's specification had not
changed. The maintainer's reading was "a protocol is passed to the engine wrongly, or the sweep's
concurrency is wrong"; both halves turned out to be true, plus a third defect the engine's own log
named.

- **Every `xray`/`sing_box_lx` row starts a per-node engine** (`sidecar_job_for`). The sweep kept
  all of them alive until the last row finished (`retain_warp_sidecars` was called once, after the
  loop). At 32-way parallelism across a large group this left up to 390 engines running at once;
  starts failed, and the failure was written as a **node** verdict.
- **A row the interface already badges `!` was still probed.** `RuntimeCompatibility::Unsupported`
  wrote `error` for 110 of the 424 rows. The `!` badge and the detail already say why; a sweep has
  nothing to measure and must not blame the node.
- **`json_as_string` rendered an integral float with its fraction**: the corpus stores XHTTP's
  `sc_max_each_post_bytes` as a JSON number, the compiler emitted `"1000000.0"`, and lx refused the
  config with `strconv.Atoi: parsing "1000000.0": invalid syntax`.

The maintainer also stated the import principle directly: what cannot be repaired, normalized and
handed to an engine that can run it must be **discarded at import**, so a red `error` never appears
at test or connect time. This ADR records the three lifecycle decisions that follow from that, and
the import policy it implies.

## Decision

**1. A sweep bounds its live engines to its probe parallelism.** `TestInFlight` is a shared set of
the server ids currently being probed. A probe inserts its id before it touches an engine and removes
it after; on every completion the sweep calls `release_test_sidecars`, which retains exactly the
plan's node keys plus the in-flight ones. The same release runs in the latency sweep, the speed
sweep and the one-shot `latency_current`/`latency_all` path. The plan's own tunnels are never
released, because `plan_sidecar_keys` names them.

**2. No probe, no verdict.** `verdict_after_a_sidecar_failure` distinguishes four kinds of evidence:

| Failure | Verdict | Why |
|---|---|---|
| `SidecarUnreachable` | `unavailable` | the engine ran and the tunnel carried nothing |
| `RuntimeBusy`, `ExternalProcessFailed`, `Timeout`, `IoError` | `None` | no packet was sent; the row keeps its last verdict |
| `SidecarEngineUnavailable`, `UnsupportedProtocol`, `SingBoxCheckFailed`, … | `error` | this build refuses the node; retrying will not help |

The unsupported pre-check writes **nothing**: the row keeps its existing mark, and the `!` badge is
the whole explanation. A sweep now reports its own failures through the operation's log, never as a
claim about the node.

**3. `json_as_string` renders an integral float as an integer.** A value such as `1000000.0` becomes
`"1000000"`; a genuinely fractional value is rendered as before. This matches what the engines
parse (`strconv.Atoi`) and what the JSON number meant.

**4. What no engine can run is discarded at import.** The importer now applies one test: *is there a
pinned engine that can start this?*

- **VLESS (or Trojan) with an Xray-only transport and no TLS** — for VLESS, no VLESS encryption
  either. Xray refuses this unless
  the endpoint is inside its **private set**: a private/loopback/link-local IP, or a domain from its
  bundled matcher (`lan`, `local`, `localhost`, `internal`, `home.arpa`, `example`, `test`,
  `invalid`, `localdomain`, and any dotless name such as `myserver`). A normal provider domain is
  **refused too** — its dotted name is not in the matcher — which `xray run -test` confirms for
  `cdn.example.com` and `a.b` as well as for `203.0.113.10`. So a private-set node is a normal Xray
  row (`Supported`), and everything else is **dropped** with a message naming the transport and the
  reason. `xray_refuses_without_transport_security` is the one predicate both the importer and the
  refusal test read.
- **NaiveProxy.** A droppable client preference cronet has no field for (`allowInsecure`, `alpn`, a
  uTLS fingerprint) is removed with a warning and the node still runs — the alternative is a row
  that cannot start. REALITY and a certificate pin are security decisions with no expression in the
  pinned engine, and dropping either would silently weaken the link, so the node is dropped.
- **An unknown SIP003 plugin.** Neither sing-box whitelists it and Xray has no SIP003 field at all:
  the node is dropped with a message naming the plugin.

A dropped entry is reported as an import failure (the preview lists it), never as a stored row with
`RuntimeCompatibility::Unsupported`. A limited set of `Unsupported` rows can still exist for older
databases; those are no longer written as `error` by a sweep, per decision 2.

**5. The red marks the old path already wrote are healed, once.** `error` rows for `Unsupported`
entries would otherwise be permanent: no sweep will ever probe such a row again, so nothing would
overwrite them. When a probe now skips an `Unsupported` row whose stored status is `error`, the
service clears it to `unknown` (no latency, `last_test_at` untouched) through
`DbHandle::clear_stale_error`. Only `error` is cleared, so a real verdict — including a genuine
configuration refusal — is never erased, and no measurement is claimed.

## Consequences

- A large sweep no longer turns a machine's bad minute into a corpus of "broken" nodes, and the
  number of concurrent engines is bounded by `LATENCY_TEST_PARALLELISM`/`SPEED_TEST_PARALLELISM`.
- A sweep over a group with `!` rows finishes without touching them; the `!` stays the answer.
- The import preview loses entries it used to keep. That is deliberate: the alternative was a row
  the product could only ever paint red. The reason and the link text are in the preview's invalid
  list so the user can see what was refused.
- `xray -test` on a public IP with VLESS `security=none` still refuses the config; the importer no
  longer needs to wait for that refusal to know the node is impossible.
- The compiler's SIP003 whitelist and the canonical-name table are unchanged; only the unknown-plugin
  arm changed from "preserve and mark" to "drop".

## Alternatives considered

- **Keep the fail-closed `Unsupported` rows and make the sweep skip them silently.** It leaves the
  import preview claiming the node was accepted for export, and the user's corpus grows rows that
  can never run. Dropping at import is the same answer earlier, where it can be explained.
- **Keep every sidecar until the sweep ends.** That was the defect; it makes engine count a function
  of group size rather than of parallelism.
- **Write `unavailable` for a failed engine start.** It is a verdict about a node that was never
  dialled, and it discards a good previous measurement. `None` is the honest answer.
- **Send mKCP/TCP HTTP-header to lx.** lx's transport set is `http, ws, quic, grpc, httpupgrade,
  xhttp` (`option/v2ray_transport.go`); it has no `kcp` and no `tcp_http_header`.
