# nekotui-rs — iteration 11 report

**Status: PARTIAL**  
**Date:** 2026-09-10  
**Project id:** `nekotui-rs`  
**Authoritative baseline:** `nekors_v10.zip` (`sha256 5db512017c41370d94e06b259fcee000f98905967bb7a88b4f25e566c5245b14`)

`PARTIAL` here is a validation status, not a statement that the requested source changes were left as placeholders. The iteration-11 implementation is present and the available static/shell/package checks pass, but this artifact environment has no Rust toolchain (`cargo`, `rustc`, `rustfmt`, `clippy-driver`, `cargo-deny`, `just` are absent). Native compile/test/fmt/clippy and the newly added GitHub-hosted platform matrix therefore remain **not-run** and are not represented as passed.

## 1. Inputs and roles

- `nekors_v10.zip` — **authoritative lineage baseline**. Iteration 11 descends from this tree.
- `nekotui-rs-iteration-11-result.zip` from the immediately preceding iteration-11 graph pass (`sha256 a950453ed9633f1cb78feb1fe49722c758b1177b467b49529e4076170586c026`) — **working current for this follow-up**. The second graph refinement was applied to that current instead of replaying/rebuilding iteration 11 from scratch.
- `docs/architecture/implementation-foundation-handbook-v1.md` plus existing ADRs — **architectural constitution**. In particular, handbook §§15.2/15.10 and §21, and ADR-0015 constrain graph invalidation, release workflows and backend selection.
- `nekotui_go_v162.zip` (`sha256 20a012ea69e958c2070eab29c2850f7731ea268e68361bcd8d9e6ed4884a7845`) — **behavioral/reference implementation**. Used for the group-manager interaction model, traffic graph mode behavior and Shadowsocks plugin handling. No Go code was copied wholesale.
- `throne_124.zip` (`sha256 b67ddee9a57fecc3869c7a4174bca74a256d558b654e160fbef19c12f57b5ad3`) — **auxiliary networking reference only**. It was inspected as a cross-platform proxy/core reference but was not merged into the Rust tree; the SIP003 decision could be resolved from the canonical model, ADR-0015, the Go reference and current primary upstream documentation.
- `nekors6.png` (`sha256 4f0585acfdbf6f99452c231ffaceec63ed4f363703f04a82675c62d8efa32620`) — **current UI visual reference**.
- `nekotui.png` (`sha256 69d90b4257c28f46766b2d7b79125e91cce13410b33583cf0ce108ea8a2fb5fb`) — **target/reference UI visual**, especially the compact traffic graph in the upper-right of the event/log block.

No secondary archive was silently treated as a patch or alternative baseline.

## 2. What was done

### 2.1 Manual-only GitHub Actions surface

Added four workflows under `.github/workflows/`, all with **only** `workflow_dispatch` and no push, pull-request, tag or schedule trigger:

- `ci.yml` — static verifier, rustfmt, workspace check, default and all-features test suites, focused parser/store/API-control/TUI lanes, Clippy `-D warnings`, rustdoc `-D warnings`, pinned `cargo-deny 0.20.2`, installer smoke and release-package smoke.
- `native.yml` — native build/test/check matrix for Linux amd64, Linux arm64, macOS Intel, macOS Apple Silicon and Windows amd64.
- `extended.yml` — upstream manifest verification, dependency policy, 100k deterministic catalog/performance lane, installer/package smoke.
- `release.yml` — manual version-gated preflight, five native release packages, verified sing-box + Xray staging, archives/checksums/installers, aggregate bundle, plus an **explicit opt-in draft-only** publication job. Default execution only creates workflow artifacts.

Every external `uses:` reference is pinned to a full 40-hex commit SHA. Normal jobs keep `contents: read`; only the explicit draft-publication job requests `contents: write`.

The release documentation and static verifier were updated to make the manual-only pre-stable policy executable rather than merely described in historical text.

