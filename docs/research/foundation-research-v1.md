# nekotui-rs — Foundation Research v1

**Статус:** архитектурное ТЗ / foundation research  
**Дата среза:** 2026-09-03  
**Рабочее имя проекта:** `nekotui-rs`  
**Baseline:** предоставленный архив `nekotui.zip` и UI-референс `nekotui.png`  
**Цель:** функционально и визуально совместимая замена NekoTUI на Rust/Ratatui с предсказуемой отзывчивостью на группах от 10 000 узлов и архитектурным запасом на 50 000–100 000.

---

## 0. Executive summary

### Решение

Проект **имеет смысл строить на Rust + Ratatui**, но ключевой вывод исследования: переход с Go/Bubble Tea на Rust сам по себе не устраняет наблюдаемое торможение. В текущем NekoTUI список уже виртуализирован на уровне видимых строк; наиболее опасные для 10k+ места находятся в другом слое: полная десериализация `parsed_json` для всей группы, отправка полного списка через daemon API, периодический polling, запросы/сканы по всей группе для статуса и повторные O(n)-поиски по ID.

Поэтому рекомендуемая архитектура Rust-версии строится вокруг пяти принципов:

1. **Разделить `ServerSummary` и `ServerSpec`.** Таблица и status-path работают только с компактным summary; полный protocol spec читается по ID только для details/edit/connect/export/test.
2. **Никакой O(n)-работы на кадр и на обычное status-событие.** В памяти есть `HashMap<ServerId, index>`, сортируются индексы/ID, отрисовываются только строки viewport.
3. **Push-delta вместо polling полного состояния.** Локальный API: loopback HTTP/JSON для команд/снимков + SSE для событий; status никогда не несёт 10k серверов.
4. **Rust остаётся control plane, sing-box — data plane.** Не переписывать proxy-протоколы. Сохранить удачную трехплоскостную модель текущего проекта: unprivileged primary, privileged TUN sidecar, отдельный AUX runtime.
5. **Одна библиотека backend-а для embedded и daemon.** TUI либо подключается к пользовательскому daemon, либо поднимает тот же `AppService` в процессе; runtime всегда имеет ровно одного owner.

### Главный продуктовый вывод

Нужно повторять **поведение и визуальный контракт** NekoTUI, а не его внутреннюю реализацию. Screenshot/reference и текущие hotkeys/layout становятся acceptance contract; Go `Model` не переносится 1:1. Парсер также переиспользуется как **совместимость поведения**, но его структура проектируется заново вокруг typed normalized model.

### Важная оговорка перед полномасштабной переписью

Статический разбор исходников показывает, что 10k-проблема, вероятно, в значительной части исправляема и в Go. Если единственная бизнес-причина rewrite — текущий лаг, рационально сделать короткий Stage 0 benchmark/patch текущего NekoTUI: compact list query + O(1) ID index + отсутствие full-list status polling. Это дешёвый способ получить baseline и не приписать Rust выигрыш, который на самом деле дал новый data-flow. Если Rust — осознанное стратегическое направление (единая архитектура, safety, меньший runtime overhead, долгий горизонт проекта), далее в этом документе описана рекомендуемая Rust-реализация.

---

## 1. Исходные материалы и границы исследования

Исследованы:

- `nekotui.zip`: текущая Go/Bubble Tea реализация;
- `nekotui.png`: визуальный UX/UI reference;
- структура command/package/store/runtime/importer/platform/release кода;
- изменяемые внешние факты по официальным Rust, Ratatui, SQLite, sing-box, GitHub, Apple и Microsoft источникам на дату 2026-09-03.

### Что не утверждается

В этом окружении не удалось выполнить Go test/benchmark baseline: локальный Go 1.23 попытался получить заявленный проектом Go 1.27, а сетевой download toolchain из контейнера недоступен. Поэтому ниже **нет выдуманных измерений производительности текущей Go-версии**. Все выводы о конкретных hot-path текущего проекта — source-level hypotheses, которые Stage 0 обязан подтвердить профилированием на реальной машине.

### Лицензионная граница baseline

В предоставленном архиве не найдено `LICENSE`, `COPYING` или `NOTICE`. Это означает: нельзя автоматически считать код разрешённым к копированию/портированию только потому, что он доступен команде. До прямого переноса кода или тестовых fixtures нужно подтвердить права/лицензию. Если права не подтверждены, новая реализация должна быть поведенчески совместимой, но написанной заново по публично/правомерно доступной спецификации и наблюдаемому поведению. Это организационно-правовой риск, а не техническая блокировка; ниже рекомендации по sing-box лицензированию приведены отдельно. Это не юридическая консультация.

---

## 2. Что представляет собой текущий NekoTUI

### 2.1 Стек и поставка baseline

В архиве:

- Go module: `nekoray_tui2`, `go 1.27.0`;
- TUI: Bubble Tea + Bubbles + Lip Gloss;
- storage: SQLite через `modernc.org/sqlite`;
- daemon API/WebSocket-related tooling: стандартный HTTP + `nhooyr.io/websocket` в зависимостях;
- tray: `github.com/getlantern/systray`;
- отдельные команды: `cmd/nekotui`, `cmd/nekotuid`, `cmd/nekotray`, `cmd/nekobuild`;
- bundled/pinned sing-box: `build/sing-box.version` = `1.13.14`;
- release targets: Linux x86_64/arm64, macOS x86_64/arm64, Windows x86_64.

### 2.2 Функциональная поверхность, которую считать продуктовым contract

Текущая реализация уже включает и потому должна рассматриваться как parity-target, если ниже явно не отложено:

- группы и подписки;
- выбор основного сервера;
- primary SOCKS и до 15 AUX SOCKS, то есть до 16 runtime slots в пользовательской модели;
- TUN и system proxy режимы;
- latency и speed tests;
- traffic counters/график;
- daemon режим;
- tray;
- profiles/split-routing;
- add/paste/import/details/edit/delete/reorder/sort UX;
- массовый импорт URL/file/raw text/base64;
- Clash/Mihomo YAML, sing-box JSON, Xray JSON, Happ, Amnezia и URI-схемы;
- protocol normalization для VLESS, VMess, Shadowsocks, Trojan, Hysteria2, TUIC, SOCKS; detector также распознаёт WireGuard/Hysteria aliases и дополнительные container formats.

### 2.3 UI contract по reference screenshot

Новый TUI должен сохранять визуальную и интерактивную модель:

- верхняя status line с именем приложения, runtime/TUN/SOCKS состоянием, endpoint, количеством SOCKS и серверов;
- строка группы/конфига и агрегированных traffic counters;
- toolbar действий;
- основной server table с колонками connection marker, index, protocol badge, address, name, test result, traffic;
- cursor/selected/runtime markers и те же смысловые состояния цветов;
- нижняя log pane;
- traffic graph overlay справа;
- bottom hotkey strip;
- те же клавиатурные действия, где это не конфликтует с исправлением явного бага.

Требование «идентичный» фиксируется не пиксельным сравнением с Bubble Tea, а **cell-level golden contract** на одинаковом terminal size, плюс отдельные acceptance snapshots для узких/широких терминалов.

---

## 3. Source-level performance findings baseline

Это наиболее важная часть первичного исследования: она объясняет, что именно нельзя повторить в Rust.

| Наблюдение | Evidence в baseline | Архитектурное следствие |
|---|---|---|
| UI уже отрисовывает только видимые server rows | `internal/tui/model.go`, `renderServerRows`: цикл только от `serverOffset` до `serverOffset + rowsAvailable` | Нельзя считать «Bubble Tea рисует все 10k» корнем проблемы. В Ratatui всё равно сохраняем virtual viewport. |
| Список группы полностью декодирует JSON каждого сервера | `internal/store/store.go`, `ListServers`: `SELECT id, parsed_json,...`, затем `json.Unmarshal` каждой строки | В новой БД list-path читает только колонко-ориентированный `ServerSummary`; `ServerSpec` загружается по ID. |
| daemon endpoint отдаёт весь список серверов | `internal/serviceapi/server.go`, `handleGroupServers` -> `ListServers` -> full JSON | Snapshot API должен быть компактным; status/event API не имеет права включать full specs. |
| Remote TUI polling: status 1s, logs 300ms | `internal/tui/model.go`, `remoteStatusPollInterval`, `remoteLogsPollInterval` | Переход на SSE event stream, snapshot только при connect/revision gap. |
| Status selection вычисляет row number по всей группе | `internal/store/store.go`, `ServerSelectionSummary`: CTE + `ROW_NUMBER()` по group | UI/backend держат stable selected `ServerId` и O(1) in-memory index; не вычислять row index SQL-окном каждый poll. |
| Есть повторные линейные ID lookup | `internal/tui/model.go`, `indexOfServerID` | Обязательный `HashMap<ServerId, usize>`. |
| Store искусственно ограничен одной DB connection | `internal/store/store.go`: `SetMaxOpenConns(1)`, WAL, `busy_timeout=5000` | В Rust использовать осознанную single-writer модель, а не случайную глобальную сериализацию всех операций. |
| Runtime selector уже ограничен 512 серверами | `internal/controller/embedded.go`: `runtimeSelectorServerLimit = 512` | Для 10k runtime не должен получать каталог целиком; selected-only compilation — правильная идея и сохраняется. |
| TUN sidecar уже не создаёт второй remote transport | `internal/singbox/config.go`, `GenerateTunSidecarConfigWithOptions` | Сохранить privilege boundary и один primary remote transport. |
| Runtime slots уже разделены | `internal/singbox/manager.go`: `primary`, `tun`, `aux` | Перенести как явную subsystem architecture, но с одним generic supervisor. |

### Вывод о характере лагов

Вероятная цепочка на большой группе выглядит так:

```text
10k DB rows
  -> decode 10k parsed_json into full Server objects
  -> keep full structs in UI state
  -> serialize/transfer large snapshots in remote mode
  -> periodic status/log polling
  -> repeated list/index scans and full sort/reprojection on selected mutations
  -> full View/layout string construction on render
```

