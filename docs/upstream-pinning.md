# Upstream pinning and update runbook

Every third-party input this product depends on is pinned **twice**: by a version, and by the content
digest of the exact bytes that are used. This document is the single place that records where each pin
lives, how to obtain a new one from GitHub, every file that has to change when a pin moves, and what
will fail if it is done wrong.

It exists because the pins are necessarily spread across more than one file — a manifest, a shipped
notice, a shell installer that cannot run `xtask` — and the *edit sites* are not all in the manifest
you are bumping.

## The rule

1. **One machine-readable source per input**: `upstream/<name>.toml`. Nothing else decides which bytes
   are correct.
2. **Content, not just version.** A version tag can be re-pointed or an asset re-uploaded; a digest
   cannot be edited into agreement. Every manifest pins a SHA-256, and every target that names an
   individual file pins that file's SHA-256 separately from the archive's.
3. **Never redistribute what we may not.** Whether a dependency is fetched at build/install time or
   committed to this repository is a licensing decision recorded per input below, not a convenience.
4. **sing-box and Xray move only with a green `just chain-check`.** Chain mode's gates are claims
   about the *pinned bytes* — a config the compiler emits is only known to be accepted by the build it
   was measured against (chain handbook §3.1) — so a bump of either engine is admissible only after
   `just chain-check` is green **on the new version**, and the spikes `S1`, `S3` and `S10` are repeated
   before the bump lands (§14.3). On a regression the pin does not move: the entry goes in the journal
   and the issue is linked here. The Xray half of this rule is not softened by a harmless-looking
   changelog — `dialerProxy` regressed once inside the 26.4.x line and the issue was closed as not
   planned (Xray #5993).
   **This paragraph is not overridden without an ADR** (chain handbook §14.6).

## Inventory

| Input | Pin lives in | Licence | Shipped in our archive? |
|---|---|---|---|
| sing-box | `upstream/sing-box.toml` | GPL-3.0-or-later | yes — `bin/sing-box` |
| Xray-core | `upstream/xray.toml` | MPL-2.0 | yes — `bin/xray` |
| zapret (bol-van) | `upstream/zapret.toml` | MIT (asserted by upstream's notices; the repository has **no** LICENSE file) | **no** — fetched at install time |
| zapret2 (bol-van) | `upstream/zapret2.toml` | MIT (`docs/LICENSE.txt` inside the pinned release) | **no** — fetched at **image build** time, together with its `lua/` directory |
| zapret-for-mac | `upstream/zapret-for-mac.toml` | MIT | **no** — fetched at install time |
| Flowseal strategy corpus | committed bytes + digest tables in `fixtures/zapret/README.md` | MIT (see `LICENSES/`) | **no** — test data only |
| usque (Diniboy1123) | `upstream/usque.toml` | MIT (`LICENSE.md` inside each pinned asset) | **yes** — `bin/usque`, the only engine shipped besides sing-box and Xray (handbook §2.2 W1, rule §22.20). Fetched by `just usque`, staged by `cargo run -p xtask -- package`, and required by `scripts/archive-release.py`, `scripts/verify-release-bundle.py` and both installers since iteration 24. |

> **DEPRECATED (ADR-0044): the host-engine pins.** The raw tier's main path is a Linux container
> exit, so nothing acquires a **host** engine any more: `zapret-for-mac` (macOS `zapretd`) and the
> Windows members of `upstream/zapret.toml` (`winws.exe`, WinDivert, `cygwin1.dll`) are pinned only
> because `scripts/install-zapret.sh` / `.ps1` still publish them as the ADR-0031 release asset and
> `cargo test -p xtask` still asserts the agreement. Do not build anything new on them. The pin that
> is very much alive is the **Linux `nfqws`** target of `upstream/zapret.toml`: `scripts/zapret-ctr.sh
> build` fetches it for the carrier's architecture into `target/nekotui-ctr` and it is what the exit
> image runs.

The two engines are not shipped for the reason ADR-0031 records: bol-van's repository has no licence
file at all, so the bytes are fetched from the copyright holder's own release and the licence stays
between the user and upstream. `scripts/install-zapret.sh` / `.ps1` is that fetch, which is why those
two scripts repeat the engine pins (see *The one deliberate duplication* below).

## Finding out that something moved

```sh
just upstream-check
```

It asks the GitHub releases API for each of the six manifests' `releases/latest` and prints
`pinned=` against `latest=`, then the AdGuard Home image line. It covers the fetched inputs only —
the Flowseal corpus is committed test data, so nothing fetches it and nothing reports on it.

At the time of writing it reports:

```
sing-box: pinned=1.14.4 latest=v1.14.4      <- 1.15.0-alpha.13 is a pre-release; the pin stays on 1.14 stable
xray: pinned=26.10.31 latest=v26.10.31     <- the 2026-10-31 security release (ADR-0179)
zapret: pinned=72.13 latest=v72.13
zapret-for-mac: pinned=0.2.0 latest=v0.2.0
zapret2: pinned=1.0.6 lua_compat=6 latest=v1.0.6
usque: pinned=4.2.1 latest=v4.2.1
adguardhome: pinned=v0.107.79 (adguard/adguardhome@sha256:aba9e3bf…) latest=v0.107.79
```

`zapret2` reports `lua_compat` beside the tag because a newer zapret2 at the **same** `lua_compat` is
safe to take, while a changed one means every strategy that names a Lua function may need
re-conversion — and that is a drift `pinned=` vs `latest=` alone would not show.

## Where the digests come from

Two mechanisms, both read from GitHub's API without downloading the asset.

**The archive digest** — the release's asset list carries a per-asset `digest` field
(`sha256:<hex>`). This is what `xtask`'s `release_digest()` reads, and it is what to copy into a
manifest's `sha256`. To see it by hand:

```sh
curl -sSL -H "User-Agent: nekotui-audit" \
  https://api.github.com/repos/<owner>/<repo>/releases/tags/<tag> |
  python3 -c "import json,sys; [print(a['name'], a['digest']) for a in json.load(sys.stdin)['assets']]"
```

**The per-file digest inside an archive** — only bol-van publishes these separately, as a
`sha256sum.txt` release asset. It is the authority for every `member_sha256` in `upstream/zapret.toml`
and for the engine digests in the two install scripts. Verified against the current pin: all six of our
Windows and Linux member digests appear there verbatim.

```sh
curl -sSL https://github.com/bol-van/zapret/releases/download/v<version>/sha256sum.txt |
  grep -E 'binaries/(linux-x86_64|linux-arm64|windows-x86_64)/'
```

Its paths carry the archive's top-level directory (`zapret-v72.13/binaries/...`), which is why our
manifests and scripts address members by **suffix** (`binaries/linux-x86_64/nfqws`). That is what makes
one table survive a version bump without being rewritten.

`zapret-for-mac` publishes no checksum list — v0.2.0 has exactly one asset and no `SHA256SUMS.txt`
(v0.1.0 did). Its per-file pins were computed once from the verified archive and are the reference for
every later fetch.

## Update procedures

### zapret2 (Linux `nfqws2`, `lua/*.lua`)

The engine and its Lua modules move as one unit, so this procedure is longer than zapret's on purpose.

1. `just upstream-check` to see whether the tag moved **and whether `lua_compat` moved with it**.
2. Get the archive digest from the release API. **Do not rely on `sha256sum.txt` for the Lua**: that
   asset lists `binaries/` only, and the modules have to be pinned by archive digest **plus** their
   own content digest, which is the only second pin available.
3. Edit `upstream/zapret2.toml`: `version`, `[lua] compat`, every target's `url`/`sha256`/
   `member_sha256`, and **all six** `lua_members[].sha256`. The modules are listed one by one rather
   than globbed so that a file added upstream without a pin update is a fetch failure instead of an
   un-pinned file entering the image.
4. Confirm the pinned `compat` against the engine's own banner: `just zapret-ctr-build` runs
   `/opt/zapret2/nfqws2 --version` inside the image and refuses to finish unless the printed
   `lua_compat_ver` matches. On a host that cannot run a Linux binary the check simply cannot happen
   there — it is not a silent pass.
5. `just zapret-lua-index` to regenerate `packaging/zapret-pack/lua-index.txt` from the newly fetched
   Lua, and commit it. `cargo test -p xtask` fails when the committed index and the manifest disagree.
6. **A changed `lua_compat` is an ADR, not a routine bump.** The index is embedded in the binary and
   the Lua lives in the image; a mismatch between them means every `--lua-desync` name this product
   compiled resolves against a different Lua than the one present, and `nfqws2` treats a missing
   function as "no such function" rather than as an error.

### usque (the WARP engine)

1. `just upstream-check` — the tag line reads `usque: pinned=… latest=…`.
2. Read the digests from the release API, and **take the asset digest and the member digest separately**.
   The asset digest is what `sha256` carries; the member digest is `sha256sum <extracted file>`, because
   `member_sha256` is what proves the bytes that will run are the bytes the manifest names. Every asset
   of v4.2.1 also carries `LICENSE.md`, so the licence does not have to be remembered.
3. Edit `upstream/usque.toml`: `version`, and for each of the five staged targets the `url`, `sha256`
   and `member_sha256`. A platform nothing stages is not pinned — `cargo test -p xtask` fails if the
   manifest's target count stops matching `PLATFORM_TARGETS`, because an unverifiable pin is not a pin.
4. `just usque`, then run `target/nekotui-tools/bin/usque version` and check it prints the version you
   pinned. **It is the `version` subcommand, not `--version`**: the latter exits 1 with
   `unknown flag`, measured on v4.2.1.
5. **A changed registration protocol is an ADR, not a bump.** This client is the one that speaks to
   Cloudflare (`ADR-0078`), and it speaks the protocol of whatever `usque` release the measurement in
   `docs/architecture/warp-w0-findings.md` was taken from. If a release renames a field in
   `config.json`, changes `key_type`, or changes the `config.Config` shape, re-read its source and
   re-measure before editing the manifest: an account file written for the old shape parses as nothing
   at all, and the engine says so only by not connecting.

### zapret (Linux `nfqws`, Windows `winws`)

1. `just upstream-check` to see whether the tag moved.
2. Get the archive digest from the release API and each member digest from `sha256sum.txt` (above).
3. Edit `upstream/zapret.toml`: `version`, every target's `url`, every `sha256`, and every
   `member_sha256` / `members[].sha256`.
4. Edit `scripts/install-zapret.sh` and `scripts/install-zapret.ps1`: the version constant, the URL,
   the archive digest, and each `suffix|name|digest` entry. **This step is not optional and is not
   skipped by the guard** — the guard fails until it is done.
5. If the release notes mention changes to the desync mode table, re-check
   `crates/neko-runtime/src/zapret/compiler.rs` (the comment naming `v72.13` records the revision the
   table was transcribed from).
6. Re-fetch for the **carrier's** architecture and let the image pick it up:
   `sh scripts/zapret-ctr.sh build` (host-engine recipes `just zapret-dev-*` are gone with the track
   they served).

There is deliberately **no macOS target**: bol-van's `binaries/mac64/` ships `ip2net`, `mdig` and
`tpws` but no packet engine, so macOS took its engine from `zapret-for-mac` instead — a host engine
that is deprecated along with that whole path (ADR-0044); on a Mac the exit runs the Linux `nfqws`
inside the container like everywhere else.

### zapret-for-mac (macOS `zapretd`) — DEPRECATED (ADR-0044)

**Retired with the host-engine track**: the Darwin daemon is off the tree's active path, no recipe
fetches it, and `just zapret-dev-*` no longer exists. The procedure below stays only so the published
`scripts/install-zapret.sh` can still be kept in step with its manifest; a bump here changes nothing
a strategy runs.

1. `just upstream-check`.
2. Get the asset digest from the release API.
3. Edit `upstream/zapret-for-mac.toml`: `version`, the `aarch64-apple-darwin` `url`, `sha256`, and both
   members' `sha256`.
4. Edit `scripts/install-zapret.sh`: the version constant, the URL, the archive digest, and both
   member entries.
5. **Check whether the strategy corpus moved with it.** `fixtures/zapret/toml/` is this tag's
   `strategies/*.toml`, and the compiler is golden-tested against them. If the tag's strategy set
   changed, follow `fixtures/zapret/README.md` § *Refreshing* — it is the detailed procedure, and it
   also rewrites the digest tables and the count assertions.
6. `just upstream-check`.

Only `aarch64-apple-darwin` exists, because that is the only asset upstream publishes. There is no
Intel-macOS entry and no fallback: on `x86_64-apple-darwin` the engine is reported absent, and
`scripts/install-zapret.sh` says so and exits rather than pretending.

### Flowseal strategy corpus (committed test data)

This one is not fetched by `xtask` and is not covered by `just upstream-check`. Its pin is the
committed bytes plus the digest tables in `fixtures/zapret/README.md`.

* `fixtures/zapret/bat/` and `fixtures/zapret/assets/` are tag `1.10.3`.
* `fixtures/zapret/bat-parity/` is commit `3b6023c` — a **different** pin, and the one that makes the
  golden comparison possible, because upstream's own converter cannot parse the `1.10.3` corpus. The
  fixtures README explains why; do not "simplify" the two corpora into one.

To refresh, use the six-step procedure in `fixtures/zapret/README.md` § *Refreshing*. Two things it
requires that are easy to miss: the parity corpus must still reproduce the published documents with
upstream's unmodified `cmd/batconv`, and every digest table plus the count assertions in
`crates/neko-runtime/tests/zapret_toml_golden.rs` must be rewritten.

Note the tag convention: Flowseal's tags have **no `v` prefix** (`1.10.3`), unlike the other four
upstreams. `xtask`'s `release_digest()` builds `releases/tags/v{version}`, so a manifest for Flowseal
would 404. That is one reason the corpus is committed rather than fetched.

### sing-box

Out of scope for the zapret track, but recorded here so this document is the whole answer.

1. `just upstream-check`.
2. Get each target asset's digest from the release API. Note that
   `x86_64-apple-darwin-legacy-macos-10.13` is a **separate asset** and must be bumped with the same
   tag — it exists because the normal Darwin amd64 build needs macOS 12+.
3. Edit `upstream/sing-box.toml`: `version`, and every target's `url` and `sha256` (the pins are
   literal here, never API-derived).
4. Edit `THIRD_PARTY_NOTICES`: the pinned version, and the licence link.
5. Edit the literals that assert the legacy macOS asset — `scripts/verify-static.py` (the URL suffix
   and the legacy digest) and the `tools/xtask` test that checks the same asset name. These are not
   derived from the manifest, so a bump that forgets them fails `just static-check` and
   `cargo test -p xtask`.
6. `just sing-box`, then `just verify`.

### Xray-core

1. `just upstream-check`.
2. Edit `upstream/xray.toml`: `version`, every target's `url`, and every `sha256` (the digests are
   literals now, not API-derived).
