# ADR-0123 — the sing-box pin moves to the 1.14 stable line

**Status:** Accepted
**Date:** 2026-10-09
**Amends:** `ADR-0005` — it moves the pinned artifact from the 1.13 line to `1.14.3`; the rest of
`ADR-0005` stands (version/capability decisions live in `neko-runtime::singbox`, and every generated
live config is still checked by the selected binary before process replacement).
**Supersedes the pin half of:** `ADR-0061` decision 3 only, which kept `1.13.21` because *that slice*
found no reason to bump. The SIP003 conclusion of `ADR-0061` is unaffected: the two supported plugin
values are the same in 1.14.
**Introduced by:** iteration 42, task 2 (the maintainer asked for the latest stable upstream pins).
**Rules invoked:** §22.9 (a stale pin is checked against the current upstream), §22.26 (the
unverified stays marked).

---

## Context

`upstream/sing-box.toml` pinned `1.13.21`. `ADR-0005` had deliberately fixed the stable line at
`1.13.x` while `1.14` was release-candidate, and `ADR-0061` re-confirmed the pin because the slice it
governed (SIP003 plugin naming) gained nothing from a bump. `just upstream-check` has since reported
`pinned=1.13.21 latest=v1.14.x`, i.e. a stable release exists.

The maintainer's instruction this iteration is explicit: raise the shipped `sing-box` and `xray`
binaries to the current latest **stable** releases and re-check that the config/API surface needs no
rewrite.

Measured against the GitHub release API on 2026-10-09:

* `Xray-core` `releases/latest` = **v26.3.27** — already the pin. Nothing to move.
* `SagerNet/sing-box` `releases/latest` = **v1.14.3** — a real move from 1.13.21.

## The decision

**`upstream/sing-box.toml` pins `1.14.3`, with a fresh literal SHA-256 per target from the release
API.** Every edit site the runbook names is updated in the same change: `THIRD_PARTY_NOTICES`,
`docs/release.md`, `docs/upstream-pinning.md`, the two legacy-macOS literals in
`scripts/verify-static.py`, and the manifest-shape test in `tools/xtask`.

### Why the config surface does not have to be rewritten

`1.14.0`'s release notes say \"Remove Deprecated Features by agreement\". Read against the project's
generated configs, the only removal in `1.14` that could have mattered is **legacy DNS server
formats**, deprecated in 1.12 and removed in 1.14. `crates/neko-runtime/src/singbox/compiler.rs`
already emits the post-1.12 object form:

```json
{"type":"https","tag":"remote","server":"1.1.1.1","server_port":443,
 "path":"/dns-query","detour":"proxy","tls":{"enabled":true,...}}
```

and the outbound dial field it emits — `{"server":…,"strategy":"prefer_ipv4"}` — is the current
`DomainResolveOptions` shape (checked against `option/outbound.go` in the upstream source: the object
serialises exactly when more than `server` is set). The other `1.14` deprecations
(`independent_cache`, the legacy `strategy` DNS rule action, the legacy address-filter fields) are
**deprecations**, removed only in 1.16 — they still load on 1.14.3. Every other removal in the list
(WireGuard outbound, legacy special outbounds, legacy inbound fields, legacy DNS rules) happened in
`1.13`, which the pin already survived.

So the bump is a version-and-digest change, not a compiler change. That is a **claim from reading the
deprecation list and the upstream option structs**, not from running our configs through the new
binary on a live machine; §22.26 applies and the live `just sing-box` / `just verify` run on the
maintainer's host is the confirmation this ADR does not itself provide.

### Xray is already latest, and its digests stay empty

`xray` is at `26.3.27`, which is `releases/latest`; `26.9.x` is a **pre-release** and the supplement
already forbids following it (`ADR-0102`'s allowlist is the single pin `26.3.27`). Nothing was
changed in `upstream/xray.toml`. The empty `sha256` fields remain the explicit stable-release blocker
`docs/release.md` records; closing that is its own decision and is not taken here.

## Consequences

* The bootstrap fetches and verifies `1.14.3`; the engine cache stamp is
  `{manifest.version}\n{target}\n{asset_target}`, so the version change alone forces a re-fetch.
* `scripts/verify-static.py` and `cargo test -p xtask` assert the literal legacy-macOS URL and digest,
  so a half-done bump fails a gate rather than shipping.
* The compatibility check is documentary; it is not a substitute for the host run.

## Alternatives considered

* **Keep `1.13.21`.** Rejected: the maintainer asked for the latest stable, `1.13` is no longer it, and
  the only blocker `ADR-0061` named (SIP003) is unaffected by the move.
* **Follow the `26.9.x` Xray pre-release.** Rejected: not a stable release, and `ADR-0102` pins the
  WireGuard engine to the version the `finalmask` behaviour was measured on.
* **Fill Xray's literal digests in this change.** Deferred: it is a release-readiness decision, not a
  bump, and `docs/release.md` already names it as a blocker with its own moment.
