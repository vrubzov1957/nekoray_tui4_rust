# nekotui-rs — Implementation Foundation Handbook v1

**Статус:** proposed architecture constitution for bootstrap and MVP implementation  
**Дата:** 2026-09-03  
**Рабочее имя:** `nekotui-rs`  
**Продуктовые референсы:** существующий NekoTUI и `nekotui.png`  
**Предшествующее исследование:** `nekotui-rs-foundation-research-v1.md`  
**Цель документа:** зафиксировать конкретную implementation architecture. После утверждения maintainer/LLM не должен заново выбирать стек, process model, storage model, API transport, state ownership или UI architecture без ADR.

---

## 0. Как пользоваться этим документом

Этот handbook является **нормативным**, а не обзорным. Формулировки `MUST`, `MUST NOT`, `SHOULD`, `MAY` имеют обычный RFC-смысл.

При конфликте решений приоритет такой:

1. утверждённый ADR, созданный после этого handbook;
2. этот handbook;
3. foundation research;
4. исходники старого NekoTUI как behavioral/UX reference;
5. удобство конкретной реализации.

Старый Go-код **не является архитектурным шаблоном**. Его UI/UX и наблюдаемое поведение являются compatibility target. Пока права на прямой перенос кода/fixtures не подтверждены письменно, Rust-реализация ведётся как clean behavioral reimplementation: идеи, поведение и black-box результаты можно воспроизводить, исходный код нельзя механически переводить/копировать.

Любая реализация, которая компилируется, но нарушает performance invariants, ownership boundaries или crash-recovery rules ниже, считается архитектурно неверной.

---

## 1. Зафиксированные решения

Ниже нет вариантов для повторного выбора в bootstrap.

| Область | Решение |
|---|---|
| Язык | Rust `1.99.1`, edition 2024, pinned `rust-toolchain.toml` |
| TUI | Ratatui `0.30.2` + Crossterm `0.29` |
| Async | Tokio `1.53.1` multi-thread runtime |
| DB | SQLite через `rusqlite 0.40.1`, feature `bundled`, WAL, STRICT |
| DB access | один dedicated `DbActor` thread; никаких SQLite calls на UI thread |
| HTTP | Axum `0.8.9` server + Reqwest `0.13.4` client, `native-tls` (platform stack; see ADR-0050) |
| Daemon transport | loopback HTTP/1.1 JSON commands/snapshots + SSE event stream |
| Data plane | внешний pinned sing-box; proxy protocols на Rust не реализуем |
| Runtime topology | Primary + privileged TUN sidecar + AUX process |
| Large-list model | compact `ServerSummary` + lazy `ServerSpec`, O(1) ID indexes, visible rows only |
| Embedded/daemon | один `AppService`; TUI либо получает embedded handle, либо local API client |
| Runtime ownership | ровно один owner per user installation; daemon и embedded backend не управляют runtime одновременно |
| Parser | собственная compatibility pipeline поверх зрелых URL/Base64/JSON/YAML primitives |
| IDs | typed UUIDv7 newtypes; JSON/SQLite representation — canonical UUID string |
| Config | versioned JSON config, atomic write, separate from SQLite |
| Linux daemon | systemd user service |
| macOS daemon | LaunchAgent для CLI-first MVP |
| Windows daemon | Task Scheduler LogonTrigger, limited interactive user token |
| Windows TUN | per-session elevated helper, живущий только пока активен TUN; named pipe с ACL текущего SID |
| Linux system proxy | GNOME `gsettings` adapter only in MVP; unsupported DE returns explicit error |
| macOS system proxy | `/usr/sbin/networksetup` with snapshot/restore |
| Windows system proxy | HKCU Internet Settings + WinINet refresh |
| Tray | deferred; будущий tray только stateless API client |
| Update | signed manifest + verified versioned install + helper-driven switch; no unsigned/latest-at-runtime update |
| CI | fmt/clippy/test/goldens/compat/cargo-deny; Actions pinned by full SHA |
| Perf target | 10k normal, 50k supported, 100k stress/headroom |

### 1.1 Performance invariants

Эти правила нельзя ослаблять локальной оптимизацией API/UI:

- cursor movement, selection patch, runtime marker patch, traffic patch: **O(1)** относительно размера группы;
- server table render: **O(number of visible rows)**;
- sort/filter/reload MAY be O(n) / O(n log n), но только по явному событию, не на frame/tick;
- status snapshot MUST NOT содержать каталог серверов;
- event MUST carry changed data only; bulk structural mutation invalidates snapshot instead of sending 100k full specs;
- list/query/render path MUST NOT deserialize `spec_json`;
- no unbounded channels/rings/queues;
- no background task may mutate `UiState` or terminal directly;
- no user-visible action may require scanning `ServerSpec` of every row unless это сама bulk import/export operation.

Initial release acceptance targets на reference laptop, release build:

- 10k cursor key → completed draw p95 <= 16 ms;
- 50k cursor key → completed draw p95 <= 25 ms;
- no navigation stall > 50 ms;
- 10k compact DB snapshot warm <= 100 ms target, cold <= 250 ms target;
- RSS at 100k summaries excluding sing-box <= 150 MiB target;
- `render_visible_rows_80` at 100k MUST stay close to 10k result; growth with catalog size is treated as a bug.

Targets MAY be recalibrated only by ADR with measured reference hardware; invariants above do not change.

---

## 2. MVP, deferred scope, explicit non-goals

### 2.1 MVP — replacement-ready core

MVP MUST contain:

- groups: create/rename/delete/switch/reorder;
- manual groups and one subscription source per subscription group;
- import from clipboard/text/file/URL;
- subscription refresh with stable identity and metadata preservation;
- formats/protocols needed by current NekoTUI: VLESS, VMess, Shadowsocks, Trojan, Hysteria2, TUIC, SOCKS; Clash/Mihomo YAML, sing-box JSON, Xray JSON, Happ, Amnezia-compatible inputs, nested Base64/raw URI lists;
- server details/edit/delete/reorder/sort/dedupe/drop unavailable;
- canonical URI copy, group URI export, versioned JSON import/export;
- profiles: `global_proxy`, `direct`, `block`, `rule_based`;
- split rules: domain, suffix, keyword, regex, IP CIDR, process name, package name, geosite, geoip; actions direct/proxy/block; ordered first-match semantics;
- Primary SOCKS and up to 15 AUX SOCKS = max 16 simultaneous connections;
- fixed/pinned AUX port hotkeys and per-connection LAN sharing;
- latency test, speed test, test progress/cancel;
- traffic counters, Primary/All graph, active connection view;
- TUN and system proxy;
- log panel and diagnostic logs;
- TUI visual/hotkey parity with reference;
- embedded mode and daemon mode with automatic daemon probe/fallback;
- Linux x86_64/aarch64, macOS x86_64/aarch64, Windows x86_64;
- one-way migration from known old NekoTUI data after backup;
- crash recovery for process ownership and system proxy;
- `doctor` command;
- signed release artifacts and signed update manifest.

### 2.2 Deferred scope

Not required to call core MVP complete:

- system tray;
- KDE/native proxy adapter beyond explicit GNOME support;
- Windows SCM service/headless multi-user service;
- macOS app-bundle `SMAppService` privileged helper;
- remote/LAN daemon API;
- FTS5 search;
- database encryption/keychain abstraction;
- general plugin SDK;
- extra sing-box protocols/endpoints not present in NekoTUI parity set;
- 32-bit targets;
- full GUI;
- mobile;
- Homebrew/native distro packages beyond release archives and installer scripts;
- rich updater UI/history; core verified updater is enough;
- 1M node production guarantee.

### 2.3 Explicit non-goals

The project MUST NOT:

- implement TLS, QUIC or proxy protocol transports itself;
- embed sing-box as a linked Rust library;
- expose daemon on `0.0.0.0` in MVP;
- make tray or TUI a second runtime owner;
- share the live legacy Go SQLite DB;
- persist per-250ms traffic samples to SQLite;
- add an actor framework/Rayon/ORM just because they are available;
- create a crate per protocol or per screen;
- optimize by unsafe code before profiling shows a material need. Workspace default policy is `#![forbid(unsafe_code)]`; platform FFI is the only exception and is isolated in `neko-platform` with documented `// SAFETY:` blocks.

---

## 3. Repository tree and subsystem boundaries

Canonical initial tree:

```text
nekotui-rs/
├── Cargo.toml
├── Cargo.lock
├── rust-toolchain.toml
├── rustfmt.toml
├── clippy.toml
├── deny.toml
├── justfile
├── README.md
├── CHANGELOG.md
├── LICENSES/
├── THIRD_PARTY_NOTICES
│
├── crates/
│   ├── neko-domain/
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── ids.rs
│   │       ├── server.rs
│   │       ├── group.rs
│   │       ├── profile.rs
│   │       ├── runtime.rs
│   │       ├── operation.rs
│   │       ├── event.rs
│   │       ├── error.rs
│   │       └── dto.rs
│   │
│   ├── neko-store/
│   │   ├── migrations/
│   │   │   ├── 0001_initial.sql
│   │   │   └── ...
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── actor.rs
│   │       ├── migrations.rs
│   │       ├── catalog.rs
│   │       ├── groups.rs
│   │       ├── profiles.rs
│   │       ├── runtime_journal.rs
│   │       └── legacy_import.rs
│   │
│   ├── neko-import/
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── source.rs
│   │       ├── detector.rs
│   │       ├── container.rs
│   │       ├── normalize.rs
│   │       ├── canonical.rs
│   │       ├── export.rs
│   │       └── protocols/
│   │           ├── mod.rs
│   │           ├── vless.rs
│   │           ├── vmess.rs
│   │           ├── shadowsocks.rs
│   │           ├── trojan.rs
│   │           ├── hysteria2.rs
│   │           ├── tuic.rs
│   │           └── socks.rs
│   │
│   ├── neko-runtime/
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── coordinator.rs
│   │       ├── plan.rs
│   │       ├── supervisor.rs
│   │       ├── ports.rs
│   │       ├── recovery.rs
│   │       ├── traffic.rs
│   │       ├── tests.rs
│   │       └── singbox/
│   │           ├── mod.rs
│   │           ├── capabilities.rs
│   │           ├── compiler.rs
│   │           ├── config.rs
│   │           └── validator.rs
│   │
│   ├── neko-platform/
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── paths.rs
│   │       ├── process.rs
│   │       ├── identity.rs
│   │       ├── clipboard.rs
│   │       ├── service.rs
│   │       ├── system_proxy.rs
│   │       ├── elevation.rs
│   │       ├── linux/
│   │       ├── macos/
│   │       └── windows/
│   │
│   ├── neko-control/
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── app.rs
│   │       ├── catalog.rs
│   │       ├── commands.rs
│   │       ├── queries.rs
│   │       ├── operations.rs
│   │       ├── event_hub.rs
│   │       ├── runtime_service.rs
│   │       ├── subscription_service.rs
│   │       └── diagnostics.rs
│   │
│   ├── neko-api/
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── client.rs
│   │       ├── server.rs
│   │       ├── auth.rs
│   │       ├── routes.rs
│   │       ├── sse.rs
│   │       └── wire.rs
│   │
│   └── neko-tui/
│       └── src/
│           ├── lib.rs
│           ├── app.rs
│           ├── state.rs
│           ├── reducer.rs
│           ├── action.rs
│           ├── input.rs
│           ├── layout.rs
│           ├── theme.rs
│           ├── render.rs
│           ├── table.rs
│           ├── logs.rs
│           ├── traffic.rs
│           └── modal/
│               ├── mod.rs
│               ├── help.rs
│               ├── add.rs
│               ├── server.rs
│               ├── groups.rs
│               ├── profiles.rs
│               ├── service.rs
│               └── connections.rs
│
├── bins/
│   ├── nekotui/
│   │   ├── Cargo.toml
│   │   └── src/main.rs
│   ├── nekotuid/
│   │   ├── Cargo.toml
│   │   └── src/main.rs
│   └── nekotui-win-helper/
│       ├── Cargo.toml
│       └── src/main.rs
│
├── tools/
│   └── xtask/
│       ├── Cargo.toml
│       └── src/
│           ├── main.rs
│           ├── upstream.rs
│           ├── package.rs
│           ├── release.rs
│           ├── perf_data.rs
│           └── sign.rs
│
├── upstream/
│   └── sing-box.toml
├── fixtures/
│   ├── import/
│   ├── export/
│   ├── singbox/
│   ├── tui/
│   ├── legacy-db/
│   └── perf/
├── benches/
│   ├── catalog.rs
│   ├── tui.rs
│   └── import.rs
├── packaging/
│   ├── linux/systemd/
│   ├── macos/launchd/
│   ├── windows/
│   └── licenses/
├── scripts/
│   ├── install.sh
│   └── install.ps1
├── docs/
│   ├── adr/
│   ├── architecture/
│   └── release.md
└── .github/workflows/
    ├── ci.yml
    ├── native.yml
    ├── nightly.yml
    ├── fuzz.yml
    └── release.yml
```

### 3.1 Crate responsibilities

#### `neko-domain`

Pure data semantics. MUST NOT depend on Tokio, Ratatui, rusqlite, Axum, Reqwest or OS APIs. Contains IDs, enums, server specs/summaries, runtime desired/applied/observed structures, events and stable error codes/DTOs.

#### `neko-store`

Owns SQLite schema, migrations and typed queries. It receives/returns domain values. It MUST NOT know TUI, HTTP or sing-box JSON.

#### `neko-import`

Owns source loading policy-independent parsing primitives, detection, protocol parsing, normalization, canonical identity and export. HTTP/file bytes are supplied through `SourceLoader`; parser code itself MUST be deterministic and side-effect free.

#### `neko-runtime`

Owns sing-box compatibility/compiler, runtime plans, process lifecycle, local port planning, traffic/test orchestration and crash recovery logic. It does not own user interaction or HTTP routing.

#### `neko-platform`

The only place for OS-specific filesystem/service/proxy/elevation/process identity and clipboard implementations. Cross-platform crates consume narrow traits/types from this crate.

#### `neko-control`

Application use-cases and state coordination. Owns `AppService`, active catalog projection, operation registry, event hub and reconciliation commands. This is the business orchestration boundary.

#### `neko-api`

Transport adapter around `AppService`: local Axum server, auth/SSE, Reqwest remote client, plus an enum `Client` that gives the TUI the same typed interface in embedded and remote modes.

#### `neko-tui`

Ratatui state/reducer/render/input/modals. No SQLite, no direct sing-box process management, no OS system-proxy calls. All side effects go through `neko_api::Client` or the platform clipboard adapter.

#### Binaries

- `nekotui`: CLI + TUI composition root.
- `nekotuid`: daemon composition root + service management subcommands.
- `nekotui-win-helper`: Windows-only elevated TUN supervisor. It is never a general command runner.
- `xtask`: developer/release tooling only, never shipped as runtime dependency.

### 3.2 Dependency direction

Normative direction:

```text
                         neko-domain
                 _________/ |  \_________
                /           |            \
          neko-store   neko-import   neko-platform
                \           |            /
                 \          |           /
                       neko-runtime
                            |
                       neko-control
                            |
                        neko-api
                            |
                        neko-tui

bins compose crates; no library crate depends on bins or xtask.
```

Allowed practical edges:

- `neko-runtime -> neko-store` is **not** allowed. Runtime persistence goes through control/store ports supplied by `neko-control`.
- `neko-import -> neko-platform` is **not** allowed. Source bytes are injected.
- `neko-tui -> neko-platform` is allowed only for clipboard/terminal environment helper, not runtime/system side effects.
- `neko-api -> neko-control` is expected.

If a new dependency edge creates a cycle, the fix is to move the contract downward, not to introduce service locators/global state.