Даже очень быстрый renderer не компенсирует лишнюю работу до рендера. Поэтому foundation architecture должна ограничивать объём данных на каждом boundary.

---

## 4. Product goals, non-goals и performance budget

### 4.1 Goals

1. Полная day-to-day замена NekoTUI без переучивания пользователя.
2. Интерактивность server list не зависит от размера группы в пределах видимого viewport.
3. 10k — обычный сценарий, 50k — поддерживаемый, 100k — stress/architectural headroom.
4. Embedded и daemon режимы используют один backend implementation.
5. sing-box остаётся заменяемым внешним engine с version/capability adapter.
6. Импорт сохраняет совместимость с текущим набором форматов и edge cases.
7. Cross-platform Linux/macOS/Windows без framework-специфичной архитектуры в domain/runtime слоях.
8. Маленькая команда может сопровождать проект: ограниченное число crates, минимум магии, явный SQL, типизированные state transitions.

### 4.2 Non-goals для первой стабильной версии

- реализация proxy protocols на Rust;
- GUI;
- Android/iOS;
- удалённое управление daemon по сети;
- multi-user system daemon;
- собственный packet tunnel stack;
- универсальная поддержка «любого» будущего sing-box config без адаптера;
- сложный plugin system;
- distributed DB/sync;
- 1M nodes как заявленный production target.

### 4.3 Performance invariants

Эти правила важнее конкретных миллисекунд:

- key navigation, selection marker update, traffic patch, runtime status patch: **O(1)** относительно размера группы;
- render server table: **O(viewport rows)**;
- sort/filter/reload могут быть O(n) или O(n log n), но выполняются только по явному событию/revision, не на frame/tick;
- status snapshot size: O(1) + число активных slots, не O(number of servers);
- daemon event size: O(changed items), не O(catalog);
- `ServerSpec` decode отсутствует в list/render/status path;
- high-frequency telemetry не может блокировать runtime coordinator или UI input.

### 4.4 Initial acceptance targets

До Stage 0 это engineering targets, а не гарантированные цифры:

| Scenario | Target на reference laptop, release build |
|---|---:|
| 10k group, cursor key -> completed draw, p95 | <= 16 ms |
| 50k group, cursor key -> completed draw, p95 | <= 25 ms |
| Visible-row render 40/80 rows | время зависит от rows, не от 10k/100k catalog size |
| O(1) patch server test/traffic by ID | без заметного роста между 10k и 100k |
| 10k compact snapshot, warm local DB | целевой бюджет <= 100 ms |
| 10k compact snapshot, cold local DB | целевой бюджет <= 250 ms |
| UI stall during navigation | no stall > 50 ms |
| App RSS at 100k summaries, excluding sing-box | initial budget <= 150 MiB, калибруется Stage 0 |

Если реальное железо/данные показывают другой baseline, значения корректируются отдельным ADR, но invariants выше не ослабляются.

---

## 5. Scope

### 5.1 MVP — первая версия, которую можно считать заменой

**Core/product parity**

- server groups and subscriptions;
- create/rename/delete/select group;
- add/paste/import URL/file/raw text;
- subscription refresh с stable identity/dedupe и сохранением test/traffic metadata;
- protocols/formats baseline NekoTUI: VLESS, VMess, Shadowsocks, Trojan, Hysteria2, TUIC, SOCKS; Clash/Mihomo YAML, sing-box JSON, Xray JSON, Happ, Amnezia-compatible inputs, nested Base64/raw URI lists;
- server details/edit/delete/reorder/sort;
- profiles/split routing, если они доступны в baseline workflow пользователя;
- primary SOCKS;
- AUX SOCKS 0–15;
- latency test, speed test, traffic counters;
- TUN;
- system proxy;
- log panel + traffic graph;
- visual/hotkey parity TUI;
- daemon mode and auto-connect/fallback embedded mode;
- Linux x86_64/arm64, macOS x86_64/arm64, Windows x86_64;
- one-way import/migration from prior NekoTUI user data after backup;
- release artifacts, checksums/signing direction, deterministic dependency lock;
- robust crash recovery for runtime/system-proxy ownership.

**MVP definition nuance:** tray не нужен для признания core MVP готовым. Это снижает cross-platform packaging risk, особенно на Linux, без потери основной ценности TUI/daemon.

### 5.2 Deferred scope

- system tray (`nekotray`) — сразу после core MVP;
- KDE/system proxy native parity beyond what can be safely delegated to tested system mechanisms;
- Windows SCM service/headless machine mode;
- macOS app-bundle `SMAppService` privileged helper; сначала CLI-friendly path;
- full automatic in-place self-update with rollback UI; MVP может иметь signed update check + guided updater helper;
- remote/LAN API;
- database encryption / OS-keychain abstraction for all secrets;
- FTS5 advanced search (до тех пор пока linear scan compact summaries не становится bottleneck);
- Rayon/general-purpose parallel data engine;
- protocol/plugin SDK;
- support for every sing-box endpoint/protocol not present in baseline;
- 32-bit targets;
- Linux distro-specific native packages beyond release archives unless distribution demand justifies.

---

## 6. Recommended architecture

### 6.1 High-level topology

```text
                         +--------------------+
                         |     nekotui TUI     |
                         |  Ratatui/Crossterm  |
                         +----------+---------+
                                    |
                  embedded calls OR | loopback HTTP/JSON + SSE
                                    v
+------------------+      +---------+----------+      +---------------------+
| future nekotray  |----->|     AppService     |<-----|   future CLI/tools  |
| stateless client |      | control boundary   |      |   stateless client  |
+------------------+      +----+----------+----+      +---------------------+
                              |          |
                    commands  |          | queries/events
                              v          v
                      +-------+----+  +--+----------------+
                      | Runtime    |  | Store / Catalog   |
                      |Coordinator |  | SQLite + cache    |
                      +--+---+---+-+  +-------------------+
                         |   |   |
        +----------------+   |   +----------------+
        v                    v                    v
+-------+---------+  +-------+---------+  +-------+---------+
| sing-box primary|  | sing-box TUN   |  | sing-box AUX    |
| unprivileged    |  | privileged L3  |  | unprivileged    |
| remote transport|  | -> primary SOCKS| | independent     |
+-----------------+  +-----------------+  +-----------------+
         |
         +-----------------> remote proxy endpoint(s)

OS adapters: system proxy / service-autostart / elevation / paths / process API
```

### 6.2 Architectural boundary: control plane vs data plane

**Rust project owns:**

- persistence/catalog;
- parser/normalizer;
- user/application state;
- sing-box config compilation;
- lifecycle/reconciliation;
- test orchestration;
- local API;
- TUI;
- OS integration.

**sing-box owns:**

- transport/proxy protocols;
- network I/O data plane;
- TUN packet processing/routing surface where applicable;
- protocol-specific TLS/QUIC/V2Ray behavior.

Это резко уменьшает security surface собственной реализации и позволяет маленькой команде фокусироваться на продукте.

### 6.3 Workspace layout

Не создавать десятки microcrates. Рекомендуемый предел — 7–9 внутренних packages/crates:

```text
Cargo.toml                   # workspace
crates/
  neko-domain/               # IDs, ServerSummary/Spec, commands/events/state contracts
  neko-store/                # SQLite, migrations, catalog queries
  neko-import/               # detector/parser/normalize/dedupe/export
  neko-runtime/              # sing-box compiler, supervisor, tests, reconcile
  neko-platform/             # OS paths, service/autostart, proxy, elevation
  neko-control/              # AppService, coordinator, use-cases
  neko-api/                  # local HTTP/SSE server + client DTOs
  neko-tui/                  # Ratatui UI state/render/input
bins/
  nekotui/
  nekotuid/
  # nekotray/ after MVP
```

Допустимо объединить `neko-api` и `neko-control`, если граница оказывается искусственной. Не допустимо дробить каждый protocol/adapter в отдельный crate без реальной причины.

### 6.4 Dependency direction

```text
neko-domain
   ^      ^
   |      |
neko-store   neko-import
   ^          ^
   +----+-----+
        |
   neko-runtime <--- neko-platform
        ^
        |
   neko-control
      ^    ^
      |    |
  neko-api  neko-tui
```

Правило: `neko-domain` не знает о Tokio, Ratatui, SQLite, HTTP и OS API. Platform-specific code не протекает в parser/store/domain.

---

## 7. Stack by subsystem

Версии ниже — проверенный срез на 2026-09-03; в репозитории они всё равно фиксируются `Cargo.lock`, а обновления проходят CI/compatibility suite.

| Subsystem | Recommended | Current checked version / channel | Why |
|---|---|---:|---|
| Language/toolchain | Rust, edition 2024 | stable `1.98.1` | 1.98.1 выпущен 2026-09-03 и исправляет miscompilation vtable в 1.98.0; pin toolchain. |
| TUI | Ratatui | `0.30.2` | зрелая retained-by-app/immediate terminal UI модель; TestBackend; нужный контроль over viewport/render. |
| Terminal backend | Crossterm | `0.29` | Ratatui прямо рекомендует Crossterm для большинства задач; Windows support и меньше platform variance. |
| Async runtime | Tokio | `1.53.1` | mature cross-platform async/process/network/channels ecosystem. |
| SQLite binding | rusqlite + `bundled` | GitHub release `0.40.1` | явный SQL, минимальный abstraction cost, контролируемая SQLite version, без async ORM. |
| Local API | Axum | `0.8.9` | простой HTTP/SSE server поверх Tokio/Hyper, небольшой conceptual overhead. |
| HTTP client | Reqwest + explicit rustls features | `0.13.4` | subscriptions + daemon client; зрелые timeout/redirect/TLS controls. |
| Serialization | Serde + serde_json | 1.x | стандарт Rust ecosystem. |
| YAML | `yaml_serde` | `0.10.7` | actively maintained fork of archived `serde_yaml` under the official YAML organization; compatibility corpus и input limits обязательны. |
| Logging | `tracing`, `tracing-subscriber` | `0.1.44`, `0.3.22` | structured async-aware diagnostics. |
| Errors | `thiserror`; `anyhow` только bin boundary | current compatible | typed library errors + ergonomic top-level context. |
| Cancellation | `tokio-util::sync::CancellationToken` | compatible with Tokio | единый cancellation contract для tests/import/runtime. |
| Win32 | Microsoft `windows` crate / direct Win32 APIs | lockfile-pinned | registry, WinINet notifications, Task Scheduler/UAC without shell parsing where feasible. |
| Supply-chain CI | cargo-deny | `0.20.2` | advisories/licenses/bans/sources в одном tool. |
| Tray, deferred | tray-icon | `0.24.2` | cross-platform, но Linux GTK/AppIndicator dependency footprint — причина отложить. |
| Proxy engine | external sing-box | stable 1.13 line; official changelog latest `1.13.21`, while `1.14.0-rc.5` is RC | не связывать stable release с RC; version adapter + tested binary. |

