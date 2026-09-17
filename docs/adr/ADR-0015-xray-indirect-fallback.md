# ADR-0015: Xray is a deterministic indirect fallback, not a second default runtime

Status: Accepted (initial semantic classifier + sidecar runtime implemented; canonical XHTTP preservation implemented per decision 10, FinalMask/mKCP preservation remains pending)
Date: 2026-09-06
Updated: 2026-09-08 (iteration 10 follow-up)
Updated: 2026-09-17 (decision 10 satisfied for XHTTP — see ADR-0023)

## Context

The Rust project normalizes supported inputs into a compact canonical `ServerSpec` and keeps the
list path on `ServerSummary`. sing-box remains the default data plane. The Go reference also carries
some configurations whose semantics cannot be represented losslessly by stock sing-box and routes
only those configurations through Xray.

A naive "if sing-box fails, try Xray" fallback is wrong. Runtime failures can mean bad credentials,
DNS, blocked endpoints, malformed configuration or local resource conflicts. Backend choice must be
a pure semantic decision made before runtime startup so tests and live connections take the same
path.

Iteration 10 implements the first coherent Xray runtime slice for semantics already preserved by the
Rust canonical model. The list projection persists the chosen `RequiredBackend`, while full specs are
classified on import/update. The current represented Xray-required cases include legacy VLESS
`xtls-rprx-vision-udp443`, the Xray-only Shadowsocks methods `chacha20-poly1305` and
`xchacha20-poly1305`, and selected Xray-only TLS fingerprints on protocols whose canonical model can
preserve them. Ordinary Hysteria2 deliberately remains on sing-box, matching the Go reference;
HY2 becomes Xray-backed only after its Xray-only semantics (notably valid FinalMask) are preserved
canonically instead of guessed from an unrelated field.

The Rust canonical model still does not preserve XHTTP/splitHTTP, FinalMask, or mKCP-specific Xray
semantics. Those shapes must not be falsely advertised as supported or routed from an opaque raw
blob merely to obtain an `x` badge.

## Decision

1. **Preserve before classifying.** Backend-relevant fields must survive parse, dedupe and
   persistence before they can influence `RequiredBackend`. Do not use an opaque source blob as the
   executable source of truth.
2. **Default remains sing-box.** `ServerSpec::required_backend()` is deterministic and selects Xray
   only for canonical semantics that sing-box cannot represent losslessly and the Xray renderer can
   validate. Arbitrary sing-box startup/test failure never changes the backend.
3. **Persist the list projection.** `servers.runtime_backend` stores `sing_box` / `xray`; migration 3
   backfills it by deserializing each existing canonical spec once. Hot list rendering therefore
   never reparses `spec_json` just to add the backend badge.
4. **Indirect sidecar topology.** An Xray-required Primary/test starts a bounded local Xray process
   exposing loopback SOCKS. Existing sing-box remains the owner of user-facing SOCKS, TUN/routing,
   accounting and system-proxy behavior and targets that local sidecar as egress.
5. **Same classifier for tests and live runtime.** Latency/speed tests instantiate exactly the same
   Xray sidecar path as a Primary connection. A server must not test through one engine and connect
   through another.
6. **Prevalidate before replacement.** Xray config is written owner-only, checked with
   `xray run -test -config`, started, and required to bind its loopback socket within a bounded
   deadline before a live sing-box Primary is handed over. Process output is bounded/redacted.
7. **Explicit Xray resolution.** Resolve from configured path, bundled release location, or
   `NEKOTUI_XRAY` in development. Release mode does not depend on ambient `PATH` discovery.
8. **No generic permanent Xray plane.** The sidecar exists only while an Xray-required test/Primary
   owns it and is stopped on replacement, runtime stop, or child failure. Current iteration-10
   connection integration is Primary-only; Xray-backed AUX remains fail-closed rather than silently
   changing topology.
9. **Visible backend is semantic.** Server badges append `x` (`VLESSx`, `SSx`, etc.) only when the
   persisted `RequiredBackend` is Xray. The details modal exposes the same backend decision.
10. **Continue the canonical migration before widening classification.** XHTTP/splitHTTP,
    FinalMask and mKCP must be added as typed canonical fields with parser/export/dedupe fixtures,
    then rendered and validated by Xray, before their classifier branches are enabled. Plain HY2
    remains sing-box until that migration makes a trustworthy `HY2x` decision possible.

## Consequences

The packaged Xray binary is no longer inert: it is an auxiliary runtime dependency for the
implemented semantic subset. Developer/release startup resolves and reports both sing-box and Xray
versions, and an Xray-required row can be tested and used as Primary through the indirect sidecar.

The implementation intentionally does **not** claim complete Go Xray parity yet. FinalMask and mKCP
preservation are still model/parser work; Xray-backed AUX and explicit sidecar
journal records are also remaining lifecycle work. These gaps are fail-closed and are not replaced by
runtime-error fallback or raw-config execution.

This preserves the high-performance Ratatui/store/control architecture: sing-box remains the normal
runtime and sole routing/TUN/accounting owner, while Xray is paid for only when canonical semantics
deterministically require it.