### 2.2 Full `G` group-manager workflow

The prior `G` screen exposed only a partial list/action surface. Iteration 11 turns it into a persistent management workflow:

- `↑/↓` or `j/k` selects a group;
- `Enter` switches the current group **without closing the manager**;
- `N` creates a group;
- `e`, `E` or `v` edits the selected group;
- `Shift+↑/↓` or `K/J` reorders groups;
- `D`/Delete opens an explicit delete confirmation;
- `r` reloads group/subscription state;
- current and selected rows are shown independently (`*` versus `>`).

Create/edit now exposes Name / Kind / URL as three explicit fields with Tab/Shift+Tab navigation, kind toggle via arrows/Space, and Ctrl+Enter save. API failures remain in the modal instead of destroying context.

Reordering is transactional from the UI point of view: a cloned order is sent to the API first and the local list is mutated only after the API accepts it. This avoids the old failure mode where a rejected reorder could leave the TUI visually ahead of persisted state.

Delete is revision-aware and confirmed. After a successful delete the TUI refreshes groups, subscriptions, status/runtime and the replacement current catalog before returning to the manager. Existing control-layer runtime conflict rules remain authoritative, so a group used by a live runtime is still refused instead of being deleted underneath active connections.

### 2.3 Shadowsocks SIP003 compatibility fix

The reported error path was caused by the importer marking every Shadowsocks SIP003 plugin as runtime-unsupported even though current sing-box supports a bounded plugin subset.

Primary-source review on 2026-09-10:

- sing-box Shadowsocks outbound documentation exposes `plugin` and `plugin_opts` and documents only `obfs-local` and `v2ray-plugin` as supported SIP003 plugins: `https://sing-box.sagernet.org/configuration/outbound/shadowsocks/`.
- Xray Shadowsocks outbound documentation exposes address/port/method/password/level fields but no SIP003 plugin field: `https://xtls.github.io/en/config/outbounds/shadowsocks.html`.

Implementation:

- `obfs-local` and `v2ray-plugin` are normalized and remain `RuntimeCompatibility::Supported` when the Shadowsocks method is sing-box-compatible.
- inline `plugin;opts` and separate `plugin_opts` are normalized without dropping export semantics; explicit options win over inline options.
- Clash mapping/options are converted deterministically to SIP003 option syntax. For `obfs-local`, Clash `mode` maps to `obfs` and `host` maps to `obfs-host`; unsupported nested/unsafe option values fail closed rather than emitting malformed runtime config.
- the sing-box compiler now writes `plugin` and `plugin_opts` into the Shadowsocks outbound and rejects unknown plugins defensively even if an unnormalized domain object reaches it.
- unknown plugins remain preserved for export but runtime-incompatible.

No generic “sing-box failed, try Xray” path was added. That would violate ADR-0015 and would not solve this case because Xray's current Shadowsocks outbound has no lossless SIP003 plugin field. A supported SIP003 plugin combined with a Shadowsocks cipher that the current canonical backend classifier routes to Xray therefore remains an explicit fail-closed backend conflict, rather than silently losing the plugin.

Regression coverage was added for supported inline plugins, unknown plugins, backend conflicts, deterministic Clash `obfs-local` options, and sing-box compiler output.

### 2.4 Traffic graph in the event/log pane

The second iteration-11 graph test exposed a more subtle ownership bug. The cadence was already close to the Go reference, but the visible tail was still conceptually provisional: a same-second/replayed point could replace a point that the TUI had already rendered. Because the peak label and braille scale are both derived from visible traffic data, one transient tail value could make the left `↑`/`↓` readout flicker and could make previously drawn columns appear to change.

The reference path was re-read end-to-end (`internal/singbox/traffic.go`, `internal/controller/traffic.go`, `internal/tui/traffic_chart.go` and its tests), not only the drawing helper. The relevant display contract is now explicit in Rust:

