# ADR-0214 — The table marks a node with no encryption, and the mark is one stored bit

**Status:** Accepted (iteration 79).
**Date:** 2026-11-21
**Related:** `ADR-0209` (the engine badge), `ADR-0212`/`ADR-0213` (XHTTP moves to lx; the stored
backend is the engine), `ADR-0198` (the compact summary row and the 100k list contract), `ADR-0231`
(the VLESS encryption layer is a second protection, iteration 88), `DB-perf` §"summary columns".

---

## Context

A row in the table already says **which engine** will render it (`*x`, `*lx`, nothing for stock
sing-box). That answers "will this start", not "is my traffic protected". Protocols in the catalogue
range from WireGuard and REALITY, which encrypt by construction, to a plain VLESS or a bare SOCKS
proxy, where the payload leaves the machine in the clear. Two rows can therefore look equally healthy
— same latency, same green status — while one of them is safe to use on a hostile network and the
other is not.

The maintainer asked for exactly this distinction in the table: *a glance that shows where encryption
exists and where it does not, so the user knows to be careful*. The question the mark answers is
narrow and must stay narrow:

> Does this node's own configuration have **any** encryption layer at all?

It is not "does the node use TLS", and not "is the node authenticated".

## Decision

**1. One predicate in the domain.** `ServerSpec::is_encrypted()` is the only place that answers the
question. It says `false` — the row is marked — for:

| shape | why it is unencrypted |
|---|---|
| VLESS with `TlsMode::Disabled` and no VLESS encryption layer | VLESS has no cipher of its own; TLS/REALITY and the `mlkem768x25519plus…` layer are the only layers, and `ADR-0231` added the second one to the model |
| SOCKS, always | the model has no TLS, and SOCKS5 username/password is cleartext authentication, not encryption |
| VMess with `security = none`/`zero` **and** no TLS | the header is authenticated, the payload is not |
| Shadowsocks with method `none` **and no TLS-providing plugin** | the AEAD **is** the encryption; `none` removes it |
| Trojan / Hysteria2 / TUIC / Naive / AnyTLS with TLS disabled | no second cipher exists behind the TLS layer |

One plugin is the exception on the Shadowsocks row: `v2ray-plugin` with its `tls` flag wraps the
Shadowsocks stream in TLS (`plugin_opts` carries a bare `tls`, or `tls=true`/`tls=1`). Such a node is
encrypted on the wire even with method `none`, so it does **not** get the mark; `obfs-local` only XORs
the stream and does not change the answer. `plugin_provides_tls` is the one helper that reads that
distinction, and it sits beside `is_encrypted` rather than inside a renderer.

WireGuard and AmneziaWG (Noise), MASQUE (TLS), Shadowsocks AEAD, VMess default crypto and any node
with TLS/REALITY never carry the mark. The predicate is about the wire; authentication never counts.

**2. The answer is derived once and stored.** Schema version 27 adds `servers.unencrypted` (additive,
`NOT NULL DEFAULT 0`) and backfills it from `spec_json` in Rust (`apply_encryption_flag_migration`),
because the predicate is the domain function and a `json_extract` `CASE` in SQL would be a second
classifier that drifts. Every spec-writing path keeps it in step: `StoredServer::from_draft` derives
it, and the insert/update statements in `neko-store` (including the WARP upserts) carry it.

It is a bit on `ServerSummary`, not a spec read in the render loop. The reason is the same one that
put `runtime_backend` there: the list query must stay a narrow scan — `SUMMARY_COLUMNS` deliberately
excludes `spec_json`, `raw_uri` and `source_meta_json` so a 100k-row catalogue stays inside the
`DB-perf` budget — and the table has no access to a spec at all. A renderer that joined `spec_json`
to draw a badge would turn every list read into a full-row read, and would look perfectly correct in
a small test.

**3. The mark sits after the engine suffix.** A badge is `VLESSx` or `VLESSlx` for the engine and
then `!` for the warning, so `VLESSlx!` and `SOCKS!` are the final shapes: engine first, warning
last. The engine is what will run; the `!` is what the user must know before sending traffic. The
protocol column was widened from 7 to 8 cells at the narrow and medium breakpoints when `!` was
added, and to 9 when the lx suffix became two letters — the widest badge is `TROJANlx!`.

**4. Absence is the safe default.** A snapshot written before the column existed deserializes with
`serde(default)` as `false`, and the migration's `DEFAULT 0` is the same answer on the SQL side. A
row that cannot justify a warning does not get one; a false `!` would train users to ignore the mark.

## Consequences

- A user can see, in the list, that `SOCKS!` or `VLESSlx!` is unprotected and that a REALITY row is
  not, without opening the details pane or reading the URI.
- The mark is independent of the engine: the same VLESS-without-TLS row shows `VLESSlx!` on lx and
  would show `VLESSx!` if a future Xray accepted it. The engine part still comes from the **stored**
  backend, so a row migration 26 moved reads `lx` and a row Xray can still render reads `x`.
- The list query grows by one integer column; the 100k definition is unchanged.
- When a new protocol arrives, `is_encrypted()` is the one match arm to extend — the store, the
  migration and the badge need no change, because they read the derived bit.
- **Widened by `ADR-0231` (iteration 88).** VLESS gained an encryption layer of its own
  (`encryption=mlkem768x25519plus…`). A VLESS node with that layer is encrypted on the wire even with
  `security=none`, so `is_encrypted()` now answers `true` for it and the `!` disappears. The
  derived-bit design absorbed the change without a schema version: only the predicate moved.

## Alternatives considered

- **Read the spec in the table.** Cheapest to write and the reason the mark would rot: it either
  needs `spec_json` in `SUMMARY_COLUMNS` (breaking the 100k contract) or per-row fetches (N+1).
- **Mark only TLS-less VLESS.** That is the migration predicate (`xray_can_render`), not the
  encryption question: it would leave a bare SOCKS proxy looking safe, which is the exact case the
  maintainer asked about.
- **Treat SOCKS authentication as protection.** It is a cleartext username and password in the
  handshake; it authenticates the client and encrypts nothing.
- **A colour or icon instead of `!`.** The badge is a plain string in the protocol column with a
  single style; a fourth style would compete with the cursor, selection and chain markers for a
  meaning that fits in one character.
