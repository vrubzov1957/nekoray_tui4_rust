# ADR-0078: The WARP account is ten measured fields, and registration is our own HTTP client

Status: Accepted for the account contract; **superseded in part** by `ADR-0203` and `ADR-0207`
where the engine contract is concerned.
Date: 2026-10-05

> **Superseded in part (iteration 76, `ADR-0207`).** Decisions 1 and 5 below describe the account
> file as the document `usque` reads, and decision 5 names the binary this product pinned and shipped.
> Since `ADR-0203` MASQUE is rendered by the Xray sidecar, and `ADR-0207` removed `usque`, its
> resolver, its binary and the two settings that selected it. What remains true, and is why this ADR
> is still cited, is the **wire shape**: the ten measured fields, their encodings, and the
> registration protocol. The file is now legacy input to the one-shot fold, not a live engine's
> configuration.

Relates to: the zapret2 + WARP foundation handbook
(`docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md`) §5 (W-1), §6.2, §6.3, §8.3,
§11.4, §15.2, §16, §17.1–§17.2, §18.1–§18.2, §20.1, and decisions W1, W4, W5, X3, X5, rules §22.11,
§22.12, §22.19, §22.21, §22.23, §22.26. It concerns `upstream/usque.toml`,
`tools/xtask/src/main.rs`, `crates/neko-domain/src/{ports,error,operation,warp}.rs`,
`crates/neko-platform/src/{paths,config}.rs` and `crates/neko-runtime/src/warp/`.

This record covers what W-1 decides. The parts of the WARP subsystem that belong to later steps — the
sidecar's state machine and the `w`/Primary algorithm — are recorded in ADR-0079 (W-3), as the handbook's
§5 allocates them. Nothing here anticipates them.

## Context

The handbook specifies a `WarpAccount` and a registration client. W-0 (`docs/architecture/warp-w0-findings.md`)
read the pinned `usque` **v4.2.1** source and reported three corrections: `config.json` has no `license`
field, it has four `endpoint_*` fields the handbook's struct lacks, and `usque` knows only **one** API host
where the handbook §11.4 step 4 specifies a two-host failover chain.

W-1 has to turn that into code, and three things about the shape were decisions rather than translations.

* **The account is a wire format, and the wire format is upstream's file.** `usque` reads the very file we
  would have to write. A field invented here, a field missing there, or a key in the wrong encoding is a
  `usque` that starts, prints `Config file not found`, or parses a key into nothing — the "enabled but
  nothing happens" family this whole track exists to remove.
* **Registration is a re-implementation, and a re-implementation is code we own.** Handbook rule §22.21
  already requires it: `usque register` fails exactly when it is needed, because it only knows the host
  that may be blocked. That makes the two-host chain a *decision* rather than an observation.
* **Two of the handbook's four claims about the protocol turned out to be wrong when checked against the
  pinned source**, and one of them (`x25519-dalek`) would have cost a dependency.

Everything below is measured from `usque` tag `v4.2.1`, commit `6aa03fc97d12848dce34eedbd187fb1077b5d1ea`,
not from the research document and not from memory (rule §22.26, handbook §11.4 step 2).

## Decision

**1. `WarpAccount` is exactly the ten fields `config.json` has, and `license` is not one of them.**
`private_key`, `endpoint_v4`, `endpoint_v6`, `endpoint_h2_v4`, `endpoint_h2_v6`, `endpoint_pub_key`, `id`,
`access_token`, `ipv4`, `ipv6` — the field list of `config.Config` at `config/config.go`, in that order.
The handbook's `license: SecretString` is dropped: a WARP+ key arrives as `register --jwt`, is used for
that one request, and is never written to `config.json` by upstream, so a persisted field would either be
permanently empty or invent a storage location for a secret upstream does not keep. Handbook §3.3 already
keeps WARP+ out of the UI; this removes it from disk too.