- the wide widget is exactly four log-panel rows, matching the reference overlay shape;
- one braille cell still represents two time samples, and the renderer consumes exactly the latest `width * 2` points;
- `↑` and `↓` are calculated as the **raw maxima of those exact visible vectors**. They are not the newest rate and they are not derived from a second history slice;
- the smart p95/max scale is calculated from the same vectors, so label/window/graph cannot disagree because of different slicing;
- an off-screen historical spike does not affect the visible readout; a visible spike remains the displayed maximum until it ages out of the `width * 2` window;
- the right-most bucket is now immutable after publication. Duplicate or out-of-order points in the same/older second are ignored instead of replacing already rendered history;
- Primary and All remain independent rings with the handbook-mandated 600-point cap.

This removes the sub-second "current value briefly became the maximum" behavior. The Go-compatible scale is intentionally window-relative, so a legitimate newly committed one-second point entering the window can still change the scale at that one-second boundary; what is no longer allowed is a previously committed raw sample changing underneath the renderer.

The missing reference header is also restored. The upper-right part of the top graph row now uses the connected **Primary** server snapshot in the same priority as the Go implementation: endpoint, `[COUNTRY, City]`, and a group label compacted to seven display cells inside parentheses. The endpoint is trimmed first on narrow space so geo/group information is preserved where possible. Metadata is cached on runtime/catalog/group changes and never looked up while painting a frame.

### 2.5 Graph data acquisition, scope aggregation and invalidation

The data path remains deliberately separated into fast provisional observation and slow committed presentation. The existing 250 ms `/connections` cumulative-counter poll is already required for traffic accounting and AUX attribution, so adding a second high-frequency graph request or a new WebSocket dependency in this follow-up would increase runtime surface without fixing the ownership problem. ADR-0020 records the decision.

`TrafficGraphSampler` now owns all provisional counter observations and publishes only closed graph intervals:

- Primary rate is calculated from cumulative byte deltas divided by the **actual monotonic elapsed duration**;
- a graph point is emitted only after at least one real second has elapsed;
- Primary uses only the Primary controller;
- All is `Primary + AUX`, with an independent AUX baseline;
- proxy-bound TUN traffic is not added again because it already traverses Primary;
- stale AUX drops its old baseline; after recovery, AUX must accumulate a complete one-second interval before it may contribute to All. A 100-500 ms recovery fragment is therefore not extrapolated into a false per-second spike;
- Primary and All are emitted with the same graph timestamp so mode switching never reinterprets one ring as the other.

At the TUI boundary a published `TrafficSample` is a closed value, not a mutable "current second" estimate. `TrafficHistory` normalizes it to the second, appends only strictly newer buckets and ignores duplicate/out-of-order buckets. Only a newly appended point in the currently visible scope raises traffic invalidation; wrong-scope events, `Off`, duplicates and stale events do not request a graph frame. The existing 100 ms frame floor remains only a safety ceiling.

Regression coverage now checks actual-elapsed rate calculation, Primary/AUX aggregation, stale AUX recovery, partial AUX recovery, 600-point ring eviction, immutable committed seconds, visible peak persistence and exclusion of off-screen peaks. This is the part humans normally discover by staring at a twitching graph for twenty minutes; it is more civilized as a test contract.

### 2.6 Continued handbook/reference parity

Besides the visible graph itself, this iteration advances two incomplete foundation areas:

- handbook §15.2 render invalidation: backend events no longer automatically imply a frame; high-frequency traffic has explicit coalesced invalidation semantics;
- handbook §21 CI/release surface: the repository now contains executable manual pre-stable verification/release workflows with SHA-pinned Actions and explicit privilege boundaries.

The next Xray transport features were **not** guessed into the model. XHTTP/splitHTTP, FinalMask and mKCP still require typed canonical/import/export persistence before classifier/runtime support can be enabled safely.

## 3. Changed/new files

