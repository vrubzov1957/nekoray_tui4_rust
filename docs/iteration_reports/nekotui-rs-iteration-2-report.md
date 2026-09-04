# nekotui-rs — iteration 2 report

**Status: PARTIAL**

**Project:** `nekotui-rs`  
**Iteration:** 2  
**Primary baseline:** `tui4_v1.zip`  
**Architecture authority:** `docs/architecture/implementation-foundation-handbook-v1.md`  
**Behavioral reference:** supplied Go `nekotui(2).zip`  
**UX reference:** supplied `nekotui.png` screenshot  
**Failure evidence:** `t4-v1-fail.md`

## 1. Input roles / baseline discipline

- `tui4_v1.zip` — **primary baseline**. All source edits in this iteration were made from a fresh extraction of this archive.
- `t4-v1-fail.md` — **diagnostic evidence** from a native developer run. The log names `neko-control v0.1.2`, while the supplied baseline workspace declares `0.1.1`; no unsupplied local 0.1.2 tree was inferred or merged.
- `docs/architecture/implementation-foundation-handbook-v1.md` — **normative architecture constitution**. The separately supplied handbook has the same SHA-256 as the repository copy.
- `docs/research/foundation-research-v1.md` — **secondary research/reference**. The separately supplied research document has the same SHA-256 as the repository copy.
- `nekotui(2).zip` — **behavioral reference only**. It was used to confirm observable importer behavior/hotkey/product semantics, not as an architectural template.
- `nekotui.png` — **visual reference only**. No pixel/golden acceptance is claimed in this environment because the Rust TUI could not be run here.

## 2. What was done

### 2.1 Native startup blocker from `j run`

Fixed the `tokio::spawn` `!Send` error in the runtime event bridge. The old code kept `tokio::sync::watch::Ref<RuntimeSnapshot>` alive inside the argument expression of an awaited EventHub send. The new code clones the `RuntimeSnapshot` into an owned value before `.await`, so the non-`Send` watch guard does not cross the suspension point.

This is a root-cause concurrency fix and preserves the handbook rule that background tasks publish immutable snapshots while the runtime/UI owners remain explicit.

### 2.2 Import failures from `j dev`

The five reported parser/test failures were traced to two independent root causes plus an insufficient terminal sanitizer.

1. **VLESS mixed-text extraction was split by the embedded `ss://` suffix.** The Rust candidate extractor searched every scheme at every substring position; `vless://` contains `ss://` as its final substring, so a VLESS URI could be split into two invalid candidates. The Go behavioral reference uses a word-boundary URI matcher. The Rust clean reimplementation now accepts a scheme only at a word boundary and has a regression test for this exact case.
2. **Reality repair warnings were swallowed by premature parser inference.** `parse_tls_fields` previously changed TLS/Reality mode before the normalizer, which made `repair_reality_inferred` impossible to observe. The parser now preserves TLS/Reality evidence, while the normalizer owns the semantic repair and emits the stable warning code. Missing VLESS/VMess port selection still uses TLS evidence so malformed-but-unambiguous Reality/TLS inputs choose 443 rather than an unsafe port 80.
3. **Terminal escape removal stripped only control bytes, not whole escape sequences.** This could leave visible payload such as `[31m` and could turn removed bidi controls into extra spaces. The sanitizer now consumes CSI, OSC and control-string escape sequences, removes C1 variants and bidi overrides, and collapses only real whitespace. Tests cover CSI/OSC/C1/bidi behavior.

The VLESS split fix also restores the path that produces `repair_fingerprint_randomized`, so the existing Reality fixture can reach the normalizer instead of failing before parse.

### 2.3 Reported warnings

- Reused `neko-import::container::{decode_base64_text, decode_wrapped_scheme}` from the actual import pipeline instead of duplicating Base64 decoding, eliminating the reported dead-code warnings and keeping one decoding primitive.
- Scoped `systemd_escape_path` to Linux so it is not dead code on macOS.
- Added WireGuard URI detection so the importer reports it explicitly as unsupported instead of silently dropping it. This follows the handbook: detect/preserve diagnostics, but do not invent a runtime-supported `ServerSpec` for WireGuard in MVP scope.

### 2.4 Toolchain / lockfile consistency