`private_key` and `access_token` are `SecretString` (handbook §22.11). The other eight are ordinary
strings. `Debug` and `Display` for the account print `<redacted>` for both secrets and **nothing else
about them** — the account's own `Debug` deliberately does not list field names for the secrets, so a
future field cannot leak by being added to a derived impl.

**2. The private key is SEC1 DER in base64, not PKCS#8 — and we write that structure ourselves rather
than taking it from `p256`.** `cmd/register.go` stores
`base64.StdEncoding.EncodeToString(privKey)` where `privKey` is `x509.MarshalECPrivateKey` — SEC1. The
public key sent in step 2 is `x509.MarshalPKIXPublicKey` — PKIX DER, which `p256` gets right on its own.

`p256::SecretKey::to_sec1_der` is **not** usable here, and that was measured rather than guessed: its
output omits the `[0] parameters` element that names the curve, and Go 1.27's
`x509.ParseECPrivateKey` — the exact call `usque` makes on `account.json` — rejects the result with
`x509: unknown elliptic curve`. A registration would succeed, the account file would be written, the
product would report the account as registered, and the tunnel would never come up. So
`neko-runtime::warp::register` composes the five-element RFC 5915 structure itself, with every length
derived from its parts, and a test pins it **byte for byte** against a vector produced by running
`x509.MarshalECPrivateKey`. That test is the reason this decision has an operational consequence worth
describing: if a future `p256` starts emitting the curve element, the test still passes and the
hand-written encoder can be deleted.

**3. `x25519-dalek` is not added; the first `POST` sends 32 random bytes.** Handbook X5 names two
dependencies and one of them exists for "a valid X25519 key in the first `POST /reg`". The pinned source
says otherwise — `internal.GenerateRandomWgPubkey` is `rand.Read(make([]byte, 32))` in base64, and
`grep -rn 'curve25519\|x25519' --include=*.go` over the whole tree matches **one** line: the string
constant `KeyTypeWg = "curve25519"`. There is no Curve25519 arithmetic, and no curve25519 crate in
`go.mod`. Generating a real X25519 public key would therefore send Cloudflare something *different* from
what every working client sends, in exchange for a dependency and a second `rand_core` in the graph —
which rule §22.23 and X5's own justification forbid. Random bytes come from the `rand` already in the
workspace, as X5 prescribes for the bytes themselves.

This is a **correction of the handbook**, recorded here rather than silently applied: X5's dependency list
is now one dependency, and the reason is measured, not preferred.

**4. The host chain is `api.devices.cloudflare.com`, then `api.cloudflareclient.com`, 5 s each — a
decision, not a measurement.** W-0 measured both hosts answering identically from one network, and
`usque` knows only the second. Keeping the host upstream does not use costs five seconds *only when the
first one is silent*, and it is the only thing that gives registration a chance from a network where
`cloudflareclient` is blocked — the single scenario the emergency channel exists for. The order is
therefore the handbook's, adopted with the evidence stated: it is untested in a blocked network, and
`warp-w0-findings.md` §5 records that as the number nobody has.

The handbook's "по 5 с на хост" is read as **five seconds per HTTP request**, not as one budget for a
host's two steps. The distinction matters in the failure it prevents: a host that answered step 1 at
4.9 s would be abandoned mid-registration under the budget reading, and the result is a device that
exists at Cloudflare and cannot connect here — the worst of both outcomes, created by our own timeout.
A transport error, a non-2xx or a timeout moves to the next host; nothing else does.

**5. The peer endpoint is split on `:`, not truncated by a constant.** `cmd/register.go` takes
`peers[0].endpoint.v4[:len-2]`, which removes the literal `":0"` and nothing else, and the v6 form by
dropping a leading `[` and a trailing `]:0`. On the input upstream receives this is identical to taking
the host part; on any other input it is a silent truncation of an IP address. We take the host part and
**refuse** an endpoint that does not parse as an IP, which is the property the truncation was reaching for.

