# ADR-0015: Xray is a deterministic indirect fallback, not a second default runtime

Status: Accepted (bootstrap packaged; runtime classifier/sidecar pending)  
Date: 2026-09-06

## Context

The Rust project currently normalizes supported inputs directly into `ServerSpec` shapes that the
sing-box compiler understands. That is intentionally compact and fast, but it also means Xray-only
semantics are rejected or lost too early. The current Go reference has already evolved beyond that
model: it classifies a node's required backend and uses Xray only for semantics that cannot be
preserved by stock sing-box, including examples such as XHTTP/splitHTTP, valid FinalMask metadata,
legacy `xtls-rprx-vision-udp443`, selected Xray-only Shadowsocks ciphers, and selected transport/TLS
fingerprint cases.

A naive "if sing-box fails, try Xray" fallback would be wrong. Runtime failures can mean bad
credentials, DNS, blocked endpoints, malformed configuration or local resource conflicts; silently
switching backend after such failures would hide the root cause and make tests/runtime disagree.
The Rust domain also does not yet preserve XHTTP/FinalMask and related backend-relevant fields, so a
sidecar supervisor by itself would still be unable to reconstruct the original semantics.

Current upstream documentation was rechecked during the spike: Xray exposes XHTTP as a distinct
transport and supports FinalMask-style transport composition, while sing-box retains its own native
transport model. The fallback therefore needs an explicit semantic classifier, not runtime-error
heuristics.

## Decision

Implement Xray support in a later migration with the following fixed boundary:

1. **Preserve before classifying.** Extend canonical import/domain representation so backend-relevant
   fields survive parse, dedupe and persistence. Do not store an opaque raw blob as the executable
   source of truth.
2. **Default remains sing-box.** A pure `RequiredBackend`/compatibility classifier selects Xray only
   when a lossless sing-box mapping is impossible and a validated Xray mapping exists. Invalid or
   unsupported input remains an explicit incompatibility; arbitrary sing-box startup/test failure
   never triggers backend switching.
3. **Indirect sidecar topology.** For an Xray-required server, supervise a bounded local Xray process
   exposing a loopback SOCKS listener. The existing sing-box Primary/TUN/AUX plane targets that
   loopback SOCKS egress. This keeps routing, TUN chaining, Clash accounting and system-proxy
   ownership in the existing sing-box control plane instead of creating a parallel application
   runtime architecture.
4. **Same classifier for tests and live runtime.** Latency/speed tests must instantiate the same
   required backend path as connection runtime; otherwise a node could test green and fail when
   selected, or vice versa.
5. **Prevalidate before replacement.** Resolve Xray from configured path / `NEKOTUI_XRAY` / bundled
   location / PATH, canonicalize it, validate generated Xray config and wait for bounded loopback
   readiness before replacing a live sing-box slot. Sidecar lifecycle is journaled/redacted and
   bounded like existing runtime children.
6. **Stable IDs and dedupe include backend semantics.** XHTTP mode/extra, FinalMask and any other
   backend-relevant normalized fields participate where required so a sing-box-compatible node is
   not accidentally collapsed with a semantically distinct Xray-only node.
7. **No generic permanent Xray plane.** Xray processes exist only for servers that deterministically
   require them and are stopped when no owned runtime/test path references them.

## Consequences

The release/developer toolchain may fetch and package the pinned Xray executable as an inert runtime
dependency candidate, but this does **not** mean Xray runtime parity is delivered. Runtime selection
remains blocked until the import/domain model preserves the semantics the classifier needs. The next
Xray implementation slice should start with canonical model/parser and classifier fixtures ported
from the Go reference, then add resolver/config generation, then the sidecar supervisor/tester
integration.

The chosen topology preserves the existing high-performance Ratatui/store/control design and keeps
sing-box as the single owner of routing/TUN/accounting while still allowing Xray-only egress when it
is genuinely required.
