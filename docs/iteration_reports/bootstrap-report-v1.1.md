# nekotui-rs bootstrap v1.1 — implementation / parity audit report

**Artifact target:** `nekotui-rs-bootstrap-v1.1.zip`  
**Project:** `nekotui-rs`  
**Iteration:** bootstrap 1.1  
**Architecture authority:** `nekotui-rs-implementation-foundation-handbook-v1.md`  
**Behavioral reference:** supplied `nekotui.zip`  
**UX/UI reference:** supplied `nekotui.png`  
**Research document:** `nekotui-rs-foundation-research-v1.md` — motivation only, lower priority than the handbook

## 1. Executive result

Bootstrap 1.1 substantially extends the first source-tree PoC into a coherent end-to-end Rust control-plane implementation. The implementation is deliberately **not** a mechanical Go/Bubble Tea port: the repository keeps the handbook ownership boundaries (`ServerSummary`/`ServerSpec`, `DbActor`, one `AppService`, three sing-box planes, compact snapshots/SSE, one UI owner and visible-row rendering).

The explicitly requested 1.1 areas are present at source level:

- external/pinned sing-box resolver, capability check, typed JSON compiler, `sing-box check`, Primary/AUX/TUN planning and supervision;
- daemon and embedded composition using the same `AppService`, with auto-probe/fallback and one runtime-owner lock;
- Ratatui UI with the supplied NekoTUI hierarchy, dense pseudo-keycap controls, server/log focus, markers and modal flows;
- broad import compatibility pipeline for URI, mixed/Base64, Clash/Mihomo, sing-box, Xray, Happ and Amnezia-shaped inputs, including conservative repair/mapping of malformed-but-unambiguous fields;
- SQLite/WAL/STRICT persistence through a bounded dedicated `DbActor`, structural revisions and atomic bulk replacement;
- compact catalog + stable ID indexes + visible-row-only table rendering for large groups;
- bounded log/traffic history, Braille graph for Primary/All and automatic per-direction scaling;
- runtime traffic/controller integration, live flows, operation registry, subscription refresh, group/profile/split-rule management and system-proxy ownership journal.

However, **this report does not call the project build-validated or stable**. The artifact environment has no Rust toolchain, so `cargo build/check/test/fmt/clippy/deny` and real Rust-side `sing-box check` could not be executed. A source-level feature being present is not the same as a passed native verification gate.

There are also remaining stable-parity gaps called out explicitly in section 11, especially Windows native privilege/proxy/clipboard work, released-Go-DB migration, exact all-server data-plane speed/latency semantics, final diagnostic bundle/update/signing flow and native release testing.

## 2. Source-of-truth order used for the audit

The implementation was reviewed in the required order:

1. `nekotui-rs-implementation-foundation-handbook-v1.md` — normative architecture and invariants;
2. `nekotui.zip` — behavioral/reference implementation only;
3. `nekotui.png` — visual geometry/density/interaction reference;
4. `nekotui-rs-foundation-research-v1.md` — rationale/background only.

No Go architecture was imported over the Rust ownership model. The Go tree was used to confirm observable hotkeys, selection/AUX semantics, test behavior, importer breadth and UI composition.

## 3. Bootstrap 1.1 repository shape

The canonical workspace boundaries are present:

```text
nekotui-rs/
├── Cargo.toml
├── Cargo.lock                  # bootstrap seed; see section 10
├── rust-toolchain.toml
├── justfile
├── README.md
├── crates/
│   ├── neko-domain/
│   ├── neko-store/
│   ├── neko-import/
│   ├── neko-runtime/
│   ├── neko-platform/
│   ├── neko-control/
│   ├── neko-api/
│   └── neko-tui/
├── bins/
│   ├── nekotui/
│   ├── nekotuid/
│   └── nekotui-win-helper/
├── tools/xtask/
├── upstream/sing-box.toml
├── fixtures/
├── packaging/
├── scripts/
├── docs/
└── .github/workflows/
```

At packaging time the working tree contains about 11.7k lines across Rust/SQL implementation files and no generated `target/`, `dist/` or VCS/build caches.

## 4. Handbook conformance matrix

