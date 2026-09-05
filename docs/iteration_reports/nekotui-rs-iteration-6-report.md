# NekoTUI Rust — iteration 6 report

**Status: PARTIAL**

Iteration 6 is implemented against `nekotui-rs-iteration-5-result.zip` as the factual baseline, with `nekotui_go_158.zip` used only as the behavioral reference and `docs/architecture/implementation-foundation-handbook-v1.md` as the architecture contract.

The implementation and repository-level static regression chain pass in the artifact environment. Native Rust compilation/tests, rustfmt/clippy and real sing-box/macOS runtime checks are **not-run** here because this environment contains no `cargo`, `rustc`, `rustfmt`, `clippy`, `just`, or `sing-box`. They are therefore not reported as passed.

## Что сделано

### 1. Latency/speed semantics aligned with the Go UI

- `l` starts latency for the **current group**.
- `L` starts latency for **all groups**.
- `s` now starts speed for the **current group** rather than for the cursor/selected server.
- `S` starts speed for **all groups**.
- The TUI has no single-selected-server test action. The old speed/server API wire value is retained only for compatibility with an older remote request shape and now returns an explicit `invalid_argument` directing callers to current-group/all-groups scopes.
- Existing handbook concurrency policy remains intact: latency max 32, speed max 3; tests do not mutate the runtime selection.

### 2. URL/file import now creates/reuses subscription-backed groups

- Import preview now carries source kind/name/URL provenance through to apply.
- A single HTTP(S) URL import creates a `subscription` group instead of silently appending into an unrelated manual group.
- Re-import of the same normalized source name + source URL reuses that group.
- The same URL under a different source name remains an independent group, matching the Go reference behavior.
- Source-group creation, subscription row creation/re-enable and server writes are one SQLite transaction.
- File imports receive canonical `file://` source identity and are refreshable with `U` without being sent through the HTTP fetcher.
- `~/...` local paths are resolved through `$HOME`.
- On macOS, paste first checks Finder's `NSPasteboard` NSURL flavor via a fixed `/usr/bin/osascript` AppKit script; copied files therefore reach import as `file://...` rather than a display filename.
- Re-import of an already-known dedupe key updates imported shape/name/spec while preserving stable `ServerId` and observed latency/speed/traffic/geo state. A one-off re-import does **not** delete absent old rows; authoritative removal remains the subscription refresh path (§9.7).

### 3. Stable terminal width for flags/emoji

- Country regional-indicator flag pairs are converted to stable ASCII markers such as `[DE]`.
- Unstable emoji/pictographs, ZWJ/variation-selector fragments, bidi controls and RTL runs are removed according to the Go reference display policy.
- The normalization is applied at import time and again at table rendering as a compatibility guard for rows already stored by older builds.
- This prevents emoji presentation width from pushing `test result` / `traffic` columns out of alignment on terminals with different emoji width rules.

### 4. Test-result visual semantics

- `available` latency/speed results are independently styled green.
- `unavailable` is muted/gray.
- running is yellow; errors remain red.
- Result-cell styling is independent from row selection/connected styling, so cursor and connection state no longer redefine the semantic result color.

### 5. Process attribution from sing-box connections

Implemented the next critical Go-reference/handbook-adjacent runtime batch:

- all generated Primary/TUN/AUX configs already enable sing-box `route.find_process`; iteration 6 consumes the resulting Clash `/connections` process metadata;
- process projection prefers `metadata.process`, falls back to basename of `processPath`, then to source endpoint;
- target uses host/IP + port; chain and `rule:rulePayload` are retained;
- missing Clash IDs receive a stable bounded fallback identity;
- a bounded background semantic observer emits one `conn: process -> target ...` event per connection identity and runtime generation;
- Primary/TUN are sampled at 2 s like the Go reference;
- TUN is the process-attribution authority for OS-captured traffic; Primary `tun-bridge-in` duplicates are suppressed so the real application process is not replaced by the internal sidecar process;
- AUX process attribution reuses the existing high-frequency traffic `/connections` snapshot instead of issuing a second request/JSON decode;
- observed identities are bounded and pruned; controller-error diagnostics are rate-limited;
- Connections modal projection now also exposes rule information and still acts as the on-demand live-flow surface.