| Path | Change and reason |
|---|---|
| `.github/workflows/ci.yml` | New manual primary CI gate with default/all-feature tests, clippy, docs, deny and package smokes. |
| `.github/workflows/native.yml` | New manual five-platform native build/test/check matrix. |
| `.github/workflows/extended.yml` | New manual upstream, dependency, 100k performance and package smoke lanes. |
| `.github/workflows/release.yml` | New manual five-target release packaging pipeline; default artifact-only, optional draft publication. |
| `crates/neko-tui/src/state.rs` | Group modal context/error state; connection-aware graph activation; independent bounded Primary/All histories; immutable committed one-second buckets; cached Primary connection metadata and history regressions. |
| `crates/neko-tui/src/reducer.rs` | Exact connection-gated graph cycle; updated group modal construction. |
| `crates/neko-tui/src/app.rs` | Traffic/full invalidation policy, 10 fps safety gate, Primary connection metadata resolution on rare runtime/catalog changes, complete persistent group manager, transactional reorder/delete refresh and runtime replacement consistency. |
| `crates/neko-tui/src/modal/mod.rs` | Full create/edit/delete/group-manager presentation, markers, fields, hints and inline errors. |
| `crates/neko-tui/src/render.rs` | Four-row upper-right log-pane graph overlay with reference width/density, cached endpoint/geo/group header, AUX-aware Primary note, narrow current-rate fallback and stable log geometry. |
| `crates/neko-tui/src/traffic.rs` | Single visible-window model for `width*2` history, raw visible peak labels, smart p95/max scaling, endpoint/geo/group fitting, `*only primary` composition and graph regressions. |
| `crates/neko-import/src/normalize.rs` | SIP003 plugin parsing/whitelist, supported mapping, unknown/conflict fail-closed compatibility. |
| `crates/neko-import/src/structured.rs` | Deterministic Clash `plugin-opts` -> SIP003 option conversion with validation. |
| `crates/neko-import/src/lib.rs` | Updated importer regression for a supported SIP003 plugin. |
| `crates/neko-runtime/src/singbox/compiler.rs` | Emit sing-box Shadowsocks `plugin`/`plugin_opts`; defensive unknown-plugin rejection; compiler regressions. |
| `crates/neko-control/src/app.rs` | Decoupled 250 ms raw accounting polls from one-second closed visual samples; actual-elapsed rate calculation; independent Primary/AUX baselines; stale/partial-AUX recovery protection and sampler regressions. |
| `scripts/verify-static.py` | Workflow full-SHA checks plus group-manager, committed graph history/visible peak/header/scope invariants and SIP003 architecture invariants. |
| `docs/release.md` | Documents the actual manual-only CI/native/extended/release workflow and stable-release gates. |
| `README.md` | Iteration-11 status/report references and current workflow state. |
| `CHANGELOG.md` | Iteration-11 change summary. |
| `docs/adr/ADR-0020-traffic-chart-committed-samples.md` | Records provisional-vs-committed graph ownership, visible-window peak semantics, AUX recovery handling and cached connection-header policy. |
| `docs/iteration_reports/nekotui-rs-iteration-11-report.md` | This report. |

No dependency was added and `Cargo.lock` was not changed.

## 4. Important architectural decisions

### Backend selection remains semantic

SIP003 support is fixed where it belongs: normalization + sing-box compiler. Xray is not used as a runtime-error fallback. This preserves ADR-0015 and keeps tests/live runtime behavior deterministic.

### Do not send SIP003 to Xray when Xray cannot represent it

Current Xray Shadowsocks outbound has no plugin/plugin-options fields. Routing `obfs-local` to Xray would therefore be a lossy workaround, not compatibility. Unknown plugin and plugin/Xray-only-cipher combinations stay explicit unsupported cases.

### Graph activity follows observed runtime truth

