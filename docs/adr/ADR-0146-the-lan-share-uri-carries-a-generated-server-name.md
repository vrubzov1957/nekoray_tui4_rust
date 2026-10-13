# ADR-0146 — the LAN-share URI carries a generated server name

**Status:** Accepted (iteration 53, follow-up; the scheme refined by a second follow-up — see
§Follow-up).
**Date:** 2026-10-13
**Related:** `ADR-0145` (the Share modal), `ADR-0053` (the LAN address and the route-hint fallback),
`ADR-0129` (no LAN-open listener for `chain-in`).
**Specification:** `docs/architecture/nekotui-lan-share-implementation-handbook-v1.md` (`HB`) — this
record **amends** `D-09` and the `§9.6` size note, which is the procedure `HB` App. D `S3` prescribes
for a wire format the clients reject.

---

## Context

`ADR-0145` shipped the Share modal with a canonical URI of `socks5://<ip>:<port>` (`HB` `D-09`). The
string is built in exactly one place (`neko_domain::lan::share_uri`, `R-07`) and drawn as a QR code at a
pinned version (`D-10`).

That form was refused by a real client: scanning the code produced an error rather than an imported
proxy. The fix the client's authors gave was to append `#<name>` — the fragment is how the v2ray-family
clients *name* a profile, and at least one of them treats a nameless proxy as an incomplete import
rather than as a proxy with an empty label. The report came back as "нужно чуть по-иному дописать"
plus the exact shape wanted:

```
socks5://<ip>:<port>#neko-<last octet of the ip>-<port>
```

`192.168.3.2` on port `2081` becomes `socks5://192.168.3.2:2081#neko-2-2081`.

Two things about that shape are worth separating from the rest of the request. The **scheme stays
`socks5://`** *(superseded — see §Follow-up)* — the product serves SOCKS5, and `socks://` is the
spelling this project's own exporter and importer disagree about (`neko-import`), so it is not
available as a fix. And the name is **generated from numbers the runtime already owns**, not stored
anywhere.

---

## Decision

**1. `share_uri` appends `#<name>`, and `share_name` is the only thing that builds the name.**

```rust
pub fn share_name(ip: Ipv4Addr, port: u16) -> String {
    format!("{SHARE_NAME_PREFIX}-{}-{}", ip.octets()[3], port)
}

// `socks5://` here is superseded — the scheme is now the `SHARE_SCHEME` constant; see §Follow-up.
pub fn share_uri(ip: Ipv4Addr, port: u16) -> String {
    format!("socks5://{ip}:{port}#{}", share_name(ip, port))
}
```

`SHARE_NAME_PREFIX` is `"neko"`. The name is a function of the address and the port and nothing else,
so there is no column, no migration and no row that could drift from the address printed beside it.
Every character it can produce is unreserved in a URI fragment, so it is written as-is and never
percent-encoded.

**2. `R-07` is not relaxed.** The rule is "one place builds the string", and the name is part of the
string. `share_name` is public because it is separately meaningful — a caller may want the label
without the address — but `share_uri` is still the only site that assembles a `socks5://` URI.

**3. The QR version moves from 3 to 4, and the sentence the modal prints moves with it.**

Version 3 holds 42 bytes at level M. The old URI was 30 bytes at the very widest; with the name it
reaches 45. A payload that does not fit is not an error the module can report — `qr_matrix` answers
`None` and the modal draws an address with no code and no explanation, for an address the product
itself had just produced. Version 4 holds 62 bytes, so the reserved geometry becomes 41×21 and the
`§9.6` sentence becomes "needs 41×21". A test parses the two numbers out of that sentence and compares
them with `qr::QR_COLUMNS` / `qr::QR_ROWS`, which is what stops the wording and the geometry from
drifting apart.

**4. The blank line before the hint is pushed only when a hint line fits.**

The version bump exposed an off-by-one: the spacer was pushed unconditionally, so on a terminal where
the address, the code and the key line filled the modal exactly, the spacer took the last row and
`pin_keys` — which can only pad while there is room — had nowhere to put the keys. The result was a
screen with a QR code and no visible way out of it. The hint is the first thing this modal is allowed
to drop; the keys are the one thing it must not.