Status vocabulary used below:

- **IMPLEMENTED (source)** — the requested path/ownership rule exists in this source tree, but native compilation may still be unverified here;
- **PARTIAL** — useful source implementation exists but does not yet satisfy the complete stable handbook/legacy behavior;
- **NOT IMPLEMENTED** — deliberately known gap;
- **NOT RUN** — verification could not be executed in the artifact environment.

| Handbook area | Bootstrap 1.1 status | Evidence / notes |
|---|---|---|
| Rust 1.98.1 / edition 2024 / workspace boundaries | IMPLEMENTED (source) | pinned `rust-toolchain.toml`, workspace crates/bins and workspace lint policy |
| `ServerSummary` / lazy `ServerSpec` split | IMPLEMENTED (source) | compact list columns exclude `spec_json`, `raw_uri`, `source_meta_json` |
| Stable UUIDv7 typed IDs | IMPLEMENTED (source) | domain ID newtypes and persistence/API serde use IDs rather than row positions |
| SQLite WAL + STRICT + one DB owner | IMPLEMENTED (source) | dedicated std-thread `DbActor`, bounded queue 128, migrations and typed commands |
| Active catalog with O(1) ID index | IMPLEMENTED (source) | catalog actor keeps rows + `HashMap<ServerId, usize>` |
| Visible rows only | IMPLEMENTED (source) | TUI `visible_projection_range` limits row creation to viewport |
| Sort/filter projections | IMPLEMENTED (source) | UI owns projection/index state; catalog identity stays stable by ID |
| Atomic import and subscription replace | IMPLEMENTED (source) | parsing/fetch outside transaction; DB bulk apply/replace and one structural revision |
| Import limits / depth / bounded parse jobs | IMPLEMENTED (source) | depth 4, 64 MiB decoded, 200k entries, 64 KiB line, blocking parse semaphore 2 |
| Protocol URI parser set | IMPLEMENTED (source) | VLESS, VMess, SS, Trojan, HY2, TUIC, SOCKS |
| Clash/Mihomo YAML | IMPLEMENTED (source) | structured compatibility parser + fixtures |
| sing-box JSON | IMPLEMENTED (source) | outbound mapping + fixtures |
| Xray JSON | IMPLEMENTED (source) | outbound/streamSettings mapping + fixtures |
| Happ / Amnezia-shaped containers | IMPLEMENTED (source) | compatibility decode/mapping paths; still requires broader real corpus |
| Dedupe canonical identity | IMPLEMENTED (source) | SHA-256 canonical identity, display/telemetry excluded |
| One `AppService` for embedded/daemon | IMPLEMENTED (source) | both `Client::Embedded` and remote Axum adapter target the same service |
| Daemon loopback HTTP + bearer + SSE | IMPLEMENTED (source) | loopback peer/Host checks, bearer token, bounded replay 4096/8 MiB, heartbeat |
| No full-catalog status polling | IMPLEMENTED (source) | compact status + SSE invalidation/patch events |
| Single runtime owner | IMPLEMENTED (source) | owner file + PID/start identity checks; remote TUI does not open DB/runtime |
| Desired / Applied / Observed runtime | IMPLEMENTED (source) | domain/runtime coordinator snapshots and generation checks |
| Primary / TUN / AUX three-plane model | IMPLEMENTED (source) | selected-only Primary, privileged TUN through local Primary bridge, independent AUX |
| Pinned external sing-box | IMPLEMENTED (source) | resolver/capabilities + 1.13.21 upstream manifest; actual download/check NOT RUN here |
| Generated typed JSON | IMPLEMENTED (source) | `serde_json::Value` construction, no text templates |
| `sing-box check` before replacement | IMPLEMENTED (source) | early preflight and final private-config validation path |
| Process identity / safe stop | IMPLEMENTED (source) | PID + start ID checks, no process-name kill |
| Port policy / pinned AUX | IMPLEMENTED (source) | bounded allocation and fail-closed busy pinned port handling |
| TUN Linux/macOS elevation | IMPLEMENTED (source) | Linux pkexec/sudo; macOS sudo askpass/ticket refresh |
| Windows TUN helper security boundary | PARTIAL | helper binary exists, but complete SID-restricted authenticated named-pipe/watchdog design is not finished |
| System proxy ownership journal | IMPLEMENTED/PARTIAL | GNOME and macOS adapters + snapshot/fingerprint/restore logic; Windows adapter incomplete |
| Traffic collection / bounded graph | IMPLEMENTED (source) | controller polling, coalesced samples, Primary/All, 600-sample UI history |
| Live connections modal | IMPLEMENTED (source) | controller flow query only while modal is open, capped results |
| Latency tests | PARTIAL | 32-way operation over current/all summaries exists, but currently measures direct endpoint TCP rather than the legacy temporary sing-box HTTPS probe |
| Speed tests | PARTIAL | SOCKS-based measurement exists for active connected servers; exact `s=current group`, `S=all groups` temporary-sing-box parity remains unfinished |
| Profile/split routing | IMPLEMENTED (source) | CRUD, ordered rules and sing-box route/DNS compiler paths |
| TUI single owner/reducer | IMPLEMENTED (source) | background work feeds event queue; only UI loop renders/mutates UI state |
| Reference layout / responsive table | IMPLEMENTED (source) | header/group bar/toolbar/table/log/footer, min 80x24 and responsive columns |
| Declarative hotkey registry | IMPLEMENTED (source) | input/help/footer use common bindings; tray hotkey intentionally omitted while tray is deferred |
| Modal enum | IMPLEMENTED (source) | one modal state enum for help/add/details/edit/delete/groups/profiles/rules/service/connections/import/TUN/error/quit |
| Braille traffic graph / autoscale | IMPLEMENTED (source) | Primary/All history, separate up/down scaling and Braille dots |
| Decorative effects budget | IMPLEMENTED (source) | isolated star/meteor effect, ~12 fps cadence, no catalog scan |
| One-way legacy SQLite migration | PARTIAL | command is conservative/non-mutating; full known-release schema converter + backup/report remains |
| Doctor | PARTIAL | summary checks exist; final compressed redacted bundle is not complete |
| Signed updater/release hardening | PARTIAL | repository/tooling skeleton exists; end-to-end signature/install/switch/rollback not verified |
| Five-target native package/sign/notarize | NOT RUN | requires native builders/credentials/toolchain |