Graph visibility uses the same effective/observed-ready connection truth as the rest of the TUI, not merely desired/applied state. Disconnect forces `Off`; first active connection defaults to `Primary`; a resync while still connected preserves the user's explicit mode, including `Off`.

### Traffic does not imply catalog work

Traffic history mutation and “a new terminal frame is needed” are separate decisions. Only the visible scope can invalidate the graph, and graph events never resort/scan the server catalog.

### Provisional controller observations never become mutable UI history

ADR-0020 makes the ownership boundary explicit. The 250 ms collector may observe and revise provisional cumulative state, but once it publishes a one-second `TrafficSample`, the TUI treats that bucket as immutable. This is what prevents a late/replayed/partial value from briefly changing the visible maximum or a previously drawn sample. No new dependency or extra controller poll was introduced.

### Primary and All are separate traffic planes

Primary is sourced only from the Primary controller. All adds the independently sampled AUX controller exactly once. TUN is not summed separately while chained through Primary. AUX baseline loss/recovery is handled independently so an AUX query gap cannot poison the Primary series or manufacture an aggregate spike.

### Reference rendering semantics do not override handbook storage policy

The Go reference stores 240 graph samples, while the current handbook specifies 600. The Rust graph keeps 600 retained samples because the handbook/ADRs are authoritative, but renders only the latest `width * 2` values. Thus timing, visible maxima, scale and plot density match the reference without silently changing the architectural storage bound.

### Graph header metadata is event-driven, not frame-driven

The reference endpoint/geo/group label requires data that may belong to a Primary server outside the group currently being browsed. The TUI resolves that compact summary only on startup/runtime transitions or catalog/group changes and caches it in `UiState`. Rendering remains O(1) with respect to catalog size and never calls the API.

### Group reorder does not optimistically corrupt local order

Persist first, then apply the local order. If the API rejects reorder, the manager remains open with the persisted order and an inline error.

### CI exists but remains deliberately inert until manually invoked

The user explicitly requested that CI/release automation not start automatically yet. All workflows are therefore manual-only. Enabling push/PR/tag/scheduled triggers is a later policy change, not silently bundled into this iteration.

## 5. Checks

| Command / check | Status | Result / reason |
|---|---|---|
| `TERM=xterm python3 scripts/verify-static.py` | **passed** | 74 passed, 0 failed. Includes TOML/upstream schema checks, 4 workflow YAML parses, manual-only trigger policy, full-SHA Action pins, iteration-11 group/graph/SIP003 invariants, 100k compact SQLite check and no generated-cache check. |
| static 100k compact SQLite summary inside verifier | **passed** | 100,000 rows; ~360.9 ms in this artifact container on the final validation run. Informational only, not a controlled performance benchmark. |
| `sh -n scripts/install.sh scripts/run-dev.sh scripts/test-install-sh.sh scripts/test-release-packaging.sh` | **passed** | Shell syntax accepted. |
| `sh scripts/test-install-sh.sh` | **passed** | `install.sh smoke: PASS`. |
| `sh scripts/test-release-packaging.sh` | **passed** | `release packaging smoke: PASS`. |
| changed-line whitespace scan from baseline diff | **passed** | No added line with trailing horizontal whitespace was found before report generation. |
| `cargo fmt --all -- --check` | **not-run** | `cargo` / `rustfmt` absent in artifact environment. |
| `cargo check --workspace --all-targets --locked` | **not-run** | `cargo` / `rustc` absent. |
| `cargo test --workspace --locked` | **not-run** | `cargo` / `rustc` absent. |
| `cargo test --workspace --all-features --locked` | **not-run** | `cargo` / `rustc` absent; manual CI now includes this lane. |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **not-run** | `cargo` / `clippy-driver` absent. |
| `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked` | **not-run** | Rust toolchain absent. |
| `cargo deny check` | **not-run** | `cargo-deny` absent. |
| `just dev` / `just release-check` | **not-run** | `just` and Rust toolchain absent. |
| `shellcheck scripts/*.sh` | **not-run** | `shellcheck` absent; native shell syntax + repository smoke scripts passed instead. |
| GitHub Actions `ci.yml` / `native.yml` / `extended.yml` / `release.yml` | **not-run** | Workflows were authored and YAML/static-policy checked locally but cannot be executed as GitHub-hosted jobs from the artifact container. |