### 7.1 Why not alternative stacks

#### Bubble Tea rewrite vs Rust/Ratatui

**Optimize Go in place:** минимум rewrite risk, вероятно исправляет текущий 10k lag после исправления data-flow.  
**Rust/Ratatui:** больше initial cost, но даёт строгую модель ownership/state, компактные data structures, хороший async/process ecosystem и долгосрочный performance headroom.

**Decision:** Rust/Ratatui для нового проекта, но Stage 0 обязан измерить baseline и доказать улучшение архитектуры, а не языка.

#### Ratatui backend: Crossterm vs Termina

Ratatui 0.30 добавляет/развивает Termina, но официальная документация всё ещё рекомендует Crossterm как default для большинства задач, особенно при Windows requirement. Маленькой команде нет пользы брать более новый backend без конкретной проблемы Crossterm.

**Decision:** Crossterm 0.29. Backend скрыть за минимальным terminal adapter, чтобы позже миграция не касалась UI domain.

#### SQLite binding: rusqlite vs SQLx

`SQLx` удобен для async/server workloads, но здесь база локальная, writer по природе один, а критичный путь требует явного контроля над shape queries. `rusqlite` проще и не заставляет тащить async abstraction в persistence.

**Decision:** `rusqlite` + dedicated DB actor/thread.

#### IPC: gRPC vs custom local socket vs HTTP/SSE

| Option | Pros | Cons | Decision |
|---|---|---|---|
| tonic/gRPC | schema, streaming | Protobuf/build complexity, heavier debugging/tooling, избыточно для local-only API | No |
| Unix socket + Windows named pipe custom RPC | local security/perf | два platform transports, framing/reconnect/ACL самим | No for MVP |
| loopback HTTP/1.1 JSON + SSE | одинаково на 3 OS, curl/debuggable, Axum/Reqwest mature, достаточная производительность | token/Host hardening нужен | **Yes** |

HTTP loopback overhead на несколько commands/events несопоставим с ценой обработки 10k объектов; оптимизация должна быть в data shape, не в выборе бинарного RPC.

#### YAML: old `serde_yaml` vs maintained fork

Оригинальный `serde_yaml` repository archived и объявлен no longer maintained. На текущую дату более сильный default — `yaml_serde` 0.10.7: actively maintained fork под официальной GitHub-организацией YAML, использующий `libyaml-rs`. Для Clash compatibility нельзя полагаться только на library promise: corpus из реальных подписок обязателен. У upstream также открыт performance issue для глубоко вложенных flow collections, поэтому наши body/decompression/depth/time limits являются частью security contract, а не опциональной оптимизацией.

---

## 8. Domain model and persistent data

### 8.1 Stable IDs

Все UI/runtime references используют **stable `ServerId`**, а не row index.

```rust
struct ServerId(/* UUID/string newtype */);
struct GroupId(/* UUID/string newtype */);
struct ProfileId(/* UUID/string newtype */);
```

Row index — ephemeral projection текущего sort/filter, никогда не identity.

### 8.2 Split summary from spec

#### `ServerSummary`

Только данные, нужные list/UI/search/sort:

```rust
struct ServerSummary {
    id: ServerId,
    group_id: GroupId,
    protocol: ProtocolKind,        // compact enum
    address: Arc<str>,
    port: u16,
    name: Arc<str>,
    geo_hint: Option<Arc<str>>,
    test_status: TestStatus,
    latency_ms: Option<u32>,
    speed_down_mbps: Option<f32>,
    speed_up_mbps: Option<f32>,
    traffic_up_total: u64,
    traffic_down_total: u64,
    sort_order: i64,
    search_key: Arc<str>,          // normalized/lowercase, optional precompute
    updated_rev: u64,
}
```

Не хранить здесь TLS keys/passwords/UUID credential fields, websocket headers и полный URI.

#### `ServerSpec`

Typed normalized configuration, loaded lazily:

```rust
enum ServerSpec {
    Vless(VlessSpec),
    Vmess(VmessSpec),
    Shadowsocks(ShadowsocksSpec),
    Trojan(TrojanSpec),
    Hysteria2(Hysteria2Spec),
    Tuic(TuicSpec),
    Socks(SocksSpec),
}
```

Каждый spec содержит endpoint/auth/tls/transport fields и source metadata, достаточные для round-trip/export и sing-box compilation.

### 8.3 Why JSON is still acceptable for full spec

Для небольших команд typed relational schema для каждого protocol field приводит к миграционной взрывной сложности. Разумный компромисс:

- summary/queryable fields — нормальные SQLite columns;
- full normalized spec — `spec_json TEXT NOT NULL` с `spec_schema_version`;
- raw/original material — отдельное поле/metadata при необходимости round-trip;
- list query **никогда** не читает и не JSON-decodes `spec_json`.

JSON здесь не performance problem, если он не попадает в hot path.

### 8.4 Proposed core schema

Упрощённый sketch, не финальная migration syntax:

```sql
CREATE TABLE groups (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    kind            TEXT NOT NULL,
    source_url      TEXT,
    revision        INTEGER NOT NULL DEFAULT 1,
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
    geo_hint            TEXT,
    dedupe_key          TEXT NOT NULL,
    sort_order          INTEGER NOT NULL,
    test_status         TEXT NOT NULL,
    latency_ms          INTEGER,
    speed_down_mbps     REAL,
    speed_up_mbps       REAL,
    traffic_up_total    INTEGER NOT NULL DEFAULT 0,
    traffic_down_total  INTEGER NOT NULL DEFAULT 0,
    search_key          TEXT NOT NULL,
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
```

Profiles/routing/subscriptions/runtime journals получают отдельные tables, но не должны смешиваться с server list table.

### 8.5 Group revision

`groups.revision` увеличивается **в той же transaction**, что меняет membership/order/display-relevant server data. API snapshots несут revision. Это позволяет:

- не перечитывать catalog на status event;
- использовать `If-None-Match`/ETag-like semantics;
- обнаруживать missed SSE events;
- сохранять cursor by ID при refresh.

Test/traffic telemetry не обязана увеличивать group structural revision; она может иметь собственный event seq/server update rev, чтобы частый traffic не инвалидировал каталог.

### 8.6 Subscription replace semantics

Refresh выполняется так:

1. fetch source under size/time/redirect policy;
2. parse/normalize вне write transaction;
3. compute canonical `dedupe_key`;
4. в одной DB transaction сопоставить existing rows;
5. для совпавших узлов сохранить stable `ServerId`, test history и traffic totals;
6. insert new, delete disappeared, update sort/display/spec;
7. increment group revision один раз;
8. publish `CatalogChanged { group_id, revision, stats }` после commit.

UI не наблюдает промежуточные 3k/7k/10k states.

### 8.7 SQLite concurrency decision

SQLite официально допускает concurrent readers в WAL, но writer одновременно только один. Это идеально совпадает с desktop control-plane workload.

**Decision:**

- `rusqlite` bundled SQLite;
- WAL;
- `foreign_keys=ON`;
- sane `busy_timeout`;
- `STRICT` tables;
- один dedicated `DbActor` thread, владеющий write connection;
- короткие transactions;
- при необходимости отдельная read connection для долгих snapshots, но не раньше профилирования;
- никаких SQLite calls на UI thread.

`DbActor` получает typed commands через bounded channel и возвращает one-shot responses. Это проще, чем скрывать blocking SQLite под большим числом `spawn_blocking` calls и случайно создать queue explosion.

---

## 9. Active group in-memory projection

### 9.1 Data structure

Для текущей группы backend/UI projection:

```text
Arc<Vec<ServerSummary>>         immutable-ish snapshot/revision
Vec<ServerId>                  current sort/filter projection when needed
HashMap<ServerId, usize>       O(1) lookup in base summary array
HashMap<ServerId, usize>       O(1) lookup in visible/sorted projection if useful
```

При небольшом patch server telemetry не нужно clone/decode всех specs. Реализация может использовать copy-on-write snapshot batches или mutating cache actor; важно сохранить один owner и дешёвые read snapshots.

### 9.2 Sorting

- сортировать `Vec<usize>`/`Vec<ServerId>`, не full `ServerSpec` objects;
- stable sort только при user sort, catalog revision или изменении ключа текущей сортировки;
- precompute normalized name/address/protocol keys;
- traffic update не пересортировывает список, если пользователь не сортирует по traffic; если сортирует — coalesce resort, например не чаще 4–10 Hz, а не на каждый byte sample.

### 9.3 Filtering/search

Для 10k–100k compact summaries обычный debounced linear scan по pre-normalized `search_key` достаточно прост и часто быстрее сложной DB round-trip.

Initial policy:

- debounce 50–100 ms;
- execute off UI render path;
- cancel superseded search;
- return ID/index projection;
- FTS5 добавлять только после benchmark, когда реальный search corpus докажет необходимость.

### 9.4 Cursor and selection

UI хранит отдельно:

- `cursor_server_id`;
- `selected_primary_server_id`;
- runtime `applied_server_id`;
- viewport offset.

После sort/filter/refresh index вычисляется через map. Если ID исчез — deterministic nearest-neighbor fallback, а не silent jump to row 0.

---

## 10. TUI architecture

### 10.1 One UI owner