### Architecture invariants checked in the source

The 1.1 tree preserves the core rules that motivated the rewrite:

- server navigation and runtime/test/traffic patches use stable IDs instead of catalog scans;
- status does not carry server specs;
- table rendering is viewport-bounded;
- SQLite is not called from the TUI or arbitrary runtime tasks;
- structural subscription replacement is atomic;
- channels/rings have explicit capacities;
- runtime generations reject stale mutations;
- Primary config contains only selected runtime specs rather than the 10k catalog;
- TUN bridges through Primary SOCKS;
- system proxy is a separately owned/recoverable side effect;
- external commands use typed argv rather than shell interpolation;
- secrets/raw URIs are not normal log payloads.

## 5. Behavioral parity audit against `nekotui.zip`

### 5.1 Hotkeys and interaction model

The Go reference exposes the familiar keyboard surface: help/quit, `Tab`, arrows/j/k, paging, groups, import/details, two-step selection, AUX/pinned ports/LAN sharing, latency/speed, dedupe/drop unavailable, graph, system proxy/TUN/service, profiles, connections/info, subscription refresh and sort keys.

Bootstrap 1.1 keeps the same core meanings:

```text
?        help
q/Ctrl-C quit
Tab      Servers/Log focus
↑↓/j/k   navigation
PgUp/PgDn/Home/End navigation
Enter/Space two-step selected/Primary behavior
+ / Shift-Enter / Alt-Enter AUX toggle
Shift+1..9 pinned AUX slot
_        LAN sharing
0..4     sort
[ / ]    previous/next group
N / G    new/manage groups
P        profiles
p        paste/import
a        add/import
e/v      details/edit
D/Delete delete
y/Y/E/I  copy/export/import flows
l/L      latency current/all groups
s/S      speed actions (scope caveat below)
x/X/u    dedupe/drop unavailable
U/R      subscription refresh current/all
g        Off -> Primary -> All graph
o/t      system proxy / TUN
d/Ctrl-S service
A        autostart
m/i      connections/runtime info
Esc      modal back/cancel
```

