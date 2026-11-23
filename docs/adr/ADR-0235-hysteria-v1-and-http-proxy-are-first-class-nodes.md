# ADR-0235 — Hysteria v1 and HTTP proxy are first-class node kinds on stock sing-box

**Status:** Accepted (iteration 88).
**Date:** 2026-11-23
**Related:** `ADR-0214` (the `!` mark), `ADR-0230` (stock sing-box first),
`crates/neko-domain/src/server.rs::{HysteriaSpec, HttpProxySpec}`,
`crates/neko-runtime/src/singbox/compiler.rs::outbound`.

---

## Context

Stock `sing-box 1.14.4` implements both `hysteria` (v1) and `http` (forward proxy) outbounds, and the
corpus contains links for both. The importer refused the first as an unknown scheme and accepted
`http(s)://` only when the authority happened to look like a proxy — which a link without an explicit
port never does. Hysteria2 had a node kind; its predecessor did not.

The two protocols are not variants of things the model already has:

- Hysteria v1 is a different wire protocol from Hysteria2 (QUIC profile, `auth_str`, `obfs` as a
  password). Its share link has no userinfo: the credential is `auth`, the TLS name is `peer`.
- An HTTP proxy is not a SOCKS proxy: it has an optional Basic credential pair and its own TLS
  question. `https://` is TLS, `http://` is cleartext.

## Decision

**1. Two new `ServerSpec` variants and two `ProtocolKind`s.** `Hysteria(HysteriaSpec)` and
`Http(HttpProxySpec)`, with debug impls that redact secrets like every other spec.

**2. Both parse as ordinary links.** `hysteria://` maps `auth`, `peer`/`sni`, `obfs`/`obfsParam`,
`upmbps`/`downmbps`, `mport` and `hopinterval`; TLS defaults to on. `http://`/`https://` require an
explicit port (a web URL in a paste is not a node), take Basic credentials from the userinfo, and
let the scheme decide TLS: `https` is TLS, `http` is cleartext even if a query says otherwise.

**3. Stock sing-box renders both.** `type: "hysteria"` with `auth_str`, `obfs` (the password),
bandwidth, ports and hop interval; `type: "http"` with `username`/`password` and an optional TLS
block. Both stay on stock sing-box (`ADR-0230`); Xray refuses them by name.

**4. Cleartext HTTP wears the `!`.** `is_encrypted()` is false for an `http://` proxy; an `https://`
proxy is encrypted (`ADR-0214`). This is the first protocol whose `!` is decided by the scheme
rather than by a TLS mode.

## Consequences

- A whole protocol the pinned engine already runs stops being refused, and a plain HTTP proxy is no
  longer mistaken for a SOCKS proxy or dropped as a web URL.
- The two protocols appear in the store mapping, the table badge, the details pane and the export
  arm; the mark and the engine are consistent across all four.
- Hysteria v1's `obfs` type (`xplus`) is preserved for export; sing-box's `obfs` field carries the
  password (`obfsParam`), which is what the engine expects. The distinction is documented in the
  model so a later renderer does not swap them.
- An `http://` link with `security=tls` keeps the scheme's answer and warns; a proxy URI with no port
  is still refused with a reason that says it is a web URL, not a node.

## Alternatives considered

- **Model Hysteria v1 as Hysteria2 with a version byte.** The fields and the link grammar differ; a
  version flag would make every match arm ask which protocol it is holding.
- **Model an HTTP proxy as `Socks` with a flag.** SOCKS has no Basic-auth HTTP handshake and no TLS
  block; the rendered outbound would be wrong.
- **Accept `https://example.com/path` as a proxy with port 443.** It would make every pasted web
  link a node. The explicit-port rule is the distinction the corpus actually supports.
- **Send Hysteria v1 to Xray.** Xray's `hysteria` outbound is Hysteria2-shaped (`version: 2`); v1
  needs stock sing-box.