Compilation is intentionally not inferred from the structural verifier. Native Rust gates remain mandatory before treating this archive as build-validated.

## 6. Exact build / run / native verification commands

On a normal development machine with Rust 1.98.1 and `just`:

```sh
rustc --version
cargo --version
just upstreams
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo test --workspace --all-features --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked
cargo deny check
TERM=xterm python3 scripts/verify-static.py
sh scripts/test-install-sh.sh
sh scripts/test-release-packaging.sh
just dev
```

Release-oriented local gate:

```sh
just release-check
```

Manual GitHub lanes, after pushing this exact tree:

```sh
gh workflow run ci.yml
gh workflow run native.yml
gh workflow run extended.yml
gh workflow run release.yml -f version=vX.Y.Z -f publish_draft=false
```

`release.yml` requires `vX.Y.Z` to exactly match the workspace package version. `publish_draft=false` is the non-publishing default.

## 7. Manual verification

1. Run `just dev`, press `G`. Verify selected row `>` and current row `*` can differ.
2. Inside `G`, switch with Enter and confirm the manager remains open and the main catalog/current marker updates.
3. Create a manual group with `N`, then edit it to subscription kind and supply a URL. Verify Tab/Shift+Tab and kind toggle work and Ctrl+Enter returns to the group manager on success.
4. Reorder with `Shift+↑/↓` and `K/J`, close/reopen `G`, and verify persisted order. Simulate/reproduce an API conflict if available and verify rejected reorder does not change local order.
5. Press `D`, confirm delete, and verify deletion returns to the manager with a coherent replacement current group/catalog. Attempt to delete the last group and a group used by a live runtime; both must fail visibly without closing the manager.
6. With no effective runtime connection, verify no graph is shown and `g` cannot force it visible.
7. Connect a Primary and keep steady traffic flowing for 15-20 seconds. Verify the graph advances approximately **one committed time sample per second**, not several samples per second, and that the right-most sample does not twitch/rewrite between advances.
8. Create one clear spike, then return to a much lower rate. While the spike remains inside the visible graph, verify the left `↑`/`↓` values stay at that visible maximum instead of following the current right-most rate. Once the spike actually leaves the `width * 2` visible window, the label may fall.
9. During a quiet period after the spike, watch previously drawn braille samples between one-second advances. Their underlying history must not be rewritten. A whole-window height rescale is allowed only at a newly committed one-second boundary when the Go-compatible window scale legitimately changes.
10. Verify the graph top-right header shows the connected Primary endpoint and, when available, `[CC, City] (group…)`. Switch the browsed group while leaving Primary connected; the header must continue to describe Primary, not the cursor/currently browsed row.
11. Add at least one AUX server while Primary stays connected. Primary mode must remain Primary and show `*only primary`. Generate traffic only through AUX: Primary should stay unchanged apart from Primary traffic, while All should include the AUX rate. Toggle `g` through `Primary -> All -> Off -> Primary` and verify both histories remain independent/coherent.
12. Temporarily stop/make the AUX controller unavailable, then recover it while traffic exists. The first partial recovery interval must not create a one-frame maximum; AUX should contribute only after a full new baseline interval is available.
13. On a narrow terminal, verify graph mode remains active but the overlay collapses to one-line current rates instead of changing log geometry.
14. With a 10k/100k fixture, leave traffic flowing and profile CPU. Traffic must not trigger catalog-size-dependent work; table formatting should remain bounded by viewport rows. Compare graph On versus Off before accepting performance.
15. Import a Shadowsocks server using `obfs-local` with a sing-box-compatible method. It should no longer show the old `shadowsocks_sip003_plugin` unsupported error; inspect generated/runtime behavior and connect/test it.
16. Repeat with `v2ray-plugin`. An unknown SIP003 plugin must still be preserved for export but marked runtime-incompatible.
17. Verify a SIP003 plugin combined with a current Xray-only Shadowsocks cipher remains explicitly unsupported rather than silently dropping plugin semantics.
18. Manually run all four GitHub workflows. Confirm no workflow starts on ordinary push/PR/tag/schedule and that the default release run produces artifacts without publishing a GitHub Release.