- Workspace `rust-version` / Clippy MSRV is `1.98.0` so the current Homebrew Rust 1.98.0 developer toolchain can compile the project. The rustup/CI preferred toolchain remains pinned to `1.98.1` per the handbook; this is an MSRV compatibility adjustment, not a release-toolchain policy change.
- `just setup` no longer mutates `Cargo.lock` as a side effect. It treats the committed lock as authoritative and verifies with `--locked`.
- Run/xtask/package/bench/doc recipes were made consistently lockfile-respecting where Cargo dependency resolution is involved.

### 2.5 CI skeleton restored

The supplied baseline had no `.github/workflows` directory even though the handbook and repository static verifier require CI scaffolding. Added:

- `ci.yml` — fmt/check/clippy/test/doc/static/cargo-deny;
- `native.yml` — Linux/macOS/Windows hosted check/test smoke;
- `nightly.yml` — parser/store checks, deterministic 100k perf fixture generation, release build;
- `fuzz.yml` — scheduled parser malformed-input regression/robustness smoke;
- `release.yml` — tag/manual native release-build preflight.

No third-party `uses:` action is referenced in these skeletons, so the handbook rule against floating GitHub Action tags is not weakened. Full five-target packaging, signing/notarization and a real `cargo-fuzz` target are still release-hardening work and are not claimed complete.

### 2.6 Documentation

README/CHANGELOG were updated to describe iteration 2, the immutable lockfile workflow, the concrete native failures addressed here, and the remaining stable-release gates without claiming unrun checks as passed.


### 2.7 Native follow-up from the first iteration-2 archive

A developer reran `j dev` on macOS/Homebrew Rust 1.98.0 after the first iteration-2 artifact. `cargo fmt --all -- --check` completed, but the targeted test build stopped in `neko-import` before tests could run:

- `finish_draft` called `.ok()` on `crate::export::canonical_uri(...)`, but `canonical_uri` already returns `Option<String>`. This was a source-level type error introduced while wiring canonical URI export. The fix is to assign the returned `Option<String>` directly; no error is being discarded and no behavior is changed. A unit regression now asserts that a normal SOCKS draft retains its canonical URI.
- `structured.rs` still imported `parse_vmess_object` after the parser refactor, producing an `unused_imports` warning. The stale import is removed.
- The local developer baseline is Homebrew Rust 1.98.0, where 1.98.1 is not yet available through that package channel. The workspace and Clippy MSRV are therefore 1.98.0. The existing `rust-toolchain.toml` and CI rustup lanes remain on 1.98.1, preserving the handbook's preferred toolchain while allowing the current Brew compiler as a supported minimum.

Because this artifact environment still has no Rust toolchain, the corrected source has not been recompiled here. The next native command remains `j dev`; any subsequent compiler/test output should be treated as the next evidence rather than assuming the build is clean after this front-most error.

## 3. Changed / new files

| Path | Change / reason |
|---|---|
| `Cargo.toml` | set Cargo MSRV to Rust 1.98.0 for the current Homebrew developer baseline while retaining 1.98.1 as the preferred rustup/CI toolchain |
| `clippy.toml` | align Clippy MSRV with Cargo MSRV 1.98.0 |
| `justfile` | immutable committed lockfile; add/normalize `--locked` on Cargo run/xtask/package/bench/doc paths |
| `crates/neko-control/src/app.rs` | drop `watch::Ref` before awaited EventHub send; fix `tokio::spawn` Send requirement |
| `crates/neko-platform/src/service.rs` | compile Linux-only `systemd_escape_path` only on Linux |
| `crates/neko-import/src/lib.rs` | shared Base64 helpers; word-boundary URI extraction; WireGuard diagnostics; regression tests |
| `crates/neko-import/src/detector.rs` | recognize WireGuard as an explicit URI/mixed-text candidate |
| `crates/neko-import/src/protocols/uri.rs` | preserve TLS/Reality evidence for normalizer-owned repair; evidence-aware default VLESS port |
| `crates/neko-import/src/normalize.rs` | CSI/OSC/control-string/C1/bidi-safe terminal sanitizer + tests; fix invalid `Option::ok()` on `canonical_uri`; add regression coverage |
| `crates/neko-import/src/structured.rs` | remove native-build-reported unused `parse_vmess_object` import |
| `.github/workflows/ci.yml` | primary PR/source validation skeleton |
| `.github/workflows/native.yml` | hosted Linux/macOS/Windows smoke matrix |
| `.github/workflows/nightly.yml` | scheduled parser/store/100k/release-build validation |
| `.github/workflows/fuzz.yml` | scheduled parser robustness regression smoke |
| `.github/workflows/release.yml` | native tag/manual release-build preflight |
| `README.md` | iteration-2 state, correct lockfile/setup behavior and current limitations |
| `CHANGELOG.md` | iteration-2 unreleased entry |
| `docs/iteration_reports/nekotui-rs-iteration-2-report.md` | this report, also shipped in the result archive |

