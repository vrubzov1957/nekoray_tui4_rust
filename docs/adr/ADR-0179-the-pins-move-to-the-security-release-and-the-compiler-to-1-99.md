# ADR-0179 — the pins move to 1.14.4 / 26.10.31 / 1.0.6, and the compiler to 1.99.1

**Status:** Accepted
**Date:** 2026-11-01
**Amends the pin half of:** `ADR-0123` (sing-box `1.14.3`, Xray `26.3.27`, zapret2 `1.0.5.2`, usque
`4.2.1`). The manifest shape, the double-pin rule and the "one machine-readable source per input" rule
are unchanged.
**Closes:** the stable-release blocker `ADR-0102` recorded — Xray's empty `sha256` fields are now
literal digests.
**Amends:** `ADR-0001`'s toolchain sentence and the `rust-version`/`clippy.toml msrv` pair, which named
Rust 1.98.
**Introduced by:** iteration 67, task 1 (raise the pinned engines; raise cargo/toolchain to the newest
stable; raise minor library versions).
**Rules invoked:** `docs/upstream-pinning.md` rule 4 (an engine pin moves only with a green
`just chain-check`), and the handbook's rule that an unmeasured claim stays marked as unmeasured.

---

## Context

At the start of the iteration the tree pinned sing-box `1.14.3`, Xray `26.3.27`, zapret2 `1.0.5.2`,
usque `4.2.1`, zapret `72.13`, and the compiler at `1.98.1` (`rust-version` / `clippy.toml msrv`
`1.98.0`).

Measured against the GitHub release API on 2026-11-01 (`gh release list` / `gh release view`, not the
changelogs):

| Input | Pinned | `releases/latest` | Decision |
|---|---|---|---|
| sing-box | 1.14.3 | **1.14.4** (2026-10-24) | bump |
| Xray-core | 26.3.27 | **26.10.31** (2026-10-31) | bump — the emergency release the task names |
| zapret2 | 1.0.5.2 | **1.0.6** (2026-10-21) | bump; `LUA_COMPAT_VER` still **6** |
| usque | 4.2.1 | 4.2.1 | already current |
| zapret | 72.13 | 72.13 | already current |
| Rust stable | 1.98.1 | **1.99.1** (`rustup check`) | bump |

`1.15.0-alpha.13` (sing-box) is a pre-release and is not taken: the product's chain gates are claims
about the *pinned bytes*, and an alpha would move them onto bytes upstream has not declared stable.

## The decision

### 1. sing-box `1.14.4`, re-pinned on all five targets

A patch bump inside the line `ADR-0123` chose. All five literal digests are replaced with the release
API's own per-asset `digest` — including the separate
`x86_64-apple-darwin-legacy-macos-10.13` asset, which is a distinct artefact rather than a rename.
The two literals that are *not* derived from the manifest (`scripts/verify-static.py` and the
`tools/xtask` test) move with it, because a half-done bump must fail a gate rather than ship.

### 2. Xray `26.10.31`, and its digests stop being empty