## 8. Known limitations

- Native Rust compile/test/fmt/clippy/doc/deny was not available in this environment. This is the reason for `PARTIAL` status.
- The GitHub workflow matrix has not been executed on GitHub-hosted Linux/macOS/Windows runners from this environment. YAML/static policy checks are not substitutes for a real runner pass.
- CPU impact of the refined graph has not been measured with a native profiler here. Graph publication is now one-second and rendering remains width-bounded/catalog-independent, but the acceptance criterion is still a native 10k/100k On-vs-Off profile.
- The Rust collector derives graph rates from the same bounded 250 ms `/connections` cumulative snapshots already required for traffic/accounting rather than introducing a separate `/traffic` WebSocket task. ADR-0020 keeps this deliberately narrow; real-runtime verification must still confirm parity under controller restarts and very short flows.
- The braille scale intentionally follows the Go reference and is recomputed from the current visible window. Therefore a newly committed sample entering/leaving the window may re-scale older *rendered heights* at a one-second boundary even though the stored historical rates are immutable. Sub-second/provisional rewrites are the bug fixed here.
- Ratatui composes a terminal frame when a graph update is due. The implementation avoids O(n) catalog work and relies on viewport-only table rendering plus Ratatui cell diffing; it does not yet maintain independent persistent framebuffers per dirty region.
- Xray does not currently provide a lossless SIP003 plugin field in its Shadowsocks outbound. Unknown plugins and plugin + current Xray-only cipher combinations remain fail-closed by design.
- The Rust canonical model still lacks typed XHTTP/splitHTTP, FinalMask and mKCP semantics required for the next safe Xray parity slice.
- Stable release hardening is intentionally incomplete: automatic triggers remain disabled, literal reviewed Xray hashes, signing/notarization/AuthentiCode, SBOM/provenance/attestation, signed updater manifest and native release smoke remain stable-release gates.
- Existing broader handbook gaps from prior iterations remain, including coordinated bounded TUN/controller port collision shifting and large mass-test DB write batching.

## 9. What matters for the next iteration

1. Run this exact archive through local/native Rust gates and the new manual `ci`, `native` and `extended` workflows. Treat any compiler/clippy/native-platform failure as the first priority.
2. Re-run the graph acceptance cases above on real sing-box traffic: immutable one-second tail, visible-peak persistence, Primary endpoint/geo/group header, AUX-only Primary/All difference, and stale/partial AUX recovery.
3. Smoke a real `obfs-local` and `v2ray-plugin` subscription/server against the pinned sing-box runtime, including Temporary and Background engine ownership.
4. Profile graph Off/Primary/All on 10k and 100k catalogs. If the graph produces measurable CPU regression despite viewport-only rendering, use the benchmark to justify a narrow Ratatui static-region/cache layer rather than adding speculative caching.
5. After those gates are green, continue ADR-0015 parity by extending the typed canonical/import/export model for XHTTP/splitHTTP and FinalMask, then mKCP where lossless, before adding new Xray classifier branches.
6. Keep automatic GitHub triggers disabled until the project explicitly leaves the current pre-stable/manual phase; enabling PR/push/tag/release publication should be a separate policy iteration with the remaining release-supply-chain gates.
