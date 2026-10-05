# nekotui-rs — iteration 22 report (Z2-0 pin + dual-engine image, W-0 spike)

**Status: PARTIAL.**

**Z2-0 is closed** on all four of its handbook pass criteria, and a zapret2 exit now genuinely starts
in the container for the first time. **W-0 is closed on three of its four questions**, and the fourth
was not run — creating a Cloudflare WARP device is a third-party account side effect this iteration is
not authorised to make; that is recorded rather than absorbed. **The headline finding is a defect the
iteration went looking for elsewhere and found here:** the `--out-range` validator shipped in iteration
21 accepted tokens the engine exits 1 on, and it was found by running the compiler's own golden argv
through the pinned binary.

**Base:** `5179258`. **New ADR:** `ADR-0076` (Accepted). `ADR-0077` remains accepted from iteration 21.
**Schema version:** unchanged at `11` — neither Z2-0 nor W-0 touches storage.

---

## 1. Why this slice

Iteration 21 delivered IR v2, the store projection and the compiler. What it could not do is *start* a
zapret2 exit: `just zapret-ctr-build` produced an image carrying only `nfqws` and `sing-box`, and
nothing fetched `nfqws2` or the `lua/` directory it loads. A user following the handbook's acceptance
checklist stops at step 1. That is the most visible remaining gap, it produces no code to admire, and
the previous iteration's report named it as the next step — so it was taken first.

W-0 is second because handbook §5 places it immediately after Z2-0 precisely to remove the largest
external risk (Cloudflare reachability) before dependent code is written.

## 2. What was done

### 2.1 Z2-0 — the pin and the image

**`upstream/zapret2.toml`** pins zapret2 `v1.0.5.2` twice over: the archive digest, plus a content
digest for `binaries/linux-{x86_64,arm64}/nfqws2` **and for all six `lua/*.lua`**. The second pin is
not redundant bookkeeping — upstream's published `sha256sum.txt` lists `binaries/` only
(`grep -i lua sha256sum.txt` is empty), so archive-plus-member is the only second pin the Lua has. The
manifest also carries `[lua] compat = 6`, the number `nfqws2 --version` prints and the number
`packaging/zapret-pack/lua-index.txt` records.

**`tools/xtask`** gained `zapret-engine --family {1,2}` and `zapret-lua-index [--check|--compat-only]`.
Family 1's code path is untouched. The index generator reproduces the committed 235-function index
**byte-identically** (verified by `diff`), so the file iteration 21 committed by hand is now
reproducible by a tool.

**`packaging/zapret-ctr/Dockerfile`** copies `nfqws2` and `lua/` to `/opt/zapret2` — the path
`neko-runtime::zapret::lua_index::CONTAINER_LUA_DIR` already names and every compiled `--lua-init`
emits. Any other location produces an engine that starts and desynchronises nothing.

**`packaging/zapret-ctr/entrypoint.sh`** picks the engine from the bundle's `engine` file (which
`exit::write` already emitted in iteration 21), defaulting to `nfqws` when the file is absent, and
**refuses an unknown name**. Four paths became overridable *only* so the new shell test can run the
real script in a sandbox; an image that sets nothing is unaffected.

**`scripts/zapret-ctr.{sh,ps1}`** fetch family 2, assert six Lua modules are present, key the image
cache on a digest of the whole `lua/` directory, label the image with `nfqws2`/`zapret2-lua`/
`lua_compat`, and finish by running the image's own `nfqws2 --version` and refusing to complete unless
the banner agrees with the pin.

### 2.2 A defect found by execution: the range validator

Feeding the compiler's exact golden argv to the pinned engine failed immediately:

```
invalid packet range value : d1
EXIT=1
```

`d1` was a token **our own test asserted as valid**. Reading `nfq2/filter.c`
(`packet_range_parse` / `packet_pos_parse`) and then measuring token by token against the binary
showed the rule was wrong in **both** directions:

| token | engine | our validator (before) |
|---|---|---|
| `d1`, `d`, `d-d`, `d1-d`, `n-d` | **rejected** | **accepted** |
| `b1-d2`, `x5`, `a5-d2` | accepted | rejected |
| `a`, `x`, `d1-`, `-d1`, `d1-d1`, `d5<d25`, `n5-s2` | accepted | accepted |

A single `dN` is **not** a range; a bare letter is **not** a counter; and `b` is a valid direction
letter the manual omits. Left alone this was a strategy that passes every gate, is written to a
bundle, and dies at container start — precisely the "enabled but nothing happens" state the track
exists to remove. `is_range_token` now matches the engine and carries the measurement as its doc
comment; the golden fixture was corrected to `d1-d3`.

### 2.3 W-0 — the WARP spike

`docs/architecture/warp-w0-findings.md`, written from the **pinned `usque` v4.2.1 source** rather than
from the research document, as handbook §11.4 requires. It answers three of four questions and
**corrects the handbook in two places**:

* **`config.json` has no `license` field**, and has four `endpoint_*` fields the handbook's
  `WarpAccount` lacks. Ten fields total; `private_key` and `access_token` are the secrets. A persisted
  WARP+ key has no upstream counterpart.
* **`usque` knows one API host** (`api.cloudflareclient.com`); handbook §2.2 W5 specifies a failover
  starting at `api.devices.cloudflare.com`. Both were measured reachable from this network and answer
  identically, so the ordering is a decision for W-1, not an observation.
* **The `socks` command line is confirmed**: `-c/--config` is a *persistent root* flag, so
  `usque socks -b 127.0.0.1 -p <port> -c <path> [--http2]` is right; both transports share one SNI, so
  `VARIANTS` is `{h3, h2} × {endpoint_v4, endpoint_h2_v4}`, not a list of hostnames.

Not run: `usque register` end to end and `warp=on`. The consequences are recorded — `VARIANTS` has no
entries, and `fixtures/warp/usque-config.golden.json` does not exist, so W-2's `spec::render` golden
test has nothing to compare against.

---

## 3. Measured, not assumed

Each of these was run in this iteration:

| Claim | Evidence |
|---|---|
| zapret2 `v1.0.5.2` is the latest release | `releases/latest` → `v1.0.5.2` |
| the archive digest is `fb3bcf69…b1158` | GitHub API digest **and** `shasum` of the downloaded archive agree |
| all eight member digests | computed from the archive; the two binary digests cross-check against upstream's `sha256sum.txt` |
| the licence is MIT | read from the archive's `docs/LICENSE.txt`, not from memory |
| the banner reports `lua_compat_ver 6` | `docker run … nfqws2 --version` on the pinned binary **and** in the built image |
| **`--dry-run` accepts a nonexistent Lua function** | `--lua-desync=totally_nonexistent_function` → banner, profile count, **exit 0** |
| the Lua index is reproducible | regeneration is byte-identical to the committed file (`diff` clean) |
| the image carries both engines | `/opt/zapret2/nfqws2` + six modules; labels `nfqws2`, `zapret2-lua`, `lua_compat` present |
| **a zapret2 exit starts** | the compiler's golden argv, real start under `--cap-add NET_ADMIN`, reaches `opening nfq library handle` and `binding this socket to queue '200'` |
| z1 is unbroken | `nfqws --version` still reports v72.13; a z1 argv still parses; the image cache stamp is stable across rebuilds |
| the new tests can fail | a catch-all dispatch branch was introduced into the entrypoint and the test caught it (2/14 failed), then removed |
| the new invariants can fail | the Dockerfile path assertion was broken deliberately and `verify-static.py` reported FAIL, then restored |

The last row is the one worth reading twice. An assertion that cannot fail is documentation.

---

## 4. Files changed

| Path | What and why |
|---|---|
| `upstream/zapret2.toml` | **NEW** — double-pinned zapret2 v1.0.5.2 (archive + `nfqws2` per target + all six `lua/*.lua`), `[lua] compat = 6` |
| `docs/adr/ADR-0076-one-exit-image-carries-both-engines.md` | **NEW** — the image decision, written before the code (rule §22.25) |
| `docs/architecture/warp-w0-findings.md` | **NEW** — the W-0 spike, with its two handbook corrections and its one unverified question |
| `scripts/test-zapret-entrypoint.sh` | **NEW** — 14 checks over 6 cases with fake engines; run against the real entrypoint |
| `tools/xtask/src/main.rs` | `--family`, `zapret-lua-index`, the Lua-directory digest, the compat cross-check, `LuaPin`/`LuaMember`, zapret2 in `upstream-check`; 5 new tests |
| `packaging/zapret-ctr/Dockerfile` | `nfqws2` + `lua/` → `/opt/zapret2` |
| `packaging/zapret-ctr/entrypoint.sh` | engine selection from the bundle, refusal on an unknown name, four test-only path overrides |
| `scripts/zapret-ctr.sh` | family-2 fetch, six-module assertion, `digest_of_lua_dir` in the stamp, three labels, `verify_engine_banner` |
| `scripts/zapret-ctr.ps1` | the Windows mirror of the same |
| `crates/neko-domain/src/zapret.rs` | `is_range_token` corrected against the engine in both directions; V6 test list; doctest |
| `crates/neko-runtime/src/zapret/compile_nfqws2.rs` | one golden fixture token (`d1` → `d1-d3`) |
| `justfile` | `zapret2-engine`, `zapret-lua-index`, `zapret-lua-index-check` |
| `scripts/verify-static.py` | 5 ADR-0076 assertions |
| `THIRD_PARTY_NOTICES`, `docs/upstream-pinning.md` | zapret2 notice; inventory row; a zapret2 update procedure |
| `CHANGELOG.md`, `project.json`, working/report docs | iteration records |