This is the move the task asked for and the one that needs the most care. Xray once regressed
`sockopt.dialerProxy` inside the `26.4.x` line (XTLS/Xray-core#5993, closed *not planned*), which is
exactly the construction `WGx` chain nodes are built from (`ADR-0102`). The pin was previously held
at `26.3.27`, before that window.

The rule is therefore applied literally: the pin moves **only together with a green
`just chain-check`** on the new binary. §Verification records what was actually run.

The same change closes the stable-release blocker: every target now carries the asset digest, and
`scripts/verify-static.py` fails on a `sha256 = ""` reappearing. An empty pin could only ever be
verified against a network answer; a literal one survives an API outage and a re-uploaded asset.

### 3. zapret2 `1.0.6`, with its Lua directory re-pinned in the same change

The engine and the modules are one unit (`ADR-0076`): `nfqws2` resolves `--lua-desync` names against
the `lua/` it is started with and silently desynchronises nothing when a name is absent. Four of the
six modules changed content in this release, so all six per-file digests are replaced and
`packaging/zapret-pack/lua-index.txt` is regenerated from the new Lua.

`LUA_COMPAT_VER` is **6** in v1.0.6 (`nfq2/nfqws.h` in the release tree), the same as v1.0.5.2, so the
index's header number does not change and no strategy needs re-conversion. Had it changed, that would
have been a separate ADR, not a line in this one.

usque and zapret do not move: `releases/latest` equals the pin for both. `bin/usque`'s member list is
therefore untouched across `xtask`, `scripts/archive-release.py`, `scripts/verify-release-bundle.py`
and both installers.

### 4. The compiler moves to `1.99.1` everywhere at once

`rust-toolchain.toml` (`1.99.1`), the workspace `rust-version` (`1.99.0`), `clippy.toml`'s `msrv`
(`1.99.0`), and the nine `rustup` lines in `.github/workflows/{ci,extended,native,release}.yml`.

The pin sites are updated together because a workflow left behind would build with a compiler the
repository does not name — the failure `scripts/lib/toolchain.sh` exists to prevent by resolving
`rustup which cargo` from `rust-toolchain.toml` instead of trusting `PATH`. `scripts/lib/toolchain.sh`
itself carries no version literal and needs no edit.

`rust-version` moves with the pin rather than staying at `1.98.0`: an MSRV is a claim that the crate
builds on that compiler, and nothing in this tree tests 1.98 any more. Declaring support for a compiler
that is never run is the kind of claim the handbook asks to either measure or drop.

### 5. Libraries move inside semver, and two advisories are closed

`cargo update` raises the graph to the highest semver-compatible versions (tokio `1.53.1` → `1.54.1`
closes RUSTSEC-2026-0386 among them). Two advisories could not be closed inside semver:

* **`zip 4.6.1` → `9.2.1`** — RUSTSEC-2026-0367 / -0368 / -0369 (extraction through symlinks, SUID/SGID
  preservation; the last is severity 9.1). The major jump is admissible because there is exactly one
  call site: `tools/xtask`'s subscription-archive reader, which builds a `ZipArchive` from memory.
* **`crypto-bigint 0.5.5`** (RUSTSEC-2026-0387, constant-time variability) arrived only through
  `p256 0.13` → `elliptic-curve 0.13`. It is **closed in this same iteration** by decision 6 below:
  `p256 0.14` pulls `crypto-bigint 0.7.10` (≥ 0.7.6), and the move was measured against the WARP
  registration path rather than assumed.

### 6. `p256` moves to 0.14, which closes the crypto-bigint advisory and deletes a hand-written encoder

The advisory's only path into the graph is `p256 0.13 → elliptic-curve 0.13 → crypto-bigint 0.5.5`.
`p256 0.14` depends on `elliptic-curve 0.14`, which pulls **`crypto-bigint 0.7.10`** — above the fixed
floor — so the advisory leaves the graph instead of being ignored in `deny.toml`.

The user-visible risk of this move is the WARP registration wire, so it was measured, not reasoned
about:

* **The API surface is unchanged.** `SecretKey::from_slice`, `to_bytes`, `public_key()`,
  `pkcs8::EncodePublicKey::to_public_key_der` all exist on 0.14. One trait was renamed:
  `sec1::ToEncodedPoint` → `sec1::ToSec1Point`, same 65-byte uncompressed point.
* **The private-key encoding got simpler, and this is the substantive finding.** `p256` 0.13's
  `SecretKey::to_sec1_der` omitted the `[0] parameters` element that names the curve, which Go's
  `x509.ParseECPrivateKey` — the call `usque` makes on `account.json` — rejects with
  `x509: unknown elliptic curve`. This repository therefore hand-wrote the SEC1 DER. On 0.14 the crate
  emits the element, and its output is **byte-for-byte** the Go vector the golden test carries, so the
  hand-written encoder was deleted and the crate's is used. The test that asserted "ours differs from
  the crate's" became the test that asserts "the crate's equals Go's" — the assertion is the same
  contract, pointed at the new owner.
* The PKIX public key (`step 2`'s `key_type: secp256r1`) is byte-identical, and the registration probe
  against Cloudflare is reported in the iteration report §Checks.

## Verification

See `docs/working/nekotui-rs-iteration-67-working.md` §7 and the iteration report §Checks for the
commands and their results. The claims this ADR makes that are *not* self-verifying are:

* the Xray chain compatibility — `just chain-check` on `26.10.31`, not the changelog;
* zapret2's `lua_compat` — read from the release source (`nfq2/nfqws.h`), because the Linux binary
  cannot be executed on a Darwin host; `just zapret-ctr-build` re-checks it inside the image.

## Consequences

* A stale binary cannot survive the bump: the engine cache stamp is
  `{manifest.version}\n{target}\n{asset_target}`.
* `THIRD_PARTY_NOTICES` names the new versions, so a release bundle cannot announce the old ones.
* Xray is now pinned by content, not by an API answer.
* The toolchain floor is 1.99.0 for every crate in the workspace, and CI installs 1.99.1 explicitly.
* `p256` is on the `0.14` line and `crypto-bigint` is `0.7.10`, so `cargo audit` reports no
  vulnerability for this project. Nothing was suppressed in `deny.toml`.

## Alternatives considered

* **Keep sing-box at `1.14.3`.** Rejected: `1.14.4` is a stable patch on the line the pin is on, and
  the rule against following pre-releases does not apply to it.
* **Follow `1.15.0-alpha.13`.** Rejected: pre-release; the chain gates are claims about pinned bytes.
* **Hold Xray at `26.3.27` because of #5993.** Rejected *conditionally*: the rule is not "never move
  Xray" but "move only with a green `chain-check`". Holding would leave the security release unshipped
  on a product whose whole point is a censored network. The gate is the decision procedure, and
  §Verification reports its outcome.
* **Fill Xray's digests from a downloaded asset rather than the API.** Rejected as unnecessary: the
  API's `digest` field is the digest of the asset bytes, and `xtask` verifies the download against it
  on first fetch — a second manual measurement would only repeat that.
* **Stay on Rust 1.98.1.** Rejected: 1.99.1 is stable and installed; the task asks for the newest
  stable, and `latex-rust`-style dependents in sibling projects already require 1.99.