No dependency family, runtime topology, database model, daemon transport or UI ownership model was changed.

## 4. Important architectural decisions

No new ADR was required. The changes deliberately stay within existing accepted handbook/ADR boundaries.

- **Parser repair ownership remains centralized in the normalizer.** Parsing records evidence; semantic inference/repair emits stable warning codes in one place. This avoids silent compatibility behavior and fixed the missing `repair_reality_inferred` warning at its root.
- **Mixed-text extraction matches behavioral boundaries, not Go implementation structure.** A word-boundary rule reproduces the observable reference behavior while remaining a Rust-native parser design.
- **Terminal safety strips complete escape protocols.** Removing only ESC/control bytes is insufficient because it leaves attacker-controlled printable escape payload in the TUI. CSI/OSC/control-string payload is now discarded as a unit.
- **WireGuard stays diagnostic-only.** It is detected as a compatibility input but remains runtime unsupported, exactly as the handbook permits.
- **`Cargo.lock` is an invariant, not setup output.** Developer and CI paths use the repository lock rather than regenerating it implicitly.
- **CI skeleton avoids unpinned actions.** The workflows use runner tools directly; this keeps the handbook supply-chain invariant while a later release-hardening iteration can add SHA-pinned actions where useful.

## 5. Checks

### Executed in this artifact environment

| Command | Status | Result / reason |
|---|---|---|
| `python3 scripts/verify-static.py` | **passed** | 20 passed, 0 failed; includes TOML/workflow parse, bounded queues/rings, visible-row invariant, summary/spec SQL separation, migration/index checks and a 100k SQLite smoke |
| `python3 -m py_compile scripts/verify-static.py` | **passed** | verifier syntax valid |
| `sh -n scripts/install.sh` | **passed** | POSIX shell syntax valid |
| host Python parse of repository TOML + workflow YAML | **passed** | all parsed successfully |
| 100k compact SQLite query inside static verifier | **passed / informational timing** | row count/query-plan invariant passed; ~272 ms in this artifact container, **not** a release performance acceptance result |

### Native Rust / product checks

The user supplied a native macOS/Homebrew Rust 1.98.0 rerun of the first iteration-2 artifact: `cargo fmt --all -- --check` completed, then `cargo test -p neko-domain -p neko-import -p neko-store --locked` **failed during compilation** on the invalid `Option::ok()` call and also reported the stale `parse_vmess_object` import. Those two findings are fixed in this updated artifact. They are not counted as passed because the corrected tree has not yet been rerun natively.

The artifact environment contains **no `rustc`, `cargo`, `rustup`, `just`, `cargo-deny`, PowerShell or native target SDKs**. Therefore the corrected-tree Rust checks below are **not-run**, not passed:

| Command | Status | Reason |
|---|---|---|
| `cargo fmt --all -- --check` | **not-run** | Rust toolchain unavailable |
| `cargo check --workspace --all-targets --locked` | **not-run** | Cargo unavailable |
| `cargo test -p neko-domain -p neko-import -p neko-store --locked` | **not-run** | Cargo unavailable; this is the direct rerun needed for `t4-v1-fail.md` |
| `cargo test --workspace --locked` | **not-run** | Cargo unavailable |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **not-run** | Cargo/Clippy unavailable |
| `cargo deny check` | **not-run** | cargo-deny unavailable |
| `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked` | **not-run** | Cargo unavailable |
| `cargo run -p xtask --locked -- sing-box` | **not-run** | Cargo unavailable; no current iteration host sing-box fetch/check |
| real generated-config `sing-box check` | **not-run** | Rust xtask/pinned binary not produced in this environment |
| `just run` / `just dev` / TUI manual screenshot verification | **not-run** | Rust/Just/interactive native environment unavailable |
| Linux/macOS/Windows privileged/native smoke | **not-run** | target OS/elevation environments unavailable |

