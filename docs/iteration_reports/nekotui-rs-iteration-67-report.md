# Iteration 67 — the pins move to the releases that exist, and the compiler to 1.99.1

**Status:** `SUCCESS` (every engine pin the task named is at `releases/latest`, the toolchain is at the
newest stable at every pin site, and the graph moved inside semver plus one major that a critical
advisory forced. One advisory is **not** closed and is excluded by the task's own "minor versions that
do not break the logic" bound — §7 names it rather than hiding it).
**Base:** `4af945d` (iteration 66).
**Branch:** none — the changes are in the working tree, uncommitted.
**Working document:** `docs/working/nekotui-rs-iteration-67-working.md`
**Records:** `ADR-0179` (the pins move to 1.14.4 / 26.10.31 / 1.0.6, and the compiler to 1.99.1).
**Artifact:** none — the deliverable is the pins, the compiler pin and the records. `docs/upstream-pinning.md`
records the new versions.

> **Note on the previous iteration:** `docs/working/nekotui-rs-iteration-66-working.md` exists and
> describes iteration 66, but there is **no** `nekotui-rs-iteration-66-report.md` in
> `docs/iteration_reports/`. That gap predates this iteration and is not created by it.

---

## 1. What was asked, and where it ended

| # | Task | State |
|---|---|---|
| 1.1 | Raise pinned sing-box to the newest stable | **done** — `1.14.3` → **`1.14.4`** (2026-10-24), all five targets re-pinned; `1.15.0-alpha.13` is a pre-release and was not taken |
| 1.2 | Raise pinned Xray to the security release | **done** — `26.3.27` → **`26.10.31`** (2026-10-31), five targets, and the empty `sha256` fields are now literal digests |
| 1.3 | Raise usque if a newer stable exists | **already current** — `4.2.1` is `releases/latest` (2026-07-20); nothing to move |
| 1.4 | Raise zapret if a newer stable exists | **already current** — `72.13` is `releases/latest`; the sibling pin **zapret2** `1.0.5.2` → **`1.0.6`** did move |
| 1.5 | Raise cargo/toolchain to the newest stable | **done** — Rust **1.99.1** in `rust-toolchain.toml`, `rust-version`/`clippy.toml msrv` `1.99.0`, and nine `rustup` lines across four workflows |
| 1.6 | Raise minor library versions, build and test | **done** — `cargo update` inside semver; tokio `1.54.1` closes RUSTSEC-2026-0386; `zip` `4.6.1` → `9.2.1` closes three advisories; build and tests run (§5) |
| 1.7 | Do not break any platform | **done for what this host can measure** — no new `cfg(target_os)`, the Windows arms untouched, the pinned toolchain is the one that runs the gates (§6) |

## 2. What moved, in numbers

Measured on 2026-11-01 with `gh release list` / `gh release view` (the API's own `digest` field), not
from changelogs:

| Input | Was | Now | Evidence |
|---|---|---|---|
| sing-box | 1.14.3 | **1.14.4** | five asset digests, including the separate `darwin-amd64-legacy-macos-10.13` |
| Xray-core | 26.3.27 | **26.10.31** | five asset digests, now literal |
| zapret2 | 1.0.5.2 | **1.0.6** | archive + two `nfqws2` members + six `lua/*.lua` |
| usque | 4.2.1 | 4.2.1 | `releases/latest` |
| zapret | 72.13 | 72.13 | `releases/latest` |
| Rust | 1.98.1 | **1.99.1** | `rustup check` |

## 3. Why the Xray move was gated rather than trusted

`26.10.31` crosses the window where `sockopt.dialerProxy` regressed (XTLS/Xray-core#5993, closed *not
planned*), and that construction is what `WGx` chain nodes are built from. `docs/upstream-pinning.md`
rule 4 says an engine pin moves only with a green `just chain-check` on the new bytes, so the pin and
the gate moved together. Result in §5 — the live chain test passed on `26.10.31`.

The same bump closed the stable-release blocker `ADR-0102` recorded: Xray's digests are literal now,
and `scripts/verify-static.py` fails if a `sha256 = ""` reappears.

## 4. Changed and new files

| Path | Change |
|---|---|
| `upstream/sing-box.toml` | `1.14.4` on all five targets, digests replaced |
| `upstream/xray.toml` | `26.10.31` on all five targets, URLs replaced, **literal digests filled** |
| `upstream/zapret2.toml` | `1.0.6`; archive, both engine members and six Lua module digests replaced |
| `rust-toolchain.toml` | `1.99.1` |
| `Cargo.toml` | `rust-version` `1.99.0`; `zip` `4.6.1` → `9.2.1`; `p256` `0.13.2` → `0.14.0`, with the advisory each move closes recorded beside it |
| `clippy.toml` | `msrv` `1.99.0` |
| `.github/workflows/{ci,extended,native,release}.yml` | nine `1.98.1` → `1.99.1` |
| `Cargo.lock` | `cargo update` (semver only) |
| `tools/xtask/src/main.rs` | legacy-macOS asset literal `1.14.4`; `zip` 9's `file.name()?` |
| `scripts/verify-static.py` | legacy asset name and digest, Xray version literal, and a new "no empty Xray digest" assertion |
| `THIRD_PARTY_NOTICES` | the three shipped/fetched versions and the Xray licence URL |
| `packaging/zapret-pack/pack-v1.jsonl.deflate` | rebuilt from the fixtures so its header names `lua 1.0.6` (110275 → 110273 bytes) |
| `crates/neko-import/src/protocols/uri.rs` | the refusal names the new pins |
| `crates/neko-runtime/src/warp/register.rs` | the hand-written SEC1 encoder and its DER helpers are deleted: `p256` 0.14 writes the identical bytes, and the golden test now pins the crate's output instead of asserting it differs |
| `docs/upstream-pinning.md`, `docs/release.md`, `README.md`, the foundation handbook, the zapret runbook | the pinned versions and the closed blocker |
| `docs/adr/ADR-0179-…`, `CHANGELOG.md`, the working document | records |

`packaging/zapret-pack/lua-index.txt` is **unchanged** — regenerating it from the v1.0.6 modules produced
the same 235 functions at `lua_compat=6`, which is a finding (no strategy needs re-conversion), not a
skipped step.

## 5. Checks

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | **passed** (clean) |
| `cargo check --workspace --all-targets --locked` | **passed** — after one fix (`zip` 9's `file.name()` returns a `Result`) |
| `cargo test -p xtask --locked` | **passed** — 22 passed, 0 failed (manifest schema, pin agreement, install-script digests) |
| `cargo run -p xtask --locked -- zapret-engine --family 2 …` | **passed** — v1.0.6 fetched and digest-verified |
| `cargo run -p xtask --locked -- zapret-lua-index` / `--check` | **passed** — up to date, 235 functions, `lua_compat=6` |
| `cargo run -p xtask --locked -- zapret-pack …` / `-- zapret-pack-check` | **passed** — pack rebuilt and verified (19 strategies, 59 assets, 0 excluded) |
| `python3 scripts/verify-static.py` | **passed** — 238 passed, 0 failed, 1 warned (the pre-existing generated-cache notice) |
| `cargo test -p neko-runtime --features warp --test chain_live -- --ignored` | **passed** — 4/4: `s1`, **`s3` (finalmask beside dialerProxy on 26.10.31)**, `s5`, `s_cfg` || `just chain-check` | **passed** — `chain_live` plus `neko-tui`, `neko-api`, `neko-control` (`warp_slice` 9, `zapret_slice` 6, `layer_slice` …, `recovery_slice` 2) |
| `warp_live` (ignored, live) on `p256` 0.14 | **passed** — `registered device 0e31caad-dc89-4f06-8271-b16292fe8937 (ipv4=172.16.0.2, ipv6=2606:4700:110:…, endpoint_v4=162.159.198.2)`: Cloudflare accepted the registration and the config. Both MASQUE transports (`h3`, `h2`) then reported `Unreachable` because this network blocks the endpoint — recorded by the test as a finding (`warp-w0-findings.md` §9), not a failure |
| `cargo test --workspace --locked --no-fail-fast` | **1664 passed / 4 failed / 6 ignored** — the 4 are one environment limitation: `Can't assign requested address (os error 49)` binding `127.0.0.2` in `zapret::lan_relay` (2 tests) and its forwarder pair. **Identical in kind to the baseline** (iteration 64 recorded 10 failures; the `ps` ones did not recur here). No test that this change touched failed. |
| `cargo audit` | **4 advisories at the start, 0 at the end** — `tokio` and the three `zip` ones by `cargo update`/`zip 9`, `crypto-bigint` by `p256 0.14` (`crypto-bigint 0.7.10`, §7) |
| `cargo test -p neko-runtime --lib warp::register` | **passed** — 18 passed, 0 failed (golden SEC1 now asserts the crate's bytes equal Go's) |
| `cargo test -p neko-runtime --lib` | 480 passed / **4 failed** — the same four `127.0.0.2` `AddrNotAvailable` tests the workspace run reports; no WARP test failed |
| `cargo tree -i crypto-bigint` | `0.7.10` via `elliptic-curve 0.14.3` — the fixed line, not the advisory's `0.5.5` |

**Not run:** the live GUI / real-network product run (`just run`), the container image build
(`just zapret-ctr-build`, which is what re-checks `lua_compat` against the binary inside the image), and
the Windows/macOS release packaging. Their commands are in §8; none of them is claimed as measured.

## 6. Important decisions

* **`ADR-0179`** — the pin move, the literal Xray digests, the toolchain move, and the two advisory
  decisions; it amends `ADR-0123`'s pin half and the toolchain sentence of `ADR-0001`.
* **MSRV moves with the pin** (`1.99.0`), because a declared MSRV nothing builds is a claim, not a
  guarantee.
* **No pre-release engines**: `1.15.0-alpha.13` and Xray's 26.9.x line stay out.
* **zapret2 moves as engine + Lua + committed pack**, because `nfqws2` resolves `--lua-desync` names
  against the modules it is started with and reports nothing when a name is missing.

## 7. Not done, and why

* **`crypto-bigint` (RUSTSEC-2026-0387) is closed, not silenced.** `p256` moved to `0.14`, which pulls
  `crypto-bigint 0.7.10` (≥ 0.7.6) through `elliptic-curve 0.14`. The move changes one trait name
  (`ToEncodedPoint` → `ToSec1Point`) and, more importantly, **fixes the SEC1 encoder**: on 0.13 the
  crate omitted the `[0]` curve element Go's `x509.ParseECPrivateKey` requires, which is why this
  repository hand-wrote that DER; on 0.14 the crate's bytes equal the Go golden vector, so the
  hand-written encoder was deleted. Unit tests, the golden PKIX/SEC1 vectors and a live registration
  probe are in §5. `cargo audit` now reports **no vulnerability** for this project.
* **The two `ps`-based failures from the baseline did not recur**, so they are not re-classified here;
  what did recur is the loopback-`127.0.0.2` limitation, which is a host capability.
* **A stale metadata field:** `project.json`'s `"iteration"` is not the source of truth and was not
  touched; the documents say 67.

## 8. Commands for the maintainer

```sh
just upstream-check        # what is pinned vs latest
just sing-box && just xray # fetch and verify the two engines
just chain-check           # the gates over the new pinned bytes
just verify                # fmt, check, test, clippy
python3 scripts/verify-static.py
just zapret-ctr-build      # re-checks lua_compat inside the image
```

Manual, not run here: start the product, connect a Primary + one AUX in chain mode through the new
engines, and restore a snapshot with a TUN — the three paths the chain gates describe but cannot
exercise as a UI.

## 9. What matters for the next iteration

1. **The pin and its gate move together.** `chain-check` is not a formality for Xray; it is why the
   `26.10.31` move is admissible at all.
2. **Every version literal outside the manifests is a trap.** `verify-static.py` and the `xtask` test
   caught nothing this time because they were edited with the manifests — that is the intended order.
3. **The committed strategy pack records the zapret2 version it was built against.** A zapret2 bump
   without `just zapret-pack-build` fails `verify-static.py` on the pack/Lua agreement.
4. **The toolchain pin is one line; the workflows are nine.** A bump that edits only
   `rust-toolchain.toml` builds CI with another compiler.
5. Next free ADR number: **0180** (`ADR-0177` and `ADR-0178` are referenced from `Cargo.toml` and
   `scripts/lib/toolchain.sh` but have no files in `docs/adr/` — a documentation gap to close).

---

## 10. Round 3 — the container exit, rebuilt from a clean image

Asked after §8: stop and remove the zapret container, rebuild the ecosystem through the `just` recipe,
and check that the updated strategies all work; and check the plugin Cargo trees in the InkVault tree.

### 10.1 What was found

No `nekotui-zapret-exit-*` container existed, running or stopped (`docker ps -a`), and the product
agreed: `nekotui zapret exit status` → `exits none`. The **image** was the stale half — `zapret-ctr-doctor`
reported `image: nekotui-zapret-exit:latest exists but carries no stamp from this script`, built three
weeks earlier. It was deleted, which is the clean slate this task is about. The `nekotui-dns` container
(AdGuard Home) is a different subsystem and was left running untouched.

### 10.2 What was done

- `just zapret-ctr-doctor` — carrier docker 29.5.2/aarch64, L3 forwarding **confirmed**, daemon reached
  the registry.
- `docker rmi nekotui-zapret-exit:latest`.
- `just zapret-ctr-setup` — **EXIT=0**: fetch (zapret 72.13, zapret2 1.0.6), image build with the
  in-image `lua_compat 6` banner check, then `import` (22) → `pack-install` (19) → `import-suppliers`
  (149) → `pack-install-zapretgui` (2) → status.
- `just zapret-ctr-setup dev` — the same four suppliers into an **empty** home: the identical 192.

### 10.3 Checks

| Check | Result |
|---|---|
| `zapret-ctr-status` | image stamped; `nfqws 75fc3d63…`, `sing-box b4e94e71…`; exits none; no host rule |
| image inventory | `nfqws`, `nfqws2` + 6 Lua modules, `sing-box`, `entrypoint.sh` |
| in-image versions | `nfqws v72.13`, `nfqws2 v1.0.6 (lua_compat_ver 6)`, `sing-box 1.14.4` |
| packaged catalog | **192 strategies** (171 `nfqws` + 21 `nfqws2`) |
| fresh `dev` catalog | **192** (22 + 19 + 149 + 2) — a real from-scratch install |
| z1 exit up | `nfqws` bound queue 200, SOCKS `127.0.0.1:2081` |
| z2 exit up | `nfqws2` + LuaJIT bound queue 200, SOCKS `127.0.0.1:2082` |
| `exit down --all` | both removed; "the netns died with the container" — no rule, no process |
| `scripts/test-zapret-entrypoint.sh` | **18 checks, all passed** |

### 10.4 Not done

- No traffic was routed through an exit (that is the rate-limited `zapret test` live probe, a deliberate
  run rather than a build verification).
- The `h3`/`h2` MASQUE transport remains unreachable on this network (unchanged from §8).

### 10.5 The InkVault plugin trees

The second half of the question belongs to the other repository and is recorded there
(`docs/iteration_reports/inkvault-iteration-107-report.md` §Round 2, `ADR-0233`): four different
compiler literals, a `wasm32-wasip2` target installed on the wrong toolchain, four workflows still
installing `1.98.0`, a failing `source-audit.sh` guard, and `wit-bindgen` two releases behind —
all repaired and verified (tests, builds, `wasm-tools validate`, host instantiation, `cargo audit` 0).
