# ADR-0103 — the opt-in AWG engine is deferred (proposed)

**Status:** Proposed — deferred, not implemented in iteration 35
**Date:** 2026-10-08
**Introduced by:** the supplement (`nekotui-warp-integration-supplement-v2.md` §D2/T2, §21.3) asked for a
formal answer to the upstream/fork questions before adopting `sing-box-extended`. Iteration 35 answered them
and chose **not** to adopt it yet.
**Rules invoked:** handbook §21.3 (a fork must answer what upstream cannot, who maintains it, and what
happens when upstream catches up), `ADR-0099` (the engine is a property of a profile), §22.22 (the emergency
path ships no fetch).

---

## Context

`AmneziaWG 3.1` against **WARP** is close to a no-op: Cloudflare is a vanilla WireGuard server, so `S`/`H`
must be the defaults and only the junk/decoy axes (`Jc/Jmin/Jmax`, `I1–I5`) are free. The Xray `finalmask`
path (`ADR-0102`) already covers exactly those axes, with the measured 6/6–8/8 result. What
`sing-box-extended` adds beyond that — full AWG 2.x/3.x with header protection and padding — is only
meaningful against AmneziaWG *servers* the user runs, which is a different product (`P2`, deferred).

The three §21.3 answers, as recorded:

1. **What upstream cannot do.** AWG and decoy chains for WireGuard. Upstream sing-box requests were closed
   "not planned" four times (#2276, #2557, #3159, #4045).
2. **Who maintains it for 12 months.** We would maintain a renderer (~1 file) and golden tests on an exact
   tag + digest; the binary is replaceable (`sing-box-lx`, `amnezia-box`). The fork is **not** on the
   emergency path.
3. **What when upstream catches up.** Not expected; if it does, the renderer switches to the official
   endpoint and the fork is dropped.

## Decision (proposed)

* The engine value `singbox_ext` stays in the domain vocabulary (`WarpEngineKind`) so the wire format does
  not have to change when it lands, but it is **not** in the `warp_profiles.engine` `CHECK` and is refused
  with a message rather than treated as one of the two shipped engines.
* Adoption, when it happens, is an **opt-in fetch** (`nekotui warp engine install awg`, `ADR-0031`-style),
  never bundled, never on the startup or emergency path.
* Version gating for a fork is an **exact allowlist**, not `major.minor ≥`, because a fork's schema can
  change under a version the current gate would accept.

## Consequences

* Nothing changes for the user in iteration 35: WireGuard-via-Xray is the delivered path.
* A future iteration that adopts the fork inherits this ADR's constraints rather than re-litigating them.