The old tray hotkey is deliberately not advertised because tray is deferred by the handbook.

Two-step Primary behavior is separate from cursor movement and persisted selection. AUX actions operate on the cursor. Pinned AUX ports rebind atomically and do not silently shift if foreign-busy. LAN sharing is per active connection and visibly marked.

### 5.2 Groups, subscriptions and profiles

Source paths exist for create/rename/delete/reorder/switch groups, manual vs subscription groups, current/all subscription refresh, profiles and ordered split rules. Subscription replacement keeps stable IDs/telemetry for matching canonical nodes and invalidates the active compact catalog only after commit.

### 5.3 Import compatibility

Compared with bootstrap v1, 1.1 adds a much broader compatibility/mapping layer. Examples of conservative repair behavior:

- malformed percent escapes are repaired when the intended literal is unambiguous and a warning is emitted;
- display/control/bidi characters are stripped before terminal presentation;
- non-standard opaque-Base64 VLESS shape is recognized;
- protocol default ports are supplied only according to protocol/TLS evidence;
- legacy structured VLESS/VMess with Reality/SNI/fingerprint/ALPN signals now infer TLS before choosing a missing-port default, preventing an unsafe port-80 guess;
- `websocket`, `h2/http2` and related aliases normalize to canonical transport variants;
- unknown transport is rejected rather than silently becoming TCP;
- Reality requires a public key, validates/normalizes short ID, and may add the current compatibility fingerprint default with a repair warning;
- `randomized` uTLS fingerprint normalizes to the accepted `random` form;
- unsupported VLESS flow is rejected;
- VLESS packet encoding maps supported legacy aliases explicitly;
- Shadowsocks plain `chacha20` is not silently changed to `chacha20-ietf`;
- SIP003 plugin metadata is retained but marked runtime-incompatible;
- Hysteria2/TUIC require TLS and validate protocol-specific options;
- SOCKS password semantics are kept to SOCKS5.

Input may be literal text/clipboard, an existing file path/`file://`, a one-shot HTTP(S) URL, a subscription URL, nested Base64 or a mixed list. HTTP source limits, redirect limits, decompressed size and cancellation are explicit.

### 5.4 Tests — exact parity caveat

The legacy Go tester launches temporary sing-box instances for arbitrary servers and then performs HTTPS latency/speed probes through those proxies. In 1.1:

- latency current/all is an asynchronous 32-concurrency operation, but the probe itself currently measures direct TCP connect to the server endpoint;
- speed measurement uses SOCKS through already active runtime connections, with max concurrency 3;
- therefore the UI hotkeys exist and result fields update, but `s`/`S` do **not yet** exactly mean the legacy "every server in current group / every server in all groups through temporary sing-box" data-plane test.

This is a deliberate reported gap rather than a false parity claim.

## 6. UX/UI audit against `nekotui.png`

The supplied screenshot establishes a compact 185x46-style hierarchy rather than a conventional multi-pane admin UI. The Rust renderer follows that structure:

```text
runtime title/status + right-side global controls
current group/profile/source/totals + group controls
compact server action toolbar
table header + virtualized rows
log panel + traffic overlay
bottom hotkey strip
```

### Implemented visual/behavioral elements

- dark Catppuccin-Mocha-inspired palette;
- compact status density rather than large widgets/cards;
- pseudo-graphic keycaps such as `┤o├ System SOCKS`, `┤t├ TUN`, `┤G├ groups`;
- separate `>` cursor, `+` saved selection, `*` Primary and `-` AUX markers;
- distinct LAN-shared runtime marker;
- protocol badges and state/test styling;
- selected row background;
- responsive columns, with lower-priority test/traffic columns collapsing first;
- bounded log pane with focus/follow semantics;
- right-side graph overlay when width allows, one-line fallback at narrower widths;
- Braille graph history rather than an expensive canvas over every sample;
- separate upload/download autoscaling using a p95/spike-resistant scale and minimum floor;
- small decorative star/meteor layer isolated from server list formatting;
- action buttons/help/footer driven by the same hotkey registry.