---

## 4. Bootstrap sequence — repository implementation order

The first implementation MUST proceed in this order. Do not start by drawing the full UI.

### Bootstrap 0 — workspace skeleton

Create:

1. root workspace and pinned toolchain;
2. all core crates/bins with minimal compile-only `lib.rs`/`main.rs`;
3. `justfile`, `deny.toml`, CI skeleton;
4. workspace lint policy;
5. build metadata module (`version`, `commit`, `build_date`, `distribution`, `sing_box_version`).

Workspace lints:

```toml
[workspace.lints.rust]
unsafe_code = "forbid"
missing_debug_implementations = "warn"
unreachable_pub = "warn"

[workspace.lints.clippy]
all = "warn"
pedantic = "warn"
```

Each crate uses `lints.workspace = true`. `neko-platform` explicitly overrides `unsafe_code` only in target-specific FFI modules.

Exit: `just verify-fast` passes on an empty vertical skeleton.

### Bootstrap 1 — domain and schema

Implement first:

- ID newtypes;
- `ServerSpec`, `ServerSummary`, `Group`, `Profile`, runtime states;
- `AppError` codes;
- initial DB migration;
- `DbActor` and basic CRUD;
- deterministic perf dataset generator.

Exit: create 100k synthetic servers, write them, load summary snapshot without decoding spec JSON, benchmark exists.

### Bootstrap 2 — parser compatibility

Implement source detector/container decoder/core URI protocols/normalizer/canonical dedupe and import report. Build fixture corpus before HTTP subscription refresh.

Exit: own fixtures round-trip and malformed input tests pass; 10k import is bounded and cancellable.

### Bootstrap 3 — Primary vertical slice

Implement:

- sing-box resolver/capabilities;
- compiler for one selected server;
- `sing-box check` validation;
- Primary supervisor;
- `AppService::set_runtime_desired`;
- traffic skeleton;
- embedded CLI command that can connect/stop one server without TUI.

Exit: one server can be selected, started on local SOCKS, readiness is observed, stop/crash cleanup works.

### Bootstrap 4 — AUX + TUN + profiles

Add AUX process and TUN sidecar, profile routing, system proxy ownership and platform adapters. Windows helper must exist before claiming Windows TUN parity.

Exit: Primary/TUN/AUX process plans are independently restartable and journaled; profile rule fixtures compile through pinned sing-box.

### Bootstrap 5 — API and daemon

Add local auth, snapshots, SSE replay, `nekotuid`, owner lock and embedded/daemon auto selection.

Exit: the same control tests run through embedded client and daemon client; daemon reconnect/resync is tested.

### Bootstrap 6 — TUI parity

Only now implement the complete reference UI/hotkeys/modals. This prevents UI architecture from becoming the accidental service layer.

Exit: cell golden tests and 10k/50k interaction performance pass.

### Bootstrap 7 — release hardening

Migration, doctor, package, signed update, platform service installers, signing/notarization, fuzz/nightly perf.

---

## 5. Runtime startup and shutdown sequences

### 5.1 `nekotui` default (`--auto`)

Exact startup order:

1. parse CLI; no terminal raw mode yet;
2. resolve platform paths;
3. initialize file logging and panic hook;
4. load new versioned config; recover/quarantine malformed config;
5. read the daemon's discovery record (`daemon.json`) and the token beside it, both from the **data**
   directory (the pre-`ADR-0202` runtime location is read as a fallback, paired with its own token); a
   record whose process is gone is "no daemon"; one whose process is live but whose token is missing
   or empty is an actionable error naming the pid, the file and the restart (§13.1);
6. probe `/v1/info` with 750 ms timeout;
7. if healthy and API major compatible: create remote `neko_api::Client`; **do not open DB and do not acquire runtime owner lock**;
8. if daemon absent: create embedded backend:
   - acquire runtime owner lock;
   - open/migrate DB;
   - resolve pinned sing-box and capabilities;
   - run crash recovery;
   - start `AppService` and embedded client;
9. if daemon record exists but is live/incompatible: show actionable error; MUST NOT silently create a second runtime owner;
10. fetch bootstrap snapshot: info/status/groups/active catalog summary/log tail;
11. only after backend is usable enter Crossterm raw mode + alternate screen;
12. start TUI event loop.

Race rule: if daemon starts between steps 6 and 8 and embedded lock acquisition fails, retry daemon probe once for up to 1 second. If still unresolved, return `runtime_owned_elsewhere`.

CLI overrides:

- `--embedded`: skip daemon probe and require owner lock;
- `--remote`: require compatible daemon, no fallback;
- `--no-effects`: disable decorative effects;
- `--safe`: embedded UI with effects off and no automatic runtime recovery/start; diagnostics mode.

### 5.2 `nekotuid run`

Exact order:

1. paths/logging/config;
2. acquire runtime owner lock as `daemon`;
3. open/migrate DB;
4. resolve sing-box;
5. recover runtime/system proxy journals;
6. construct store/import/runtime/platform services;
7. start `AppService` actors;
8. bind API only to `127.0.0.1:47310` by default; optionally also `[::1]` after same token checks;
9. write `daemon.json` atomically only after listener is live;
10. emit `BackendReady` event;
11. on shutdown stop accepting mutations, cancel operations, reconcile safe runtime shutdown only when requested by service stop policy, flush traffic totals/logs, remove discovery file, release owner lock.

A daemon process restart MAY recover and keep desired runtime. A user request to `service stop` MUST stop managed runtime and restore owned system proxy before service exits unless `--leave-runtime` is an explicit admin/debug flag; the TUI never uses that flag.

### 5.3 TUI shutdown

- `q`/Ctrl+C closes TUI.
- In remote mode daemon/runtime are untouched.
- In embedded mode, if runtime is active, UI asks once: `Stop runtime and quit` / `Leave runtime requires daemon handoff` / `Cancel`.
- Embedded process MUST NOT orphan sing-box intentionally. “Leave running” is implemented only by successful handoff to installed daemon; otherwise option is unavailable.
- Terminal restoration runs in a guard even on panic.

---

## 6. Core IDs, structures and contracts

### 6.1 IDs

Use UUIDv7 for every newly-created persistent/application identity:

```rust
#[repr(transparent)] pub struct ServerId(Uuid);
#[repr(transparent)] pub struct GroupId(Uuid);
#[repr(transparent)] pub struct SubscriptionId(Uuid);
#[repr(transparent)] pub struct ProfileId(Uuid);
#[repr(transparent)] pub struct RuleId(Uuid);
#[repr(transparent)] pub struct OperationId(Uuid);
#[repr(transparent)] pub struct InstanceId(Uuid);
```

Rules:

- internal identity is never row number;
- JSON and SQLite store lower-case canonical UUID strings;
- migration generates UUIDv7 IDs and builds an explicit old→new mapping transactionally;
- `Display` is safe for IDs; secrets never implement unrestricted `Debug`.

### 6.2 Server summary

`ServerSummary` is the only server type allowed in list/search/sort/render/status paths.

```rust
pub struct ServerSummary {
    pub id: ServerId,
    pub group_id: GroupId,
    pub protocol: ProtocolKind,
    pub address: Arc<str>,
    pub port: u16,
    pub name: Arc<str>,
    pub geo_country_code: Option<Arc<str>>,
    pub geo_city: Option<Arc<str>>,
    pub test_status: TestStatus,
    pub latency_ms: Option<u32>,
    pub speed_down_mbps: Option<f32>,
    pub speed_up_mbps: Option<f32>,
    pub traffic_up_total: u64,
    pub traffic_down_total: u64,
    pub sort_order: i64,
    pub search_key: Arc<str>,
    pub update_rev: u64,
}
```

`Arc<str>` is used for long shared summary strings; no blanket interning crate is introduced.

### 6.3 Protocol spec

```rust
pub enum ProtocolKind {
    Vless, Vmess, Shadowsocks, Trojan, Hysteria2, Tuic, Socks,
}

pub enum ServerSpec {
    Vless(VlessSpec),
    Vmess(VmessSpec),
    Shadowsocks(ShadowsocksSpec),
    Trojan(TrojanSpec),
    Hysteria2(Hysteria2Spec),
    Tuic(TuicSpec),
    Socks(SocksSpec),
}
```

Common normalized types:

```rust
pub struct Endpoint { pub host: String, pub port: u16 }

pub enum Transport {
    Tcp,
    WebSocket { path: String, host: Option<String> },
    Grpc { service_name: String },
    Http { path: Option<String>, host: Option<String> },
    HttpUpgrade { path: String, host: Option<String> },
}

pub enum TlsMode { Disabled, Tls, Reality }

pub struct TlsOptions {
    pub mode: TlsMode,
    pub server_name: Option<String>,
    pub alpn: Vec<String>,
    pub allow_insecure: bool,
    pub utls_fingerprint: Option<String>,
    pub certificate_pin_sha256: Option<String>,
    pub reality: Option<RealityOptions>,
}

pub struct RealityOptions {
    pub public_key: String,
    pub short_id: Option<String>,
}
```

Protocol payloads preserve the current NekoTUI semantic fields:

- VLESS: endpoint, UUID, flow (`xtls-rprx-vision` or none), transport, TLS/Reality, compatibility packet-encoding metadata;
- VMess: endpoint, UUID, transport, TLS;
- Trojan: endpoint, password, transport, TLS;
- Shadowsocks: endpoint, method, password, optional imported plugin metadata; unsupported SIP003 plugin is preserved for round-trip but marked runtime-incompatible until compiler support exists;
- Hysteria2: endpoint, password/auth, TLS, obfs + obfs password, up/down Mbps hints;
- TUIC: endpoint, UUID, password, TLS, congestion control, UDP relay mode, UDP-over-stream;
- SOCKS: endpoint, version, optional username/password.

Every spec includes:

```rust
pub struct SourceMeta {
    pub source_kind: SourceKind,
    pub source_name: Option<String>,
    pub imported_at_ms: i64,
    pub original_format: ImportFormat,
}
```

Raw imported text is optional and sensitive. It is retained only when required for round-trip/debug import report; list DTOs never expose it.

### 6.4 Runtime compatibility is explicit

Normalization returns a valid semantic spec even when the pinned sing-box cannot execute it:

```rust
pub enum RuntimeCompatibility {
    Supported,
    Unsupported { reason_code: String, message: String },
}
```

Import MUST NOT silently mutate a semantically distinct protocol to “something close”. Repairs such as transport alias normalization are reported; unsafe mapping is rejected.

### 6.5 Dedupe identity v1

`dedupe_key` is SHA-256 of a domain-separated canonical identity, not display name and not raw URI.

Canonical writer uses a fixed field order and length-prefixed UTF-8 values:

```text
nekotui-dedupe-v1\0
protocol\0<...>
endpoint_host\0<...>
endpoint_port\0<...>
auth_identity\0<...>
transport_identity\0<...>
tls/reality_identity\0<...>
protocol_specific_identity\0<...>
```

Display name, geo, test results, traffic, source URL and sort order are excluded. Any change to canonicalization requires a new dedupe schema version and ADR because it affects stable IDs/history on subscription refresh.

### 6.6 Groups, subscriptions and profiles

```rust
pub enum GroupKind { Manual, Subscription }

pub struct GroupSummary {
    pub id: GroupId,
    pub name: String,
    pub kind: GroupKind,
    pub revision: u64,
    pub server_count: u32,
    pub traffic_up_total: u64,
    pub traffic_down_total: u64,
    pub last_update_at_ms: Option<i64>,
    pub last_error: Option<String>,
}

pub enum ProfileMode { GlobalProxy, Direct, Block, RuleBased }
pub enum RuleAction { Direct, Proxy, Block }
pub enum RuleKind {
    Domain, Suffix, Keyword, Regex, IpCidr,
    ProcessName, PackageName, Geosite, GeoIp,
}
```

Rule ordering is `sort_order ASC, id ASC`; first matching sing-box route rule wins. `final_outbound` is one of direct/proxy/block. DNS policy mirrors domain-based direct/proxy rules; block remains a traffic reject and does not invent a DNS reject behavior.

### 6.7 Desired / Applied / Observed runtime

```rust
pub struct RuntimeConnection {
    pub group_id: GroupId,
    pub server_id: ServerId,
    pub profile_id: ProfileId,
    pub socks_port: Option<u16>,   // None = allocator chooses role port
    pub primary: bool,
    pub share_lan: bool,
}

pub struct DesiredRuntime {
    pub generation: u64,
    pub profile_id: ProfileId,
    pub socks_enabled: bool,
    pub tun_enabled: bool,
    pub connections: Vec<RuntimeConnection>, // max 16
}

pub struct AppliedRuntime {
    pub generation: u64,
    pub plan_hash: Option<PlanHash>,
    pub status: RuntimeStatus,
    pub connections: Vec<AppliedConnection>,
    pub slots: SlotStates,
    pub last_error: Option<PublicError>,
}

pub struct ObservedRuntime {
    pub owner: RuntimeOwner,
    pub slots: Vec<ObservedSlot>,
    pub ports: Vec<ObservedPort>,
    pub foreign_process_detected: bool,
}
```

Invariants:

- `tun_enabled => socks_enabled`;
- `connections.len() <= 16`;
- exactly one primary connection when runtime enabled;
- primary is `connections[0]` after normalization;
- server identity is ID; row index never enters backend contracts;
- desired can differ from applied after an apply failure; UI displays this explicitly;
- stale completion from older generation MUST NOT overwrite newer generation state.

---

## 7. Persistent storage and migrations

### 7.1 New file locations and side-by-side safety

The Rust version MUST NOT reuse `nekotui.db` in place.

New filenames are versioned:

- config: `config-v1.json`;
- DB: `catalog-v1.sqlite3`;
- daemon discovery: `daemon.json`;
- API token: `daemon.token`;
- runtime owner: `runtime-owner.json`;
- logs: `logs/nekotui.log` / `logs/nekotuid.log`.

The daemon's **control files** — discovery `daemon.json` and token `daemon.token` — live in the
**data** directory on every platform, not in the runtime directory (`ADR-0202`). The runtime directory
is derived state that the OS may empty (on macOS it is the swept `$TMPDIR` tree), while the token is
a credential minted once and the record names a live process; a daemon that outlived a sweep used to
leave a record without the token that authenticated it. A build from before `ADR-0202` is still
reachable: the runtime location is read as a fallback, paired with its own token, and removed once a
new daemon has advertised itself.

Old Go files are read-only migration sources and remain untouched except optional user-approved archival copy.

Platform roots are defined in `neko-platform::paths`, not scattered literals:

- Linux: XDG config/data/state/runtime dirs, with standard `~/.config`, `~/.local/share`, `~/.local/state` fallbacks;
- macOS: `~/Library/Application Support/NekoTUI`, `~/Library/Logs/NekoTUI`, private `$TMPDIR/NekoTUI-<uid>` runtime;
- Windows: `%APPDATA%\NekoTUI` config, `%LOCALAPPDATA%\NekoTUI` data/log/runtime.

### 7.2 SQLite pragmas

Every opened DB connection applies:

```sql
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA busy_timeout = 5000;
```

`DbActor` owns the connection for process lifetime. Connection is not behind a global `Mutex` used from arbitrary async tasks.

### 7.3 Initial schema

`0001_initial.sql` is normative in shape; implementation can adjust harmless constraints/index syntax but not split-summary semantics.