The baseline native run in `t4-v1-fail.md` is recorded as **failed baseline evidence**, not as a current-result check.

## 6. Exact build / run / verification commands

Run on the developer machine from the repository root (Homebrew Rust 1.98.0 is accepted by the workspace MSRV):

```sh
just setup
just dev
```

The most important first rerun, because it directly covers the reported failures:

```sh
cargo fmt --all -- --check
cargo test -p neko-domain -p neko-import -p neko-store --locked
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
```

Then the full non-privileged gate:

```sh
just verify-fast
just test-parser
just test-store
just test-golden
just test-e2e
just deny
just sing-box-check
```

Interactive embedded / auto mode:

```sh
just run-embedded
# or
just run
```

Daemon parity:

```sh
just run-daemon
# second terminal
just run-remote
```

Large-list smoke:

```sh
just bench-large
```

Static supplemental verifier:

```sh
python3 scripts/verify-static.py
```

## 7. Manual verification checklist

After native compile/tests pass:

1. Run `just run-embedded` in a wide terminal close to the supplied 185x46 reference and compare hierarchy/markers/toolbars/log/graph density with `nekotui.png`.
2. Paste/import `fixtures/import/vless-reality-ws/input.txt`; verify one VLESS server is accepted, port is 443, transport is WS, and repair output includes `repair_fingerprint_randomized`.
3. Paste a VLESS URI embedded in surrounding text; verify it is imported as exactly one VLESS node and never split as Shadowsocks.
4. Import a malformed legacy Reality JSON without explicit port/security but with a Reality public key; verify port 443 and `repair_reality_inferred` warning.
5. Import a name containing CSI/OSC/bidi controls; verify the table/log/modal displays safe single-line text without `[31m`, OSC title payload or bidi reordering controls.
6. Start/stop one Primary server, then AUX/TUN where the host supports it; verify runtime events continue to reach the TUI without startup panic/compile failure.
7. Run daemon + remote TUI and verify compact catalog/SSE resync behavior still works after these changes.

## 8. Known limitations / not completed in iteration 2

The following pre-existing gaps from the handbook/reference audit remain and are **not hidden by this iteration**:

- exact legacy per-server test parity: current latency path still uses direct endpoint TCP and speed is limited to active SOCKS connections rather than temporary sing-box tests for arbitrary current/all-group servers;
- Windows native system-proxy adapter remains fail-closed/incomplete;
- Windows direct clipboard adapter remains incomplete;
- Windows TUN helper still lacks the complete SID-restricted named-pipe + authenticated challenge + daemon-death watchdog boundary required by ADR/handbook;
- one-way released Go SQLite migration with backup, ID/history preservation and migration report remains incomplete;
- `doctor --bundle` is still metadata-summary output rather than the final redacted zip/tar bundle;
- signed updater install/switch/health/rollback and public signing/notarization are not complete;
- release CI/package evidence does not yet cover all five required architecture targets or signing credentials;
- `fuzz.yml` is a parser robustness regression smoke, not a real `cargo-fuzz` target yet;
- full committed Ratatui `TestBackend` 185x46/80x24/modal golden suite and manual screenshot acceptance remain incomplete;
- traffic attribution can still miss very short AUX flows between controller samples;
- several diagnostics counters are still placeholders/zero rather than measured values;
- privileged Linux/macOS/Windows safety paths require native VM/manual validation.

## 9. What is important for the next iteration

1. **First consume native rerun logs from this result.** Do not add broad features until `just dev`, workspace check and Clippy are green; fix any compile/API fallout from the source-level changes first.
2. **Close server-test parity** by moving arbitrary-server latency/speed probing behind the runtime/sing-box test boundary without mutating the user's selected/applied runtime and while preserving bounded concurrency/cancellation.
3. **Add real Ratatui TestBackend goldens** for the canonical 185x46 reference plus 80x24, markers, graph modes and every modal; then do a manual screenshot comparison.
4. **Finish migration/doctor release hardening**: released Go DB fixture converter + backup/report, then a truly redacted diagnostic archive.
5. **Finish Windows boundaries on a Windows runner/VM** rather than guessing Win32/UAC behavior from a non-Windows environment.
6. **Turn CI skeleton into evidence**: run hosted/native workflows, add real cargo-fuzz target(s), and later expand release jobs to the five required target architectures/signing gates.