**6. `redact()` is one function, applied to every path a secret could leave by.** `PublicError::detail`,
the registration failure bodies, and the sidecar's log lines all pass through it (handbook §15.2). It
removes the values of `private_key`, `access_token` and `license`, any `Authorization: Bearer …` header,
and any base64-looking JSON value of 40 characters or more. Four test fixtures cover those four places
separately, because "we remembered to redact the one we thought of" is exactly the failure a shared
function with four tests removes.

**7. The account file is written by us, at 0600, atomically, and `endpoint_h2_v4` is a named constant
carrying its provenance.** Upstream writes `config.json` with `os.Create` — 0644 — which is the right file
for a laptop user and the wrong one for a file holding a device token (handbook W4). The two HTTP/2
endpoint constants are usque's (`config.DefaultEndpointH2V4 = "162.159.198.2"`,
`DefaultEndpointH2V6 = ""`), not API output; they live in Rust as named constants with that provenance in
the doc comment rather than being invented at render time, because `usque` will read the value back and a
value we guessed would be a tunnel that connects to nothing.

**8. `Absent` is a fact about the file, and `warp_port` is a fact about the block.**
`WarpPhase::Absent` is derived from whether `account.json` exists and parses, never from a database
column (handbook §8.3) — a restored backup on another machine reports `Absent`, which is correct. The
WARP port is `base + AUX_SLOTS + 1`, one above the AUX run, and it is outside the pool by construction
(rule §22.19): `MAX_BASE_PORT` therefore drops to `u16::MAX - AUX_SLOTS - 1`, and the existing
`parse_base_port` refusal now protects the WARP port as well as the AUX block.

## Consequences

* `upstream/usque.toml` pins `usque` **twice** — archive digest and member digest — for each of the five
  release platforms, exactly as `zapret.toml` and `xray.toml` do. `cargo deny` stays green; the graph
  gains one RustCrypto crate (`p256`) and no new `rand_core`.
* The registration client is testable with no network and no Cloudflare account: a local `axum` server
  answers the two requests, and the suite covers success, host failover on timeout, a non-2xx answer, a
  malformed body, redaction, and `--via`.
* `--via` is the only coupling between the two subsystems in the MVP (handbook W8). It goes through the
  `reqwest` client the workspace already builds with the `socks` feature and the platform TLS stack
  (`ADR-0050`).
* The pinned `usque` version banner is `usque version`, **not** `usque --version` (measured: the latter
  exits 1 with `unknown flag`). The resolver for W-2 must use the subcommand; `xtask`'s existing
  `version_flag` fallback already yields the right word, and the fact is recorded so it is not
  re-discovered later.
* One handbook claim is corrected on the record (§3 above). Two more corrections are recorded in
  `warp-w0-findings.md` (the JSON field is `serial_number`, and `endpoint_h2_v4` is a client constant),
  and the golden fixture W-2 needs still does not exist because no registration has been performed.

## Alternatives rejected

* **Add `x25519-dalek` and send a real Curve25519 public key.** Rejected in decision 3: it changes the
  bytes on the wire away from the pinned client's, for no measured gain, and adds a dependency.
* **Keep only `api.cloudflareclient.com`, matching `usque` exactly.** Rejected in decision 4: this is the
  product's only reason for re-implementing registration, and dropping the failover would drop it.
* **Reorder the chain to put `api.cloudflareclient.com` first, since it is the one upstream uses.**
  Rejected for the same reason; the cost of the order is a five-second stall on a network that is already
  having trouble, and the benefit is the one blocked-network case.
* **Persist `license` so a WARP+ key survives a re-registration.** Rejected: it is a storage location
  upstream does not have, for a non-goal (handbook §3.3) that the UI is not allowed to show anyway.
* **Write `account.json` with upstream's own permissions.** Rejected in decision 7: the file holds a device
  access token, and handbook W4 makes its mode a stated property of the product.
* **Ship WARP's `ErrorCode`s before there is a caller that returns them.** Not a question, only an
  ordering one: the four codes of X3 are added here because `register` returns three of them and
  `ports::warp_port` is what the rest of the subsystem will be written against.