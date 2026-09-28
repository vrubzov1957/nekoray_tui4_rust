# ADR-0028: The zapret engine is fetched from pinned upstream releases, never compiled locally

Status: Accepted
Date: 2026-09-26

## Context

Zapret Handbook §22.1 describes three vendoring modes, one per platform: Windows fetches a pinned release
asset, Linux builds from source in CI (`make -C nfq`), macOS builds from source (`go build`,
`CGO_ENABLED=0`). §12.2 adds that the Linux engine's privileges are granted by the ADR-0014 mechanism —
a private `setcap` copy — parameterised by binary instead of hard-coding the sing-box path.

Two things were unresolved by that text, and both block Bootstrap Z3, whose exit criterion is that
activating an IR strategy on Linux really brings up `nfqws`:

1. **"Build from source" is not a plan, it is a prerequisite list.** `nfq/Makefile` links
   `-lz -lnetfilter_queue -lnfnetlink -lmnl` and compiles with `-flto=auto`, which is GCC-only. A
   source build therefore needs gcc, make, zlib, and the libnetfilter_queue, libnfnetlink and libmnl
   development headers on the user's machine. Upstream's own `install_prereq.sh` cannot be delegated to:
   it requires root, sources eight helpers from `common/`, and runs an interactive firewall-type dialog.
   "Turnkey" would mean us writing and maintaining a per-distribution package installer.
2. **Nobody had checked what upstream actually publishes.** The handbook's split was written as if no
   prebuilt Linux engine existed.

This ADR records what was measured, and the decision that follows from it.

### What upstream actually publishes (measured, not assumed)

| Rust target | Engine file(s) | Source | Form |
|---|---|---|---|
| `x86_64-unknown-linux-gnu` | `nfqws` | `bol-van/zapret` v72.13, `binaries/linux-x86_64/nfqws` | static ELF |
| `aarch64-unknown-linux-gnu` | `nfqws` | `bol-van/zapret` v72.13, `binaries/linux-arm64/nfqws` | static ELF |
| `x86_64-pc-windows-msvc` | `winws.exe`, `WinDivert.dll`, `WinDivert64.sys`, `cygwin1.dll` | `bol-van/zapret` v72.13, `binaries/windows-x86_64/*` | PE / driver / DLLs |
| `aarch64-apple-darwin` | `zapretd`, `zaprctl` | `naladwepo/zapret-for-mac` v0.2.0 | Mach-O arm64 |
| `x86_64-apple-darwin` | — | none published | — |

Four measured facts decide the question:

* **The Linux engines are statically linked.** `file` reports `ELF 64-bit LSB executable, x86-64,
  version 1 (SYSV), statically linked` (and the same for aarch64). There is no glibc/musl matrix and no
  runtime package to depend on; one file works on every distribution.
* **Every engine file's digest is independently published.** bol-van ships a `sha256sum.txt` release
  asset that is separate from the archive. All six file digests we pin were cross-checked against it and
  matched, so a fetched engine is verified against two independent artefacts rather than one.
* **`bol-van/zapret` ships no licence file at all** — the repository has no `LICENSE`, no `README` at the
  root, and GitHub detects no licence for it. The MIT grant relied on here is the one the redistribution
  notices assert, naming bol-van's copyright.
* **`binaries/mac64/` contains `tpws` but no packet engine.** There is no Darwin `nfqws`/`dvtws` to
  fetch, which is why macOS takes its engine from `zapret-for-mac` (§12.3) rather than from bol-van.

## Decision

**Every zapret engine is fetched from a pinned upstream release. Nothing is compiled as part of the
product, and no source-build fallback is shipped.**

1. `upstream/zapret.toml` pins bol-van v72.13 for the two Linux targets and the Windows bundle;
   `upstream/zapret-for-mac.toml` pins zapret-for-mac v0.2.0 for arm64 macOS.
2. Every engine **file** carries its own digest, not just the archive that carried it. The archive pin
   proves what was downloaded; the per-file pin names the exact bytes that will later run with
   `CAP_NET_ADMIN` or Administrator. `extract_members` verifies each file as it lands.
3. `xtask zapret-engine --target <triple>` is the single entry point, and the platform picks the
   upstream. `just zapret-dev-engines` fetches for the host; the three `zapret-dev-engines-<platform>`
   recipes are explicit.
4. **Windows takes its engine from bol-van, not from Flowseal.** Flowseal's distribution contains the
   same four files byte for byte (sizes 223232 / 47616 / 94144 / 2954293 and matching digests), so
   fetching them from the copyright holder removes a trust hop. Flowseal's archive remains the source of
   the `.bat` golden fixtures (Z1) and is unaffected by this decision.
5. The version-banner probe is **skipped** where a per-file digest exists. A content digest establishes
   identity far more strongly than parsing a banner, and `nfqws` prints one of two banner shapes
   depending on how it was built (`github version <n>` when built with the release stamps, otherwise
   `self-built version <date> <time>`), so the probe would be testing the build stamp rather than the
   download. sing-box and Xray keep the probe, which is the behaviour the static verifier asserts.
6. macOS on Intel is **unavailable**, not broken: there is no `x86_64-apple-darwin` entry, so the
   resolver reports the engine as absent. That is the same shape §12.4 already uses for Windows on
   ARM64, and it is what lets §9.3 step 4 distinguish "refuse a `RawRequired` strategy" from "warn about
   a `RawSupported` one" without inventing an error for a machine that simply has no engine.

## Consequences

**Gained.** `just zapret-dev-engines-linux` installs a working engine with no C toolchain, no cmake, no
development headers and nothing installed on the user's machine — which is what "turnkey" has to mean if
it is to mean anything. The product never redistributes an engine, so the licensing question for a binary
whose upstream ships no licence file stays between the user and upstream. Two-level digest pinning makes
a tampered or swapped engine fail the fetch rather than start privileged.

**Paid.** The fetched Linux binaries are **UPX-packed** (`UPX!` in the header, no readable strings), so
the code that runs as root is not inspectable and the packer stub is an extra layer to trust. This is the
real cost of the decision and it is accepted deliberately: the alternative was requiring a compiler
toolchain on every user's machine, and the digests still pin the exact bytes. A user who wants to audit
the engine can build it themselves with `make -C nfq` from the same pinned tarball — we simply do not
ship half an installer for a path nothing depends on. Also paid: no engine for `riscv64` or any other
target bol-van does not publish, and an ~8 MB download the first time.

**Deviations recorded.**

* From **§22.1**: "Linux build from source in CI" is replaced by a fetch, on the measured grounds above.
  The engine files and digests are pinned, so reproducibility is preserved; what changes is where the
  compilation happened.
* From **§20.1's tree**: the engine lands in `target/nekotui-tools/bin/` at build time (the existing
  `fetch_upstream` location for sing-box and Xray) rather than being vendored into `bin/` at the
  repository level. Packaging into the release bundle is unchanged and remains `xtask package`.

**Not decided here.** The **proxy tier** (§11.6) gains a concrete basis from this survey: bol-van ships
`tpws`, the proxy-tier engine, for `linux-x86_64`, `linux-arm64`, `windows-x86_64` and `mac64` — so the
`ProxyEngineSupervisor` placeholder has a real implementation path when §2.2's `ProxyOnly` strategies
arrive. No pin is added for it now, because nothing selects it yet.