Только TUI task/thread владеет terminal state и mutable `UiState`. Background jobs не вызывают Ratatui напрямую; они отправляют typed messages.

```text
Crossterm input ------+
SSE/backend events ---+--> bounded UiEvent channel --> UiReducer --> dirty flags --> draw
resize ---------------+
local timers ---------+
```

Это устраняет races и делает snapshots/tests детерминированными.

### 10.2 Virtualized server table

Ratatui `Table` не должен получать 10k `Row`. На каждый draw строятся только строки:

```text
visible = projection[viewport_start .. min(viewport_start + rows_available, len)]
```

Complexity: O(terminal height), а не O(group size).

### 10.3 Render invalidation

Не использовать бесконечный fixed-rate «полный redraw tick» как механизм синхронизации состояния.

Рисовать при:

- input;
- resize;
- state delta;
- coalesced telemetry sample;
- animation/timer, если конкретный widget реально требует.

Использовать dirty flags по крупным regions:

```text
HEADER | TOOLBAR | SERVER_TABLE | LOG | GRAPH | FOOTER | MODAL
```

Ratatui всё равно формирует frame, но reducer может не пересобирать тяжёлые derived data и formatted strings без нужды. Для traffic/log updates server table не должен пересчитывать все stable cells.

### 10.4 Frame rate and coalescing

- hard upper bound: 60 fps;
- telemetry/graph целесообразно coalesce до 10–20 Hz;
- обычный idle state не redraw-ится;
- input event не ждёт telemetry cadence;
- если queue telemetry переполнена, оставляем latest/coalesced value и увеличиваем `dropped_telemetry` diagnostic counter.

Commands/user actions не дропаются.

### 10.5 Row formatting/cache

Stable fragments `proto badge`, formatted address, name truncation inputs, geo suffix могут кешироваться на summary revision. Width-dependent final truncation пересчитывается:

- при row mutation;
- при terminal resize;
- при column layout change.

Не кешировать ANSI-rendered строку навсегда: selected/cursor/runtime styles динамические и должны накладываться дешёво.

### 10.6 Logs and traffic graph

- UI log ring: минимум 500 строк для parity screenshot; разумный max 2 000–5 000, configurable;
- daemon log ring отдельный, sequence-numbered;
- graph ring: фиксированное число samples, например 300–600;
- никакого unbounded Vec;
- log event payload redacted до попадания в ring.

### 10.7 UI parity testing

Ratatui `TestBackend` становится ключевым инструментом.

Golden cases:

- canonical reference layout приблизительно 185x46 cells;
- 80x24 minimum supported;
- narrow width where columns collapse;
- wide terminal;
- empty list;
- 1 row;
- 10k synthetic rows with cursor at start/middle/end;
- connected primary, TUN, AUX markers;
- latency/speed values;
- unavailable/error states;
- modal overlays;
- long Unicode names/address clipping.

Golden tests сравнивают buffer cells/styles, а не PNG pixels. Отдельный manual screenshot acceptance сравнивает визуальный результат с `nekotui.png`.

### 10.8 Hotkey contract

Сделать declarative action map:

```rust
enum Action {
    Quit,
    Help,
    SwitchPanel,
    MoveUp,
    MoveDown,
    ConnectPrimary,
    ToggleAux,
    AddServer,
    PasteImport,
    Details,
    LatencyTest,
    SpeedTest,
    ToggleTun,
    ToggleSystemProxy,
    ToggleService,
    ...
}
```

Renderer footer читает те же bindings, что input mapper. Это предотвращает рассинхрон «подсказка говорит одно, handler делает другое».

---

## 11. Concurrency and state model

### 11.1 Runtime

Tokio multi-thread runtime используется в `nekotuid` и embedded backend. TUI rendering остаётся single-owner; network/process/subscription/test jobs async.

### 11.2 Actor-like ownership without framework

Не нужен отдельный actor framework. Достаточно Tokio channels и явных owners:

- `RuntimeCoordinator`: единственный writer runtime/system side effects;
- `DbActor`: единственный DB writer;
- `CatalogService`: owns active compact projections/revisions;
- `UiReducer`: единственный writer UI state.

### 11.3 Channel semantics

| Channel | Use | Overflow policy |
|---|---|---|
| bounded `mpsc` | commands, mutations, runtime actions | backpressure; не дропать |
| `watch` | latest runtime/status/traffic aggregate | latest value wins |
| bounded broadcast/ring | SSE event feed | bounded replay; detect gap |
| one-shot | request/response to actor | caller timeout/cancel |

### 11.4 Cancellation

Каждая долгоживущая operation получает `CancellationToken`:

- subscription refresh;
- batch latency test;
- speed test;
- daemon shutdown;
- runtime reconcile generation;
- search/filter;
- updater/download.

Новая операция того же logical scope отменяет superseded operation, если безопасно.

### 11.5 Bounded concurrency

Initial defaults, configurable and tuned by benchmark:

- subscription refresh network tasks: 4;
- latency probes: 32;
- speed tests: 2–4;
- expensive imports: bounded queue + CPU parsing outside UI thread.

Не добавлять Rayon до профилирования. 10k string parses редко требуют отдельного parallel framework; чрезмерный parallelism может ухудшить cache locality и network behavior.

### 11.6 Desired / Applied / Observed

У текущего NekoTUI уже есть полезная эволюция state model. Новая версия должна закрепить её как invariant:

```rust
struct DesiredRuntime { ... }
struct AppliedRuntime { generation: u64, plan_hash: PlanHash, ... }
struct ObservedRuntime { pid/status/ports/readiness/error/... }
```

- **Desired:** что хочет пользователь/config;
- **Applied:** что coordinator последним успешно применил;
- **Observed:** что реально видно в OS/processes.

Reconcile idempotent: повтор после crash/reconnect не создаёт второй runtime и не ломает system proxy.

### 11.7 Generation and stale-result rejection

Каждая apply/restart/test/refresh операция получает generation/operation ID. Result старой generation игнорируется, если пользователь успел выбрать другой сервер/группу. Это обязательно для быстрой навигации и daemon reconnect.

---

## 12. Runtime architecture around sing-box

### 12.1 Preserve the three-plane design

Это одна из архитектур baseline, которую стоит сохранить почти дословно по смыслу.

#### Plane 1 — Primary

Unprivileged sing-box process:

- remote outbound выбранного сервера;
- primary local SOCKS inbound;
- основной владелец remote transport.

Для маленьких групп можно поддерживать sing-box selector только если это даёт UX benefit и adapter гарантирует совместимость. Для больших групп **не компилировать 10k outbounds**: config содержит выбранный server only. Текущий baseline уже ограничивает selector 512, что подтверждает правильность этого направления.

#### Plane 2 — TUN sidecar

Privileged sing-box process содержит L3/TUN surface, но outbound указывает на `127.0.0.1:<primary-socks-port>`.

Плюсы:

- remote protocol credentials остаются в unprivileged primary;
- TUN restart не обязан рвать primary remote process;
- privilege surface меньше;
- один owner remote transport;
- проще platform elevation.

#### Plane 3 — AUX

Separate unprivileged sing-box process/config для AUX SOCKS. Изменение AUX не перезапускает primary/TUN.

### 12.2 Generic process slot supervisor

Не писать три отдельных manager implementation. Один `ProcessSlotSupervisor` с policy/config:

```rust
enum RuntimeSlot { Primary, Tun, Aux }

struct SlotPlan {
    slot: RuntimeSlot,
    privileged: bool,
    config_path: PathBuf,
    expected_ports: Vec<u16>,
    readiness: ReadinessPolicy,
    owner_generation: u64,
}
```

Supervisor умеет:

- write temp config atomically with owner-only permissions;
- run `sing-box check` before start where practical;
- spawn/elevate;
- capture redacted logs;
- readiness probe;
- graceful stop -> bounded wait -> kill fallback;
- PID/owner journal;
- orphan detection;
- restart/backoff policy только там, где это безопасно.

### 12.3 Runtime plan hash

Config compiler produces semantic `PlanHash`. Если desired changes не меняют effective sing-box plan, process не рестартует. Пример: UI cursor move не имеет runtime effect; обновление display name не должно рвать соединение.

### 12.4 sing-box compatibility layer

Не распределять version checks по коду. Один adapter:

```text
SingBoxCapabilities
  version
  supported_fields
  deprecated_fields
  tun_features
  selector_behavior
  build_tags/features if relevant
```

Compiler получает capabilities и формирует version-correct JSON.

### 12.5 Version policy

На дату исследования официальный sing-box changelog показывает stable 1.13 line до `1.13.21`, а 1.14 — `1.14.0-rc.5`. Baseline архив фиксирует `1.13.14`.

**Decision для первой стабильной Rust-версии:**

- не начинать production baseline с 1.14 RC;
- взять последний stable 1.13.x, который прошёл наш compatibility corpus, ориентир — 1.13.21;
- отдельная CI lane проверяет 1.14 RC/next, но не блокирует stable до решения migration ADR;
- каждый bump sing-box проходит generated-config fixtures и smoke tests.

### 12.6 Config validation

Официальная документация поддерживает `sing-box check`. Все golden generated configs в CI проверяются реальным pinned binary для каждой поддерживаемой version family/build.

### 12.7 TUN Linux specifics

Официальные sing-box docs рекомендуют на Linux `auto_redirect` вместе с `auto_route`: это улучшает routing/performance и снижает конфликты с Docker bridges. Включать не безусловно, а через tested platform capability/policy, потому что users могут иметь custom nftables/routes.

### 12.8 System proxy as separate side effect

System proxy не является «режимом sing-box process». Он имеет собственные:

```text
DesiredSystemProxy
AppliedSystemProxy(snapshot_before_change, generation)
ObservedSystemProxy
```

На enable сначала сохраняется точный OS snapshot. На disable/crash-recovery восстанавливается snapshot, но только если current state всё ещё принадлежит нам; нельзя затереть изменения, которые пользователь сделал вручную после старта.

---

## 13. Local daemon API

### 13.1 Backend modes

`AppService` — одна implementation. Есть два transport способа:

1. **Embedded:** `nekotui` вызывает service через in-process trait/handle.
2. **Daemon:** `nekotuid` оборачивает тот же service в local HTTP/SSE; TUI использует API client.

TUI startup policy:

```text
probe local daemon
  -> healthy + compatible API? connect remote
  -> absent? start embedded
  -> incompatible? show actionable error / optional daemon restart
```

Нельзя молча запускать embedded runtime, если daemon существует и может владеть sing-box slots.

### 13.2 Runtime owner lock

На пользователя/installation создаётся ownership lock с instance ID/generation. Он предотвращает ситуацию «daemon и embedded TUI одновременно управляют primary/TUN».

Lock должен переживать stale PID scenario: проверяется PID/process identity/start time, а не только наличие файла.

### 13.3 API security

Server слушает только loopback (`127.0.0.1` и при необходимости `[::1]`), не `0.0.0.0`.

- random bearer token при первом запуске;
- token file: owner-only permissions / Windows user ACL;
- API version handshake;
- reject non-loopback peers;
- Host validation;
- CORS disabled;
- request size limits;
- no secrets in URL query strings;
- token rotation possible;
- no remote management in MVP.

### 13.4 API shape

Illustrative endpoints:

```text
GET  /v1/info
GET  /v1/status
GET  /v1/groups
GET  /v1/groups/{group}/servers?view=summary&offset=&limit=&revision=
GET  /v1/servers/{id}
POST /v1/runtime/apply
POST /v1/runtime/stop
POST /v1/import
POST /v1/subscriptions/{id}/refresh
POST /v1/tests/latency
POST /v1/tests/speed
GET  /v1/events                 # SSE
```

Не обязательно публично поддерживать pagination UX для TUI: 10k compact snapshot приемлем. Но endpoint должен уметь range/page для будущих consumers и 100k stress. Ключевое — summary only.

### 13.5 Status contract

`GET /v1/status` содержит:

- app/api version;
- active group ID + revision + count;
- cursor **не daemon concern**;
- selected primary ID;
- desired/applied/observed runtime slots;
- TUN/system proxy states;
- aggregate traffic;
- active operations counts/progress IDs;
- health/errors.

Он **не содержит `Vec<ServerSpec>` и не требует SQL scan всех servers**.

### 13.6 SSE event model

```rust
enum Event {
    CatalogChanged { group_id, revision, summary },
    ServerPatched { id, fields, update_rev },
    RuntimeChanged { snapshot },
    SystemProxyChanged { snapshot },
    LogBatch { from_seq, to_seq, entries },
    TrafficSample { ... },
    TestProgress { operation_id, completed, total, patches },
    SubscriptionProgress { operation_id, phase, stats },
    OperationFailed { operation_id, error },
}
```

Каждое event получает monotonically increasing `seq`. Daemon держит bounded replay ring. Client reconnect передаёт `Last-Event-ID`:

- seq available -> replay delta;
- gap too old -> `resync_required`, client запрашивает snapshots;
- duplicate seq -> idempotently ignore.

Это существенно надёжнее постоянного polling и не требует WebSocket bidirectional protocol для задач, где commands уже HTTP.

### 13.7 API compatibility

`/v1/info` отдаёт `api_major`, `api_minor`, app version, supported capabilities. Major mismatch — отказ с понятным сообщением. Minor changes additive.

---

## 14. Importer/parser architecture

### 14.1 Write parser semantics ourselves, reuse primitives

Не искать «магический crate, который парсит все proxy links». Это критичный product compatibility layer, и у случайного crate будут другие edge cases/canonicalization.

Переиспользовать зрелые primitives:

- `url`;
- `base64`;
- percent encoding;
- Serde JSON;
- `yaml_serde`;
- standard crypto/hash only when needed for stable fingerprints, не для самодельной encryption.

Сами пишем protocol parsers и normalization logic.

### 14.2 Pipeline

```text
SourceLoader
   -> Detector
   -> ContainerDecoder (plain/base64/yaml/json/...)
   -> ProtocolParser
   -> Normalizer -> typed ServerSpec
   -> Canonicalizer/DedupeKey
   -> Validator
   -> Store batch
```

Каждый stage тестируется отдельно.

### 14.3 Detector behavior to preserve

Baseline detector распознаёт как минимум:

```text
vless vmess ss trojan socks socks5
happ vpn tuic hy2 hysteria2 hysteria wireguard
```

и nested Base64/raw URI/mixed payloads. В текущем code есть depth-limited nested decoding; новая версия должна сохранить защиту от recursive/bomb payloads и зафиксировать максимальную глубину явно.

### 14.4 JSON/YAML import coverage

MVP compatibility corpus должен покрывать:

- Clash/Mihomo YAML protocol variants and transport/tls fields;
- sing-box JSON relevant outbound types;
- Xray JSON relevant outbound/streamSettings fields;
- URI forms and aliases;
- Happ/Amnezia encodings used by baseline;
- multiline/mixed/base64 subscription payloads;
- malformed/truncated/duplicate entries;
- Unicode names;
- IPv6 endpoints;
- query param ordering/casing/percent encoding edge cases.

### 14.5 Compatibility oracle

Если права позволяют запускать старую реализацию как reference tool:

1. сформировать corpus input;
2. old Go parser emits sanitized normalized JSON;
3. Rust parser emits same canonical model;
4. compare structurally with explicit allowed differences.

Если прямое использование old code/tests лицензионно не подтверждено — corpus формируется из собственных fixtures и observable outputs; old app используется только как black-box behavior reference там, где это разрешено.

### 14.6 Source loader safety

Для remote subscriptions:

- schemes: `https`, `http` для parity; `https` preferred, warning for credential-bearing plain HTTP;
- local: explicit file/path handling only;
- connect/read/overall timeouts;
- redirect cap, initial proposal 5;
- maximum body size, initial proposal 32 MiB configurable;
- compressed body decompression limit, чтобы gzip bomb не обходил body cap;
- reject unexpected schemes;
- redact credentials/query secrets in logs;
- no automatic execution/includes from imported YAML/JSON;
- cancellation support.

### 14.7 Dedupe/canonical identity

Dedupe key строится не из display name. Он должен учитывать protocol + normalized endpoint + authentication identity + transport/security identity, но не transient display/test fields. Правила versioned и покрыты fixtures: изменение canonicalization может иначе сопоставить 10k subscription rows и потерять stable IDs/history.

---

## 15. Testing subsystem design

### 15.1 Latency tests

- bounded concurrency;
- per-probe timeout;
- cancellation;
- batch patches every N results / short interval, не event per micro-change if UI would flood;
- stable operation ID;
- results write in batches;
- UI updates by `ServerId` O(1).

### 15.2 Speed tests

Speed test дороже network/CPU и может влиять на user traffic. Ограничить до 2–4 concurrent jobs, иметь explicit payload cap/duration, cancellation и понятное distinguish `latency unavailable` vs `speed failed`.

### 15.3 Test implementation boundary

Если baseline использует specific test endpoint/procedure, повторить семантику для comparable results. Не смешивать protocol-connectivity test с arbitrary public internet speed test без UI distinction.

---

## 16. Platform-specific architecture

Общий принцип: domain/control/runtime plan cross-platform; только последний adapter делает OS-specific side effects.

### 16.1 Linux

#### Daemon/autostart

**Recommended:** systemd **user** service, как в baseline.

- unit в user config directory;
- `systemctl --user`;
- restart policy with bounded backoff;
- не root daemon;
- install/uninstall commands idempotent.

Это соответствует desktop-user product: config, system proxy и runtime принадлежат пользователю.

#### System proxy

Baseline использует GNOME `gsettings` (`org.gnome.system.proxy`) с snapshot/restore. Для MVP это разумно сохранить как явно поддерживаемый GNOME adapter.

Не угадывать settings других DE. При отсутствии GNOME adapter:

- вернуть `UnsupportedEnvironment` с actionable message;
- SOCKS и TUN продолжают работать;
- KDE-native/system-proxy support добавить отдельным adapter после тестирования.

Хотя sing-box умеет `set_system_proxy` для некоторых inbound вариантов, наша архитектура использует primary SOCKS и должна сохранять точный OS snapshot/restore; поэтому собственный platform adapter остаётся оправданным.

#### TUN privilege

MVP:

1. `pkexec` при наличии usable Polkit agent;
2. documented `sudo` fallback;
3. privileged только TUN sidecar, не весь daemon.

Не делать `setcap cap_net_admin` bundled sing-box по умолчанию: capability остаётся на binary между запусками/обновлениями и расширяет постоянную privilege surface.

#### Routing

При совместимой системе использовать sing-box `auto_route` + `auto_redirect` policy на Linux; перед включением проверять capability/version и иметь opt-out для конфликтующих nftables/network namespaces.

### 16.2 macOS

#### Daemon/autostart

Для CLI-first MVP — user `LaunchAgent`, как в baseline. Он живёт в user session и соответствует desktop semantics.

Современный `SMAppService` на macOS 13+ умеет регистрировать LaunchAgents/Daemons, но helper должен жить внутри app bundle. Для standalone CLI archive это лишняя packaging/signing complexity.

**Decision:**

- MVP CLI: LaunchAgent plist/user service;
- когда появится signed app/tray bundle: migration to `SMAppService` как отдельный ADR.

#### System proxy

Использовать `/usr/sbin/networksetup` для активных network services, с точным snapshot/restore SOCKS settings. Команды формировать без shell interpolation. Authorization — системный пользовательский prompt там, где нужен.

#### TUN privilege

Сохраняем privileged sidecar. Для CLI-first MVP допустим controlled sudo/osascript authorization flow с минимальным временем повышенных прав.

Требования:

- не хранить password;
- temp/config directories owner-only;
- не подставлять user strings в shell command;
- kill/cleanup only process with matching instance token/PID identity;
- no broad sudoers modification.

Долгосрочный polished path — signed app bundle + ServiceManagement helper, но это не должно задерживать core TUI.

#### Release polish

- universal or separate x86_64/arm64 artifacts;
- codesign;
- notarization;
- quarantine-aware installation documentation.