This narrow background semantic observer is documented in `ADR-0013-process-attribution-observer.md` because handbook §11.8 otherwise keeps full live-flow listing scoped to the Connections modal.

### 6. Regression coverage / static architecture checks

`verify-static.py` now checks the new group/all test semantics, explicit rejection of single-server speed tests, source-backed atomic import, local file refresh, source re-import state preservation, Finder file URLs, stable-width names, test-result palette, process attribution/TUN de-duplication, AUX snapshot sharing and process discovery in all generated sing-box planes.

## Изменённые/новые файлы

- `CHANGELOG.md` → iteration 6 behavior and architecture summary.
- `crates/neko-api/src/client.rs` → current-group speed request; removed client single-server speed entry point.
- `crates/neko-api/src/server.rs` → current-group speed routing; explicit rejection of legacy single-server speed scope.
- `crates/neko-control/src/app.rs` → import provenance/source loading/apply flow, file refresh, current-group speed operation, process observer, Clash flow parsing, TUN duplicate suppression, AUX shared connection snapshot.
- `crates/neko-domain/src/dto.rs` → import provenance/apply destination fields; process-flow inbound/rule projection.
- `crates/neko-import/src/lib.rs` → initializes import provenance fields.
- `crates/neko-import/src/normalize.rs` → stable flag/emoji/RTL display normalization and tests.
- `crates/neko-platform/src/clipboard.rs` → macOS Finder file-URL extraction before `pbpaste`, with tests.
- `crates/neko-store/src/actor.rs` → atomic source group/subscription apply, source reuse, re-import upsert with stable telemetry/identity preservation, store tests.
- `crates/neko-store/src/catalog.rs` → source-import apply result type.
- `crates/neko-store/src/lib.rs` → exports source-import apply result.
- `crates/neko-tui/src/app.rs` → group-speed dispatch and post-import source-group switching when runtime is inactive.
- `crates/neko-tui/src/modal/mod.rs` → process-flow rule display.
- `crates/neko-tui/src/table.rs` → stable table names and semantic test-result cell colors.
- `docs/adr/ADR-0013-process-attribution-observer.md` → bounded process-attribution exception/ownership decision.
- `scripts/verify-static.py` → new iteration-6 regression invariants.
- `docs/iteration_reports/nekotui-rs-iteration-6-report.md` → this report (included in result archive).

## Важные архитектурные решения

1. **Group/all tests are the public TUI contract.** The old wire enum value for `server` is retained to fail explicitly rather than silently changing meaning, but no TUI/client single-server speed entry point remains.
2. **Imported source identity belongs to persistence, not UI heuristics.** HTTP/file provenance is resolved before parse, carried through preview and applied atomically to a source-backed group.
3. **Initial/re-import and authoritative refresh remain separate operations.** Re-import updates matching rows without deleting absent ones; subscription refresh remains the §9.7 replace-set operation that removes disappeared rows.
4. **Terminal display width is sanitized before layout.** Unicode content is preserved where stable, but flags become `[CC]` and terminal-dependent emoji/RTL fragments are removed instead of attempting to compensate downstream columns for terminal-specific emoji width.
5. **TUN owns process attribution for captured traffic.** Primary internal bridge flows are explicitly suppressed to avoid duplicate/misleading process events.
6. **No second high-frequency AUX `/connections` poll.** AUX semantic attribution shares the traffic collector payload to avoid doubling JSON fetch/decode cost on large live connection tables.
7. **Background process observation is bounded and semantic only.** It does not persist full flow history and does not turn the TUI into an unbounded connection recorder; ADR-0013 records the narrow handbook exception.

## Checks