### UI verification limitation

The source contains deterministic unit-level rendering helpers and virtualization tests, but this artifact environment could not execute Rust `TestBackend` snapshots. A full committed 185x46 cell-golden suite and manual screenshot comparison remain native verification work, not a passed claim in this report.

## 7. Database / large-list implementation

### Compact summary path

The active group SQL explicitly selects summary fields only:

```text
id, group_id, protocol, port, address, name,
geo_country_code, geo_city,
test_status, latency_ms, speed_down_mbps, speed_up_mbps,
traffic_up_total, traffic_down_total,
sort_order, search_key, update_rev
```

It does not select/decode `spec_json`, `raw_uri` or `source_meta_json`.

### Ownership and revisions

- one dedicated DB thread owns the long-lived SQLite connection;
- Tokio -> DB queue capacity is 128;
- WAL, foreign keys, STRICT tables and busy timeout are applied;
- group structural revision changes in the same transaction as relevant mutations;
- telemetry uses row `update_rev` without forcing structural catalog revision;
- server deletion updates selection to a deterministic nearest survivor before delete;
- traffic increments server totals and group aggregate totals transactionally;
- active compact projection is replaced after committed bulk mutation.

### Static 100k smoke performed

`python3 scripts/verify-static.py` creates a temporary database from the actual SQL migrations, inserts 100,000 synthetic summary/spec rows, executes the extracted summary column query and inspects `EXPLAIN QUERY PLAN`.

Latest run in the artifact container:

```text
PASS summary columns exclude full spec/raw/source metadata
PASS SQLite migration creates handbook core tables
PASS summary query uses group/order index
PASS 100k compact summary row count
INFO 100k compact SQLite summary: 232.3 ms in artifact container
```

The 232.3 ms number is **informational only**. It is a Python/host-SQLite artifact-container smoke, not the handbook's compiled Rust/bundled-SQLite reference benchmark. It therefore is not reported as a formal performance pass.

## 8. sing-box / runtime implementation

### Resolver / supply-chain path

- stable target is pinned to sing-box 1.13.21 in `upstream/sing-box.toml`;
- resolution prefers explicit config, bundled install path and dev override according to mode;
- version/capability logic is centralized in `neko-runtime::singbox`;
- release does not depend on ambient "latest" discovery;
- `xtask` contains host artifact fetch/check/extract logic.

The actual network fetch/check was **NOT RUN** in this environment, so literal manifest hashes/URLs are present but not independently re-verified here.

### Runtime planes

**Primary**
- one selected remote server only;
- local SOCKS inbound;
- profile direct/block/proxy objects and controller;
- optional local TUN bridge inbound.

**TUN**
- privileged sidecar;
- TUN infrastructure rules precede user split rules;
- ICMP direct, runtime-process exclusion, sniff and DNS hijack infrastructure;
- remote traffic is sent to the local Primary SOCKS bridge rather than duplicating credentials.

**AUX**
- independent unprivileged process;
- up to 15 SOCKS inbounds/outbound pairs;
- independent restart when AUX desired state changes.

### Process lifecycle

- private runtime directories/config permissions on Unix;
- exact binary argv, no shell;
- generated config validation before live replacement;
- stdout/stderr drained concurrently and redacted;
- listener/readiness checks;
- PID + process-start identity check before stop;
- bounded graceful/hard stop path;
- previous validated plan rollback attempt after a replacement start failure;
- runtime journals bridged to persistence;
- no process-name reaping.

### Traffic

The collector polls local sing-box controllers, publishes bounded/coalesced samples and batches persistent totals. Primary and All scopes are separated, and the TUN->Primary chain is not blindly double-counted. AUX per-server attribution is derived from controller tag information where available; extremely short flows between polling samples can still escape precise attribution and are documented as a current limitation.

## 9. Daemon / embedded implementation

### `nekotui --auto`

Source startup follows the handbook sequence in substance:

1. CLI/path/config/logging before terminal raw mode;
2. read daemon discovery/token;
3. probe `/v1/info` around the 750 ms budget;
4. healthy compatible daemon -> remote client, without opening DB/runtime ownership;
5. absent daemon -> acquire embedded owner lock, open DB, resolve sing-box, recover and create `AppService`;
6. if lock race fails, retry daemon probe for a bounded period;
7. fetch bootstrap state;
8. only then enter alternate/raw terminal.

`--embedded`, `--remote`, `--safe` and `--no-effects` are present.

### `nekotuid run`

The daemon composition root acquires runtime ownership, opens/migrates storage, resolves runtime, builds the same application service, binds the loopback API and only then publishes discovery. Shutdown removes discovery and reconciles runtime according to the daemon policy.

### API

- loopback-only default;
- bearer token stored separately;
- peer and Host validation;
- 1 MiB normal JSON limit, 32 MiB import envelope limit;
- compact status/groups/catalog/details APIs;
- mutation/test/subscription/service/doctor endpoints;
- bounded SSE replay (4096 events / 8 MiB) with heartbeat and resync semantics;
- TUI uses the same typed `Client` methods in embedded and remote modes.

## 10. Verification actually performed

The artifact environment has **no** `rustc`, `cargo`, `rustfmt`, `clippy`, `just` or `cargo-deny`, and no usable network path to install the pinned Rust toolchain. This is a hard distinction between static source verification and native validation.

### PASSED

Latest executed checks:

| Check | Result |
|---|---|
| `python3 scripts/verify-static.py` | PASS — 20 checks, 0 failed |
| Project TOML parse | PASS — 18 files |
| GitHub workflow YAML parse | PASS — 5 files |
| implementation placeholder scan | PASS — no `todo!`, `unimplemented!`, TODO/FIXME in implementation Rust |
| obvious shell-string execution scan | PASS |
| handbook queue/ring/limit markers | PASS — DB 128, parser jobs 2, runtime 64, UI 512, SSE 4096/8 MiB, graph 600 |
| API body limit markers | PASS — 1 MiB normal, 32 MiB import |
| visible-row source invariant | PASS |
| gross Rust delimiter scanner | PASS — lexical balance only, not compilation |
| SQLite migrations | PASS with host SQLite |
| 100k synthetic insertion/list | PASS |
| compact summary excludes full spec | PASS |
| `EXPLAIN QUERY PLAN` uses `idx_servers_group_order` | PASS |
| repository cache hygiene | PASS |
| `sh -n scripts/install.sh` | PASS |

### FAILED

No check that was actually executed in the artifact environment failed.

### NOT RUN / NOT VERIFIED

| Required native check | Status |
|---|---|
| `cargo generate-lockfile` | NOT RUN — no Cargo |
| `cargo check --workspace --all-targets --locked` | NOT RUN |
| `cargo build --workspace --locked` | NOT RUN |
| `cargo build --release --workspace --locked` | NOT RUN |
| `cargo fmt --all -- --check` | NOT RUN |
| `cargo clippy ... -D warnings` | NOT RUN |
| `cargo test --workspace --locked` | NOT RUN |
| parser/store/TUI/API Rust test suites | NOT RUN |
| Ratatui TestBackend goldens | NOT RUN |
| `cargo deny check` | NOT RUN |
| `cargo doc --workspace --no-deps` | NOT RUN |
| `xtask` real sing-box download/checksum/version | NOT RUN |
| real generated config `sing-box check` | NOT RUN |
| live Primary/AUX/TUN readiness | NOT RUN |
| embedded-vs-daemon E2E | NOT RUN |
| Linux/macOS privileged TUN smoke | NOT RUN |
| Windows UAC/helper/native proxy smoke | NOT RUN |
| system proxy mutation/restore smoke | NOT RUN |
| controlled 10k/50k UI latency benchmark | NOT RUN |
| 100k RSS target | NOT RUN |
| all five target packages | NOT RUN |
| signing/notarization/update switch/rollback | NOT RUN |

## 11. Known remaining limitations / blockers

These are intentionally visible rather than hidden behind stubs.