### 16.3 Windows

#### Why not a Windows Service for MVP

Baseline service adapter на Windows отсутствует. Более того, system proxy используется в user context через HKCU/WinINet. Microsoft прямо указывает, что WinINet не следует использовать из Windows Service/server context.

Поэтому SCM service создаёт лишние проблемы:

- session 0 / no interactive authorization;
- user-specific HKCU semantics;
- proxy restore от имени конкретного пользователя;
- elevation boundary смешивается с normal daemon.

#### Daemon/autostart

**Recommended:** per-user `nekotuid.exe`, запускаемый Task Scheduler `LogonTrigger` с **limited** user token.

Microsoft Task Scheduler поддерживает trigger на логон пользователя; это лучше соответствует Linux user service/macOS LaunchAgent.

Installer commands создают/обновляют task idempotently; uninstall удаляет только task нашего exact path/identity.

#### System proxy

Сохранять current behavior conceptually:

- HKCU `Software\Microsoft\Windows\CurrentVersion\Internet Settings`;
- exact snapshot of relevant proxy values;
- write SOCKS/proxy configuration;
- `InternetSetOptionW` notifications to refresh desktop apps;
- restore only owned state.

Win32 calls делать через `windows` crate/direct bindings, без PowerShell как основного runtime dependency.

#### TUN privilege — required Stage 0 spike

Правильная target architecture: ordinary daemon остаётся unelevated, а только TUN sidecar создаётся через UAC-controlled helper.

Варианты:

| Option | Dev cost | Security/UX | Recommendation |
|---|---:|---|---|
| запускать весь daemon elevated | low | broad privileges, autostart/UAC awkward | fallback only |
| one-shot elevated helper per start/stop | medium | privilege scoped, но lifecycle/status сложнее | possible MVP |
| small persistent elevated helper + user-restricted named pipe | medium/high | лучший lifecycle/isolation | target if spike succeeds |

**Stage 0 must answer this before claiming Windows TUN parity.** Если persistent helper оказывается непропорционально дорогим для маленькой команды, первая стабильная версия может документировать «Windows TUN требует запуска `nekotuid` elevated», но это должно быть явным known limitation, а SOCKS/system proxy останутся unelevated.

### 16.4 Tray

Tray — stateless API client. Он **никогда не владеет runtime** и не открывает DB напрямую.

`tray-icon 0.24.2` подходит как кандидат; его release dependency set показывает GTK/libappindicator footprint на Linux, поэтому:

- Windows/macOS tray можно добавить первым;
- Linux tray — optional package/feature with documented desktop deps;
- отсутствие tray не блокирует daemon/TUI.

---

## 17. Reuse vs write ourselves

### Reuse

| Area | Reuse |
|---|---|
| Proxy/network data plane | sing-box binary |
| Terminal primitives | Ratatui + Crossterm |
| Async/process/network | Tokio |
| DB engine | SQLite bundled via rusqlite |
| HTTP server/client | Axum + Reqwest |
| JSON | Serde/serde_json |
| YAML parser | yaml_serde |
| URL/base64/encoding primitives | mature crates |
| Structured diagnostics | tracing |
| OS APIs | systemd/launchd/Task Scheduler, Win32, networksetup/gsettings/Polkit |
| Supply chain | Cargo.lock + cargo-deny + GitHub security features |

### Write ourselves

| Area | Why custom |
|---|---|
| Domain state model | core product semantics |
| ServerSummary/ServerSpec schema | performance + compatibility boundary |
| URI/proxy format parsers/normalizers | NekoTUI parity edge cases, no single trustworthy universal crate |
| Dedupe/canonicalization | stable identity/history contract |
| sing-box config compiler/capability adapter | must match our runtime architecture and pinned versions |
| Runtime reconciler/supervisor | product lifecycle/privilege invariants |
| Local API DTO/event protocol | specifically optimized for compact deltas |
| TUI layout/actions | exact UX reference |
| System proxy snapshot/ownership logic | safe per-OS restore semantics |
| Migration importer from old NekoTUI | schema/product-specific |

### Explicitly do not write

- TLS stack;
- proxy protocol transport implementation;
- terminal parser/backend;
- database engine;
- generic async runtime;
- custom serialization format for daemon just to save microseconds.

---

## 18. Security model

### 18.1 Secrets

Proxy URLs/specs may contain UUIDs/passwords/tokens/keys. Treat all raw import material and `ServerSpec` as sensitive.

- `Debug` implementations for secrets redact;
- logging layer has explicit sanitizer;
- no raw URI in normal logs;
- panic/error context must not dump full spec;
- daemon API details endpoint requires local auth and only returns secrets when UI action needs them; default list never does;
- clipboard contents never logged.

### 18.2 At-rest storage

MVP can keep SQLite plaintext for parity/simplicity, но:

- config/data dir owner-only;
- DB/file permissions owner-only;
- API token separate owner-only file;
- backups preserve permissions;
- threat model documents that local account compromise exposes proxy credentials.

OS keychain/encrypted spec storage is deferred unless product threat model requires before public release.

### 18.3 Temp sing-box configs

- create in private runtime dir;
- 0600-like owner-only semantics;
- atomic write + fsync where needed before spawn;
- randomized names/instance ID;
- delete after stop when safe;
- crash startup cleanup validates ownership before deletion.

### 18.4 Command execution

- use `Command` argv, not shell strings;
- no user-controlled path concatenated into `sh -c`/PowerShell;
- resolve bundled sing-box by installation root and verify identity/version;
- privileged helper accepts narrow typed command/config path under owned runtime dir, not arbitrary executable/argv.

### 18.5 Local API

Loopback is not sufficient authentication because another process under same/other context can reach localhost.

- bearer token;
- user-only file ACL;
- Host/peer checks;
- bounded body;
- operation-level authorization implicitly same user;
- no CORS/browser API;
- CSRF irrelevant only because token is not cookie-based and browser origins are not allowed.

### 18.6 Subscription input

Remote input is untrusted:

- max size/decompressed size;
- depth limit;
- parser recursion limit;
- timeouts;
- redirect limit;
- malformed data returns bounded diagnostics;
- no YAML object construction beyond Serde data structures;
- no file inclusion/execution;
- fuzz parser and detector.

### 18.7 Privilege minimization

Primary/AUX/daemon run unprivileged. Only TUN helper/sidecar elevates. System proxy elevation, если нужна, scoped to exact OS action.

### 18.8 sing-box license/distribution

Official sing-box repository states GPL v3 or later and additionally says derivative works may not use the name or imply association without prior consent.

Recommended distribution posture:

- keep sing-box an unmodified external executable, not linked/embedded as Rust library;
- include required license notices and upstream attribution;
- include corresponding-source compliance path appropriate for distributed binary/version;
- preserve exact upstream binary name only in factual dependency context, not project branding implying affiliation;
- legal review before public distribution, especially if binary is bundled;
- updater manifest treats sing-box as separate component/version/digest.

Не делать вывод «external process automatically removes all GPL obligations» — distribution obligations всё равно существуют.

---

## 19. Build and CI

### 19.1 Toolchain

Commit:

```toml
# rust-toolchain.toml
[toolchain]
channel = "1.98.1"
profile = "minimal"
components = ["rustfmt", "clippy"]
```

Edition 2024. `Cargo.lock` committed. CI/release используют `--locked`.

### 19.2 Standard CI gates

На каждый PR:

```text
cargo fmt --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --locked
parser compatibility fixtures
store migration/query tests
API contract tests
Ratatui golden buffer tests
sing-box config compiler unit tests
cargo deny check
```

Platform adapters имеют conditional unit tests на каждом native runner; privileged integration tests отделены и не запускаются на untrusted PR с secrets/elevation.

### 19.3 Test layers

1. **Unit:** parser fields, dedupe, reducers, plan compiler.
2. **Property:** canonicalization/idempotence, sort/filter consistency.
3. **Golden:** TUI buffers, generated sing-box JSON.
4. **DB integration:** migrations, 10k replace, rollback, revision.
5. **Process integration:** fake sing-box process supervisor.
6. **Real sing-box contract:** `sing-box check`, minimal connect fixtures where feasible.
7. **Platform smoke:** service install, system proxy snapshot/restore in controlled VM.
8. **End-to-end:** TUI/backend API commands through daemon.
9. **Perf:** synthetic 1k/10k/50k/100k datasets.
10. **Fuzz:** detector/URI/YAML/JSON normalization in scheduled/nightly lane.

### 19.4 GitHub Actions hardening

Baseline workflows use moving tags such as `actions/checkout@v5`. Для нового проекта исправить это сразу: GitHub security docs называют full-length commit SHA единственным immutable way to reference an action.

Policy:

- every third-party action pinned to full commit SHA;
- comment рядом показывает human-readable version/tag;
- minimal `permissions:` per job;
- PR jobs without release secrets;
- release workflow triggered only trusted refs/environment approval;
- OIDC instead of long-lived cloud credentials where applicable;
- dependency update bot opens reviewed PR, not auto-merge release chain blindly.

### 19.5 Supply-chain

`cargo-deny` checks:

- advisories;
- allowed licenses;
- duplicate/banned crates where material;
- source allowlist;
- unexpected git dependencies.

Дополнительно:

- `cargo metadata`/SBOM generation in release pipeline;
- sing-box checksum/version verified before packaging;
- no download of arbitrary latest binary during end-user start.

---

## 20. Performance test plan

### 20.1 Stage 0 datasets

Generate deterministic groups:

- 1 000;
- 10 000;
- 50 000;
- 100 000.

Mix protocols/names/IPv4/IPv6/Unicode/test statuses and realistic spec sizes. Сохранять seed.

### 20.2 Benchmarks to keep permanently

- `store_list_summaries_10k/50k/100k`;
- `store_get_spec_by_id`;
- `subscription_replace_10k` preserving IDs;
- `build_id_index`;
- `patch_summary_by_id`;
- `sort_projection_10k/100k`;
- `filter_projection_10k/100k`;
- `render_visible_rows_40/80` with catalog sizes 1k/10k/100k;
- `ui_navigation_reducer`;
- `api_encode_compact_snapshot_10k`;
- `api_apply_patch_batch`;
- `runtime_compile_selected_only` independent of catalog size.