---

## Consequences

- **The accepted risk does not change.** The listener is still an open SOCKS5 with no credentials
  (`HB` §3.9); the name carries no secret and no capability, and no new check is needed for it.
- **A device set up last week keeps working.** The port is unchanged and the name is derived, so
  re-opening the window on a new address produces the same name for the same channel.
- **The hint is fully dropped at 80×30.** The code is 21 rows instead of 19 and the modal's height is
  fixed at 96 % of the terminal, so the handbook's recommended size now shows the address, the code and
  the keys and none of the eighteen hint lines. That is the order of removal `§9.6` fixes — hint before
  code — and it reverses on any taller terminal. Recorded as a measured deviation.
- **A client that does not want a fragment still works** on the address half: the fragment is the last
  thing in the URI and a client that ignores it sees the same `socks5://host:port` it saw before.

---

## Follow-up — the scheme is centralized, and the URI carries empty userinfo

A second refinement arrived in the same iteration, with the exact string wanted:

```
socks://@<ip>:<port>#neko-<last octet>-<port>
```

`192.168.3.2` on `2081` is `socks://@192.168.3.2:2081#neko-2-2081`. Two things changed, and they
supersede parts of the Decision above:

**1. The scheme is `socks`, not `socks5`, and it is one constant.** The Decision kept `socks5://`
because `socks://` is the spelling `neko-import` disagrees with itself about. The client that actually
consumes this QR — happ — requires `socks://`, so the product now writes it. `R-07` is strengthened
rather than relaxed: the scheme lives in a single `SHARE_SCHEME` constant (`"socks"`), `share_uri`
builds the string from it, and the verifier fails the build if a socks scheme is assembled anywhere
else — flipping the prefix is a one-line change.

**2. The URI carries empty userinfo: `socks://@host`.** A LAN SOCKS share has no login and no password,
so both fields are empty, but the `userinfo@host` grammar wants the `@` so the host is unambiguous.
Clients that parse `user:pass@host` read the bare `@` as "no credentials".

The `@` is length-neutral against the dropped `5` (`socks5://` → `socks://@` is the same byte count),
so the version-4 decision, the 41×21 geometry and every byte-count figure above are unchanged.

---

## Rejected

- **`socks://`** *(superseded — see §Follow-up)* — the scheme the client's report was paraphrased
  with, and the one the product cannot agree on internally (`neko-import` writes it for SOCKS4 and
  reads it back as SOCKS5). At the time the scheme was never the problem; the missing name was. A
  later report from the same client made the scheme a requirement too, and it is now the
  `SHARE_SCHEME` constant.
- **A stored name** — a column, a migration, and a second answer to "what is this channel called" that
  could disagree with the address it is printed beside.
- **Keeping version 3 and letting the encoder choose** — the version is pinned precisely so that the
  size the modal reserves and the size it draws are the same for every address (`D-10`). Letting the
  encoder choose is what makes the too-small sentence a lie for short addresses.
- **Error-correction level L** — it would keep version 3 (53 bytes) and the 37×19 geometry, but `D-10`
  rejected it already: a code a phone camera struggles with in a dark room is not the trade to make to
  save two terminal rows.

---

## Evidence

| ID | Observation |
| --- | --- |
| E-1 | The widest URI a LAN interface can produce is 45 bytes (`share_uri(192.168.255.255, 65535)`), past version 3's 42-byte ceiling at level M. |
| E-2 | With `QR_VERSION = 3`, `the_longest_uri_a_lan_address_can_produce_still_encodes` fails: `qr_matrix` answers `None`. With `4` it passes. |
| E-3 | With the unconditional spacer restored, `the_key_line_survives_when_the_code_fills_the_modal` fails at 80×30 — the code is drawn and `y copy address` is not. |
| E-4 | `socks://@` is the same length as `socks5://`, so the widest URI stays 45 bytes and the pinned version-4 geometry is unaffected. |
| E-5 | `SHARE_SCHEME` is the single scheme definition: reverting `share_uri` to a `socks5://` literal removes `{SHARE_SCHEME}://@` from `lan.rs` and the guard's centralization assertion fails. |