**Untouched:** `neko-store` (schema stays 11), `neko-import`, `neko-platform`, `neko-control`,
`neko-api`, `neko-tui`, both bins, and the rest of `crates/neko-runtime/src/zapret` — `exit.rs`
already wrote the `engine` file in iteration 21.

---

## 5. Architectural decisions

1. **One image, two engines, chosen per exit by the bundle** (ADR-0076 decision 1). The alternative —
   a second image, a second `just` family, a second carrier path — would duplicate a script surface
   that is entirely engine-agnostic and would give the user a second place where "which engine is
   this exit" is answered.
2. **An unknown engine name is a refusal, not a fallback** (decision 2). A catch-all would turn a
   corrupt bundle into a running exit executing the *wrong* engine for the chosen strategy, which no
   layer can detect afterwards.
3. **The `lua/` digest is part of the image cache key** (decision 3, D4). Without it, a Lua change at
   a fixed engine version reuses a cache running new Lua against an index the product was compiled
   with — the split brain rule §22.4 forbids.
4. **`lua_compat` lives in the manifest, not in Rust** (decision 4). A value compiled into the product
   turns every pin bump into a code change.
5. **Where the banner can be checked, it is; where it cannot, that is stated** (decision 5).
   `nfqws2` is a Linux binary: `xtask` verifies digests everywhere and the banner **inside the image**,
   reported as two checks rather than one green light.
6. **A second fetch path, not a generalisation of the member writer** (decision 6). The shared writer
   places every member flat in `bin/`, which is right for four manifests and wrong for a directory
   whose layout the compiler's argv depends on. Two *placements*, one manifest **format** — `Manifest`,
   `Target` and the digest rules are reused unchanged.
7. **W-0 is a document, not code** (D5). Writing the registration client without reading the pinned
   source would have violated §22.26 and §11.4 п.2.

---

## 6. Checks

| Command | Result | Note |
|---|---|---|
| `cargo fmt --all -- --check` | **pass** | run after the last edit |
| `cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked` | **pass** | 0 errors, 0 new warnings |
| `cargo test --workspace --exclude nekotui-win-helper --locked --no-fail-fast` | **pass** | **846 tests, 0 failed** (xtask 21, domain 52, runtime 269, store 123, platform 101, tui 87) |
| `cargo clippy -p xtask -p neko-domain -p neko-runtime --all-targets --all-features --no-deps` | **pass on changed lines** | 0 findings in new code; 2 `doc_markdown` in xtask's test module and 2 in `neko-domain` are pre-existing at `HEAD` |
| `shellcheck packaging/zapret-ctr/entrypoint.sh scripts/test-zapret-entrypoint.sh` | **pass** | 0 findings |
| `sh scripts/test-zapret-entrypoint.sh` | **pass** | 14/14; **and verified able to fail** |
| `python3 scripts/verify-static.py` | **142 pass / 1 fail** | the 1 fail is the **pre-existing** environment check "no generated build caches" naming `dist/` and `target/` — not ours |
| `cargo run -p xtask -- zapret-lua-index --check` | **pass** | index byte-identical to the committed file |
| `cargo run -p xtask -- upstream-check` | **pass** | `zapret2: pinned=1.0.5.2 lua_compat=6 latest=v1.0.5.2` |
| `just zapret-ctr-build` | **pass** | image built from pinned files; ends `ok zapret2 engine banner confirms lua_compat 6` |
| `docker run --rm <image> /opt/zapret2/nfqws2 --version` | **pass** | `github version v1.0.5.2 (…) lua_compat_ver 6` |
| compiler's golden argv → real engine, `--dry-run` | **pass** | 2 profiles parsed, no range error |
| compiler's golden argv → real engine, **real start** (4 s, `--cap-add NET_ADMIN`) | **pass** | `opening nfq library handle`; `binding this socket to queue '200'` — handbook §19.2 step-3 signal |
| `docker run --rm <image> /usr/local/bin/nfqws --version` + a z1 argv | **pass** | v72.13; parses; **z1 not broken** |
| `just zapret-ctr-build` (second run) | **pass** | cached image, stamp stable |
| `cargo check --workspace --all-targets` (no `--exclude`) | **not-run** | known pre-existing: `nekotui-win-helper` does not build on a macOS host; file not ours |
| `sh scripts/zapret-ctr.ps1 …` on Windows | **not-run** | no Windows host. The mirror was edited as a mirror, not executed. Its `Get-DirectoryDigest` deliberately uses a different construction from the `.sh` (PowerShell string accumulation vs `sha256sum | sha256sum`) because the pipelines differ — **that difference is unverified** |
| `usque register` + `warp=on` | **not-run** | creates a Cloudflare device on a third party's service; not authorised. Recorded in the findings |
| Z2-5 acceptance on Linux+Docker, macOS+Colima, Windows | **not-run** | only this machine's carrier was exercised |