Critical benchmark assertion: `render_visible_rows_80` for 100k catalog should be near 10k case; significant growth indicates accidental hidden O(n).

### 20.3 Profiling

Before optimization:

- Linux `perf`/flamegraph or equivalent;
- heap/allocation profiling where toolchain allows;
- count allocations in row formatting;
- SQLite `EXPLAIN QUERY PLAN` for list/id/dedupe queries;
- serialized API bytes.

Не принимать «Rust должен быть быстрым» как performance evidence.

### 20.4 CI regression policy

Hosted GitHub runners шумные. Поэтому:

- normal CI проверяет correctness и gross performance bounds;
- nightly/required release perf runs на controlled runner/reference hardware;
- alert threshold initial 15–20% regression over rolling baseline;
- regression can be waived only with recorded reason/ADR.

---

## 21. Release and packaging

### 21.1 Target matrix

Preserve baseline targets:

```text
x86_64-unknown-linux-gnu
# Linux arm64 target selected according to chosen libc strategy
# Prefer same distro compatibility policy across releases.
aarch64-unknown-linux-gnu
x86_64-apple-darwin
aarch64-apple-darwin
x86_64-pc-windows-msvc
```

Do not add musl by default unless TUN/system integration and bundled dependencies are tested there; «single static binary» is less valuable than predictable OS integration for this product.

### 21.2 Artifact contents

Per target archive:

```text
nekotui
nekotuid
sing-box/<binary>
README / install notes
LICENSES/
THIRD_PARTY_NOTICES
checksums / manifest metadata
```

Tray added later as separate/optional component.

### 21.3 Signing/attestation

- macOS: codesign + notarization;
- Windows: Authenticode when distribution channel is public;
- Linux/all: SHA-256 manifest + GitHub artifact attestation/provenance;
- release manifest signed independently from transport where possible.

### 21.4 sing-box packaging

Build/download step must pin:

- exact version;
- exact upstream artifact;
- SHA-256 expected digest;
- target architecture;
- license/source info.

No `latest` URL in reproducible release job.

---

## 22. Update architecture

### 22.1 Channels

- `stable`;
- `nightly`/`preview` opt-in.

Stable never silently takes sing-box RC just because it is newer.

### 22.2 Signed manifest

Conceptual manifest:

```json
{
  "channel": "stable",
  "app_version": "1.x.y",
  "api_major": 1,
  "db_schema": 4,
  "sing_box_version": "1.13.21",
  "targets": {
    "...": {
      "url": "...",
      "sha256": "...",
      "size": 123
    }
  }
}
```

Manifest signature is verified before artifact URL/trust decision. Затем SHA-256 artifact verification.

### 22.3 Atomic install model

Use versioned install directories:

```text
install-root/
  versions/1.2.3/...
  versions/1.2.4/...
  current -> versions/1.2.4   # symlink/junction/launcher abstraction per OS
```

Updater:

1. download to temp;
2. verify signature/digest;
3. unpack new version;
4. run `--self-check`/version check;
5. stop daemon cleanly;
6. switch current atomically/platform-appropriately;
7. start + health probe;
8. rollback pointer on failed health where DB schema remains compatible.

Windows нельзя надёжно перезаписывать running exe; нужен small updater/launcher process после выхода основных executables.

### 22.4 MVP update scope

Чтобы не перегрузить первую реализацию, допустим staged delivery:

- MVP: signed update check + download/verified installer/update helper;
- immediately post-MVP: polished one-command in-place rollback UX.

Но manifest/schema/signature design задаётся до первой публичной release, иначе потом трудно сделать совместимость безопасно.

---

## 23. Data migration from NekoTUI

### 23.1 Do not share the live DB

Новая программа не должна одновременно использовать old NekoTUI DB как рабочую. Сделать one-way migration/import:

1. locate old config/DB explicitly;
2. require old app/daemon stopped or open immutable snapshot safely;
3. backup/copy source DB;
4. read supported schema version;
5. convert groups/servers/profiles/preferences;
6. parse old `parsed_json`/raw fields into new typed `ServerSpec`;
7. preserve IDs where valid or store source legacy ID mapping;
8. preserve test/traffic data;
9. validate counts/dedupe;
10. commit new DB;
11. never modify source DB.

### 23.2 Migration report

User получает summary:

```text
Groups: 12/12
Servers: 48,392 imported
Skipped: 3 unsupported/malformed
Profiles: 4/4
Warnings: ...
```

Secrets не попадают в report.

### 23.3 New DB migrations

- forward-only numbered migrations;
- migration table + app/db schema version;
- backup before major destructive migration;
- transaction where SQLite permits;
- `PRAGMA quick_check`/integrity policy after risky migration;
- rollback application only обещается для schema versions, которые previous app понимает.

---

## 24. Observability and diagnostics

### 24.1 Structured events

`tracing` spans/fields:

- operation ID;
- group ID hashed/opaque ID (not name if sensitive);
- server ID, never credentials;
- runtime slot/generation;
- sing-box version;
- duration/count/bytes;
- DB query category, not SQL containing secrets.

### 24.2 Built-in diagnostic counters

Expose in help/doctor command:

- catalog size/revision;
- summary snapshot bytes/load duration;
- UI frame p50/p95/max recent;
- dropped/coalesced telemetry;
- event reconnects/gaps;
- DB actor queue high-water mark;
- runtime restarts/readiness failures;
- parser skipped/error counts;
- sing-box version/capabilities.

Это позволит расследовать future «10k снова лагает» без guesswork.

### 24.3 Doctor command

Сохранить идею current doctor tooling и расширить:

```text
nekotui doctor
```

Checks:

- DB open/migration/integrity;
- runtime dirs permissions;
- daemon ownership lock;
- API token perms;
- sing-box present/version/check;
- ports free/owned;
- TUN capability/elevation path;
- platform service registration;
- system proxy ownership snapshot;
- update manifest channel.

Вывод redacted.

---

## 25. Small-team implementation sequence

Не привязывать архитектуру к оптимистичной календарной оценке. Делить на вертикальные milestones с exit criteria.

### Stage 0 — evidence and blockers

**Deliver:**

- benchmark dataset generator 1k/10k/50k/100k;
- profile current Go build на реальной machine;
- minimal Go experiment compact list/O(1) index/no full status scan для baseline comparison;
- confirm NekoTUI source/license rights;
- parser compatibility corpus plan;
- Windows TUN elevation spike;
- confirm old DB migration schema.

**Exit:** понятен root-cause baseline, legal provenance, Windows TUN path. Без этого full rewrite всё равно можно начать, но release risk будет скрыт.

### Stage 1 — domain/store/import foundation

**Deliver:**

- Rust workspace/toolchain/CI;
- domain IDs/spec/summary/errors;
- SQLite schema/migrations/DbActor;
- 100k catalog benchmark;
- parser detector + core protocols;
- old data migration skeleton.

**Exit:** import 10k/100k, list summary fast, full spec lazy.

### Stage 2 — runtime/control vertical slice

**Deliver:**

- sing-box capability adapter/compiler;
- primary process supervisor;
- connect one server;
- desired/applied/observed reconcile;
- latency/traffic skeleton;
- TUN sidecar + AUX.

**Exit:** stable primary/TUN/AUX lifecycle with no full catalog compile.

### Stage 3 — TUI parity

**Deliver:**

- Ratatui layout matching reference;
- virtual list;
- hotkeys/modals/log/graph;
- sort/filter/details/import/test actions;
- golden tests + perf navigation.

**Exit:** 10k/50k navigation acceptance met, core screenshot parity.

### Stage 4 — daemon/API/platform

**Deliver:**

- Axum/Reqwest local API;
- SSE/replay/reconnect;
- user daemon on Linux/macOS/Windows;
- system proxy adapters;
- privilege flows;
- embedded/daemon ownership handoff.

**Exit:** TUI behaves equivalently embedded and daemon-backed.

### Stage 5 — release hardening

**Deliver:**

- native release matrix;
- signing/notarization path;
- sing-box packaging/license notices;
- signed update manifest/checker;
- fuzz/nightly perf;
- old-data migration UX;
- crash-recovery tests.

**Exit:** replacement-ready stable build.

### Stage 6 — deferred polish

Tray, richer updater rollback UX, extra desktop proxy adapters, headless Windows service if real demand exists.

---

## 26. Risks and mitigations

| Risk | Probability/impact | Mitigation |
|---|---|---|
| Rewrite consumes time but 10k lag was fixable in Go | medium/high | Stage 0 baseline patch + quantitative goals; Rust decision strategic, not magical. |
| Parser parity regressions | high/high | compatibility corpus, black-box/reference comparison, typed normalize stages, fuzz. |
| Unknown NekoTUI source license | high/high for public release | confirm ownership/license before copying code/tests; clean behavioral reimplementation otherwise. |
| sing-box upstream config churn | high/medium | version capability adapter, stable pin, `sing-box check`, next-version CI lane. |
| sing-box GPL/additional naming term packaging | medium/high | external binary separation, notices/source compliance/legal review. |
| Windows TUN elevation complexity | high/medium | Stage 0 spike; minimize privileged helper; documented fallback if necessary. |
| Linux desktop proxy fragmentation | high/medium | explicit GNOME support + graceful unsupported; TUN/SOCKS remain universal. |
| macOS helper/signing complexity | medium/medium | LaunchAgent/CLI-first MVP; SMAppService deferred to app bundle. |
| UI «identical» drifts over rewrite | medium/high | cell golden snapshots, hotkey contract, manual screenshot acceptance. |
| Hidden O(n) returns through convenience code | medium/high | benchmark 100k and invariant tests; O(1) ID indexes; code review checklist. |
| SSE event loss/reconnect bugs | medium/medium | monotonic seq, bounded replay, gap -> snapshot resync. |
| DB writer stalls UI | low/medium if design followed | DB actor, no DB on UI thread, short transactions, metrics. |
| Unbounded logs/telemetry memory | medium/medium | fixed rings/bounded channels/drop/coalesce policy. |
| Subscription bomb/malformed payload | medium/high | size/decompression/depth/time limits + fuzz. |
| Update breaks runtime/DB | medium/high | signed manifest, versioned dirs, health-check, migration backups, compatibility gates. |