1. **Rust lock/build validation.** The included `Cargo.lock` is an explicit bootstrap seed because dependency resolution could not be run. A real lockfile must be generated with Rust 1.98.1 before `--locked` validation.
2. **Exact test parity.** Latency currently tests direct endpoint TCP; speed currently tests active SOCKS connections. The Go reference's temporary-sing-box HTTPS test of every server in current/all groups is not yet reproduced exactly.
3. **Windows system proxy.** Native HKCU/WinINet implementation is not complete.
4. **Windows clipboard.** Direct Win32 clipboard parity is not complete.
5. **Windows TUN helper.** The binary is intentionally narrow, but the full handbook SID-restricted named-pipe ACL + challenge token + daemon-death watchdog protocol remains unfinished and untested.
6. **Legacy SQLite migration.** `nekotui migrate` currently inspects/fails safely instead of converting released Go DB schemas with backup, mapping and migration report. Normal JSON/config import is much broader than bootstrap v1, but it is not a substitute for stable DB migration.
7. **Doctor bundle.** Redacted diagnostic summary exists; final zip/tar bundle assembly is not complete.
8. **Release/update hardening.** Signed manifest verification, versioned install switch, helper-driven Windows replacement, rollback, notarization/AuthentiCode and five-target release smoke remain release work.
9. **Golden/UI acceptance.** Source geometry/hotkeys/markers/graph match the reference contract by inspection, but compiled Ratatui goldens/manual 185x46 screenshot acceptance are still required.
10. **Traffic attribution edge.** Controller polling can miss very short AUX flows between samples.
11. **Diagnostics counters.** Several handbook diagnostics exist in DTO shape but are still zero/default rather than fully instrumented.
12. **Native privilege safety evidence.** Linux/macOS elevation paths are implemented at source level but have not been executed in this environment.

These gaps prevent a "stable v1 replacement" claim. They do **not** invalidate bootstrap 1.1 as an MVP/PoC source iteration for the requested Rust architecture and UI/data-flow direction.

## 12. Changes since bootstrap v1

Major additions/fixes in 1.1 include:

- broader structured importer and legacy field repair/mapping;
- Xray/Happ/Amnezia-shaped compatibility paths and additional fixtures;
- HTTP/file/clipboard/import-source policy and limits;
- safer TLS/Reality inference for incomplete legacy structured entries;
- group/profile/split-rule CRUD and more complete store transactions;
- deletion selection fallback and traffic aggregate persistence;
- subscription operation registry/cancellation/replacement behavior;
- runtime journal/recovery bridge;
- Linux/macOS TUN elevation path and macOS sudo-ticket refresh;
- system-proxy snapshot/fingerprint/restore ownership logic;
- runtime controller traffic collection and live-flow querying;
- richer daemon/embedded lifecycle and API surface;
- full modal enum/workflows used by the current TUI;
- pseudo-graphic keycap controls in header/group bar/toolbar/footer;
- dense Braille Primary/All traffic history and automatic scaling;
- decorative effects isolated from catalog rendering;
- static architecture verifier with 100k compact-SQL smoke.

## 13. Required first-run sequence on a real development host

From the repository root:

```sh
just setup
```

`just setup` must produce the **real** `Cargo.lock` and fetch/verify the pinned host sing-box artifact. Then run, in order:

```sh
just static-check
just verify-fast
just test-parser
just test-store
just test-golden
just test-e2e
just sing-box-check
```

Then exercise the product modes:

```sh
just run-embedded
```

and separately:

```sh
just run-daemon
# another terminal
just run-remote
```

For performance evidence after correctness:

```sh
just bench-large
```

For native/elevated behavior, use the explicit host-specific smoke recipes/tests; these must not be run implicitly by untrusted CI.

## 14. Packaging statement

The bootstrap 1.1 source archive is intended to contain the full repository source/config/docs/fixtures and **exclude generated build caches**. It does not bundle the Go reference implementation. The normative handbook/research/reference materials kept under `docs/` are documentation/reference copies, not code dependencies.

The release artifact should be treated as:

> **source-level bootstrap/MVP iteration requiring the first native Rust verification pass before acceptance**, not as a pre-verified stable binary release.