---

## 7. Exact commands

```sh
export PATH="/opt/homebrew/bin:$PATH"

# checks
cargo fmt --all -- --check
cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked
cargo test  --workspace --exclude nekotui-win-helper --locked --no-fail-fast
cargo clippy -p xtask -p neko-domain -p neko-runtime --all-targets --all-features --no-deps
python3 scripts/verify-static.py
shellcheck packaging/zapret-ctr/entrypoint.sh scripts/test-zapret-entrypoint.sh
sh scripts/test-zapret-entrypoint.sh

# the pin and the index
cargo run -p xtask --locked -- upstream-check
NEKOTUI_TOOLS_DIR=target/nekotui-ctr \
  cargo run -p xtask --locked -- zapret-engine --family 2 --target x86_64-unknown-linux-gnu
NEKOTUI_TOOLS_DIR=target/nekotui-ctr cargo run -p xtask --locked -- zapret-lua-index --check
just zapret-lua-index

# the image
just zapret-ctr-build
docker run --rm --entrypoint /opt/zapret2/nfqws2 nekotui-zapret-exit:latest --version
docker run --rm --entrypoint ls nekotui-zapret-exit:latest -la /opt/zapret2/lua

# manual verify: a zapret2 exit really starts
# 1. take the compiler's golden argv from
#    crates/neko-runtime/src/zapret/compile_nfqws2.rs::the_token_order_is_the_contract
# 2. mount it with the image's own lua/ into a workdir and run:
D=$PWD/target/z2e2e; mkdir -p "$D"
cp -r target/nekotui-ctr/zapret2/lua "$D/"
#    argv.txt = the golden token list, one per line
docker run --rm --entrypoint /opt/zapret2/nfqws2 -v "$D:/zapret" -w /zapret \
  nekotui-zapret-exit:latest --qnum=200 --dry-run $(cat "$D/argv.txt" | tr '\n' ' ')
# 3. the real start (detached so it does not block):
cid=$(docker run -d --cap-add NET_ADMIN --entrypoint /opt/zapret2/nfqws2 -v "$D:/zapret" -w /zapret \
  nekotui-zapret-exit:latest --qnum=200 $(cat "$D/argv.txt" | tr '\n' ' '))
sleep 4; docker logs "$cid"; docker rm -f "$cid"
#    expect: LUA initialised, `opening nfq library handle`, `binding this socket to queue '200'`
```

---

## 8. Known limitations

* **`VARIANTS` is empty and `fixtures/warp/usque-config.golden.json` does not exist.** Both blocked on
  the un-run registration. W-2 must not invent variants; it either runs the spike first or ships an
  empty table with `warp up` reporting `WarpUnreachable` honestly.
* **The handbook is wrong about WARP in two places** (§3 above). W-1 must be designed against the
  measured layout; the host order needs an ADR line.
* **Z2-3's precondition P0 is still unmet** — the ZapretGUI distribution's `lists/`+`bin/` and its tar
  digest — so the pack would build smaller than 18+12 with a printed G6 exclusion table.
* **Z2-4 is not started.** The build already labels the image `nekotui.zapret.lua_compat=<N>`, so
  `doctor` has what it needs once something reads it.
* **The Windows mirror was not executed.** Its digest construction differs from the `.sh` by necessity
  and that difference is unverified.
* **The range grammar and the engine dispatch are verified against `v1.0.5.2` only.** A future zapret2
  could change either without the version number making it visible, so the pin-bump procedure in
  `docs/upstream-pinning.md` is the thing that has to be run, not optional.
* **`verify-static.py` has one pre-existing failure** (generated build caches naming `dist/` and
  `target/`), unchanged from iteration 21 and not ours.

## 9. What matters next

1. **W-1** — `upstream/usque.toml` (pin `v4.2.1`), `neko-domain/src/warp.rs`,
   `ports::warp_port`, the five `ErrorCode`s of X3, `neko-runtime::warp::{account,register}` with
   `p256` and `x25519-dalek` (X5). Build `WarpAccount` against the **measured** layout, not §6.2's.
2. **Z2-3** — `z2preset.rs`, `pack.rs`, `xtask zapret-pack`, `curated.toml`. Resolve P0 or accept the
   smaller pack with its G6 table.
3. **Z2-4** — the badge `1`/`2`, the `engine:<n>` search token if the search supports prefix tokens,
   and `nekotui doctor` comparing the image's `lua_compat` against the pin.
4. **Z2-5** — acceptance on all three carriers into `docs/zapret-dev-runbook.md`.
5. **Open decision for the maintainer:** whether to authorise the live `usque register` run. It is the
   single measurement blocking the largest part of the WARP vertical.