```sql
CREATE TABLE schema_migrations (
    version     INTEGER PRIMARY KEY,
    applied_at  INTEGER NOT NULL
) STRICT;

CREATE TABLE groups (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    kind                TEXT NOT NULL CHECK(kind IN ('manual','subscription')),
    revision            INTEGER NOT NULL DEFAULT 1,
    traffic_up_total    INTEGER NOT NULL DEFAULT 0,
    traffic_down_total  INTEGER NOT NULL DEFAULT 0,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE TABLE subscriptions (
    id              TEXT PRIMARY KEY,
    group_id        TEXT NOT NULL UNIQUE REFERENCES groups(id) ON DELETE CASCADE,
    url             TEXT NOT NULL,
    source_type     TEXT NOT NULL DEFAULT 'auto',
    enabled         INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
    user_agent      TEXT,
    etag            TEXT,
    last_modified   TEXT,
    source_rev      INTEGER NOT NULL DEFAULT 1,
    last_update_at  INTEGER,
    last_error      TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
) STRICT;

CREATE TABLE servers (
    id                  TEXT PRIMARY KEY,
    group_id            TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
    protocol            TEXT NOT NULL,
    address             TEXT NOT NULL,
    port                INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),
    name                TEXT NOT NULL,
    geo_country_code    TEXT,
    geo_city            TEXT,
    dedupe_schema       INTEGER NOT NULL DEFAULT 1,
    dedupe_key          TEXT NOT NULL,
    sort_order          INTEGER NOT NULL,
    test_status         TEXT NOT NULL DEFAULT 'unknown',
    latency_ms          INTEGER,
    speed_down_mbps     REAL,
    speed_up_mbps       REAL,
    last_test_at        INTEGER,
    traffic_up_total    INTEGER NOT NULL DEFAULT 0,
    traffic_down_total  INTEGER NOT NULL DEFAULT 0,
    search_key          TEXT NOT NULL,
    update_rev          INTEGER NOT NULL DEFAULT 1,
    spec_schema_version INTEGER NOT NULL,
    spec_json           TEXT NOT NULL,
    raw_uri             TEXT,
    source_meta_json    TEXT,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE INDEX idx_servers_group_order
    ON servers(group_id, sort_order, id);
CREATE UNIQUE INDEX idx_servers_group_dedupe
    ON servers(group_id, dedupe_key);
CREATE INDEX idx_servers_group_name
    ON servers(group_id, name);

CREATE TABLE profiles (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    mode                TEXT NOT NULL,
    selected_group_id   TEXT REFERENCES groups(id) ON DELETE SET NULL,
    selected_server_id  TEXT REFERENCES servers(id) ON DELETE SET NULL,
    final_outbound      TEXT NOT NULL DEFAULT 'proxy',
    active              INTEGER NOT NULL DEFAULT 0 CHECK(active IN (0,1)),
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE UNIQUE INDEX idx_profiles_one_active
    ON profiles(active) WHERE active = 1;

CREATE TABLE split_rules (
    id          TEXT PRIMARY KEY,
    profile_id  TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    action      TEXT NOT NULL,
    kind        TEXT NOT NULL,
    value       TEXT NOT NULL,
    enabled     INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
    sort_order  INTEGER NOT NULL,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX idx_split_rules_profile_order
    ON split_rules(profile_id, sort_order, id);

CREATE TABLE app_state (
    id                  INTEGER PRIMARY KEY CHECK(id = 1),
    current_group_id    TEXT REFERENCES groups(id) ON DELETE SET NULL,
    current_profile_id  TEXT REFERENCES profiles(id) ON DELETE SET NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE TABLE runtime_state (
    id                  INTEGER PRIMARY KEY CHECK(id = 1),
    desired_generation  INTEGER NOT NULL DEFAULT 0,
    desired_json        TEXT NOT NULL,
    last_apply_error    TEXT,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE TABLE runtime_journal (
    slot                TEXT PRIMARY KEY CHECK(slot IN ('primary','tun','aux')),
    generation          INTEGER NOT NULL,
    plan_hash           TEXT NOT NULL,
    owner_instance_id   TEXT NOT NULL,
    pid                 INTEGER,
    process_start_id    TEXT,
    config_path         TEXT,
    privileged          INTEGER NOT NULL DEFAULT 0 CHECK(privileged IN (0,1)),
    status              TEXT NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE TABLE system_proxy_journal (
    id                    INTEGER PRIMARY KEY CHECK(id = 1),
    generation            INTEGER NOT NULL DEFAULT 0,
    backend               TEXT,
    enabled_by_us         INTEGER NOT NULL DEFAULT 0 CHECK(enabled_by_us IN (0,1)),
    snapshot_json         TEXT,
    applied_state_json    TEXT,
    ownership_fingerprint TEXT,
    status                TEXT NOT NULL DEFAULT 'idle',
    updated_at            INTEGER NOT NULL
) STRICT;
```

No `traffic_samples` table in v1. Rate graph is in-memory. Persisted totals are batch-flushed.

### 7.4 Summary query

The active group list query names columns explicitly and MUST NOT select `spec_json`, `raw_uri` or `source_meta_json`.

`EXPLAIN QUERY PLAN` output for list/get/dedupe queries is included in store integration tests or documented fixture assertions when schema changes.

### 7.5 Group revision semantics

`groups.revision` increments in the same transaction as membership/order/display-relevant changes:

- add/edit/delete server where list fields change;
- bulk import;
- subscription replace;
- reorder/sort persisted order;
- group-affecting dedupe.

Latency/speed/traffic only increment `servers.update_rev`, not structural group revision.

### 7.6 DB actor contract

`DbActor` is a dedicated std thread. Tokio sends typed messages over bounded `tokio::sync::mpsc` capacity **128**; thread consumes with `blocking_recv`; response uses oneshot.

Rules:

- queue wait is measured separately from SQL duration;
- commands have cancellation/deadline metadata, but once a SQLite transaction has begun, it completes/rolls back atomically;
- no arbitrary closure messages crossing the actor boundary; define typed commands/queries;
- max transaction work is bounded; parse/network never happens inside a DB transaction;
- a second long-lived read connection is **not** created in v1. If measured 100k summary snapshots cause DB queue p95 > 100 ms during normal mutations, adding a dedicated read actor requires ADR with benchmark evidence.

### 7.7 Migration rules

- migrations are forward-only and versioned;
- before any schema migration above current DB version, copy DB + WAL/SHM consistently to a timestamped backup after checkpoint;
- migration runs before daemon API becomes ready;
- failure leaves original DB usable and returns an actionable error;
- destructive data rewrite is never hidden inside app startup without backup/report;
- old Go import writes into a fresh Rust DB transaction and emits `migration-report.json` with counts/warnings, never secrets.

---
## 8. Active catalog state and large-list flow

### 8.1 Backend active projection

`neko-control::CatalogService` is a single owner actor for the currently active group projection. It stores:

```rust
struct ActiveCatalog {
    group_id: GroupId,
    revision: u64,
    rows: Vec<ServerSummary>,
    by_id: HashMap<ServerId, usize>,
}
```

The backend projection is mutable only inside this actor. It is not wrapped in a shared `RwLock` and mutated by random tasks.

Load flow:

```text
DB summary query
  -> Vec<ServerSummary>
  -> build by_id once O(n)
  -> install ActiveCatalog atomically in CatalogService
  -> emit CatalogReady/CatalogInvalidated revision
```

Patch flow:

```text
latency/speed/traffic result by ServerId
  -> DB batch update
  -> CatalogService.by_id[id] O(1)
  -> mutate only that summary/update_rev
  -> emit ServerPatched
```

Bulk structural flow:

```text
transaction commit + group revision++
  -> reload compact summaries for active group
  -> replace ActiveCatalog as one state transition
  -> emit CatalogInvalidated { revision }
```

For small single-row mutations (`add`, `edit`, `delete`) control MAY update the active projection in place and emit a structural delta, but the public client contract does not depend on that optimization. Bulk refresh/dedupe/reorder always invalidates and causes a summary refetch. No event carries 100k `ServerSpec` values.

### 8.2 UI projection

The TUI owns its own active-group copy:

```rust
struct UiCatalog {
    revision: u64,
    summaries: Vec<ServerSummary>,
    by_id: HashMap<ServerId, usize>,
    projection: Vec<usize>,
    projection_pos: HashMap<ServerId, usize>,
}
```

`projection` is sort/filter order. If no filter/special sort is active it MAY be identity indices, but code still accesses it through one abstraction.

- cursor identity: `Option<ServerId>`;
- persisted selection identity: `Option<ServerId>` from active profile;
- applied runtime identity: server IDs from status;
- viewport start: projection index, never base-row index.

After refresh/filter/sort:

1. keep old cursor ID;
2. rebuild projection/index maps once;
3. if old ID exists, keep it;
4. if removed, select nearest surviving row by previous projected position;
5. if list empty, cursor becomes `None`;
6. never jump to row 0 merely because an index changed.

### 8.3 Search/filter

MVP search is in-memory linear scan over pre-normalized `search_key`.

- input debounce: 75 ms;
- superseded search cancellation token;
- search runs outside render path in a Tokio task;
- result is `Vec<usize>`/IDs;
- only the newest search generation is accepted;
- FTS5 is not implemented until benchmark shows linear search is a real bottleneck.

### 8.4 Sort

Supported persistent/view sorts:

- `0`: original/persisted sort order;
- `1`: normalized name;
- `2`: latency (`None` last);
- `3`: speed down (`None` last, descending by default);
- `4`: total traffic descending.

Sort changes `projection`; it does not rewrite DB unless the user explicitly commits/reorders the original order. Telemetry sort keys are coalesced: if sorting by latency/speed/traffic, at most one resort per **250 ms** while tests/traffic are flowing.

---

## 9. Application operations and conflict behavior

### 9.1 Command boundary

All mutations are typed application commands handled by `AppService`. The TUI never sequences DB/runtime/platform steps itself.

Representative command enum:

```rust
pub enum AppCommand {
    SetCurrentGroup { group_id: GroupId },
    SetActiveProfile { profile_id: ProfileId },
    SaveProfileSelection { profile_id: ProfileId, group_id: GroupId, server_id: ServerId },
    CreateGroup { name: String, kind: GroupKind },
    RenameGroup { group_id: GroupId, name: String, expected_revision: u64 },
    DeleteGroup { group_id: GroupId, expected_revision: u64 },
    UpsertServer { group_id: GroupId, draft: ServerDraft, expected_revision: u64 },
    DeleteServer { group_id: GroupId, server_id: ServerId, expected_revision: u64 },
    ReorderServers { group_id: GroupId, ordered_ids: Vec<ServerId>, expected_revision: u64 },
    ApplyImport { plan: ImportPlan, expected_revision: u64 },
    RefreshSubscription { group_id: GroupId },
    DedupeGroup { group_id: GroupId, expected_revision: u64 },
    DedupeAll,
    DropUnavailable { group_id: GroupId, expected_revision: u64 },
    SetRuntimeDesired { desired: DesiredRuntime },
    StopRuntime,
    SetSystemProxy { enabled: bool },
    StartTest { scope: TestScope, mode: TestMode },
    CancelOperation { operation_id: OperationId },
}
```

Large payload import preview/apply may be exposed as dedicated methods rather than a single enum allocation; semantics stay the same.

### 9.2 Optimistic revision policy

Every structural mutation to an already-loaded group carries `expected_revision`.

- equal revision -> mutation may proceed;
- mismatch -> return `stale_revision` with current revision; **do not auto-retry** delete/edit/reorder/bulk actions;
- TUI resyncs compact catalog, restores cursor by ID, and asks user to repeat destructive intent if still relevant.

Runtime/selection operations use stable IDs and do not require catalog revision. If referenced ID vanished, return `not_found` and resync.

### 9.3 Two-step Primary selection behavior

Preserve current NekoTUI semantics exactly:

1. cursor row and persisted selected row are different concepts;
2. first `Enter`/`Space` on a cursor different from persisted selection saves profile selection only and **does not change a running connection**;
3. second `Enter`/`Space` when cursor row is already selected changes the **Primary role only**:
   - if the cursor row is already the active Primary -> **no-op** with a notice; nothing is stopped;
   - otherwise -> make it the Primary SOCKS connection, **preserving the AUX set**; the former Primary is **released** (dropped from the set, not demoted into an AUX slot), so the set never grows on a switch and no SOCKS port is handed to a server the user did not put there;
   - **stopping every plane is no longer part of `Enter`.** Reset is a separate, explicitly confirmed action (`Shift+Enter` / `\`, see §9.4). The fall-through this replaces — `sole active Primary -> stop SOCKS/TUN runtime` — made the most-pressed key in the interface the one that tore down TUN, the zapret raw tier and every AUX connection;
4. during selection save, repeated Enter on the same row may queue one connect-after-selection intent; Enter on another row reports the pending transition and does not create concurrent selection writes.

This is a UX contract, not an incidental Go behavior.

### 9.4 AUX semantics

`+` / Alt+Enter acts on **cursor**, not persisted selection.

`Shift+Enter` is **not** an AUX key. It is the primary "reset the whole runtime" key, and the AUX toggle was moved off it for exactly that reason; `\` is its twin for terminals that never report the modifier (see the modifier note in `neko-tui/src/input.rs`). Reset stops every plane at once — Primary, the AUX set, TUN and the zapret raw tier — so it is confirmed by a modal that **names what will stop**, counted when the key was pressed. Neither key is destructive when nothing is running: there the action is a notice, not a modal. Both keys are in the footer, because a terminal that drops the modifier would otherwise have no visible path to reset.

- stopped runtime: cursor server starts as Primary; persisted selection is unchanged;
- connected server: removes that connection;
- removing the last connection stops runtime;
- removing Primary when AUX remain promotes the remaining connection with the lowest SOCKS port; promoted connection is rebound to the stable Primary role port;
- adding when 16 total connections already exist returns `connection_limit`;
- same server cannot appear twice in desired connection set for the same group.

Pinned Shift+1..9 semantics:

- target port is `primary_base + digit`;
- same server already on exact pinned port -> remove it;
- another server on pinned port -> atomically rebind that slot to cursor server;
- cursor server connected elsewhere -> move it, do not duplicate it;
- if target equals active Primary role port -> reject with explanatory message;
- pinned port busy by a foreign process -> `port_busy`; never silently move to another port.

### 9.5 LAN sharing

`_` toggles `share_lan` for the cursor server only if it is currently connected.

- loopback: bind SOCKS inbound to `127.0.0.1`;
- shared: bind to `0.0.0.0` (and appropriate IPv6 behavior only after explicit support test);
- changing share state restarts the **whole slot**, not a plane inside it. The listen address is part
  of the slot's compiled config, so flipping `share_lan` changes the slot's `semantic_hash` and the
  slot is rebuilt — a live connection on it drops for a moment. The boundary is the slot and nothing
  smaller; a per-plane restart would need an ADR;
- UI must visibly distinguish LAN-shared runtime marker;
- enabling LAN share logs a warning that local network peers can use that proxy port.

The modal, the URI and the absolute intent are specified by
`docs/architecture/nekotui-lan-share-implementation-handbook-v1.md` (iteration 53), which refines
this section:

- `n` opens the **Share** modal from the main screen and from the `m` window; `_` keeps the toggling
  meaning above;
- the modal acts on `applied` and sends an **absolute** `enabled` flag (`POST /v1/runtime/lan/set`),
  never a toggle — after a refused apply `desired` holds an attempt that `applied` never confirmed,
  and a toggling request computed from `desired` would invert the intent it was asked to set;
- the address the user is told to dial is `socks5://<ipv4>:<port>`, built by exactly one function
  (`neko_domain::lan::share_uri`), and is shown with a QR code and copied with `y`.

### 9.6 Import operations

Import is always two-phase:

1. `PreviewImport(source)` -> deterministic `ImportPreview` with detected format, valid servers, warnings, invalid entry summaries, duplicates and proposed destination;
2. `ApplyImport(preview_token/plan, expected_revision)` -> one DB transaction.

Rules:

- raw input never logged;
- preview has a max lifetime of 10 minutes and is tied to an operation generation;
- apply revalidates target group/revision;
- malformed individual entries do not discard all valid entries unless the container itself is invalid;
- user sees `found/imported/duplicates/invalid` counts;
- any DB failure rolls back whole apply.

### 9.7 Subscription refresh

Refresh algorithm is fixed:

1. capture `group_id`, `source_rev`, current revision, operation generation;
2. fetch outside DB transaction under network limits;
3. parse/normalize/canonicalize outside DB transaction;
4. before commit verify subscription still exists and `source_rev` is unchanged;
5. one transaction:
   - load existing `dedupe_key -> ServerId + telemetry/history` for that group;
   - matched rows keep stable `ServerId`, test metadata, traffic totals and geo fields;
   - new rows get UUIDv7;
   - disappeared rows are deleted;
   - sort/display/spec are replaced from subscription order;
   - group revision increments exactly once;
   - subscription ETag/Last-Modified/update status update;
6. commit;
7. if active group, rebuild compact projection;
8. publish one catalog invalidation + operation result.

Old/superseded refresh results are discarded before commit. A refresh cannot partially expose 3k/7k/10k intermediate states.

### 9.8 Dedupe

Group dedupe uses current dedupe schema and transactionally:

- picks survivor by lowest persisted `sort_order`, then oldest `created_at`, then ID;
- merges telemetry by keeping newest test result and summing only traffic records that are not already the same logical row; because v1 stores aggregate totals, global cross-group dedupe uses **max** per-direction total rather than blind sum to avoid obvious double-counting imported duplicates;
- remaps profile selections/runtime desired references to survivor where safe;
- increments affected group revision once each;
- active runtime is not silently switched to an unrelated duplicate across groups. If the exact runtime-referenced row would be deleted and remap is ambiguous, operation returns `runtime_conflict`.

### 9.9 Deletion conflicts

- deleting currently applied server: reject `runtime_conflict`; user must disconnect/switch first;
- deleting a group containing any applied connection: reject;
- deleting active profile used by runtime: reject;
- deleting selected but not applied server: allowed; profile selection becomes nearest surviving server or NULL via explicit control update, not hidden DB cascade only;
- deleting subscription group while refresh is active cancels refresh, waits for cancellation checkpoint, then deletes.

### 9.10 Error contract

Stable error payload:

```rust
pub struct PublicError {
    pub code: ErrorCode,
    pub message: String,
    pub detail: Option<String>,      // redacted, human-safe
    pub retryable: bool,
    pub operation_id: Option<OperationId>,
    pub current_revision: Option<u64>,
}
```

Canonical error codes:

```text
invalid_argument
not_found
stale_revision
conflict
runtime_conflict
runtime_busy
runtime_owned_elsewhere
runtime_foreign
connection_limit
port_busy
auth_required
permission_denied
unsupported_environment
unsupported_protocol
sing_box_incompatible
sing_box_check_failed
external_process_failed
subscription_fetch_failed
parse_failed
import_expired
test_busy
timeout
cancelled
database_busy
database_error
io_error
api_incompatible
internal
```

HTTP mapping:

- 400 invalid_argument/parse_failed;
- 401 API bearer auth only;
- 403 permission/auth/elevation refusal;
- 404 not_found;
- 409 stale_revision/conflict/runtime_conflict/runtime_busy/port_busy/test_busy;
- 410 import_expired;
- 422 unsupported protocol/environment or sing-box incompatible config;
- 408/504 timeout according to boundary;
- 500 internal/database/io/external failures after mapping.

Library errors use `thiserror`; binaries add `anyhow::Context` only at composition/CLI boundaries. UI decisions are made on `ErrorCode`, never substring matching.

---

## 10. Concurrency and event model

### 10.1 Ownership model

No actor framework. Owners are explicit tasks/threads:

| Owner | Mutable state it exclusively owns |
|---|---|
| `DbActor` thread | SQLite connection/transactions |
| `CatalogService` task | active compact catalog projection |
| `RuntimeCoordinator` task | desired/applied/observed runtime state and reconcile serialization |
| `OperationRegistry` task | long-running operation status/cancellation |
| `EventHub` task | event sequence + replay ring |
| `TrafficCollector` task | current rates/rings before coalesced publication |
| `UiReducer` loop | all `UiState` and terminal render state |

Shared `Arc` values are immutable snapshots/handles. Do not replace ownership with broad `Arc<Mutex<AppState>>`.

### 10.2 Tokio runtime

- `nekotuid`: Tokio multi-thread runtime, worker_threads default Tokio policy; do not tune before profiling;
- embedded `nekotui`: same runtime runs in a background/runtime context while terminal loop remains one logical UI owner;
- blocking SQLite: DbActor thread;
- CPU-heavy parse of very large payload: `spawn_blocking`, bounded by a semaphore of **2** concurrent parse jobs;
- no Rayon in v1.

### 10.3 Channel capacities and overflow

| Channel | Capacity | Policy |
|---|---:|---|
| App command queue | 256 | backpressure, never drop |
| DB queue | 128 | backpressure, timeout at caller boundary |
| Runtime command queue | 64 | backpressure, serialized reconcile |
| UI event queue | 512 | commands/state transitions not dropped |
| Log ingress | 2048 | low-priority debug may drop; warn/error retained where possible |
| SSE replay | 4096 events AND 8 MiB byte cap | oldest evicted; gap forces resync |
| UI log ring | 5000 entries | oldest evicted |
| daemon log ring | 10000 entries | oldest evicted |
| graph ring | 600 samples per scope | fixed |

High-frequency telemetry uses `watch`/latest-value semantics internally, then EventHub publishes coalesced traffic at max 10 Hz. If telemetry is superseded, increment `dropped_or_coalesced_telemetry`; never block runtime on graph rendering.

### 10.4 Cancellation

Every long operation has `OperationId` + `CancellationToken`:

- subscription refresh;
- import preview/apply parsing phase;
- batch latency/speed tests;
- search/filter;
- runtime apply generation;
- update download;
- daemon shutdown.

Cancellation rules:

- network/read loops check promptly;
- parse loops check between entries/containers;
- once a DB transaction starts it commits/rolls back, then reports cancelled if superseded;
- process start/stop has bounded cleanup even after caller disconnects;
- HTTP client disconnect does not automatically abort an already-entered runtime mutation; mutation is owned by operation registry and queryable by ID.

### 10.5 Generations

Use separate monotonically increasing generations per logical scope:

- `runtime_generation`;
- each subscription source `operation generation`;
- test operation ID/generation;
- UI search generation.

A completion may mutate current state only if its generation still matches. Stale results are logged at debug and discarded.

### 10.6 Event model

Domain event variants:

```rust
pub enum Event {
    BackendReady { instance_id: InstanceId },
    CatalogInvalidated { group_id: GroupId, revision: u64, reason: CatalogReason },
    ServerPatched { id: ServerId, update_rev: u64, patch: ServerPatch },
    GroupsChanged { revision: u64 },
    ProfilesChanged { revision: u64 },
    RuntimeChanged { snapshot: RuntimeSnapshot },
    SystemProxyChanged { snapshot: SystemProxySnapshot },
    OperationProgress { snapshot: OperationSnapshot },
    OperationFinished { snapshot: OperationSnapshot },
    LogBatch { from_seq: u64, to_seq: u64, entries: Vec<PublicLogEntry> },
    TrafficSample { scope: TrafficScope, sample: TrafficPoint },
    ResyncRequired { reason: String },
}
```

Every event envelope has:

```rust
pub struct EventEnvelope {
    pub instance_id: InstanceId,
    pub seq: u64,
    pub at_ms: i64,
    pub event: Event,
}
```

`seq` is monotonically increasing **within backend instance**. SSE `id` is `<instance_uuid>:<seq>`.

Reconnect behavior:

- same instance + seq still in replay -> replay from next event;
- same instance + evicted seq -> send `resync_required` then close/reopen stream;
- different instance ID -> immediate full resync;
- duplicate event -> client ignores by cursor.

### 10.7 No polling of full app state

Remote TUI performs snapshot fetch only:

- startup;
- explicit group switch/catalog invalidation;
- SSE gap/backend instance change;
- user opens details that require full spec.

It does not poll `/status` every second or logs every 300 ms. Traffic and log delivery are events.

---

## 11. Runtime architecture and sing-box integration

### 11.1 Three planes

#### Primary

One unprivileged sing-box process containing:

- exactly one selected remote server outbound;
- Primary SOCKS inbound;
- direct/block DNS/routing objects required by profile;
- local Clash API for traffic/connections.

Never compile 10k catalog outbounds. Switching server compiles selected server only.

#### TUN

One privileged sing-box sidecar containing:

- TUN inbound;
- direct/local infrastructure rules;
- outbound to Primary local SOCKS endpoint, not a second copy of remote credentials;
- its own local controller if needed for TUN flow attribution.

TUN restart should not restart Primary unless the Primary bridge endpoint itself changes.

#### AUX

One unprivileged sing-box process containing up to 15 independent remote outbounds and up to 15 SOCKS inbounds. Each inbound routes deterministically to its paired outbound. AUX changes restart only AUX process.

### 11.2 Public/default ports

User-facing defaults:

```text
Primary SOCKS preferred     2080
AUX role ports              2081..2095
TUN bridge preferred        2208   (internal loopback only)
Primary controller          9097   (internal loopback only)
TUN controller              9098   (internal loopback only)
AUX controller              9099   (internal loopback only)
Daemon API                  47310  (loopback only)
```

Port allocator rules:

- Primary attempts configured preferred port; if foreign-busy, auto allocation scans at most next 127 ports and reports actual port;
- ordinary AUX allocation prefers `primary+1...` and scans bounded range;
- pinned AUX port never auto-shifts;
- internal controller/bridge ports may shift within bounded 64-port ranges and are written into observed state;
- allocator probes availability, but race is resolved by process readiness/bind result; bind failure maps to `port_busy` with ownership diagnostics where available;
- never kill a foreign process to free a port.

### 11.3 Runtime plan

```rust
pub enum RuntimeSlot { Primary, Tun, Aux }

pub struct SlotPlan {
    pub slot: RuntimeSlot,
    pub generation: u64,
    pub privileged: bool,
    pub config: ValidatedSingBoxConfig,
    pub expected_listeners: Vec<SocketAddr>,
    pub readiness: ReadinessPolicy,
    pub semantic_hash: PlanHash,
}

pub struct RuntimePlan {
    pub generation: u64,
    pub primary: Option<SlotPlan>,
    pub tun: Option<SlotPlan>,
    pub aux: Option<SlotPlan>,
    pub system_proxy: DesiredSystemProxy,
}
```

`PlanHash` is SHA-256 of canonical semantic config excluding volatile temp path, PID, log timestamp and generated API secret. Display-name-only changes do not restart runtime.

### 11.4 Apply algorithm

`SetRuntimeDesired` is serialized by `RuntimeCoordinator`:

1. normalize desired state and enforce max 16;
2. load required full `ServerSpec` values by ID only;
3. load active profile/rules;
4. compile all affected slot configs in memory;
5. write candidate configs to private temp files;
6. run pinned `sing-box check -c <file>` for each changed slot **before stopping live slots**;
7. compute plan hashes and unchanged/changed slots;
8. persist desired state + new generation;
9. apply in dependency order:
   - Primary start/change first;
   - wait readiness;
   - AUX independently;
   - TUN after Primary readiness;
   - system proxy only after Primary SOCKS ready;
10. update applied journal after each successful transition;
11. publish one coherent runtime snapshot after meaningful steps, not every subprocess log line;
12. on failure attempt rollback of changed slot to previous validated plan when safe; preserve old unaffected slots;
13. desired remains requested state with error, applied reflects what actually survived.

Stop order:

1. disable/restore owned system proxy;
2. stop TUN;
3. stop AUX;
4. stop Primary;
5. flush traffic totals;
6. clear journals after process identity/ports confirm stopped.

### 11.5 Supervisor

One generic `ProcessSlotSupervisor`, configured per slot. It MUST:

- create private runtime directory;
- atomic-write config with owner-only permissions;
- never put credentials on command line;
- spawn exact resolved sing-box binary with argv, no shell;
- capture stdout/stderr through redacting log parser;
- readiness: process alive + expected listener(s) + controller probe where configured;
- start timeout 10 s unprivileged, 30 s privileged including elevation interaction;
- stop: graceful signal/request -> 3 s wait -> TERM/TerminateProcess -> 2 s -> kill fallback;
- verify PID **and process start identity** before killing/reaping;
- write runtime journal with instance/generation/plan hash;
- never reap user-managed sing-box merely by process name.

### 11.6 sing-box resolver and capabilities

Resolution order:

1. explicit `config.sing_box_path` if set;
2. bundled `<install-root>/bin/sing-box[.exe]`;
3. developer override env `NEKOTUI_SING_BOX` only in non-release/dev mode;
4. no ambient PATH fallback in stable release unless explicit `--allow-path-sing-box` diagnostic option.

On startup run `sing-box version`; parse semver; build `SingBoxCapabilities`. Version checks exist **only** in `neko-runtime::singbox::capabilities`.

Stable release pins a tested stable 1.13.x artifact in `upstream/sing-box.toml` (research target: `1.13.21`). 1.14 RC/next is compatibility CI only until a reviewed bump changes the pin.

### 11.7 Generated config rules

- JSON is produced from typed Rust structs, never string templates;
- credentials live only in generated config file with private permissions;
- every fixture is validated by real pinned `sing-box check` in CI;
- profile infrastructure rules (LAN exclusions, ICMP direct, DNS hijack, runtime process exclusion) precede user split rules where needed for safety;
- user split rules preserve order;
- Linux TUN uses `auto_route=true`, `auto_redirect=true` when capability check succeeds; user can disable auto-redirect via advanced config if it conflicts with nftables/container networking;
- TUN name default `nekotui0`, address default `172.19.0.1/30`; MTU default **9000** to preserve current behavior, but platform capability/config may override. Changing default is a product ADR.

### 11.8 Traffic and live connections

Traffic collector reads sing-box local controller; this internal polling is acceptable and independent from TUI daemon polling.

Defaults:

- raw controller sample cadence: 250 ms;
- UI/SSE publish cadence: max 100 ms (10 Hz), latest wins;
- graph: 600 samples;
- persisted totals flush every 30 s and on clean slot stop/shutdown;
- no per-sample SQLite rows;
- TUN chained traffic must be de-duplicated from Primary totals; Primary graph and All graph remain distinct scopes;
- live flows are queried only while Connections modal is open, cadence 1 s, cancelled immediately on close.

### 11.9 Latency and speed tests

- latency max concurrency: 32;
- speed max concurrency: 3;
- per-server timeout is explicit/configurable, default latency 8 s;
- results batch publish every 32 completions or 100 ms, whichever first;
- DB writes are batched;
- operation progress is by `OperationId`;
- starting another same-scope test returns `test_busy` with existing operation ID unless user cancels first;
- tests never mutate runtime selected server;
- cancellation leaves completed results intact and marks operation cancelled.

---
## 12. Platform-specific layer

### 12.1 Platform contracts

`neko-platform` exposes narrow traits/value types; control/runtime code does not call shell commands directly.

Conceptual interfaces:

```rust
pub trait ServiceManager {
    fn status(&self) -> Result<ServiceStatus>;
    fn install(&self, spec: ServiceInstallSpec) -> Result<ServiceStatus>;
    fn uninstall(&self) -> Result<()>;
    fn start(&self) -> Result<ServiceStatus>;
    fn stop(&self) -> Result<ServiceStatus>;
    fn set_autostart(&self, enabled: bool) -> Result<ServiceStatus>;
}

pub trait SystemProxyBackend {
    fn snapshot(&self) -> Result<SystemProxyOsSnapshot>;
    fn apply_socks(&self, host: IpAddr, port: u16) -> Result<SystemProxyOsSnapshot>;
    fn restore_if_owned(&self, journal: &SystemProxyJournal) -> Result<RestoreOutcome>;
}

pub trait ProcessIdentity {
    fn current() -> Result<ProcessInstance>;
    fn inspect(pid: u32) -> Result<Option<ProcessInstance>>;
}
```

Async wrappers live above these interfaces where needed. Shell invocation always uses argv and absolute system executable paths.

### 12.2 Runtime owner lock

One per-user `runtime-owner.json` is created with atomic create-new semantics. Contents:

```json
{
  "schema": 1,
  "instance_id": "uuid",
  "pid": 1234,
  "process_start_id": "platform-specific",
  "owner": "daemon|embedded_tui",
  "started_at_ms": 0
}
```

Acquisition:

1. create-new;
2. if exists, read and inspect PID + process start identity;
3. exact live process -> `runtime_owned_elsewhere`;
4. missing/mismatched process -> rename lock to `.stale.<timestamp>` and retry once;
5. malformed lock -> quarantine and retry only if no managed runtime journal/process evidence exists; otherwise fail safe.

Presence of a file alone never authorizes process kill.

### 12.3 System proxy ownership algorithm

System proxy is a separately journaled side effect.

Enable:

1. require ready Primary SOCKS;
2. capture exact OS snapshot;
3. apply our SOCKS endpoint;
4. read back applied OS state;
5. persist snapshot + applied state + ownership fingerprint;
6. publish enabled.

Disable/recovery:

1. read current OS state;
2. if it still equals our applied state/fingerprint, restore saved snapshot;
3. if user/another app changed it, **do not overwrite**; journal `externally_modified` and warn;
4. clear ownership only after verified restore or explicit user acknowledgement.

If Primary crashes while system proxy is owned, coordinator immediately attempts restore to avoid leaving desktop networking pointed at a dead proxy.

### 12.4 Linux

Supported baseline: modern glibc desktop Linux, **glibc >= 2.31**. Release build is produced in a glibc-2.31-compatible environment.

#### Daemon

systemd user unit:

```ini
[Unit]
Description=NekoTUI user daemon
After=network-online.target

[Service]
Type=simple
ExecStart=%h/.local/lib/nekotui/current/nekotuid run
Restart=on-failure
RestartSec=2

[Install]
WantedBy=default.target
```

Installer substitutes an exact absolute stable daemon entrypoint; it MAY be the versioned-current launcher rather
than a raw version directory. Service manager never edits unrelated units, and service registration MUST continue
to resolve the active `current` release after an installer version switch (ADR-0018).

#### System proxy

MVP supports GNOME only via absolute `gsettings` binary discovery + schemas:

- `org.gnome.system.proxy`;
- mode and SOCKS host/port fields;
- exact snapshot/restore.

No KDE guessing. Non-GNOME returns `unsupported_environment`; SOCKS/TUN continue to work.

#### TUN privilege

Launch TUN sidecar using `pkexec` when available and a Polkit agent is active. Fallback is explicit `sudo` flow from interactive client. The daemon itself stays unprivileged.

Stopping a privileged TUN process uses a narrowly constructed privileged kill action after verifying recorded PID + process start identity + owned config path. Never `pkill sing-box`.

No permanent `setcap` on bundled sing-box by default.

### 12.5 macOS

Minimum supported: **macOS 12 Monterey** on x86_64/arm64.

#### Daemon

CLI-first MVP uses user LaunchAgent in `~/Library/LaunchAgents/<project>.nekotuid.plist` with exact absolute program arguments. Install/update is idempotent. `SMAppService` is deferred until a signed app bundle/tray phase.

#### System proxy

Use absolute `/usr/sbin/networksetup` with argv. Determine enabled network services, snapshot SOCKS settings per service, apply/restore only those services successfully modified by us. No shell interpolation.

#### TUN

TUN remains a privileged sidecar. The MVP authorization mechanism is fixed and intentionally mirrors the proven CLI-first behavior without installing a permanent root helper:

1. Before TUN start, check `/usr/bin/sudo -n -v`. If the ticket is valid, continue without prompting.
2. If authorization is missing, create an owner-only `0700` askpass script inside this NekoTUI instance's private runtime directory. The script contains only a fixed `/usr/bin/osascript` password dialog; it contains no user-controlled command text or paths.
3. Run `/usr/bin/sudo -A -v` with `SUDO_ASKPASS` pointing to that owned helper. Cancellation or absence of a GUI session returns `tun_authorization_required`; the daemon never waits forever for credentials.
4. Launch only the resolved bundled sing-box TUN sidecar using `/usr/bin/sudo -n -- <absolute-sing-box> run -c <owned-config>`. Primary/AUX remain unprivileged.
5. While TUN is active, refresh the sudo ticket every 60 seconds with `/usr/bin/sudo -n -v`; stop refreshing when the last TUN sidecar stops. Do not call `sudo -k`, because invalidating unrelated user sudo state is not our side effect to own.
6. Stop a privileged sidecar only after verifying the journalled PID, process-start identity and owned config path, then use `/usr/bin/sudo -n /bin/kill -TERM <pid>` and bounded escalation to `-KILL`. Never use process-name killing.
7. Delete the askpass helper on shutdown and startup recovery; its containing directory is private to the current user and installation.

This works from the LaunchAgent daemon because credential prompting is performed by `osascript`, not by a controlling TTY. A permanently installed privileged helper is deferred; introducing one requires ADR plus signed-app packaging justification.

### 12.6 Windows

Minimum supported: **Windows 10 22H2 x86_64** and Windows 11. Runtime is per interactive user, not SCM service.

#### Daemon/autostart

Task Scheduler task:

- LogonTrigger for current user;
- limited user token;
- no `RunLevel=Highest` for normal daemon;
- exact installed **`nekotuid-background.exe`** as the action, with argument `run` (`ADR-0162`): the
  windowless GUI-subsystem daemon, because a console-subsystem action in an interactive session is
  given a console window and closing that window is a `CTRL_CLOSE_EVENT` that kills the daemon while
  its engines keep running. `nekotuid.exe` stays the console CLI and the interactive `run`;
- the bundle must carry the windowless binary, and every staging path requires it;
- bounded restart: `<RestartOnFailure>` `PT1M` / `3`, so a crashed daemon comes back but cannot
  loop, and a `/End` from `service stop` does not restart it;
- `service stop` is idempotent: `schtasks /End` also fails when there is nothing to end, and the
  daemon's own discovery record tells "nothing running" from "would not go";
- at session end (logoff/shutdown) the windowless binary exits without a graceful teardown
  (`ADR-0163`): its only possible console events are the session's own, teardown spawns would fail
  with loader errors and dialogs, and logoff kills every process in the session anyway — the next
  start's journal recovery owns the aftermath. `service start` re-arms a disabled task
  (`/Change /ENABLE` before `/Run`), because `schtasks /Run` refuses one and the temporary-engine
  switch had disabled it;
- task name scoped to NekoTUI installation;
- installer updates only task whose recorded path/install ID matches ours;
- registered from a **user-scoped XML definition** (`<LogonTrigger><UserId>` plus
  `<Principal><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel>`), because
  the `schtasks /SC ONLOGON` keyword builds an unscoped trigger that requires an administrator;
- autostart toggled with `schtasks /Change /TN … /ENABLE|/DISABLE`, not the nonexistent
  `/Enable` / `/Disable` top-level verbs. See `ADR-0161` and `ADR-0162`.

Crash recovery is the same contract on every platform: a journalled engine is stopped by verified
PID **and** process-start identity, then the journal is cleared. On Unix the signal is
`/bin/kill -TERM` with bounded escalation to `-KILL`; on Windows it is `taskkill /PID <pid> /F`
resolved from `%SystemRoot%\System32`, never `PATH`, without `/T`. A privileged (elevated) engine
that a standard session cannot stop is `PermissionDenied` with a reason, never a silent success —
and never the reason a later start fails, which is what the missing Windows arm used to make
permanent (`ADR-0162`).

#### System proxy

Use `windows` crate/direct Win32:

- HKCU `Software\Microsoft\Windows\CurrentVersion\Internet Settings`;
- exact relevant value snapshot;
- write SOCKS/proxy state;
- call WinINet `InternetSetOptionW` refresh notifications;
- restore only owned state.

PowerShell is not a runtime dependency.

#### Windows TUN helper — fixed design

`nekotui-win-helper.exe` is the only elevated Rust component.

Lifecycle:

1. limited daemon creates private runtime plan/config and random 256-bit helper token;
2. daemon creates a named pipe with DACL restricted to current user SID and SYSTEM;
3. daemon launches helper via `ShellExecuteExW` verb `runas`, passing only:
   - pipe name;
   - owned config path;
   - instance/generation IDs;
   - no proxy credentials on argv beyond the path;
4. elevated helper connects to named pipe, validates caller challenge token from protected handshake, validates config path is under owned runtime root and file owner is expected user;
5. helper launches only the resolved bundled sing-box binary with fixed `run -c <owned path>` shape;
6. helper reports child PID/start identity/readiness/errors over length-prefixed JSON messages on the pipe;
7. helper remains alive only while TUN slot is active and supervises that child;
8. daemon `Stop` command asks helper to terminate child and exit;
9. pipe disconnect or daemon death causes helper to stop child after a short grace period and exit;
10. helper rejects arbitrary executable paths, arbitrary argv, file writes, shell commands and non-TUN actions.

This is deliberately a **per-session privileged supervisor**, not an installed service and not a general privileged RPC broker.

### 12.7 Clipboard

Clipboard is a platform adapter with fixed MVP backends:

- Linux Wayland: `wl-paste` / `wl-copy`; Linux X11: `xclip`. Prefer Wayland when `WAYLAND_DISPLAY` is present, otherwise X11. If the required tool is absent, return a non-fatal actionable `clipboard_backend_unavailable` error naming the package/tool to install.
- macOS text: `/usr/bin/pbpaste` / `/usr/bin/pbcopy`. For a Finder-copied file, first query `NSPasteboard` file URLs through a fixed `/usr/bin/osascript` AppKit script and return the `file://` URL so import treats it as a file rather than display text.
- Windows: direct Win32 clipboard APIs through the existing `windows` crate dependency; PowerShell is not used.

No shell interpolation is allowed. Clipboard content is never logged or included in diagnostic bundles.

---

## 13. Local API and daemon protocol

### 13.1 Discovery/auth

Default daemon address: `127.0.0.1:47310`.

`daemon.json`:

```json
{
  "schema": 1,
  "instance_id": "uuid",
  "addr": "127.0.0.1:47310",
  "api_major": 1,
  "pid": 1234,
  "process_start_id": "..."
}
```

Bearer token:

- generated once with 256 bits CSPRNG;
- stored in `daemon.token`, owner-only / current-user ACL, in the **data** directory beside
  `daemon.json` and never in the runtime/temp tree (`ADR-0202`); an empty file is replaced on the
  next daemon start, a missing one is never silently rewritten while a daemon is running;
- Authorization header `Bearer <token>`;
- never query parameter;
- rotate command can rewrite token and force clients to reconnect.

Server MUST:

- bind loopback only;
- reject non-loopback peer even if misconfigured listener is introduced;
- validate `Host` as loopback addr/known discovery addr;
- disable CORS;
- reject browser credential assumptions;
- set request body limits;
- use JSON content type;
- redact auth header from logs.

### 13.2 API version

`/v1/info` returns:

```json
{
  "api_major": 1,
  "api_minor": 0,
  "app_version": "...",
  "instance_id": "...",
  "capabilities": ["sse", "tun", "aux", "profiles", "import_preview"],
  "sing_box_version": "..."
}
```

Major mismatch: fail connection. Minor changes are additive; clients ignore unknown JSON fields.

### 13.3 Required endpoints

```text
GET  /v1/info
GET  /v1/status
GET  /v1/groups
POST /v1/groups
PATCH/DELETE /v1/groups/{id}
GET  /v1/groups/{id}/servers?offset=&limit=&revision=
GET  /v1/servers/{id}
POST/PATCH/DELETE server mutation endpoints as typed operations
GET  /v1/profiles
POST/PATCH/DELETE /v1/profiles/...
POST /v1/selection/server
POST /v1/runtime/apply
POST /v1/runtime/stop
POST /v1/system-proxy
POST /v1/import/preview
POST /v1/import/apply
POST /v1/subscriptions/{id}/refresh
POST /v1/tests
POST /v1/operations/{id}/cancel
GET  /v1/operations/{id}
GET  /v1/logs?after_seq=&limit=
GET  /v1/runtime/flows
GET  /v1/events
POST /v1/service/action
GET  /v1/doctor/summary
```

Route layout may use nested Axum routers, but wire semantics/error codes are fixed.

### 13.4 Snapshot rules

`GET /v1/status` includes only:

- app/backend version/mode/instance;
- current group ID + revision + server count;
- active profile ID;
- selected primary server ID;
- desired/applied/observed runtime summaries;
- system proxy/service state;
- aggregate traffic latest values;
- active operations summary;
- health/errors.

It MUST NOT include `Vec<ServerSummary>` or `ServerSpec`.

Group servers endpoint returns summaries only. Default `limit` may be entire 10k group in TUI bootstrap; hard maximum per response is **100,000 summaries**. `offset/limit` exist for future clients and stress safety. Response carries group revision and total count.

Details endpoint returns one full spec and is never preloaded for the table.

### 13.5 HTTP timeouts and limits

Server defaults:

- header read: 5 s;
- normal JSON body max: 1 MiB;
- import body max: 32 MiB compressed/input envelope;
- import decompressed content max: 64 MiB;
- runtime apply server-side operation timeout: 3 min;
- stop: 45 s;
- subscription refresh: 10 min;
- import apply: 10 min;
- normal query: 15 s.

Long operations return/track `OperationId`; client HTTP disconnect does not corrupt them.

### 13.6 SSE

Content type `text/event-stream`; heartbeat comment every 15 s when idle. Event IDs use `<instance_id>:<seq>`. Client sends standard `Last-Event-ID`.

Server never serializes secrets in events. Log events are already redacted. If replay gap occurs, explicit `resync_required` precedes client snapshot refresh.

### 13.7 Embedded client parity

`neko-api::Client` is an enum, not a dynamic plugin system:

```rust
pub enum Client {
    Embedded(EmbeddedClient),
    Remote(RemoteClient),
}
```

It exposes the same async methods and an event stream abstraction. TUI code must not branch on embedded/remote except displaying mode/diagnostics. Core behavior tests are parameterized over both clients.

---

## 14. Import/parser foundation

### 14.1 Pipeline

Fixed pipeline:

```text
SourceLoader
  -> SourceLimits
  -> Detector
  -> ContainerDecoder
  -> ProtocolParser(s)
  -> Normalizer
  -> Validator
  -> CanonicalIdentityV1
  -> ImportPreview
  -> Store apply
```

Parsing stages are deterministic pure functions where possible.

### 14.2 Reused primitives

Use mature crates only for primitives:

- `url`;
- `base64`;
- percent decoding from URL ecosystem;
- `serde` / `serde_json`;
- `yaml_serde`;
- `sha2`;
- standard IP/socket parsing.

Do not adopt a universal proxy-parser crate as source of truth. Product compatibility belongs to us.

### 14.3 Detection order

Detector recognizes explicit schemes first, then structured containers, then bounded Base64 decoding, then mixed text. At minimum:

```text
vless vmess ss trojan socks socks5
tuic hy2 hysteria2 hysteria
happ amnezia
clash/mihomo yaml
sing-box json
xray json
raw/mixed uri list
```

WireGuard may be detected/reported if present in source compatibility inputs but is not a runtime-supported MVP `ServerSpec` unless explicitly added by ADR/product scope; unsupported entries are preserved in preview diagnostics rather than misparsed.

Nested decode maximum depth: **4**. A decoded payload cannot recursively expand without counting toward decompressed byte and entry limits.

### 14.4 Source limits

Remote subscription defaults:

- schemes: `https` and `http`; plain HTTP produces a visible warning;
- redirects: max 5;
- connect timeout: 10 s;
- per-read/idle timeout: 20 s;
- overall: 60 s default, operation-level max higher for slow links;
- compressed response max 32 MiB;
- decompressed max 64 MiB;
- max entries: 200,000;
- max single text line/URI: 64 KiB;
- user agent fixed product string unless subscription has explicit override;
- ETag/Last-Modified supported;
- no file includes, command execution or YAML tags with custom object construction.

### 14.5 Normalization rules

- trim display/control whitespace safely;
- validate host and port;
- normalize protocol/transport aliases (`websocket -> ws`, `h2/http2 -> http`, etc.);
- preserve semantically relevant case where protocol requires it;
- Reality requires public key; default uTLS fingerprint to `chrome` only where current compatibility behavior does so, and report the repair;
- invalid Reality short ID is rejected;
- unsupported VLESS flow rejected;
- Shadowsocks plain `chacha20` is not silently mapped to `chacha20-ietf`;
- unsupported SIP003 plugin remains imported with runtime-incompatible marker, not silently dropped;
- names are normalized to single-line terminal-safe text and default to `noname` only at display boundary when truly empty.

Every automatic repair/warning has a stable code so tests do not compare prose only.

### 14.6 Compatibility corpus

`fixtures/import/` is source-of-truth test data written/owned for this project. It must cover:

- each supported URI protocol;
- TLS/Reality/WS/gRPC/http/httpupgrade variants;
- IPv4/IPv6/domain endpoints;
- Unicode names and terminal-control injection attempts;
- Clash/Mihomo YAML variants;
- sing-box JSON;
- Xray JSON/stream settings;
- Happ/Amnezia samples;
- nested Base64/mixed input;
- duplicates;
- malformed/truncated/bomb-like structures;
- plain HTTP source warning;
- canonical URI round-trip.

If legacy NekoTUI can legally be used as a black-box oracle, sanitized structural outputs may be compared. No old implementation source is copied into parser code without provenance approval.

### 14.7 Export

Two export paths:

- canonical URI for protocols that can represent the normalized spec without loss;
- versioned NekoTUI Rust JSON format for lossless app backup.

Export JSON includes schema version, groups/profiles/rules/servers/settings needed for restore, but excludes runtime PIDs/journals/API token. Secret-bearing export warns user and is written owner-only.

---

## 15. UI foundation and interaction model

### 15.1 UI architecture

Only one loop owns terminal + `UiState`:

```text
Crossterm input -------+
backend event stream --+--> UiEvent queue --> UiReducer --> dirty flags --> draw
resize ----------------+
local animation timer -+
```

Background code never calls Ratatui. Renderer is pure over state plus `Frame`.

Recommended state split:

```rust
pub struct UiState {
    pub backend: BackendView,
    pub groups: GroupsView,
    pub profiles: ProfilesView,
    pub catalog: UiCatalog,
    pub focus: FocusPanel,
    pub cursor_id: Option<ServerId>,
    pub viewport_start: usize,
    pub sort: ServerSort,
    pub filter: FilterState,
    pub runtime: RuntimeView,
    pub operations: OperationsView,
    pub logs: LogView,
    pub traffic: TrafficView,
    pub modal: Option<ModalState>,
    pub layout: LayoutState,
    pub effects: EffectsState,
    pub dirty: DirtyRegions,
}
```

### 15.2 Render invalidation

Dirty regions:

```text
HEADER | GROUP_BAR | TOOLBAR | SERVER_TABLE | LOG | GRAPH | FOOTER | MODAL
```

Draw triggers:

- user input;
- resize;
- backend state event;
- coalesced traffic/log batch;
- animation frame while effects active.

Idle app does not redraw on a fixed “status tick”. Hard draw cap: 60 fps. Decorative effects cap: **12 fps**. Traffic graph cap: 10 fps.

Cached derived row fragments are invalidated on row `update_rev`, resize or column layout change, not every frame.

### 15.3 Virtualized table

Renderer receives only:

```rust
projection[viewport_start .. min(viewport_start + rows_available, projection.len())]
```

It MUST NOT build Ratatui `Row` values for all 10k/100k servers and rely on the widget to clip them.

Use `unicode-width`/Ratatui cell width logic for clipping; all imported text passes terminal-safety normalization before rendering. Never render raw ANSI/OSC/control sequences from server names/import data.

### 15.4 Reference layout

Canonical wide layout is based on `nekotui.png` and current NekoTUI:

```text
┌──────────────────────────────── Server panel ────────────────────────────────┐
│ title/status + global runtime buttons                                        │
│ group/profile/subscription/traffic bar + group actions                       │
│ server toolbar                                                               │
│ table header                                                                 │
│ virtual server rows                                                          │
└───────────────────────────────────────────────────────────────────────────────┘
┌──────────────────────────────── Log panel ───────────────────────────────────┐
│ bounded log viewport                                      traffic overlay     │
└───────────────────────────────────────────────────────────────────────────────┘
 bottom hotkey strip
```

Focus panels are `Servers` and `Log`. Group/profile management is via top bar/hotkeys/modals, not a third permanent list panel.

Minimum supported terminal: **80x24**. Smaller terminal renders a compact “terminal too small” view with required dimensions and still accepts quit/help.

### 15.5 Server table columns

Wide defaults preserve current visual contract:

```text
cursor 2
selected 1
connected 1
index 4 right-aligned
proto 8
address 24
name = remainder
result 18
traffic 18
```

Responsive policy:

- `<64`: hide selected/test/traffic; proto 6; address ~14;
- `<78`: hide test/traffic; proto 6; address ~16;
- `<96`: hide traffic; address ~18; test ~12;
- `<120`: address ~20; test ~14; traffic ~12;
- always preserve name >= 6 if possible;
- if still too narrow, shrink address then proto, never overflow terminal width.

Protocol badge colors/palette match existing Catppuccin-Mocha-inspired NekoTUI palette. Theme switching is deferred.

### 15.6 Row markers

Semantics:

- `>` cursor;
- `+` persisted selected server;
- `*` active Primary;
- `-` active AUX;
- connected marker uses a distinct style when LAN shared;
- applied/connected name is green-ish success;
- cursor row uses selection background;
- unavailable is muted;
- latency/test success green; running yellow; error/unavailable muted/red according to severity.

Do not conflate selection and connection markers.

### 15.7 Title/header state

Header palette changes by effective runtime state:

1. TUN active;
2. else system proxy active;
3. else SOCKS active;
4. idle.

Header shows app name, mode/state, Primary endpoint, AUX count, current visible range/server count. Status calculation uses already-held runtime/catalog state and MUST NOT query DB.

### 15.8 Group bar

Display at least:

```text
G:<name> [index/total] • <server_count> srv • P:<profile>/<final> • <source> • <update/error> • ↑/↓ totals
```

Right-side hints/actions include previous/next group, current subscription refresh when applicable, group manager, profiles, help, new group, refresh all. Width collapse removes low-priority hints before truncating essential left state.

### 15.9 Logs

- ring 5000;
- follow tail by default;
- when user scrolls log panel, follow pauses;
- `End` resumes follow;
- severity styles: debug/info/warn/event/error/critical/subscription/success;
- duplicate noisy process lines MAY be rate-limited in presentation, but raw redacted file log preserves enough diagnostics;
- no credentials/raw subscription content.

### 15.10 Traffic graph

`g` cycles exactly:

```text
Off -> Primary -> All -> Off
```

Graph overlay appears in log pane/right area when enough width exists. Narrow terminals may replace overlay with one-line rate values without changing mode.

### 15.11 Decorative effects

Starfield/meteor/protocol shimmer are allowed because they are part of current visual feel, but implemented independently from table derivation.

Default config: `effects = "auto"`.

`auto` enables effects for normal local interactive terminals and disables them for `TERM=dumb`, safe mode, explicit `--no-effects`, or known non-interactive output. SSH alone does not force disable if terminal performance meets budget; user can disable.

Effects MUST NOT invalidate/re-sort/reformat the entire catalog. 10k/50k performance acceptance is run with effects **enabled** and disabled.

### 15.12 Declarative actions/hotkeys

One registry is the source for input handling, help modal and footer. Never hardcode footer labels separately.

Core map:

| Key | Action |
|---|---|
| `?` | help |
| `q`, Ctrl+C | quit |
| Tab | switch Servers/Log focus |
| Up/Down, `k/j` | navigate |
| PgUp/PgDn, Home/End | page/start/end |
| Enter, Space | two-step select/connect toggle (the second press changes the **Primary role only**) |
| `+`, Alt+Enter | AUX toggle on cursor |
| Shift+Enter, `\` | reset the whole runtime — every plane, confirmed |
| Shift+1..9 / shifted punctuation | fixed AUX port |
| `_` | LAN sharing toggle |
| `a` | add servers |
| `p`, paste | paste/import |
| `e`, `v` | details/edit |
| `D`, Delete | delete |
| `y` | copy canonical server URI |
| `Y` | copy group URIs |
| `E` | export JSON |
| `I` | import JSON |
| `l` / `L` | latency current group / all groups |
| `s` / `S` | speed current group / all groups |
| `0..4` | original/name/latency/speed/traffic sort |
| `x` / `X` | dedupe group / global |
| `u` | drop unavailable |
| `g` | traffic graph cycle |
| `o` | system proxy |
| `t` | TUN |
| `d`, Ctrl+S | service control |
| `A` | service autostart |
| `i` | SOCKS/IP/runtime info |
| `m` | active connections |
| `[` / `]` | previous/next group |
| `N` | new group |
| `G` | group manager |
| `U` | refresh current subscription |
| `R` | refresh all subscriptions |
| `P` | profile manager |
| Esc | modal cancel/back |
| Ctrl+S/Ctrl+Enter/Cmd+Enter | modal save |

Tray hotkey `T` is hidden/disabled until tray scope is implemented; help must not advertise unavailable functionality.

### 15.13 Modals

Modal state is an enum, not many independent booleans:

```rust
pub enum ModalState {
    Help(HelpModal),
    AddServers(AddServersModal),
    ServerDetails(ServerDetailsModal),
    ConfirmDelete(DeleteModal),
    GroupManager(GroupManagerModal),
    ProfileManager(ProfileManagerModal),
    Service(ServiceModal),
    Connections(ConnectionsModal),
    ImportPreview(ImportPreviewModal),
    TunAuthorization(TunAuthorizationModal),
    Error(ErrorModal),
}
```

Only active modal receives text/navigation input except global emergency quit. Modal async action sets explicit pending state and operation ID; double-submit is ignored.

### 15.14 UI golden contract

Use Ratatui `TestBackend`. Golden snapshots include cells + style semantics for:

- 185x46 canonical reference;
- 80x24;
- narrow/wide;
- empty/one row;
- 10k catalog cursor start/middle/end;
- Primary/TUN/AUX/LAN markers;
- available/unavailable/testing states;
- traffic overlay modes;
- each modal;
- long Unicode/wide glyphs/control characters.

Manual release acceptance includes screenshot comparison to `nekotui.png`; pixel-identical font rendering is not required, but layout hierarchy, colors, markers, hotkeys and density are.

---
## 16. Diagnostics, logging and failure visibility

### 16.1 `tracing` policy

Use `tracing` + `tracing-subscriber` everywhere above domain pure functions.

Each meaningful operation span includes safe structured fields:

```text
operation_id
runtime_generation
slot
group_id
server_id
profile_id
catalog_revision
server_count
sing_box_version
duration_ms
bytes
result_code
```

Do not log:

- raw URI;
- UUID/password/auth token from proxy spec;
- subscription Authorization header/query secrets;
- daemon bearer token;
- clipboard body;
- full generated sing-box config;
- unredacted HTTP body.

IDs are acceptable; group/server display names are omitted from normal structured logs unless sanitized and needed for user-facing UI log.

### 16.2 Log destinations

- stderr during explicit CLI commands/dev;
- rotating full/lite file logs in platform state/log dir;
- dedicated private import-pipeline file stream for sanitized parse/decode/apply diagnostics;
- bounded in-memory public log ring for TUI/SSE.

Default production rotation:

- max 10 MiB/file;
- keep 5 files;
- `full` mode includes debug-ish operational context without secrets;
- `lite` mode info+ and reduced process chatter;
- import-pipeline stream is isolated from full/lite and never records raw URI/body/credentials.

Use a non-blocking writer. If debug logs are dropped under pressure, increment diagnostic counter. Error/critical entries should bypass low-priority filtering where practical.

### 16.3 Public vs internal errors

Internal errors keep source chains in file log. `PublicError` exposes safe message/detail only. A redaction test suite feeds secret-shaped strings through errors/log paths and asserts they do not appear.

### 16.4 Diagnostic counters

`DiagnosticsSnapshot` exposes at least:

```text
catalog_size
catalog_revision
catalog_load_ms_last
catalog_snapshot_bytes_last
ui_frame_ms_p50/p95/max_recent
ui_rendered_rows_last
ui_full_projection_rebuilds
dropped_or_coalesced_telemetry
event_seq
event_replay_size
event_reconnects
event_resyncs
db_queue_depth/db_queue_high_water
db_queue_wait_ms_p95
db_query_ms_by_category
runtime_restart_count
runtime_readiness_failures
runtime_rollback_count
parser_entries_seen/imported/skipped/invalid
subscription_bytes_last
sing_box_version
sing_box_capabilities
```

Metrics are in-process diagnostics, not a Prometheus server in MVP.

### 16.5 `nekotui doctor`

Doctor is redacted and safe to paste into an issue. Checks:

1. build/version/platform;
2. config parse + permissions;
3. DB open/schema/integrity and migration status;
4. data/log/runtime dir permissions;
5. owner lock identity/staleness;
6. daemon discovery/token permissions/API compatibility;
7. sing-box exists, version, checksum/source where bundled, `sing-box check` smoke fixture;
8. default/runtime ports and owners;
9. runtime journals vs observed processes;
10. system proxy journal vs OS state;
11. TUN elevation capability/path;
12. daemon service registration/autostart;
13. update channel/manifest signature check;
14. summary performance counters if app has run.

`nekotui doctor --bundle <path>` produces a zip/tar diagnostic bundle containing redacted config metadata, doctor output and recent redacted logs; it never includes DB/specs/token/generated configs unless user explicitly passes a separate dangerous debug flag with confirmation.

### 16.6 Panic/crash handling

- binaries install panic hook writing crash context to file log;
- TUI terminal guard restores raw mode/alternate screen;
- panic hook must not format whole `UiState`/`ServerSpec`;
- daemon crash leaves journals for next recovery;
- no attempt to perform complex async cleanup inside panic hook; recovery happens next startup.

---

## 17. Config foundation

### 17.1 `config-v1.json`

Initial config:

```json
{
  "schema_version": 1,
  "socks_port": 2080,
  "controller_port": 9097,
  "effects": "auto",
  "file_log_mode": "full",
  "update_channel": "stable",
  "sing_box_path": null,
  "linux_tun_auto_redirect": true,
  "subscription_http_warning": true
}
```

Rules:

- unknown fields ignored for forward compatibility;
- invalid known field returns validation warning and uses safe default only if doing so cannot change security/runtime semantics; otherwise startup error;
- malformed JSON is copied to `.corrupt.<timestamp>`, then a new default config may be created with a prominent warning;
- writes are temp + fsync + atomic rename, owner-only;
- DB path is not user-configurable in normal UI v1. This avoids accidental two-process/shared DB confusion. A developer override can exist behind env/CLI.

### 17.2 Environment variables

Keep environment surface intentionally small:

```text
NEKOTUI_HOME              developer/test path override only
NEKOTUI_SING_BOX          developer/bundled sing-box override only
NEKOTUI_XRAY              developer/packaged Xray override for deterministic ADR-0015 auxiliary fallback
NEKOTUI_LOG               tracing filter override
RUST_BACKTRACE            standard Rust behavior
```

Release behavior must not depend on dozens of undocumented env variables.

---

## 18. Build/dev tooling and `just` recipes

### 18.1 Canonical developer interface

`just` is the human command runner. There is no duplicate Makefile API. Cross-platform logic that is non-trivial lives in Rust `xtask`; `just` only composes commands.

Canonical `justfile` recipes:

```text
just                       list recipes
just setup                 verify Rust/tooling; prepare pinned host runtime executables
just build                 cargo build --workspace --locked
just build-release         cargo build --workspace --release --locked
just run                   run TUI --auto using dev data dir
just run-embedded          run TUI --embedded
just run-daemon            run daemon foreground
just run-remote            run TUI --remote
just dev                   direct interactive alias of `just run`; prepares dev daemon entrypoint (ADR-0017/0018)
just test                  cargo test --workspace --locked
just test-nextest          cargo nextest run --workspace --locked if installed
just test-native           target-specific integration tests on host
just test-golden           TUI + sing-box golden tests
just test-parser           import compatibility corpus
just test-store            DB/migration tests
just test-e2e              local daemon embedded/remote parity suite
just bench                 criterion core benchmarks
just bench-large           10k/50k/100k controlled perf suite
just fuzz-smoke            bounded local fuzz smoke
just fmt                   cargo fmt --all
just lint                  cargo clippy --workspace --all-targets --all-features -- -D warnings
just deny                  cargo deny check
just check                 cargo check --workspace --all-targets --locked
just verify-fast           fmt-check + check + unit tests + clippy
just verify                full non-privileged PR gate
just sing-box              xtask download/verify pinned host sing-box
just xray                  xtask download/verify pinned host Xray candidate
just upstreams             prepare both pinned host runtime executables
just upstream-check        report upstream stable versions without changing pins
just sing-box-check        compatibility alias of `just upstream-check`
just xray-check            compatibility alias of `just upstream-check`
just generate-perf         deterministic perf fixtures
just doctor-dev            run doctor against dev root
just package               host release bundle
just package-target T      explicit release target on correct builder
just release-check         all release preflight gates
just clean                 cargo clean + generated temp artifacts only
```

Recipes MUST be non-destructive by default. Anything that modifies service/system proxy/privileged TUN is named explicitly, for example `just smoke-tun-privileged`, and never part of an untrusted PR job.

### 18.2 `xtask`

`xtask` owns:

- pinned sing-box/Xray download and integrity validation;
- release archive assembly;
- build metadata generation;
- update manifest generation/signing;
- deterministic perf dataset generation;
- license/third-party notice assembly;
- artifact checksum generation.

It does not contain product business logic.

### 18.3 Build metadata

Inject/compile:

```text
APP_VERSION
GIT_COMMIT
BUILD_DATE_UTC
DISTRIBUTION = dev|standalone|nightly
SING_BOX_VERSION
XRAY_VERSION
API_MAJOR/API_MINOR
DB_SCHEMA_VERSION
```

Build metadata is available in `/v1/info`, `--version`, doctor and logs. Reproducibility prefers `SOURCE_DATE_EPOCH` when release pipeline provides it.

### 18.4 Profiles

Root release profile:

```toml
[profile.release]
lto = "thin"
codegen-units = 1
strip = "symbols"
panic = "abort"
```

Do not use `opt-level = "z"` by default; runtime performance matters more than a small binary. Benchmark before changing allocator or codegen settings.

---

## 19. Test architecture

### 19.1 Test pyramid

Every subsystem has a defined test type. “cargo test passes” alone is insufficient.

1. unit;
2. property/invariant;
3. parser compatibility fixtures;
4. DB integration/migrations;
5. TUI golden buffers;
6. sing-box generated-config golden + real `sing-box check`;
7. fake process supervisor integration;
8. real sing-box smoke;
9. embedded vs daemon API parity;
10. native platform smoke;
11. performance;
12. fuzz/nightly.

### 19.2 Unit/invariant tests

Required examples:

- ID serde round-trip;
- `DesiredRuntime` normalization max/primary/TUN invariants;
- pinned AUX rebind semantics;
- system proxy ownership restore decision;
- dedupe canonicalization stable fixtures;
- profile rule mapping/order;
- event cursor/replay gap;
- stale generation ignored;
- cursor survives projection rebuild;
- responsive table never exceeds width;
- terminal text sanitizer removes OSC/CSI/bidi/control injection.

Use `proptest` for canonicalization/idempotence, projection consistency and random malformed parser structures where valuable.

### 19.3 Store tests

Use temp DB files, not only `:memory:`, because WAL/migration/filesystem behavior matters.

Required:

- fresh migration;
- migration from every shipped schema fixture;
- interrupted/failed migration leaves backup/original usable;
- 10k/100k insert/list;
- list summary query does not request `spec_json` — assert query shape/test instrumentation;
- subscription replace preserves IDs/test/traffic;
- transaction rollback on injected failure;
- revision increments exactly once for bulk operation;
- stale revision mutation rejected;
- foreign keys/remaps on server/group/profile delete;
- DB actor bounded queue behavior.

### 19.4 Parser tests

Fixture pattern:

```text
fixtures/import/<case>/input.txt
fixtures/import/<case>/expected.json
```

Expected output is sanitized normalized domain data with secrets represented by deterministic placeholders in committed fixtures when possible. Secret-bearing real-user configs must never enter repository.

Fuzz targets:

- detector;
- nested base64/container decode;
- every URI parser;
- YAML/JSON normalize entrypoint;
- canonical URI exporter/importer.

A fuzz crash gets minimized into a regression fixture before fix is merged.

### 19.5 Runtime tests

Fake sing-box executable fixture supports scripted:

- successful readiness;
- bind failure;
- slow start;
- crash after readiness;
- ignores graceful stop;
- log output containing secret bait;
- controller responses.

Tests verify supervisor state transitions and no foreign PID kill.

Real pinned sing-box tests:

- `version`;
- `check` all generated config goldens;
- Primary localhost smoke using a controlled test target where CI networking permits;
- TUN/elevation tests only in trusted native VM/runner, never ordinary PR.

### 19.6 API parity tests

A shared behavior suite receives a `neko_api::Client`:

```text
Embedded(AppService handle)
Remote(Axum server on ephemeral loopback port)
```

Same assertions for groups/catalog/selection/runtime mocked operations/import/events/errors. This prevents daemon mode becoming a second implementation.

### 19.7 TUI tests

Golden tests use fixed deterministic state, terminal size and clock/effect seed. No wall clock/random star positions in snapshot.

Performance tests call reducer + render with 1k/10k/100k catalogs and assert visible row count drives render work. Add debug-only counter `rows_formatted_this_frame`; expected <= viewport rows + small constant.

### 19.8 Performance benchmarks

Permanent Criterion or controlled benchmark names:

```text
store_list_summaries_10k
store_list_summaries_50k
store_list_summaries_100k
store_get_spec_by_id
subscription_replace_10k
subscription_replace_100k
build_id_index_100k
patch_summary_by_id_100k
sort_projection_10k/100k
filter_projection_10k/100k
render_visible_rows_40_catalog_1k/10k/100k
render_visible_rows_80_catalog_1k/10k/100k
ui_navigation_reducer_100k
api_encode_summary_snapshot_10k/100k
api_apply_patch_batch
runtime_compile_selected_only_catalog_independent
```

Release performance runs on controlled reference hardware. Normal shared CI checks gross bounds/invariants, not noisy microsecond regressions. Alert threshold for controlled run: 20% regression unless explicitly reviewed.

### 19.9 Native platform tests

Linux/macOS/Windows jobs test:

- path resolution/permissions;
- process identity;
- service config generation;
- system proxy snapshot/apply/restore in disposable VM/session where safe;
- daemon discovery/lock;
- packaging install/uninstall.

Windows trusted integration additionally tests helper named-pipe ACL and UAC flow manually/VM-automated; CI cannot fake UAC correctness with unit tests alone.

---

## 20. Packaging and release

### 20.1 Target matrix

Release targets:

```text
x86_64-unknown-linux-gnu
aarch64-unknown-linux-gnu
x86_64-apple-darwin
aarch64-apple-darwin
x86_64-pc-windows-msvc
```

No musl release in v1. Linux artifacts are built against glibc 2.31-compatible base.

### 20.2 Bundle layout

Unix archive:

```text
nekotui-<version>-<target>/
  nekotui
  nekotuid
  bin/sing-box
  bin/xray
  LICENSES/
  THIRD_PARTY_NOTICES
  README.txt
  manifest.json
```

Windows additionally includes:

```text
  nekotui.exe
  nekotuid.exe
  nekotui-win-helper.exe
  bin/sing-box.exe
  bin/xray.exe
```

No runtime download of “latest sing-box” or “latest Xray”. Bundle contains the reviewed runtime binaries for the release; runtime selection of Xray remains governed by ADR-0015.

### 20.3 Install root

Canonical user installation:

Linux/macOS CLI:

```text
~/.local/lib/nekotui/
  versions/<app-version>/...
  current -> versions/<app-version>
~/.local/bin/nekotui   -> ../lib/nekotui/current/nekotui
~/.local/bin/nekotuid  -> ../lib/nekotui/current/nekotuid
```

macOS installer may use an equivalent Application Support install root when required by signing; launcher semantics remain versioned-current. A pre-stable script implementation may use executable wrapper launchers plus an atomic `current` pointer file instead of filesystem symlinks, provided `nekotui` and `nekotuid` both resolve the same active version and service registration targets the stable daemon launcher.

Windows:

```text
%LOCALAPPDATA%\NekoTUI\
  versions\<app-version>\...
  current.json
  bin\nekotui.exe      # stable launcher/shim or copy managed by updater
  bin\nekotuid.exe
```

Installer modifies user PATH only with explicit user action and does not require admin for normal install. Windows TUN elevation happens at use time.

### 20.4 sing-box supply chain

`upstream/sing-box.toml` records for every target:

```toml
version = "1.13.21"
source_repository = "https://github.com/SagerNet/sing-box"
license = "GPL-3.0-or-later"

[target.x86_64-unknown-linux-gnu]
url = "exact upstream asset URL"
sha256 = "..."
```

`xtask upstream fetch` refuses checksum mismatch. Release bundle includes license/source compliance metadata. Project branding must not imply upstream affiliation.

### 20.5 Xray fallback supply chain

`upstream/xray.toml` records the reviewed Xray version and exact release assets for the same target matrix. Xray is packaged only as the deterministic ADR-0015 fallback candidate; sing-box remains the default backend. Stable release promotion requires literal reviewed SHA-256 values for every Xray target. During the pre-stable bootstrap only, tooling MAY verify the exact tagged GitHub release asset digest as an explicit temporary gate; an empty literal hash therefore blocks stable publication.

### 20.6 Signing

- macOS binaries/archive: codesign; public distribution notarized;
- Windows executables: Authenticode when release credentials are available for public stable channel;
- all archives: SHA-256 in manifest;
- GitHub artifact attestation/provenance enabled;
- update manifest: detached **Ed25519** signature over exact UTF-8 manifest bytes; public key compiled into release binary; verification uses a mature Ed25519 Rust library, not custom crypto.

Release signing secrets exist only in protected release environment, never PR jobs.

### 20.7 Update manifest

`update.json` shape:

```json
{
  "schema": 1,
  "channel": "stable",
  "app_version": "1.2.3",
  "api_major": 1,
  "db_schema": 1,
  "sing_box_version": "1.13.21",
  "xray_version": "26.3.27",
  "published_at": "...",
  "targets": {
    "x86_64-unknown-linux-gnu": {
      "url": "...",
      "sha256": "...",
      "size": 123
    }
  }
}
```

Stable lookup uses release channel endpoint equivalent to GitHub `releases/latest/download/update.json`; nightly uses fixed `nightly` release asset. Repository/update base is compile-time release metadata, not an arbitrary server supplied by downloaded manifest.

### 20.8 Updater algorithm

1. GET manifest + signature over HTTPS with timeout;
2. verify Ed25519 signature **before** trusting artifact URL/version;
3. ensure channel/target/api constraints;
4. download archive to private temp with size cap;
5. verify SHA-256;
6. extract with path traversal/symlink escape protection;
7. verify expected binaries and bundled sing-box/Xray versions;
8. run extracted `nekotui --self-check` against isolated paths;
9. install into new `versions/<version>` directory;
10. ask/perform graceful daemon stop;
11. spawn copied temporary updater-helper mode so running executable can exit, especially Windows;
12. switch `current` pointer/shim atomically;
13. restart daemon if it was running;
14. health probe `/v1/info`;
15. if startup fails before any irreversible DB migration, restore previous `current` pointer and restart previous daemon;
16. retain previous one version for rollback/cleanup.

DB migrations are forward-only, so automatic binary rollback after a schema migration is allowed only when previous binary advertises compatibility with the new schema. Otherwise updater reports failed update and leaves new binary for manual diagnosis rather than corrupting DB.

### 20.9 Release versioning

App uses SemVer. API major and DB schema are independent integers.

Release requires:

- clean git tag `vX.Y.Z`;
- exact Cargo.lock;
- exact sing-box and Xray pins/checksums;
- CHANGELOG entry;
- migration compatibility matrix update;
- perf release run;
- native smoke gates;
- generated third-party notices/SBOM;
- signed manifest.

---

## 21. CI/CD

### 21.1 PR CI

`ci.yml` on Linux x86_64, no secrets:

```text
cargo fmt --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
parser fixtures
store migrations
TUI goldens
API embedded/remote parity
cargo deny check
cargo doc --workspace --no-deps (warnings denied)
```

`native.yml` matrix on Linux/macOS/Windows runs target-specific compile/unit/safe smoke. Privileged tests are skipped on fork/untrusted PR.

### 21.2 Scheduled/nightly

- fuzz smoke/minimized corpus;
- dependency advisory scan;
- next sing-box compatibility lane;
- controlled performance suite;
- installer/package smoke;
- `sing-box-check` upstream version report.

Nightly build is opt-in channel, may use newer app commits but still uses an explicitly pinned sing-box artifact, never “whatever latest is today”.

### 21.3 Release workflow

Triggered only by trusted `v*` tag and protected environment approval.

Stages:

1. verify source tag/version;
2. full CI again with `--locked`;
3. build each native target;
4. fetch pinned sing-box with expected checksum;
5. package;
6. native self-check/doctor bundle smoke;
7. sign/notarize binaries where applicable;
8. assemble SBOM/notices/checksums;
9. create artifacts;
10. upload draft release;
11. generate final artifact URLs/digests;
12. generate/sign update manifest;
13. publish release after all required target jobs succeed.

One failed required target blocks stable release. Do not publish partial stable release silently.

### 21.4 GitHub Actions hardening

- every action `uses:` pinned to full commit SHA; comment human-readable tag;
- explicit minimal `permissions:` per job;
- no `pull_request_target` executing untrusted checkout with secrets;
- release secrets only protected environment;
- OIDC for external signing/storage when available;
- cache keys include lockfile/toolchain; caches are performance only, not trusted artifacts;
- generated binaries from PR are never promoted to release without rebuild in release workflow.

### 21.5 Dependency policy

Dependabot/Renovate may open Cargo/GitHub Action updates. Merge requires normal gates. Major Tokio/Ratatui/rusqlite/Axum/sing-box changes are separated from unrelated feature PRs.

`Cargo.lock` is always committed. Git dependencies require explicit justification and `cargo-deny` source allowlist; crates.io releases are preferred.

---

## 22. Upstream strategy

### 22.1 sing-box

sing-box is the critical upstream and is treated as a versioned external engine.

Rules:

- one pinned stable version per app release;
- all compatibility logic centralized in `SingBoxCapabilities`;
- generated-config corpus checked against pinned stable;
- scheduled CI checks next stable/RC separately;
- bump is a focused PR containing:
  - `upstream/sing-box.toml` version/checksums;
  - capability changes;
  - regenerated config fixtures only when semantic output intentionally changes;
  - `sing-box check` results;
  - smoke/perf result;
  - changelog note;
- no scattered `if version >= ...` outside adapter;
- no automatic stable app adoption of RC.

### 22.2 NekoTUI baseline

The old project remains a product oracle for:

- hotkeys;
- layout/visual semantics;
- parser behavior;
- import/export edge cases;
- runtime user-facing semantics.

It is **not** imported as a Go library or executed as part of production. Until provenance is approved, no direct code translation/fixture copy. Once provenance is approved, an ADR may permit selected test data reuse with license notices; architecture still stays Rust-native.

### 22.3 Library upstreams

Ratatui/Crossterm/Tokio/Axum/rusqlite updates are routine dependencies, not architectural events unless they force public contract changes. Update cadence: grouped monthly maintenance or security-driven immediately. Release branch never floats versions.

---

## 23. Security rules

### 23.1 Secrets

Secret-bearing types use wrappers such as `SecretString` with redacted `Debug`/Display. Avoid `derive(Debug)` on `ServerSpec` if it would expose credentials.

At-rest v1 DB is plaintext but owner-only. Threat model: compromise of the user's OS account can reveal proxy credentials. This is documented; encryption/keychain is deferred.

### 23.2 Runtime files

- private runtime dir;
- Unix mode 0700 dir, 0600 config/token;
- Windows DACL current user + SYSTEM as required;
- random filenames/instance IDs;
- configs deleted after verified stop; stale configs removed only after ownership/process checks.

### 23.3 Subscription/parser safety

All remote input is untrusted. Enforce bytes/decompression/depth/entry/time limits before or during parse. YAML does not execute tags/includes. URL schemes other than HTTP(S) are not fetched remotely.

### 23.4 Command execution

No `sh -c`, `cmd /C`, PowerShell string interpolation in normal runtime. External commands use absolute executable + argv. User strings never become executable names/flags without validation.

### 23.5 Local API

Loopback is necessary but not authentication. Bearer token + peer/Host checks remain mandatory. No CORS, cookies or browser control panel in v1.

### 23.6 Unsafe/FFI

Workspace forbids unsafe except narrow `neko-platform` target modules. Every unsafe block documents invariant and has unit/integration coverage around the safe wrapper. Unsafe optimization in TUI/store/import/runtime is prohibited without ADR + benchmark.

---

## 24. Implementation milestones and exit criteria

### M0 — evidence + skeleton

Deliver:

- workspace/CI;
- deterministic perf data;
- old Go baseline profiling notes where executable environment allows;
- provenance decision record;
- Windows helper proof-of-concept;
- legacy DB schema fixtures.

Exit: major release blockers are visible; 100k fixture generator committed.

### M1 — domain/store/import

Deliver fixed schema, DbActor, parser core, migration skeleton, benchmarks.

Exit:

- 100k summary load works;
- list path proves no spec decode;
- supported URI protocols normalize;
- dedupe stable fixtures pass.

### M2 — runtime vertical slice

Deliver Primary, then AUX/TUN, profiles, traffic/tests, crash recovery.

Exit:

- selected-only compile independent of catalog size;
- `sing-box check` all configs;
- plan hash prevents irrelevant restart;
- crash/port conflict tests pass.

### M3 — API/daemon

Deliver local auth/SSE/replay/service owner lock and per-OS daemon registration.

Exit:

- embedded/remote parity suite;
- reconnect gap -> resync;
- duplicate runtime owner impossible in tested race.

### M4 — TUI parity

Deliver reference layout, hotkeys/modals/graph/logs/effects.

Exit:

- golden suite;
- 10k/50k nav budgets;
- 100k hidden-O(n) tests;
- manual reference screenshot accepted.

### M5 — migration/release

Deliver doctor, old-data migration, packaging, signing, update, native smoke.

Exit: replacement-ready stable release DoD below.

---

## 25. Architecture rules maintainers MUST NOT violate without ADR

This section is the constitution checklist. A PR violating any numbered rule requires an ADR approved before merge.

1. **Control/data plane:** Rust owns control plane; sing-box remains external data plane. Do not implement proxy transports in Rust casually.
2. **Single runtime owner:** daemon and embedded backend cannot both own runtime/system proxy.
3. **Summary/spec split:** server list/status/render/query paths may not load/decode full `ServerSpec`.
4. **Stable identity:** backend operations use typed `ServerId`; row indices are UI projections only.
5. **No O(n) frame/status:** ordinary navigation, traffic patch, runtime marker patch and status event cannot scan whole catalog.
6. **Virtual rows:** Ratatui receives visible table rows only.
7. **Single UI owner:** only UiReducer/event loop mutates UI/terminal.
8. **Single DB owner:** SQLite access goes through DbActor; no ad-hoc connection from TUI/runtime tasks.
9. **Atomic subscription replace:** no partially visible subscription refresh.
10. **Revision conflicts:** destructive structural operations do not silently overwrite a newer catalog revision.
11. **Bounded concurrency:** all channels, rings, network/test parallelism and parser expansion have explicit caps.
12. **Generation safety:** stale async result never overwrites newer desired state.
13. **Three runtime planes:** Primary, TUN and AUX are independently planned/supervised; TUN routes through Primary local SOCKS.
14. **Selected-only Primary compile:** catalog size never determines Primary sing-box config size.
15. **System proxy separate ownership:** exact snapshot/restore with external-modification detection.
16. **Privilege minimization:** normal daemon/Primary/AUX unprivileged; only TUN helper/sidecar elevated.
17. **No shell injection surface:** typed argv/Win32 APIs; privileged helper is narrow, not general execution.
18. **API local authenticated:** loopback + bearer token + peer/Host checks; no remote API in v1.
19. **Push events:** remote TUI uses SSE deltas/replay; no return to frequent full status/log polling.
20. **Secrets redacted:** no raw URI/spec/token/config in standard logs/events/panic.
21. **Pinned upstream:** release pins Rust deps via lockfile and sing-box version/checksum; no runtime `latest` download.
22. **Generated config validation:** supported configs must pass real pinned `sing-box check` in CI.
23. **Migration safety:** never modify legacy live DB in place; schema upgrades backup first.
24. **No unmeasured complexity:** new actor framework, ORM, Rayon, FTS, allocator, unsafe optimization or extra process requires measured reason/ADR.
25. **UI contract source:** hotkey registry drives handler/help/footer; selected and connected markers remain separate.
26. **Embedded/remote one backend:** daemon is transport wrapper around same application service, not a second business implementation.
27. **Platform isolation:** OS-specific side effects do not leak into domain/import/store/UI.
28. **No per-sample DB telemetry:** traffic rates stay in memory; totals flush in batches.
29. **Windows TUN boundary:** elevated helper only supervises TUN sing-box through authenticated user-SID pipe; it is not expanded into arbitrary privileged RPC without ADR/security review.
30. **Performance regression is correctness:** a regression that reintroduces catalog-size-dependent frame work blocks release even if functional tests pass.

### 25.1 What requires an ADR

Examples:

- replacing SQLite/rusqlite;
- changing HTTP/SSE transport to gRPC/WebSocket/custom socket;
- adding persistent elevated service;
- changing process topology;
- storing full specs in list cache/API;
- adding a second DB connection actor;
- changing canonical dedupe algorithm/schema;
- altering profile routing semantics;
- changing supported OS minimums;
- changing update trust/signature model;
- switching Ratatui backend;
- accepting sing-box major/RC line for stable;
- moving tray into runtime ownership;
- changing core hotkey semantics.

Small internal refactors that preserve contracts/invariants do not need ADR.

### 25.2 ADR template

```markdown
# ADR-NNNN: Title
Status: proposed|accepted|superseded
Date:

## Context
Measured/product reason.

## Decision
One decision, not a list of options.

## Consequences
Positive/negative trade-offs.

## Compatibility/migration
Data/API/runtime/UI impact.

## Performance/security evidence
Benchmarks/threat changes.

## Rollback/revisit trigger
Concrete condition.
```

---

## 26. Definition of Done for first stable replacement

A stable v1 is not done until all are true:

### Product

- agreed MVP parity checklist passes;
- TUI visual hierarchy/hotkeys match reference;
- two-step selection/AUX/pinned/LAN-sharing semantics pass acceptance;
- parser corpus covers all supported formats;
- profile routing works through pinned sing-box;
- embedded and daemon modes are behaviorally equivalent.

### Performance

- 10k/50k navigation targets pass on reference hardware;
- 100k stress shows no catalog-sized per-frame work;
- summary query does not decode spec JSON;
- status/events do not carry full catalog;
- O(1) ID patch benchmark exists and passes;
- perf results are stored with release evidence.

### Runtime correctness

- Primary/TUN/AUX lifecycle + independent restarts tested;
- port conflict does not kill foreign process;
- crash recovery identifies managed processes by identity/journal;
- system proxy restores only owned state;
- Windows TUN helper boundary has native smoke evidence;
- all generated configs pass `sing-box check`.

### Data

- atomic 10k subscription refresh preserves IDs/history;
- DB migration backup/rollback behavior tested;
- old NekoTUI representative migration fixtures pass;
- export/import backup round-trip passes.

### Security/diagnostics

- secret redaction tests pass;
- parser limits/fuzz smoke pass;
- token/runtime file permissions pass native tests;
- doctor output is actionable and redacted;
- cargo-deny/advisory/license/source gates pass;
- source/provenance question is resolved for anything copied/reused.

### Release

- all five targets build/package;
- bundled sing-box checksum/version verified;
- macOS signing/notarization and Windows signing path ready for public channel;
- update manifest signature/verification tested;
- install/update/uninstall smoke tests pass;
- release Actions pinned by SHA and protected secrets policy applied.

---

## Appendix A. Initial workspace dependency policy

The exact compatible patch versions are locked by `Cargo.lock`. Initial direct dependency families:

```text
ratatui 0.30.2
crossterm 0.29
tokio 1.53.1
tokio-util
rusqlite 0.40.1 + bundled
axum 0.8.9
reqwest 0.13.4 with native-tls (the platform stack), default-features off
serde
serde_json
yaml_serde 0.10.7
thiserror
anyhow (bins/xtask boundaries only)
tracing
tracing-subscriber
uuid with v7 + serde
url
base64
sha2
hex
unicode-width
clap with derive
directories or equivalent path primitive isolated behind neko-platform
windows (target Windows only)

Dev/tooling:
criterion
proptest
insta or equivalent snapshot helper
tempfile
cargo-deny external tool
cargo-fuzz external/nightly tool
```

Rules:

- no dependency solely to avoid writing a trivial 20-line helper;
- no crate with unclear maintenance/license for security-critical parsing/privilege work;
- new direct dependency requires reason in PR description and cargo-deny license/source pass;
- avoid feature `default` when it silently pulls TLS/native/system stacks we do not use.

---

## Appendix B. Default limits and timing constants

Centralize these in typed config/constants modules; do not scatter magic numbers.

| Constant | Default |
|---|---:|
| Max simultaneous SOCKS connections | 16 |
| AUX connections | 15 |
| Subscription network concurrency | 4 |
| Latency concurrency | 32 |
| Speed concurrency | 3 |
| Parser blocking jobs | 2 |
| Nested container depth | 4 |
| Remote redirect count | 5 |
| Remote compressed/body limit | 32 MiB |
| Decompressed/import limit | 64 MiB |
| Import entry limit | 200,000 |
| Single URI/text line | 64 KiB |
| UI event queue | 512 |
| DB queue | 128 |
| App command queue | 256 |
| Runtime queue | 64 |
| Event replay count | 4096 |
| Event replay bytes | 8 MiB |
| UI log ring | 5000 |
| Daemon log ring | 10000 |
| Traffic graph samples | 600 |
| Traffic raw poll | 250 ms |
| Traffic publish | <=10 Hz |
| Effects | <=12 fps |
| Draw cap | 60 fps |
| Search debounce | 75 ms |
| Resort coalesce on telemetry sort | 250 ms |
| SSE heartbeat | 15 s |
| Daemon probe | 750 ms |
| Unprivileged runtime readiness | 10 s |
| Privileged runtime readiness | 30 s |
| Graceful process stop | 3 s + 2 s hard fallback |
| Traffic totals DB flush | 30 s |
| Import preview lifetime | 10 min |

Changing a limit for operational tuning does not require ADR unless it changes product/security guarantees; keep tests around boundary behavior.

---

## Appendix C. Initial CLI surface

```text
nekotui [--auto] [--embedded|--remote] [--no-effects] [--safe]
nekotui doctor [--bundle PATH]
nekotui update [--check] [--channel stable|nightly]
nekotui migrate [--from PATH] [--dry-run]
nekotui --version

nekotuid run [--addr 127.0.0.1:47310]
nekotuid service status
nekotuid service install
nekotuid service uninstall
nekotuid service start
nekotuid service stop
nekotuid service autostart on|off
nekotuid --version

# Windows-only internal; not a user API:
nekotui-win-helper --tun-supervisor <fixed narrow args>
```

Internal updater-helper/self-check modes are hidden CLI flags and must validate invocation/path strictly.

---

## Appendix D. Bootstrap PR checklist for the next maintainer/LLM

For the first implementation PR, do **not** build feature breadth. The PR should contain exactly the foundation necessary to make later work safe:

- [ ] workspace/tree from section 3;
- [ ] pinned toolchain/Cargo.lock;
- [ ] workspace lints and `unsafe` policy;
- [ ] `just` interface + minimal xtask;
- [ ] domain ID/error/basic ServerSummary/Spec types;
- [ ] `0001_initial.sql`;
- [ ] DbActor with bounded queue;
- [ ] 1k/10k/50k/100k deterministic fixture generator;
- [ ] store benchmark proving compact summary path;
- [ ] minimal tracing/redaction foundation;
- [ ] CI fmt/check/clippy/test/cargo-deny skeleton;
- [ ] `docs/adr/ADR-0001` through core accepted decisions, either copied as concise records from this handbook or referenced to it;
- [ ] no placeholder TODO pretending runtime/UI/parser is implemented.

Second PR begins parser corpus or Primary vertical slice depending team split, but both must consume the fixed contracts here rather than invent parallel models.

---

## Final implementation stance

The project is intentionally **not** a “Rust port of a Bubble Tea model”. It is a behavioral replacement with the same product surface and a different hot-path architecture.

The most important implementation discipline is to keep the amount of work proportional to the thing that actually changed:

```text
one key press          -> one cursor/state mutation + visible rows
one traffic sample     -> one latest-value patch
one test completion    -> one ServerId patch
one runtime change     -> one reconciled plan generation
one details request    -> one ServerSpec load
one subscription refresh -> one parse + one atomic bulk commit + one catalog reset
```

If a future implementation turns any of those ordinary paths back into “scan/decode/serialize the whole group”, it has violated the foundation even if the code looks idiomatic Rust.