| Command / check | Status | Result / reason |
|---|---|---|
| `python3 -m py_compile scripts/verify-static.py` | passed | verifier syntax valid; generated `__pycache__` removed before packaging |
| `python3 scripts/verify-static.py` | passed | **43 passed, 0 failed**; 100k compact SQLite summary smoke ~212 ms in artifact container |
| repository generated-cache/log scan | passed | no `target`, `build`, `dist`, `node_modules`, `__pycache__`, `*.pyc`, or `*.log` in work tree |
| `cargo fmt --all -- --check` | not-run | `cargo`/`rustfmt` unavailable in artifact environment |
| `cargo check --workspace --all-targets --locked` | not-run | `cargo`/`rustc` unavailable |
| `cargo test --workspace --locked` | not-run | `cargo`/`rustc` unavailable |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | not-run | `cargo`/`clippy` unavailable |
| `just verify-fast` / `just test` | not-run | `just` unavailable (and Rust toolchain absent) |
| pinned/generated `sing-box check` | not-run | `sing-box` unavailable |
| real macOS SOCKS/TUN/system-proxy/process-attribution smoke | not-run | artifact environment is not the target macOS runtime |

## Точные команды build/run/manual verify

From the result repository on the target macOS machine:

```bash
just setup
just verify-fast
just run-embedded
```

If `j` is your shell alias for `just`, the equivalent field workflow is:

```bash
j test
j run
```

Manual verification sequence:

1. Create at least two groups. With current group A active, press `l`; only A must enter testing. Press `L`; all groups must test. Repeat for `s` / `S`. There must be no cursor-only test behavior.
2. Import an HTTP subscription URL with `p`. Verify a source/subscription group appears and becomes visible while runtime is inactive. Import the same URL again and verify the same group is reused. Import a new endpoint into that source and verify it is appended; re-import the same dedupe key with changed display data and verify the row updates without losing prior latency/traffic.
3. Import a local file path and `file://` URL. On macOS, copy a subscription file in Finder and press `p`; preview must be the file contents, not the Finder display filename. Press `U` and verify refresh reads that file locally.
4. Import names containing flags and emoji. Verify flags render as `[CC]`, unstable emoji do not shift right columns, and older stored rows receive the same render-time guard.
5. Run latency/speed. Verify working values are green, unavailable is muted gray, running is yellow and error is red.
6. Connect Primary SOCKS and generate traffic from recognizable processes (`curl`, browser, `gh`, etc.). Verify semantic log lines contain `conn: <process> -> <target>` plus chain/rule when available.
7. Enable TUN and generate OS traffic. Verify the originating application appears and no second Primary `tun-bridge-in` event reports the internal sing-box bridge as the application.
8. Add AUX connections and generate traffic through their SOCKS ports. Verify process events appear and per-server traffic accounting continues to update.
9. Open `m` Connections and verify process, target, chain and rule projection while the modal is live.

## Известные ограничения

- Native Rust compile/test/lint status is unknown until the target environment runs the commands above; static checks are not a substitute for `cargo`.
- Primary/TUN semantic process observation samples every 2 seconds, matching the Go reference; a connection that opens and closes entirely between samples can be missed. AUX is sampled more frequently through the shared accounting path.
- Process attribution depends on sing-box process lookup support and host permissions. If sing-box cannot resolve the owning process, the UI falls back to the source endpoint rather than fabricating a name.
- Background process observation retains only bounded identities and semantic events; it intentionally does not persist a complete historical connection database.
- One-off source re-import is additive/update-only for existing subscription groups. Deletion of disappeared nodes occurs only in authoritative subscription refresh, preserving the handbook's stable-ID/telemetry refresh semantics.

## Что важно следующей итерации

- First consume the target macOS `j test` / `j run` evidence for any native compile errors or real Clash metadata shape differences.
- Exercise process attribution with Primary, TUN and multiple AUX ports under short-lived/high-concurrency traffic and tune the AUX polling cadence if controller JSON cost becomes measurable.
- Continue remaining handbook/Go parity from the highest-impact runtime/UI gaps rather than adding new dependencies; priority should follow observed field behavior after this process/import/test batch.