---

## 27. Open questions requiring explicit ADRs

1. **Source/license provenance:** можно ли legally port/reference existing implementation/tests, или только black-box behavior?
2. **Windows TUN elevation:** persistent privileged helper vs one-shot helper vs documented elevated-daemon fallback.
3. **Minimum OS versions:** особенно macOS and Windows; должны согласоваться с Rust/sing-box/signing support.
4. **Exact profile/split-routing parity:** зафиксировать all baseline profile semantics/fields before schema freeze.
5. **Old DB locations/schema versions:** какие released NekoTUI versions migration обязана поддержать.
6. **System proxy Linux:** GNOME-only in MVP accepted or KDE required before release?
7. **Update MVP:** guided verified updater enough or exact current self-update UX is launch blocker?
8. **Stable sing-box baseline:** после compatibility suite подтвердить 1.13.21 vs another pinned 1.13.x.
9. **HTTP subscription policy:** разрешать plain HTTP без warning/confirmation ради exact parity или считать warning acceptable UX difference.
10. **Privacy threat model:** plaintext local DB acceptable for v1 or OS secret storage required.
11. **Selector threshold:** сохранять 512 behavior или для новой architecture selected-only всегда проще/надёжнее; benchmark + switching semantics decides.
12. **Tray release order:** Windows/macOS first or all platforms simultaneously.

---

## 28. Recommended ADR set

Создать в начале разработки:

```text
ADR-0001 Rust + Ratatui replacement and performance invariants
ADR-0002 ServerSummary/ServerSpec split and SQLite schema
ADR-0003 Local HTTP/JSON + SSE API
ADR-0004 Runtime three-plane primary/TUN/AUX model
ADR-0005 sing-box version/capability policy
ADR-0006 Parser compatibility and provenance rules
ADR-0007 Per-user daemon model by OS
ADR-0008 System proxy ownership/snapshot restore
ADR-0009 Windows TUN privilege model
ADR-0010 Release/update/signing model
```

ADR должны описывать не только choice, но и «что заставит пересмотреть».

---

## 29. Definition of Done for foundation/MVP

Проект нельзя считать «решившим проблему 10k» только потому, что он компилируется или написан на Rust.

MVP done when:

- functional parity checklist пройден для согласованного MVP scope;
- reference TUI golden/manual parity accepted;
- 10k и 50k navigation targets выполнены на reference hardware;
- 100k stress не демонстрирует accidental per-frame O(n);
- server list query не декодирует `ServerSpec`;
- status/events не передают full catalog specs;
- O(1) ID lookup покрыт benchmark/test;
- primary/TUN/AUX ownership survives crash/restart tests;
- daemon reconnect handles event gap via resync;
- subscription refresh 10k atomic and preserves stable IDs/history;
- parser corpus covers all baseline formats/protocols;
- old-data migration tested on representative DBs;
- Linux/macOS/Windows native smoke tests pass;
- no secrets in standard logs/diagnostic bundle;
- `sing-box check` passes all generated config fixtures;
- release dependencies/actions pinned and supply-chain checks pass;
- license/provenance questions resolved before public distribution.

---

## 30. Concrete first implementation decisions

Чтобы команда могла начать без повторного архитектурного обсуждения:

```text
Language             Rust 1.98.1, edition 2024
TUI                  Ratatui 0.30.2 + Crossterm 0.29
Async                Tokio 1.53.1
DB                   SQLite / rusqlite 0.40.1 bundled, WAL, STRICT, DbActor
HTTP                 Axum 0.8.9 + Reqwest 0.13.4, rustls explicitly selected
Daemon protocol      loopback HTTP/1.1 JSON commands/snapshots + SSE events
Data model           compact ServerSummary + lazy ServerSpec JSON
In-memory index      HashMap<ServerId, usize>
Rendering            visible rows only, event-driven dirty render, telemetry coalescing
Runtime              external sing-box, primary + privileged TUN sidecar + AUX
sing-box stable       validate against 1.13 stable line; target 1.13.21 after suite
Parser               custom compatibility layer over url/base64/Serde/YAML primitives
Linux daemon         systemd user service
macOS daemon         LaunchAgent; SMAppService after app-bundle phase
Windows daemon       Task Scheduler LogonTrigger, limited user context
System proxy         explicit OS adapters with ownership-aware snapshot/restore
Tray                 deferred, stateless API client
CI                   fmt/clippy/test/goldens/compat/cargo-deny; actions pinned by SHA
Performance          permanent 1k/10k/50k/100k benchmark suite
```

---

## 31. Primary-source research log (checked 2026-09-03)

External facts in this document were checked against the following upstream/official sources. Version numbers are a date-specific snapshot; repository `Cargo.lock` and scheduled dependency review remain the source of truth during implementation.

### Rust / TUI / libraries

- Rust 1.98.1 release announcement, including the vtable miscompilation fix:  
  https://blog.rust-lang.org/2026/09/03/Rust-1.98.1/
- Rust 2024 edition context (edition is stable; toolchain above pins current stable):  
  https://doc.rust-lang.org/edition-guide/rust-2024/
- Ratatui releases, current 0.30.2:  
  https://github.com/ratatui/ratatui/releases
- Ratatui backend comparison: «Choose Crossterm for most tasks»:  
  https://ratatui.rs/concepts/backends/comparison/
- Ratatui feature flags: 0.30.2 default Crossterm feature selects Crossterm 0.29:  
  https://ratatui.rs/installation/feature-flags/
- Crossterm releases, 0.29 line:  
  https://github.com/crossterm-rs/crossterm/releases
- Tokio releases, 1.53.1 release:  
  https://github.com/tokio-rs/tokio/releases
- Axum releases, 0.8.9:  
  https://github.com/tokio-rs/axum/releases
- Reqwest releases, 0.13.4:  
  https://github.com/seanmonstar/reqwest/releases
- Reqwest upstream README/TLS behavior:  
  https://github.com/seanmonstar/reqwest
- rusqlite releases, checked latest GitHub release 0.40.1:  
  https://github.com/rusqlite/rusqlite/releases
- `serde_yaml` original repository archived/no longer maintained:  
  https://github.com/dtolnay/serde-yaml
- `yaml_serde` 0.10.7, actively maintained fork under the official YAML organization:  
  https://github.com/yaml/yaml-serde  
  https://github.com/yaml/yaml-serde/blob/main/Cargo.toml
- Upstream `yaml_serde` nested-flow performance issue (reason to enforce depth/time limits on untrusted YAML):  
  https://github.com/yaml/yaml-serde/issues/1
- tracing releases (`tracing` 0.1.44, `tracing-subscriber` 0.3.22 visible in release stream):  
  https://github.com/tokio-rs/tracing/releases
- cargo-deny releases / 0.20.2:  
  https://github.com/EmbarkStudios/cargo-deny/releases
- tray-icon releases / 0.24.2 and Linux dependency footprint in release packaging:  
  https://github.com/tauri-apps/tray-icon/releases

### SQLite

- WAL concurrency: readers and writer can overlap, but only one writer at a time:  
  https://www.sqlite.org/wal.html
- Transaction semantics / SQLite docs entry:  
  https://www.sqlite.org/lang_transaction.html
- STRICT tables, supported since SQLite 3.37.0:  
  https://www.sqlite.org/stricttables.html
- PRAGMA reference (`busy_timeout`, etc.):  
  https://www.sqlite.org/pragma.html

### sing-box

- Official changelog; at research date shows 1.13.21 stable line and 1.14.0-rc.5:  
  https://sing-box.sagernet.org/changelog/
- Official configuration introduction, including `sing-box check`:  
  https://sing-box.sagernet.org/configuration/
- Official TUN docs; Linux `auto_redirect` recommendation with `auto_route`:  
  https://sing-box.sagernet.org/configuration/inbound/tun/
- Official repository/license text: GPL v3 or later plus additional naming/association statement:  
  https://github.com/SagerNet/sing-box  
  https://github.com/SagerNet/sing-box/blob/testing/LICENSE

### CI security

- GitHub Actions secure use reference: full-length commit SHA is the immutable action reference:  
  https://docs.github.com/en/actions/reference/security/secure-use

### Windows

- Microsoft WinINet overview: do not use WinINet from Windows services/server-side code:  
  https://learn.microsoft.com/en-us/windows/win32/wininet/about-wininet
- Microsoft Task Scheduler LogonTrigger: task starts when matching user logs on:  
  https://learn.microsoft.com/en-us/windows/win32/taskschd/logontrigger

### macOS

- Apple ServiceManagement overview: LaunchAgents run on behalf of logged-in user; LaunchDaemons are system/background:  
  https://developer.apple.com/documentation/ServiceManagement
- Apple `SMAppService`: macOS 13+ app-bundle helpers can register LaunchAgents/Daemons/LoginItems:  
  https://developer.apple.com/documentation/servicemanagement/smappservice

---

## 32. Final recommendation

Строить `nekotui-rs` как **data-efficient control plane**, а не как буквальный перенос Bubble Tea model в Ratatui. Самые ценные design decisions — `ServerSummary/ServerSpec` split, revisioned compact catalog, O(1) ID indexes, push events, bounded concurrency и three-plane sing-box runtime. Они непосредственно адресуют 10k+ проблему и остаются полезными даже если terminal renderer поменяется в будущем.

Ratatui/Rust здесь хороший выбор именно потому, что новая архитектура может быть сделана компактной, type-safe и легко профилируемой. Но acceptance должен измерять latency/data volume/complexity, а не язык реализации. При этом продуктово нужно быть консервативным: UI/hotkeys/import semantics и runtime behavior NekoTUI уже доказаны пользователем и должны меняться только там, где есть конкретная техническая причина.

