# Reality through a chain — what fails, and what settles it

**Status: NOT CLOSED. Two hypotheses are eliminated by reading the pinned sources; three survive, one
of which is a difference our own compiler introduces. The runbook that settles the rest needs a live
stand.**

Reported by the maintainer during iteration 49/50: with a `WGx` (Xray WireGuard) node as the Primary
and a VLESS node as an AUX, **some** Reality AUX nodes fail with `reality verification failed` while
others on the same primary work.

Constitution: `docs/architecture/nekotui-implementation-chain-handbook-v1.md` §15.2 (`R2`, the deferred
scope), `docs/architecture/chain-spike-results-v1.md` (`S3`). Sources read: the pinned sing-box
(`/Users/user/Dev/sing-box`) and Xray (`/Users/user/Dev/Xray-core`).

---

## 1. Where the message comes from — this is established, not inferred

`reality verification failed` is **sing-box's own string**, not Xray's and not ours:

```
sing-box/common/tls/reality_client.go:238   return nil, E.New("reality verification failed")
```

Xray's equivalents are all different (`REALITY: processed invalid connection`,
`REALITY: received real certificate …`, `REALITY: failed to get fingerprint`). So:

* the failing party is the **AUX** — our sing-box process carrying the chained VLESS outbound;
* the failure is **client-side** — the AUX rejected the certificate the server presented.

That already rules out the reading "the Xray primary refused us". The primary is a byte pipe here.

## 2. What the client actually checks — and therefore what can break it

`reality_client.go` builds the ClientHello, sets the Reality session id, derives `authKey` by X25519
ECDH against the node's `publicKey`, and then, in `VerifyPeerCertificate`, accepts the server **only**
if the certificate's signature is `HMAC-SHA512(authKey, certPublicKey)`:

```
Xray-core/transport/internet/reality/reality.go:101   func (c *UConn) VerifyPeerCertificate(…) error
Xray-core/transport/internet/reality/reality.go:108       h := hmac.New(sha512.New, c.AuthKey)
Xray-core/transport/internet/reality/reality.go:110       if bytes.Equal(h.Sum(nil), certs[0].Signature)
```

If it does not match, sing-box calls `realityClientFallback` — which means **the server treated our
handshake as a foreign one and proxied it to the site it borrows**, so the client sees the *real*
certificate of that site and verification fails. This is the server saying "you are not one of mine".

The server decides that from exactly three things (`reality.go:65` → `xtls/reality.Server`):

1. the client's `publicKey` matching the server's private key,
2. the `shortId` and the SNI matching the server's `serverNames` / `shortIds`,
3. the ClientHello arriving **byte-identical** to what the client built — its raw bytes are the AEAD's
   additional data (`reality_client.go:214`: `aesGcmCipher.Seal(…, hello.Raw)`).

### Eliminated: "the chain corrupts the handshake"

(3) is the only one a chain could break, and a chain cannot break it. The hop is a SOCKS5 dial to the
primary's `chain-in` (`crates/neko-runtime/src/chain.rs::chain_hop_socks`), and `chain-in` routes to
the primary's own `proxy` outbound. Both are TCP byte pipes; nothing in our compiler rewrites,
re-frames or re-encrypts the stream, and the only key the compiler removes is `domain_resolver`
(`strip_domain_resolver`, `CD-08`), which is a *configuration* key and never appears on the wire.

### Eliminated: the `minClientVer` refusal