3. Edit `THIRD_PARTY_NOTICES`: the pinned version, and the licence URL, which embeds the tag.
4. Edit `scripts/verify-static.py`, which asserts the literal `version = "26.10.31"` in the manifest
   and that no `sha256 = ""` survives there (the empty-digest state is closed, `ADR-0179`).
5. `just xray`, then `just verify`.

**The `sha256` fields in `upstream/xray.toml` are literal now.** They were empty while Xray was a
pre-stable fallback (an empty pin meant "verify against the digest the release API reports"), which
`docs/release.md` and `THIRD_PARTY_NOTICES` recorded as a stable-release blocker. The move to the
26.10.31 security release closed it: every target carries the asset digest the release API reports,
and `scripts/verify-static.py` fails if a `sha256 = ""` reappears (`ADR-0179`).

## The one deliberate duplication, and the guard that makes it safe

`scripts/install-zapret.sh` and `.ps1` repeat the engine version and every engine digest, because a
`curl -fsSL <url> | sh` script runs on a machine with no checkout and no Rust toolchain — it cannot ask
`xtask` what the pins are. Generating the scripts from the manifests at release time was considered and
rejected: it would mean the published script differs from the committed one, which is worse for the one
file a security-conscious user is most likely to read before piping it into a shell.

The duplication is made safe rather than merely discouraged:

```
cargo test -p xtask the_install_scripts_pin_exactly_what_the_manifests_pin
```

It asserts that the digests each script carries are **exactly** the digests the manifests pin for the
targets that script serves — nothing missing (a fetch that would go unverified) and nothing extra (a
stale pin surviving a bump). It has been verified to fail on a single changed hex digit, naming the
digest. A digest in the wrong script also fails, because the split is by platform.

## What catches a mistake

| Guard | Protects |
|---|---|
| `cargo test -p xtask` | manifest schema and pin shape; every member pinned; install scripts agree with the manifests; the WARP engine is pinned twice on all five staged platforms |
| `scripts/verify-static.py` | sing-box/Xray manifest schema and target coverage; the literal legacy-macOS and Xray pins; the `bin/usque` member list agreeing across `xtask`, the archivist, the bundle checker and both installers |
| `sh scripts/test-release-packaging.sh` | the five archives really carry every required member (`bin/usque` among them), `checksums.txt` covers exactly the published assets, and the generated installer unpacks a complete bundle |
| `cargo test -p neko-runtime -p neko-import` | the corpus digests, the parity comparison, the fixture count assertions |
| `just upstream-check` | pinned vs latest, for the six fetched inputs (needs network) |

## Verification sequence after any bump

```sh
just upstream-check                                   # what moved
sh scripts/zapret-ctr.sh build                        # re-fetch the carrier's Linux engines
cargo test -p xtask                                   # pins, schema, script agreement
python3 scripts/verify-static.py                      # static gates
just verify                                           # fmt, check, test, clippy
```

The engine cache stamp is `{manifest.version}\n{target}\n{asset_target}`, so bumping `version` is
enough to force a re-fetch — a stale binary cannot survive a bump by being cached.

`THIRD_PARTY_NOTICES` is copied into every release bundle (`dist/<platform>/THIRD_PARTY_NOTICES`), so a
version bump that skips it ships a notice naming the wrong version. It records sing-box, Xray and the
WARP engine; the two zapret engines are recorded there too, which is what ADR-0028 refers to.
