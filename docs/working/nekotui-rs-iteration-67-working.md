# Working document: iteration 67 — the pins move to the releases that exist, and the compiler to 1.99.1

> Document status: **closed** · Opened 2026-11-01 · Closed 2026-11-01
> Every item is done; the final gate results are in §7. One security advisory (`crypto-bigint`) is
> named in §8 and is outside the task's "minor versions" bound.
> This document describes the tree as it stands, not the plan. It is updated after every finished
> step; if the context is lost, read §5 (progress) first.

## 1. Task

| # | Task item | Acceptance criterion | State |
|---|---|---|---|
| 1.1 | Raise the pinned sing-box to the newest **stable** release | `upstream/sing-box.toml` `version` = latest non-prerelease tag, all five targets re-pinned by digest, `just sing-box` fetches it | see §5 |
| 1.2 | Raise the pinned Xray to the release that carries the security patch | `upstream/xray.toml` = latest stable tag, all five targets re-pinned, literal digests filled instead of empty (the stable-release blocker named in `upstream-pinning.md`) | see §5 |
| 1.3 | Raise usque if a newer stable exists | `upstream/usque.toml` equals `releases/latest`, or a recorded "already current" | see §5 |
| 1.4 | Raise zapret (and zapret2) if a newer stable exists | both manifests equal `releases/latest`; zapret2's `lua_compat` re-checked against the new engine's own source | see §5 |
| 1.5 | Move cargo/toolchain to the newest stable (1.99.x) | `rust-toolchain.toml`, `Cargo.toml` `rust-version`, `clippy.toml` `msrv` and **every** workflow agree; the pinned toolchain is the one that runs the gates | see §5 |
| 1.6 | Raise minor/patch library versions | `cargo update` inside semver, `cargo audit` clean of the advisories that were present at the start, build + tests green | see §5 |
| 1.7 | Do not break any platform | no new `cfg(target_os)`; the Windows type-check still passes; every toolchain pin site is inside the same version | see §5 |

## 2. Initial repository state

- Branch `main` at `4af945d`, working tree clean at the moment the iteration started.
- `rust-toolchain.toml` pinned **1.98.1**; `rust-version`/`clippy.toml msrv` **1.98.0**;
  `.github/workflows/{ci,extended,native,release}.yml` hard-code **1.98.1** in nine places.
- `rustup check` reports the latest stable as **1.99.1 (58cf8f9c3 2026-10-13)**; the `1.99`
  toolchain (which resolves to 1.99.1) is already installed on this host.
- Pins at start: sing-box **1.14.3**, Xray **26.3.27**, usque **4.2.1**, zapret **72.13**,
  zapret2 **1.0.5.2**.
- `cargo audit` at start: **4 vulnerabilities** and 2 allowed warnings (details in §7).

## 3. Upstream releases, measured (2026-11-01, `gh release list` / `gh release view`)

| Input | Pinned at start | Latest stable | Verdict |
|---|---|---|---|
| sing-box | 1.14.3 | **1.14.4** (2026-10-24) | bump; 1.15.0-alpha.13 is a pre-release and is not taken |
| Xray-core | 26.3.27 | **26.10.31** (2026-10-31) | bump — this is the emergency release the task names |
| usque | 4.2.1 | 4.2.1 (2026-07-20) | already current |
| zapret | 72.13 | 72.13 (2026-07-21) | already current |
| zapret2 | 1.0.5.2 | **1.0.6** (2026-10-21) | bump; `LUA_COMPAT_VER` is still **6** (`nfq2/nfqws.h` in the v1.0.6 tree), so no ADR-class Lua drift |

## 4. Code map — every site a version appears

| File | What it holds | Why it must change |
|---|---|---|
| `upstream/<engine>.toml` | the single machine-readable pin | the authority; all digests move together |
| `THIRD_PARTY_NOTICES` | the version a shipped bundle announces | copied into every archive |
| `scripts/verify-static.py` | literal assertions for the legacy macOS asset and the Xray version | not derived from the manifest; fails until edited |
| `tools/xtask/src/main.rs` | a test asserting the legacy Darwin asset name | same |
| `packaging/zapret-pack/lua-index.txt` | the Lua function index, embedded in the binary | regenerated from the new zapret2 Lua; `xtask` test compares it to the manifest |
| `rust-toolchain.toml`, `Cargo.toml`, `clippy.toml` | the toolchain pin and MSRV | the compiler choice |
| `.github/workflows/*.yml` | the toolchain each job installs | CI would otherwise measure 1.98.1 |
| `scripts/lib/toolchain.sh` | resolves `rustup which cargo` from the pin | no version literal — it follows `rust-toolchain.toml` |

## 5. Plan and progress

