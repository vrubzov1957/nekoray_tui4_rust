# ADR-0253 — A renderer writes the engine's own spelling, and an option the engine removed is dropped rather than refused

**Status:** Accepted (iteration 99). Amends `ADR-0244` (the "client preference with no wire meaning is
dropped" rule now covers Xray's removed `allowInsecure` as well as NaiveProxy's TLS fields).
**Date:** 2026-11-25
**Related:** `ADR-0212` (XHTTP on lx), `ADR-0233` (Xray's private-address set), `ADR-0244` (drop what
no engine can run),
`crates/neko-runtime/src/xray/mod.rs::stream_settings`,
`crates/neko-runtime/src/singbox/compiler.rs::{xhttp_xmux, xmux_range}`,
`crates/neko-runtime/src/tester.rs::proxy_client`,
`crates/neko-import/src/protocols/uri.rs::parse_uri_with_warnings`.

---

## Context

The live subscription group `All_Configs_Sub.txt` reported two kinds of wrong row after a chain-mode
sweep: **10 `vless`/`xray` rows finished as red `error`** and **5 `vless`/`sing_box_lx` rows were
skipped with no output at all** (`unknown`). Both were already the product's own verdicts, not the
nodes'.

- **The lx renderer wrote a key lx does not have.** `xmux` was copied from Xray's spelling, including
  `cMaxLifetimeMs`, which became `c_max_lifetime_ms`. `sing-box-lx` decodes `V2RayXHTTPXmuxOptions`
  with unknown-field rejection (`option/v2ray_xhttp.go:174-195`), so `sing-box-lx check` answered
  `decode config: outbounds[0].transport.xmux.c_max_lifetime_ms: json: unknown field
  "c_max_lifetime_ms"`. The application starts a node's sidecar *before* the tester, the start failed
  with `ExternalProcessFailed`, and `verdict_after_a_sidecar_failure` correctly answered "no probe, no
  verdict" — which is exactly the silent skip the maintainer saw. The same mapping also coerced
  `"16-32"`-style ranges to integers, silently replacing a tuned pool with "unlimited".
- **The Xray renderer refused a removed option.** Every one of the 10 rows carried `allowInsecure=1`,
  and the renderer answered `TLS certificate verification cannot be disabled on the pinned Xray`.
  Xray 26 did remove the key (`infra/conf/transport_security.go:362`), but `allowInsecure=1` is pasted
  into most of the subscription corpus without the certificate ever needing it, and Xray is the only
  backend that speaks `tcp` + `headerType=http` — lx refuses `transport.type=tcp` outright
  (`unknown transport type: tcp`), and stock sing-box has no TCP-header transport either. A refusal
  therefore left the row permanently red for a **preference**, with no engine left to route it to.
- **A proxy-generated 502 was counted as a working node.** The tester's client spoke HTTP to the
  `mixed` inbound of its own test config. When the measured node fails, `sing-box`'s HTTP forward
  fabricates `502 Bad Gateway` locally (`transport/http/forward.go:110`), and the relaxed discovery
  tier accepts any HTTP response as proof of application traffic. Measured on the 10 Xray rows: all
  reported blue `reachable` at a suspiciously identical ~2 011 ms, while `curl` through the same
  sidecar got `Connection reset by peer`.

## Decision

**1. A renderer's field name is the pinned engine's field name, and the engine's own `check` is the
test.** Where the two engines name the same concept differently, the renderer translates. XHTTP's
`xmux` is emitted in lx's spelling (`max_concurrency`, `c_max_reuse_times`, `h_max_request_times`,
`h_max_reusable_secs`, `h_keep_alive_period`), ranges keep the `"min-max"` / `[min,max]` / integer
spellings `XmuxRange` documents (`option/v2ray_xhttp_xmux_range.go`), and Xray's `cMaxLifetimeMs` is
**dropped** because lx has no counterpart and is not a substitute for `h_max_reusable_secs` (a
different quantity). A key the engine does not know is never "close enough".

**2. An option the pinned engine removed is dropped like any other client preference, not turned into
a node refusal** (`ADR-0244`'s rule, applied to Xray). `allowInsecure=1` renders **without** the
removed key, so verification stays on: the result is strictly stricter than the link asked for, the
config starts, and a certificate that genuinely cannot verify surfaces as `unavailable` — the honest
verdict — instead of `error`.

**3. The measurement client speaks SOCKS5 to its own test inbound.** A failure inside our proxy must
be a failed dial, not an HTTP response we could mistake for the node's. `socks5h` also resolves at
the proxy, which is what the test config does with the node's own DNS settings.

## Alternatives

- **Keep refusing `allowInsecure`.** Rejected: it is the status quo that produced the report. The
  refusal is true about the engine and false about the node, and it is unrecoverable for a transport
  only Xray can speak.
- **Move `tcp`+`headerType=http` to `sing-box-lx`.** Rejected by measurement:
  `sing-box-lx check` answers `unknown transport type: tcp`; neither sing-box build implements
  V2Ray's TCP HTTP-header camouflage.
- **Translate `allowInsecure` into `pinnedPeerCertSha256`.** Rejected: a pin needs the leaf
  certificate's hash, which the link does not carry, and it breaks when the certificate rotates. It
  is also a different promise ("trust exactly this certificate") than "do not verify".
- **Filter a local 502 in the probe by status code.** Rejected: a destination may legitimately
  answer 502, and the two are indistinguishable at the HTTP layer. Moving the measurement to the
  SOCKS half removes the ambiguity instead of guessing.

## Consequences

- Easier: a subscription's `tcp`+`headerType=http` rows and its XHTTP rows are measured instead of
  refused or skipped; a renderer bug is caught by `sing-box-lx check` / `xray run -test` before it
  becomes a row verdict.
- Harder or more costly: a node that relies on skipping certificate verification can no longer be
  measured at all on Xray — it will read `unavailable`. That is a limitation of the pinned engine,
  and the UI says so through the verdict rather than a build error.
- What must be maintained: every XHTTP `xmux` field must be re-checked against
  `option/v2ray_xhttp.go` when `sing-box-lx` is repinned; the relaxed discovery tier must stay on the
  SOCKS side of the test inbound, because the HTTP side manufactures responses.