Xray has a `REALITY: The default minimal client version is …` warning and a `MinClientVer` field, which
would be a genuine sing-box-versus-Xray interop hazard (sing-box writes `1.8.1` into the version bytes,
`reality_client.go:193`; Xray's own is `26.x`). In the pinned revision the comparison does not exist:
`MinClientVer` appears only in `config.pb.go`, `config.go` and `transport_security.go` — it is parsed
and stored, and **never read**. The check is not enforced here.

## 3. The three surviving hypotheses

Each is stated with the check that settles it. None of them is closed by this document.

### H1 — configuration mismatch on the node itself (most likely)

A wrong `shortId`, a stale `publicKey`, or an SNI outside the server's `serverNames` produces exactly
this message, and it produces it **whether or not a chain is used**. The "some work, some do not" shape
is what a mixed subscription looks like.

*Check:* measure the failing node **directly** (chain off) with the same credentials. If it fails there
too, the chain is innocent and the finding is a subscription problem. This is a two-minute test and it
is the first thing to run.

### H2 — the chain changes how the node's **hostname** is resolved (ours)

This is the one difference our own compiler introduces, and it is worth stating precisely.

`compile_aux` gives an AUX outbound `"domain_resolver": "local"`, and then, when a chain is applied,
**removes it** (`compiler.rs:316` then `:326`). The removal is `CD-08`: "the proxy's own server name
must not be resolved on the local resolver before the dial, or the lookup leaves the machine outside
the chain".

What sing-box does with no `domain_resolver` and no `route.default_domain_resolver` is the open
question — the AUX config declares neither (`compiler.rs:344`), and sing-box's own documentation says
the key is *optional* when only one DNS server is configured
(`sing-box/docs/configuration/shared/dial.md:182`). So a domain-named node is resolved by whatever
sing-box falls back to, and **that fallback is not the same path the direct (unchained) case takes**.

If the node's hostname is behind a CDN or a rotating address pool, the two paths can select **different
addresses**, and a different address can be a different Reality deployment with a different private
key — which is `reality verification failed`, caused by the chain, on exactly the nodes whose hostname
resolves to more than one thing.

*Check:* take a failing node whose endpoint is a **hostname** (not a literal IP), and:
1. `dig +short <host>` twice, before and during a chained measurement, and compare with what the
   unchained measurement dials;
2. compile the same AUX config with and without `strip_domain_resolver` and diff the dialled address
   from the primary's `chain-in` log.
If the addresses differ, H2 is confirmed and the fix is in `CD-08`'s reading: the key must be
**repointed at a resolver that goes through the chain**, not merely removed. A node whose endpoint is a
literal IP cannot exhibit H2 at all, which is itself a discriminator worth using.

### H3 — the primary's WireGuard path and the `finalmask` decoy

The `WGx` primary's traffic leaves through the Xray sidecar's WireGuard tunnel, whose UDP carries the
`finalmask` decoy (`ADR-0102`). `S3`'s **config half** passed and its **live half was never run**, so
"a Reality handshake carried over WireGuard-through-Xray arrives intact" is an untested claim.

This hypothesis does not explain "some nodes work" on its own — the tunnel is the same for all of them
— but it would explain a *rate* of failure if combined with MTU: a ClientHello is a large first flight,
and a path whose MTU handling is marginal can behave differently per node (different certificate
chains, different ALPN sets, different SNI lengths produce different first-flight sizes).

*Check:* the `S3` live spike, plus a failing node measured through a **sing-box** primary. If it passes
over sing-box and fails over `WGx`, the primary's transport is implicated; if it fails over both, it is
H1 or H2.

## 4. What this iteration did about it

Nothing in the chain path was changed on the strength of a hypothesis. What changed is that the mode is
now **observable**:

* **§9's diagnostics** (`chain.applied`, `chain.refused`, `chain.intent_changed`, `chain.port_retry`,
  `chain.sidecar_restarted`, `chain.measure_cancelled`) now exist. `chain.refused` carries the error
  code, the protocol, the role and the block, so a refused measurement is visible in the log rather
  than only as a red row.
* The **`m` window's chain map now prints `host:port`** rather than node names, so the addresses a
  chain actually uses can be read off the screen — which is the first thing H2's check needs.

## 5. Protocol encapsulation — the survey the maintainer asked for

"Finish the encapsulation of hysteria2 and other protocols where possible", with the sing-box and Xray
sources available. The state, per the table that decides it
(`crates/neko-domain/src/chain.rs::chain_support`):

| Protocol | As Primary | As AUX | State |
|---|---|---|---|
| VLESS / VMess / Trojan / Shadowsocks / SOCKS | yes | yes | **done** — the hop is a `detour` on the proxy outbound |
| Hysteria2 | yes | yes, **warned** | **done** — `QuicInChain`, escalated to `QuicOverQuic` over a QUIC primary. The warning is the deliverable (`M-10`); nothing is missing in the compiler |
| TUIC | yes | yes, **warned** | **done**, same as Hysteria2 |
| WGx | yes | yes | **done** — the hop lives inside the Xray sidecar (`CD-04`), because the sidecar's UDP bypasses a `detour` |
| Mu (WARP MASQUE) | — | **refused** | **deferred** by the handbook (`§15.2`): `usque` has no upstream-proxy option, so a MASQUE node cannot be told to dial through the chain. `ChainBlock::Mu` is the honest answer, and it is what the product gives |
| any node requiring Xray as AUX | — | **refused** | **deferred** (`§15.2`, PR C). `ChainBlock::XrayRequired`. The refusal is also what makes the measurement path correct (`ADR-0137`): the test sidecar carries no hop, so a chained measurement of such a node is refused rather than run direct |

**So "hysteria2 encapsulation" is not outstanding work in the compiler.** Hysteria2 chains today; what
it gets is a warning, by design. What *is* outstanding is exactly the two deferrals the handbook names:
the Xray-required AUX path (PR C) and Mu (blocked on an upstream feature in `usque`). Neither is a bug
and neither should be attempted without the handbook being amended, because both are recorded decisions
with stated return conditions.

## 6. What the next iteration must run

1. **H1** — the failing node measured with the chain off. Cheap, and it eliminates the most likely cause.
2. **H2** — the hostname-versus-IP discriminator, and the `strip_domain_resolver` A/B. This is the only
   hypothesis that is ours, and it is the one that would produce a code change.
3. **H3** — `S3`'s live half, plus a sing-box-primary A/B.

Until (1) is run, nothing here should be reported as a chain defect: the most likely cause is a
subscription whose `shortId` or `publicKey` does not match the server, and that failure mode is
indistinguishable from the reported one without the A/B.