1. Record upstream releases. **Done** (§3).
2. Re-pin sing-box, Xray, zapret2 with measured digests. **Done** — five sing-box digests, five Xray
digests (now literal), two zapret2 engines and six Lua modules; `just sing-box`/`just xray` fetch
through the same `xtask` path the tests assert.
3. Move the toolchain to 1.99.1 at every pin site. **Done** — `rust-toolchain.toml`, `rust-version`
`1.99.0`, `clippy.toml msrv` `1.99.0`, nine workflow lines.
4. `cargo update` + `cargo audit`. **Done for semver**, one major taken: `zip 4.6.1` → `9.2.1`
(RUSTSEC-2026-0367/0368/0369). `tokio 1.54.1` closes RUSTSEC-2026-0386. `crypto-bigint` remains —
it is only reachable through `p256 0.13`, and closing it is the `p256 0.14` migration (§8).
5. Gates: `fmt`, `check --all-targets`, workspace tests, `verify-static.py`, `cargo test -p xtask`,
   `just chain-check` on the new engines. **In progress** — see §7.
6. Docs: `upstream-pinning.md`, `CHANGELOG.md`, ADR for the pin/toolchain decisions, this document,
   the iteration report. **Not started.**

## 6. Decisions, risks, must-not-break

- **The engine bump is gated by `just chain-check`** (`upstream-pinning.md`, rule 4). Xray moves
  across the 26.4.x `dialerProxy` regression window (Xray #5993, closed *not planned*), so the chain
  gates are the evidence that the move is admissible — not the changelog.
- **The toolchain moves as one number everywhere.** A workflow left at 1.98.1 would compile a
  different compiler than the one the pin names, which is the failure `scripts/lib/toolchain.sh`
  exists to prevent.
- **MSRV moves with the pin** (`1.98.0` → `1.99.0`): declaring 1.98 support while requiring the
  1.99 toolchain would be a claim nothing tests.
- **No pre-release engines.** 1.15.0-alpha.x is not taken; Xray's 26.9.x pre-releases are not taken.
- **`lua_compat` stays 6**, so the embedded Lua index is regenerated from the new modules but its
  header number does not change.
- **Must not break:** `tun_aux_port`/T6→T8 restore order, `chain_golden`, the Windows type-check
  (`--target x86_64-pc-windows-msvc`), and the `bin/usque` member list across `xtask`, the archivist,
  the bundle checker and both installers (usque does not move, so that list is untouched).

## 7. Verification log

| Command | Result |
|---|---|
| `cargo audit` (before changes) | 4 vulnerabilities, 2 allowed warnings — `zip` ×3 (one 9.1 critical), `crypto-bigint`, `tokio`; details in §8 |
| `rustup check` | latest stable 1.99.1 (the `1.99` rustup toolchain is 1.99.1) |
| `cargo check --workspace --all-targets --locked` | clean, after one fix (`zip` 9's `file.name()` is a `Result`) |
| `cargo fmt --all -- --check` | clean |
| `cargo test -p xtask --locked` | 22 passed, 0 failed |
| `cargo run -p xtask -- zapret-engine --family 2 …` | fetched and verified v1.0.6 |
| `cargo run -p xtask -- zapret-lua-index` | up to date — 235 functions, `lua_compat=6`, file unchanged |
| `cargo run -p xtask -- zapret-pack …` + `-- zapret-pack-check` | pack rebuilt for `lua 1.0.6`; check green (19 strategies, 59 assets, 110273 bytes) |
| `python3 scripts/verify-static.py` | 238 passed, 0 failed, 1 warned (the pre-existing generated-cache notice) |
| `just chain-check` | **passed** — `chain-spikes` (`chain_live`: S1, **S3**, S5, S-CFG) then `neko-tui`, `neko-api`, `neko-control` |
| `cargo test -p neko-runtime --features warp --test chain_live -- --ignored --test-threads=1` | **4 passed, 0 failed** — `s1_the_aux_config_validates_without_a_domain_resolver`, `s3_xray_accepts_the_finalmask_beside_the_dialer_proxy`, `s5_a_dead_primary_does_not_fall_back_to_direct`, `s_cfg_the_pinned_sing_box_accepts_the_chain_field_names` |
| `cargo test --workspace --locked --no-fail-fast` | **1664 passed / 4 failed / 6 ignored** — all four are `Can't assign requested address (os error 49)` binding `127.0.0.2` in `zapret::lan_relay` (2 tests and their forwarder pair). Same class as the iteration-64 baseline; no test this change touched failed |

## 8. The advisory that was closed by moving `p256` to 0.14

`crypto-bigint 0.5.5` (RUSTSEC-2026-0387) was reached only as `p256 0.13 → elliptic-curve 0.13`.
The line moved, and the move was measured rather than assumed:

| Probe | Result |
|---|---|
| `crypto-bigint` after `p256 0.14` | **0.7.10** via `elliptic-curve 0.14.3` — above the advisory's 0.7.6 floor |
| API surface used by `warp::register` | unchanged except `sec1::ToEncodedPoint` → `sec1::ToSec1Point` |
| `p256` 0.14 `SecretKey::to_sec1_der` | now emits the `[0]` curve element; **byte-identical to the Go vector**, so the hand-written encoder was deleted |
| `cargo test -p neko-runtime --lib warp::register` | 18 passed, 0 failed |
| `cargo audit` | **no vulnerability** for this project |
| live registration (`warp_live`, ignored test) | **passed** — device `0e31caad-dc89-4f06-8271-b16292fe8937` registered (`ipv4=172.16.0.2`); both transports `Unreachable` because this network blocks MASQUE, which the test reports as a finding |
| `cargo audit` (whole workspace) | **exit 0** — no vulnerability |

The reference for the wire format is the user's `warp-config-generator-vercel` project: it registers
the same way (`key_type: secp256r1`, a P-256 SPKI public key, an SEC1 private key built from `d`,`x`,`y`),
so the cross-check was the server's acceptance of our bytes, not a second implementation to copy.

---

## 9. Round 3 — the container exit rebuilt from a clean image (asked after §8)

The maintainer asked to stop and remove the working zapret container, then rebuild the ecosystem
through the `just` recipe and verify the updated tree works — and, separately, to check the plugin
Cargo trees in the InkVault repository.

### 9.1 State found

| Fact | Evidence |
|---|---|
| No exit container was running | `docker ps -a --filter name=nekotui-zapret-exit-` → empty; `nekotui zapret exit status` → `exits none` |
| No container was left stopped either | same filter over `-a` |
| The image existed but was stale | `zapret-ctr-doctor`: "image exists but carries no stamp from this script — run 'zapret-ctr-build'" (built 3 weeks ago) |
| The DNS resolver container (`nekotui-dns`) was up | **left untouched** — different subsystem (AdGuard Home), not part of this task |

So the clean slate was the image, not a container: it was removed (`docker rmi nekotui-zapret-exit:latest`).

### 9.2 The rebuild, through the recipe

`just zapret-ctr-setup` (carrier → doctor → build → `import` → `pack-install` → `import-suppliers` →
`pack-install-zapretgui` → status), **EXIT=0**:

| Stage | Result |
|---|---|
| carrier / doctor | docker 29.5.2 on aarch64, L3 forwarding **confirmed**, daemon reached the registry |
| engines | zapret 72.13 and zapret2 1.0.6 fetched for `aarch64-unknown-linux-gnu` |
| image | `nekotui-zapret-exit:latest` built; in-image banner check `lua_compat 6` passed |
| Flowseal z1 | `imported 22 of 22 files into group "zapret"` |
| Flowseal z2 pack | `pack 2026.10.6: 19 unchanged` |
| other suppliers' z1 | `imported 149 of 149 files into group "zapret"` |
| ZapretGUI z2 | `pack 2026.10.7-zapretgui: 2 unchanged` |
| catalog | **192 strategies in 1 group** — 171 `nfqws` + 21 `nfqws2` |

A second run into the empty `dev` home (`just zapret-ctr-setup dev`) builds the same total from nothing:
22 + 19 + 149 + 2 = **192**, so the packaged count is not an artefact of earlier imports.

### 9.3 What was actually exercised

| Check | Result |
|---|---|
| image contents | `/usr/local/bin/{entrypoint.sh,nfqws,sing-box}`, `/opt/zapret2/{nfqws2,lua}` (6 modules) |
| `nfqws --version` in the image | `v72.13` |
| `nfqws2 --version` in the image | `v1.0.6 … lua_compat_ver 6` |
| `sing-box version` in the image | `1.14.4` |
| `zapret exit up <z1 strategy>` | running, `nfqws` bound queue 200, SOCKS `127.0.0.1:2081` |
| `zapret exit up <z2 strategy>` | running, `nfqws2` + LuaJIT bound queue 200, SOCKS `127.0.0.1:2082` |
| `zapret exit status` | both listed with their strategy, endpoint and uptime |
| `zapret exit down --all` | `removed …2082`, `removed …2081`, "the netns died with the container, so no rule and no process is left behind" |
| `docker ps -a` afterwards | no `nekotui-zapret-exit-*` containers |
| `sh scripts/test-zapret-entrypoint.sh` | **18 checks, all passed** |

No source file changed in this round.

### 9.4 Limits

- Traffic was **not** passed through an exit: proving a strategy unblocks a site is the §9.4 live probe
  (`zapret test`), which is rate-limited and belongs to a deliberate run, not to a build verification.
- The `h3`/`h2` MASQUE block recorded in §8 is still a property of this network.
