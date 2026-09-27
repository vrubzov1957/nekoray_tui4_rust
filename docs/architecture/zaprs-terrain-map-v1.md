# neko-zapret — Карта местности v1 (terrain map для исполнителя)

**Назначение.** Первоначальная разведка перед началом реализации по
`zaprs-implementation-foundation-handbook-v1.md`. Карта отвечает на вопросы «что где лежит», «что откуда брать»,
«как проверять». Архитектурных решений здесь **нет** — при расхождении с Handbook побеждает Handbook.

**Дата:** 2026-09-25 (обновлено 2026-09-27 по итогам Z3 §15 и Z4: строки Z3/Z4 в §2, пункты 15–16 в §7 и шаг 6
в §8 — это статус, а не новые решения). **Среда:** macOS 26.6.2, arm64, `cargo 1.98.1`, `go 1.27.1`, `gcc`,
`just` — всё установлено.

---

## 0. Канонические документы (порядок чтения)

| Документ | Где лежит | Роль |
|---|---|---|
| **Base Handbook** | `docs/architecture/implementation-foundation-handbook-v1.md` (3478 строк) | Конституция всей кодовой базы. Уже реализована. §25.1 — список правил, §3.1 — обязанности крейтов, §9.1 — command boundary. |
| **Zapret Handbook v1** | `zaprs-implementation-foundation-handbook-v1.md` (корень репо, **untracked**, 1470 строк) | Конституция модуля `neko-zapret`. Побеждает v4/v5 при расхождениях. **Должен переехать в `docs/architecture/`** (§3 дерева) — отдельный docs-коммит. |
| **Research v5** | `zaprs-foundation-research-v5.md` (корень, **untracked**, 103 КБ) | Обоснования. §2.3 — capability-матрица `zapretd` (авторитет: `zapret-for-mac/docs/limits.md`), §3 — выбор варианта 2, §12 — источники, §13 — «что дальше». |
| Research v4 | упоминается, **в репо отсутствует** (есть только `docs/research/foundation-research-v1.md`) | Не блокирует: Handbook самодостаточен. |
| ADR | `docs/adr/ADR-0001..0026` | Нужны как образец и как источник паттернов: **ADR-0004** (runtime-плоскости), **ADR-0009** (Windows TUN helper), **ADR-0014** (TUN-привилегии, setcap/askpass — переиспользуются для zapret), ADR-0013 (наблюдаемость процессов). |

Читать Handbook в порядке: §1 (зафиксированные решения) → §2 (scope) → §3 (дерево) → §4 (Bootstrap Z0–Z6) →
остальное по мере шага.

---

## 1. Текущее состояние основного репозитория

- Ветка `main`; рабочее дерево **грязное** — незакоммичены пятый runtime-слот и живой путь Z3 (см. `project.json`
  → `vcs.workingTree`). Документы переехали в `docs/architecture/` и `docs/research/` (Z0), untracked-мусора в корне нет.
- Workspace: **12 members** (`Cargo.toml`, включая `tools/xtask`). Ключевая строка: `[workspace.lints.rust] unsafe_code = "forbid"` —
  **нельзя ослаблять** (Handbook §25.2).
- Наличие нужных workspace-зависимостей проверено: `flate2`, `base64`, `sha2`, `serde_json`, `toml = 0.9.5`,
  `hex`, `uuid(v7)`, `tokio(process/net/fs)`, `rand`.
  **Нет в `workspace.dependencies`: `bitflags`** (есть только транзитивно в `Cargo.lock`) и **`async-trait`**
  → либо добавить оба явно, либо написать `PlatformMask` как новыйтайп на `u8` и trait-объект без макроса
  (Handbook §11.4 прямо допускает «решает исполнитель по месту»).
- `crates/neko-import` уже содержит `flate2`/`base64`/`sha2` — кодек `zapret://` можно писать без новых зависимостей.
- `crates/neko-runtime` **не содержит** `toml` и `async-trait` — для `IR → TOML` нужно добавить `toml.workspace = true`.

---

## 2. Bootstrap-порядок (Handbook §4) — что это значит практически

| Шаг | Суть | Выходной критерий (проверяется) |
|---|---|---|
| **Z0** | Домен (`neko-domain::zapret`) + миграция + store-команды | Программно: создать `GroupKind::Zapret`-группу → вставить spec → прочитать summary-список → удалить, без runtime/UI |
| **Z1** | `batconv` (.bat→IR) + кодек `zapret://` + detector/export | `.bat` Flowseal → IR → строка `zapret://` → decode → тот же IR (round-trip) |
| **Z2** | Компилятор `IR → TOML` (macOS target), golden против `zapret-for-mac/strategies/*.toml` | Побайтово (после нормализации TOML) совпадает с опубликованным файлом; **до** Z3 нужен `ADR-0027` |
| **Z3** | Linux: `nfqws` (**готовым бинарём по пину, не сборкой** — см. `ADR-0028`), 5-й runtime-слот, взаимное исключение с TUN, стейджинг ассетов, правило очереди (`nft`) | На Linux CI: Enable поднимает `nfqws`, деактивация снимает nft-правило; **до** Z3 нужен `ADR-0027`. Пункты 1–5 выполнены и **живой путь закрыт** (ассеты материализуются, правило `queue num $QNUM bypass` создаётся и снимается); невыполнен только пункт 6 и сам прогон критерия — на этой машине нет раннера с `CAP_NET_ADMIN` |
| **Z4** | macOS: `zapretd` (launchd), ctl-клиент JSON-lines | На macos-14/15 arm64: старт под нашим лейблом, `status`/`version`/`use`/`stop`; **до** Z4 нужен `ADR-0029` (номер `0028` занят решением о добыче движка). Реализовано (лаунч-джобы и сокет наши, документ отдаётся абсолютным путём, `HostEngine` на macOS — реальный тип, §9.5 сообщается, recovery идёт через сокет); **прогон критерия не выполнен** — установка джобов требует root, на этой машине привилегированного раннера нет. Записи: `docs/architecture/zapret-bootstrap-z4.md`, `docs/adr/ADR-0029-zapret-macos-daemon.md` |
| **Z5** | Тестер (rate-limit+jitter), Windows (`winws.exe`), `neko-control`/`neko-api`/`neko-tui` | Полный vertical slice из TUI на трёх платформах |
| **Z6** | `THIRD_PARTY_NOTICES`, `nekotui doctor`, CI, release matrix | `just verify` зелёный + ручной smoke на живых машинах |

Z0/Z1 не параллелится. Z2 независим от Z3 (golden-тесты без root). MZ0 = после Z0–Z1, MZ1 = после Z2–Z3,
MZ2 = после Z4, MZ3 = после Z5, MZ4 = после Z6.

---

## 3. Карта основного репозитория (что трогать и где это сейчас)

### 3.1 Z0 — домен и хранилище

| Файл | Сейчас | Что делается |
|---|---|---|
| `crates/neko-domain/src/zapret.rs` | **нет** | NEW: все типы Handbook §6 (`ZapretStrategyId/Summary/Spec/Profile/Technique/FilterSet/FakePayloads/Fooling/CapabilityTier/PlatformMask/RawEngineKind/EngineCompat/CatalogItemKind/TestOutcome/StrategyProvenance/AssetRef`) |
| `crates/neko-domain/src/ids.rs` | макрос `id_type!` (строка 5) | `ZapretStrategyId(Uuid)` тем же макросом |
| `crates/neko-domain/src/group.rs:6` | `GroupKind { Manual, Subscription }` | + `Zapret`; в `GroupSummary` (строка 13) + `zapret_strategy_count: u32` |
| `crates/neko-domain/src/operation.rs:6` | `OperationKind { Import, SubscriptionRefresh, LatencyTest, SpeedTest, RuntimeApply, Update }` | + `ZapretApply`, `ZapretTest` |
| `crates/neko-domain/src/event.rs:69` | `Event` (serde `tag="type", content="data"`) | + `ZapretStrategyChanged`, `ZapretEngineChanged` (§10.4) |
| `crates/neko-domain/src/error.rs:8` | `ErrorCode`, 38 вариантов (последний `TunAuthorizationRequired`) | + 4 новых §9.6 |
| `crates/neko-domain/src/dto.rs` | `CatalogSnapshot { … }` (строка 48) | расширение под `CatalogItemKind` |
| `crates/neko-domain/src/lib.rs` | re-export модулей | + `pub mod zapret;` |
| `crates/neko-store/migrations/0004_zapret.sql` | `0001..0003` существуют | NEW. **Подтверждено:** `CURRENT_SCHEMA_VERSION: i64 = 3` в `src/migrations.rs:11` → номер `0004` |
| `crates/neko-store/src/migrations.rs` | `include_str!` миграций 1–3 | + `MIGRATION_4`, версия 4 |
| `crates/neko-store/src/zapret.rs` | **нет** | NEW: `StoredZapretStrategy` + CRUD/summary-запросы (§7.2) |
| `crates/neko-store/src/actor.rs` | **3497 строк**, один большой `enum DbMsg` + match (первый вариант `ListSummaries` строка 93, match строка 943), `DB_QUEUE_CAPACITY: usize = 128` | + типизированные zapret-команды **в этот же enum** (не замыкания) |
| `crates/neko-store/src/catalog.rs` | summary-запросы серверов | модель: summary **не селектит** полный spec |

Выход Z0: тест `crates/neko-store` (round-trip IR JSON, «summary не выбирает `ir_json`», constraint
`idx_zapret_strategies_one_active`).

### 3.2 Z1 — импорт/кодек

| Файл | Сейчас | Что делается |
|---|---|---|
| `crates/neko-import/src/zapret/{mod,codec,batconv,assets}.rs` | **нет** (модульной директории нет) | NEW, §14.2/§14.3 |
| `crates/neko-import/src/detector.rs` | `detect_format()` → `ImportFormat::{Mixed,Happ,Amnezia,Uri,ClashYaml,XrayJson,SingBoxJson,NekoJson,Base64}` (порядок проверок — строки 26–81) | + ветка `zapret://` (префикс) и `.bat` |
| `crates/neko-import/src/export.rs` | только `canonical_uri(spec, name)` | + `zapret_share_uri(spec)` |
| `crates/neko-import/src/lib.rs` | оркестрация импорта | подключение zapret-пути |
| `fixtures/` | `import/`, `markdown/`, `benchmark-vault/` | сюда (или в `crates/neko-import/tests/`) — golden `.bat`/`.toml` фикстуры |

### 3.3 Z2/Z3/Z4/Z5 — компилятор и движки

| Файл | Сейчас | Что делается |
|---|---|---|
| `crates/neko-runtime/src/zapret/` | **есть** (Z2/Z3): `mod.rs`, `compiler.rs`, `capabilities.rs`, `supervisor.rs`, `host.rs`, `proxy.rs` (заглушка), `engines/{mod,nfqws}.rs` + `assets.rs` (стейджинг) и `capture.rs` (правило очереди). Ещё нет: `engines/{winws,zapretd}.rs`, `ctl.rs`, `tester.rs` | Z4: `engines/zapretd.rs` + `ctl.rs`; Z5: `engines/winws.rs` + `tester.rs` |
| `crates/neko-runtime/src/singbox/capabilities.rs` | `SingBoxInfo` / `SingBoxCapabilities` / `SingBoxResolver::resolve(&AppConfig)` — **эталон для зеркалирования** `ZapretEngineResolver` (§11.3) | копировать форму, не код |
| `crates/neko-runtime/src/singbox/compiler.rs` | `CompileInput` → `compile_plan` (чистая функция, `Result<RuntimePlan, String>`) | эталон стиля для `compile(spec, target)` |
| `crates/neko-runtime/src/supervisor.rs` | `prevalidate_slot`, `RunningSlot { start / poll_exit / stop / journal_record }` | процессная механика winws/nfqws |
| `crates/neko-runtime/src/coordinator.rs` | `RUNTIME_QUEUE = 64` (строка 23), `RuntimeManager::spawn`, слоты **primary/tun/aux** (+xray-sidecar), порядок `Primary → AUX → TUN` (строки 477–522), rollback-логика `apply_slot` (строка 771) | сделано (Z3): пятый слот `zapret`, команды `ZapretApply`/`ZapretStop`, `subscribe_zapret`, взаимное исключение с TUN (§1 п.11) в обе стороны через один параметризованный предикат |
| `crates/neko-runtime/src/lib.rs` | `#![forbid(unsafe_code)]`, модули | сделано: `pub mod zapret;` |
| `crates/neko-runtime/src/tester.rs` | константы latency/speed таймаутов, `ServerTestMode/Result` | шаблон для `zapret::tester` + rate-limit/jitter (§9.4, **с первого коммита**) |
| `crates/neko-platform/src/elevation.rs` | `tun_command()`, `linux_capabilities_ready()`/`grant_linux_capabilities()` (штамп пути/размера/mtime + `setcap`), Windows/macOS-ветки askpass | сделано: `CapabilityRole{Tun, ZapretEngine, ZapretCapture}` — механизм параметризован ролью, а не бинарём, и у роли захвата **меньше** прав (`cap_net_admin=ep` без `cap_net_raw`); Z4: `zapret_engine_install_command()` |
| `crates/neko-platform/src/zapret_daemon.rs` | **нет** | NEW: `ZapretSystemPaths` (§12.3: `/Library/Application Support/NekoTUI-Zapret`, `/var/run/nekotui-zapretd.sock`, `/Library/LaunchDaemons/dev.nekotui.zapretd.plist`, анкор `nekotui-zapret`), `install/uninstall/status`, `foreign_install_detected()` |
| `crates/neko-platform/src/paths.rs` | `AppPaths::{resolve, ensure, config_file, db_file, …}` | сделано: `zapret_catalog_dir()`, `zapret_assets_dir()`, `zapret_asset_path()`, `zapret_run_dir()` |
| `crates/neko-platform/src/clipboard.rs` | `read_text()` / **`write_text()`** (не `set_text`, как написано в Handbook §12.5) | `Share` → `write_text` |
| `crates/neko-platform/src/service.rs` | user-level LaunchAgent для `nekotuid` | **не трогать** — `zapretd` это системный LaunchDaemon, отдельный модуль |

### 3.4 Z5 — control / api / tui

| Файл | Сейчас | Что делается |
|---|---|---|
| `crates/neko-control/src/app.rs` | **4562 строки**, `AppService` с *методами* (`create_group`, `toggle_tun`, `start_latency_*`, `export_json_v1`, …) — единого `enum AppCommand` в коде **нет** (Base Handbook §9.1 допускает «dedicated methods») | + методы `ZapretCommand`-класса §9.1; секвенирование DB → runtime → platform → event |
| `crates/neko-control/src/catalog.rs` | `struct ActiveCatalog` (строка 16) + `CatalogService` | + `ActiveZapretCatalog` (отдельная структура, §8.1 — **не** generic) |
| `crates/neko-control/src/operation_registry.rs` | `begin/begin_test/progress/test_progress/finish/fail/cancel` | `OperationKind::ZapretTest` идёт этим же путём |
| `crates/neko-control/src/event_hub.rs` | `Event` → SSE | новые события тем же каналом |
| `crates/neko-api/src/server.rs:55+` | axum-роуты `/v1/...` | + блок `/v1/zapret/*` (§13.3) |
| `crates/neko-api/src/client.rs` | enum `Client` (embedded/remote) | + те же методы в обеих ветках |
| `crates/neko-tui/src/table.rs` | `server_table()` (строка 21), `protocol_badge()` (строка 115), `test_result_display`, `responsive_widths` | `enum ColumnSet { Server, Zapret }`, выбранный по `GroupKind` активной группы |
| `crates/neko-tui/src/{state,reducer,input,render,modal/}` | `FocusPanel`, `ModalState`, хоткеи в `input.rs` | новые модалки (capability warning, Edit, Create zapret group), хоткеи §15.2 |
| `crates/neko-tui/src/app.rs` | рендер-дерево | бейдж/колонки zapret |

### 3.5 Инструменты, upstream, CI

| Файл | Сейчас | Что делается |
|---|---|---|
| `justfile` | `upstreams: sing-box xray`, `verify-fast` = fmt+check+test+clippy, `test-*`-рецепты | + §18 (`zapret-engines`, `zapret-engine-{linux,windows,macos}`, `test-zapret`, `test-zapret-golden`, `zapret-golden-refresh`). **Не** добавлять zapret в `upstreams` |
| `tools/xtask/src/main.rs` | `enum Command { SingBox, Xray, GeneratePerf, Package, UpstreamCheck }` (строка 20); функции **`fetch_upstream(tool, manifest, stem, target)`** (177), `release_digest` (284), `extract_member` (330), `strip_quarantine`, `upstream_check` (469) | + `ZapretEngine{target}` и `ZapretRefreshFixtures`; качать/проверять SHA-256 **теми же** функциями |
| `upstream/sing-box.toml`, `upstream/xray.toml` | формат: `version/source_repository/github_repository/license` + `[target.<triple>] {url, sha256, archive, member}` | + `upstream/zapret-{linux,windows,macos}.toml` тем же форматом |
| `scripts/verify-static.py` | статический верификатор архитектуры, гоняется в CI **первым шагом**; проверяет `check_upstream_manifest_schema()` **только для sing-box/xray**; `check_architecture_constants()` — сотни assert'ов по конкретным строкам в 40+ файлах; запрещает `spec_json`-подобные колонки в summary | **главный подводный камень**: новое не ломает старое, но при правках `coordinator.rs`/`actor.rs`/`table.rs`/`server.rs`/`justfile`/`upstream/*.toml` обязательно `python3 scripts/verify-static.py` |
| `.github/workflows/{ci,extended,native,release}.yml` | все `workflow_dispatch`-only; ci: fmt/check/test/clippy/deny/docs + smoke; extended: `xtask upstream-check` + 100k perf | + `just test-zapret` в ci, `just zapret-engines` + sha-пины в extended, zapret-smoke в native, vendoring в release (§21) |
| `THIRD_PARTY_NOTICES`, `packaging/`, `scripts/package.sh` | есть генерация/сборка бандла | + записи §20.3 и бинарии §20.1 |

---

## 4. Три локальных референса (что брать откуда)

### 4.1 `/Users/user/Dev/zapret` — bol-van/zapret (исходники `nfqws`, `tpws`)

- remote: `https://github.com/bol-van/zapret.git`; локально HEAD `d437963`; теги до `v72.13`
  (последний релиз GitHub: **v72.13**, ассеты — только исходники `zapret-v72.13.{zip,tar.gz}` + `sha256sum.txt`).
- **Сборка `nfqws` для Linux:** `make -C nfq` (цель `all: nfqws`; `nfq/Makefile:13` —
  `LIBS_LINUX = -lz -lnetfilter_queue -lnfnetlink -lmnl`), т.е. на раннере нужны `libnetfilter-queue-dev`,
  `libmnl-dev`, `zlib` (полный список — `install_prereq.sh` в корне репо).
- `nfq/Makefile` также умеет `cygwin64` (сборка `winws`), `mac` (`dvtws`) — **не используется**, у нас Windows берётся готовым бинарём.
- Здесь же первоисточник семантики флагов (`--dpi-desync*`) для `batconv` и `Technique`.

### 4.2 `/Users/user/Dev/zapret-discord-youtube` — **Flowseal** (стратегии `.bat` + Windows-бинарии)

- remote: `https://github.com/Flowseal/zapret-discord-youtube.git` (проверено — это основной репозиторий Flowseal);
  локально HEAD `865da4f` (2026-09-20 «Bump version»), `git describe` = **`1.10.3`**, т.е. клон совпадает с
  последним тегом; в рабочем дереве **22 стратегии `general*.bat`** (включая `general (EXP).bat` и
  `general (ALT13).bat`) + `service.bat` — состав идентичен содержимому release-zip `1.10.3`.
- Последний релиз GitHub: **`1.10.3`** — ассеты
  `https://github.com/Flowseal/zapret-discord-youtube/releases/download/1.10.3/zapret-discord-youtube-1.10.3.zip`
  (и `.tar.gz`, `.rar`), 1.5 МБ. Содержимое проверено: `general*.bat` (**22 стратегии** в zip), `bin/`
  (`winws.exe`, `WinDivert.dll`, `WinDivert64.sys`, `cygwin1.dll`, все `*.bin`-фейки), `lists/`, `service.bat`,
  `utils/`.
- **Источник для Windows-vendoring:** либо release-zip (пин на тег `1.10.3` + SHA-256 ассета), либо raw-файлы
  `bol-van/zapret-win-bundle/zapret-winws/{winws.exe, WinDivert.dll, WinDivert64.sys, cygwin1.dll}`
  (проверено: файлы лежат в этом репо, `winws.exe` 223232 байта; **релизов у zapret-win-bundle нет** — только raw).
- **Источник для golden `.bat`:** нормализованные фикстуры берутся из этого репо (Handbook §1 п.10 фиксирует
  «зафиксированный релиз/коммит» → рекомендуется пин на тег релиза `1.10.3`, не на локальный HEAD).
- Структура `.bat` (см. `general (ALT11).bat`): `chcp 65001` → `call service.bat …` → `start … winws.exe
  --wf-tcp=… --wf-udp=… ^` + профили через `--new` — ровно то, что должен разбирать `batconv`.
  Переменные `%GameFilterTCP%`/`%LISTS%`/`%BIN%` и вызовы `service.bat` — **не** являются частью стратегии:
  конвертер должен читать только командную строку `winws.exe`.

### 4.3 `/Users/user/Dev/zapret-for-mac` — naladwepo/zapret-for-mac (`zapretd`, целевой macOS-движок)

- remote: `https://github.com/naladwepo/zapret-for-mac.git`, клон на теге **`v0.2.0`** (HEAD `763790e`).
- Релизы GitHub: `v0.2.0` → ассет **`zapret-for-mac_v0.2.0_darwin_arm64.tar.gz`** (проверено: содержит `zapretd`,
  `zaprctl`, `batconv`, `strategies/*.toml` 22 шт., `lists/`, `fakes/*.bin`, `packaging/`, `docs/`).
  Это готовый альтернативный путь vendoring для macOS (fetch pinned asset) наряду со сборкой из исходников.
- **Сборка из исходников** (эталон для `xtask::ZapretEngine{MacOS}`), `Makefile`:
  `CGO_ENABLED=0 GOOS=darwin GOARCH=arm64 go build -trimpath -ldflags "-s -w -X main.version=$VERSION"
  -o bin/zapretd ./cmd/zapretd/` (+ `zaprctl`, `batconv`); `ARCHS="arm64 amd64"` → `lipo` (universial).
  `make test` = `CGO_ENABLED=0 go test ./...`.
- **Установка/пути** — `packaging/README.md` и `Makefile install`: `/usr/local/libexec/zapretd`,
  `/usr/local/bin/zaprctl`, данные `/Library/Application Support/zapret-mac`,
  plist `/Library/LaunchDaemons/io.zapretmac.zapretd.plist`, лейбл `io.zapretmac.zapretd`,
  сокет `/var/run/zapret-mac.sock` (`root:admin 0660`), логи `/var/log/zapret-mac.{log,err.log}`.
  Генерация plist: `zapretd install-daemon --plist … --data … --transport divert --allow-vpn` (с `plutil`-линтом).
  **Наши собственные пути/лейбл/анкор/сокет из Handbook §1 п.7 — другие**, чужие используются только для
  foreign-install detection (§9.5).
- **ctl-протокол** — `internal/ctl/proto.go` (+ `client.go`, `server.go`, тесты `ctl_test.go` 1012 строк):
  JSON-lines, один объект на строку, `MaxLine = 1 MiB`, таймауты `DefaultTimeout 15s` / `SelftestTimeout 90s`;
  `Request { cmd, args: map<string,string> }`, `Response { ok, error, data, more }`;
  команды: `status, start, stop, reload, use, list, stats, caps, doctor, selftest, hosts-apply, hosts-remove,
  ipset, vpn, logtail, version`. **Поля версии протокола нет** (риск v5 §10) → Handbook требует сверять `version()`
  с пином из `upstream/zapret-macos.toml`.
- **Схема TOML-стратегии** — `internal/strategy/types.go` («CONTRACT FILE»): `File{name,description,source,window{tcp,udp},profile[]}`,
  `ProfileSpec{name,filter,cutoff,start,on_unsupported,ops[]}`, `FilterSpec{proto,ports,l3,l7,hostlist,…,ipset,…}`,
  `OpSpec{op,repeats,ttl,fooling,badseq_increment,…,pos[],seqovl,seqovl_pattern,fake,tls_mod,mod,udplen_*,…}`.
  Разбор/валидация: `parse.go` (641), `load.go` (1147, «anything unrecognised is an error») + тесты.
- **Правила `.bat → конфиг`** — `cmd/batconv/convert.go` (1309 строк) + `convert_test.go` (631) —
  **эталон для сверки golden-тестов**, но не зависимость (Handbook §14.2: своя реализация, его правила).
- **Golden TOML** — `strategies/general*.toml` (22 файла, есть `general-alt9.toml`, `general-alt11.toml`,
  `general-exp.toml`, `cloud-gaming.toml`); лежат и в клоне, и в release-таре.
- **Capability-матрица** — `docs/limits.md` (§ «Таблица паритета с flowseal/winws»), воспроизведена в v5 §2.3;
  `docs/parity.md` — побайтовый паритет с winws; `docs/known-issues.md` — честный список проблем.
- Транспорты: `internal/transport/{divert,proxy}`, `internal/netcfg/anchor.go` (pf-анкор **без** правки
  `/etc/pf.conf`), guard-восстановление анкора каждые 5 с (v5 §2.1) — паттерн, который стоит перенять.

---

## 5. Адреса GitHub для `just`/`xtask` (проверены API на 2026-09-25)

| Потребность | Репозиторий | Что качать | Режим (Handbook §22.1) |
|---|---|---|---|
| Linux `nfqws` | `https://github.com/bol-van/zapret` | исходники тега (напр. `v72.13`), сборка `make -C nfq` | build from source |
| Windows `winws.exe`+`WinDivert.dll`+`WinDivert64.sys`+`cygwin1.dll` | `https://github.com/Flowseal/zapret-discord-youtube/releases/tag/1.10.3` (ассет `.zip`) **или** raw `https://github.com/bol-van/zapret-win-bundle/tree/master/zapret-winws` | pinned binary + SHA-256 | fetch pinned asset |
| Windows-стратегии `.bat` (golden) | `https://github.com/Flowseal/zapret-discord-youtube` (тег релиза) | `general*.bat`, `lists/`, `bin/*.bin` | фикстуры коммитятся |
| macOS `zapretd`/`zaprctl` | `https://github.com/naladwepo/zapret-for-mac` | тег `v0.2.0`: `go build ./cmd/{zapretd,zaprctl}` **или** ассет `zapret-for-mac_v0.2.0_darwin_arm64.tar.gz` | build from source (предпочтительно) / fetch asset |
| macOS golden TOML | тот же репо, тег `v0.2.0` | `strategies/*.toml` | фикстуры коммитятся |

Пины фиксируются в `upstream/zapret-{linux,windows,macos}.toml` по формату `upstream/sing-box.toml`.
SHA-256 считать `shasum -a 256 <файл>` и вписывать в манифест; `xtask::upstream_check` умеет проверять их.

---

## 6. Как проверять (команды)

```bash
just verify-fast          # fmt + check + test + clippy -D warnings  — минимальный зелёный порог
just lint                 # clippy --workspace --all-targets --all-features -D warnings
python3 scripts/verify-static.py   # статический верификатор архитектуры (CI гоняет его первым)
cargo test -p neko-domain -p neko-store --locked
just test-zapret          # (появится после §18) cargo test -p neko-runtime/-p neko-import/-p neko-store zapret::
just zapret-golden-refresh # ручная регенерация фикстур из пинов (не в обычном test-прогоне)
cargo deny check          # только после изменения зависимостей
```

Точный `cargo test -p <crate> -- <filter>` — рабочий способ для итераций; workspace-прогон обязателен перед
мержем. Интеграционные тесты с root/CAP_NET_ADMIN — за флагом (§19), в обычный прогон не входят.

---

## 7. Расхождения Handbook ↔ текущий код (принять к сведению, не «чинить» молча)

1. **Путь документа:** Handbook §3 требует `docs/architecture/zaprs-implementation-foundation-handbook-v1.md`.
   **Выполнено:** документ перенесён туда вместе с этой картой; `zaprs-foundation-research-v5.md` переехал в
   `docs/research/` рядом с `foundation-research-v1.md`. Корень репо больше не содержит untracked-документов.
2. **`AppService`:** в коде нет `enum AppCommand`/`enum ZapretCommand` — операции это методы `AppService`.
   Base Handbook §9.1 явно допускает «dedicated methods»; реализовывать §9.1 как методы, сохраняя семантику
   секвенирования. То же для TUI: `neko_api::Client` должен получить зеркальные методы.
3. **`DbHandle`:** команды — варианты `enum DbMsg` в `crates/neko-store/src/actor.rs`, не отдельные async-методы
   с замыканиями, как в псевдокоде §7.2.
4. **Clipboard:** функция называется `write_text`, не `set_text` (§12.5).
5. **`bitflags`/`async-trait`** отсутствуют в `workspace.dependencies` (§6.4/§11.4) — решение за исполнителем.
6. **`toml`** не подключён к `neko-runtime` — нужен для `IR → TOML` (§11.2/§23).
7. **`unsafe_code = "forbid"`** действует на весь workspace, включая новые модули (§23, §25.2) — для
   `zapret_daemon`/`ctl` это выполнимо: только Unix-сокет, файлы и argv.
8. **Пин Flowseal обязателен:** локальный клон сейчас на теге `1.10.3` (совпадает с последним релизом), но это
   рабочее дерево, а не контракт — golden-фикстуры фиксируются на конкретный тег + комментарий с исходным
   тегом в файле (§19), иначе при обновлении апстрима тесты «молча» начнут сверяться с другой стратегией.
   В `.bat` присутствует обвязка (`chcp`, `call service.bat …`, `%GameFilterTCP%`, `%BIN%`/`%LISTS%`) —
   конвертеру её надо отбрасывать, парсится только командная строка `winws.exe`.
9. **`verify-static.py`** проверяет манифесты только `sing-box`/`xray` — новые `upstream/zapret-*.toml`
   в эту проверку не попадут (можно и нужно добавить отдельную проверку).
10. **Нет `zapret-foundation-research-v4.md`** в репозитории — ссылки Handbook на v4 невыполнимы, но не обязательны.
11. **`groups.kind` не допускал `zapret` (найдено и исправлено в Z0).** §6.2 требует `GroupKind::Zapret`, но
    `0001_initial.sql` объявляет `CHECK(kind IN ('manual','subscription'))`, а §7.1 эту проверку не расширяет —
    буквальный выходной критерий Z0 невыполним. SQLite не меняет `CHECK` на месте, поэтому `0004_zapret.sql`
    перестраивает таблицу (create/copy/drop/rename); `DROP TABLE groups` при включённых FK каскадно удалил бы
    `servers`/`subscriptions`, поэтому `migrate()` выключает FK на время этой миграции и обязательно включает
    обратно. Подробности и регрессионные тесты — `docs/architecture/zapret-bootstrap-z0.md` §3.
12. **§1 п.11 противоречит §9.6 по коду ошибки взаимоисключения (найдено и решено в Z3).** §1 п.11 требует
    `ErrorCode::RuntimeConflict` для «явного запрета» на Windows/Linux, а §9.6 объявляет отдельный вариант
    `ZapretMutualExclusionTun` ровно для этого случая и в комментарии ссылается обратно на §1 п.11. Решение:
    **побеждает конкретный код** — §9.6 и есть контракт ошибок, его описание совпадает дословно, а возврат
    общего кода оставил бы специализированный вариант навсегда неиспользованным. Выбор сделан в одной функции
    и закреплён тестом. Запись: `docs/architecture/zapret-bootstrap-z3.md` §5.
13. **§1 п.11 фактически неверен в обосновании пропуска interface-aware исключения (найдено в Z3).** §1 п.11
    объясняет, что interface-aware вариант отложен, потому что «`winws`/`nfqws` принимают `--wf-tcp`/`--wf-udp`».
    Для `winws` это так, для `nfqws` — **нет**: измерено на пине `v72.13`, `--wf-tcp`/`--wf-udp`/`--wf-l3`/
    `--wf-raw` объявлены внутри `#ifdef __CYGWIN__` (`nfq/nfqws.c:2268-2275`), а Linux-ветка `exithelp()` даёт
    только `--qnum` (`:1767-1769`), которым `nfqws` лишь `nfq_create_queue` (`:237`) и никогда не трогает
    nftables/iptables (бинарь не линкует `libnftnl`). Следствие: на Linux окно захвата — это правило файрвола,
    которое должен создать **вызывающий**, и в хендбуке не сказано, кто это. Компилятор честно передаёт окно «из
    рук в руки» (`CompiledArgv`), и **потребитель этой передачи теперь есть**:
    `crates/neko-runtime/src/zapret/capture.rs` строит правило `... queue num $QNUM bypass` в собственной таблице
    `inet nekotui-zapret` (приоритет хука 99, как в `common/nft.sh`) и снимает его через `delete table`, так что
    клауза выходного критерия «деактивация снимает nft-правило» больше не «ничья». Запись:
    `docs/architecture/zapret-bootstrap-z3.md` §1.1, §10.2 и §15.1.
14. **У `WindowSpec` нет направления (найдено в Z3, живой путь).** §6.3 (и рассуждение §1 п.11 про
    `--wf-tcp`/`--wf-udp`) задаёт порты и транспорты, но **не направление**, потому что модель снята с
    Windows-драйвера, который видит оба направления и никогда не спрашивает, какое имеется в виду. Linux-правило
    захвата обязано выбрать netfilter-хук, а хук и есть направление, поэтому реализация строит только
    **output**-стиринг (`inet nekotui-zapret output`). Для всего пинового корпуса этого достаточно: все 22
    `fixtures/zapret/bat/*.bat` объявляют `--wf-tcp`/`--wf-udp` без направления. Но это ограничение **IR, а не
    реализации**: входящее окно в IR невыразимо, и у `pf`-анкора в Z4 и у WinDivert-окна в Z5 направление есть —
    то есть это первая дырка в IR, в которую упрётся следующий шаг. Закреплено тестом
    `the_rule_steers_outbound_traffic_only`. Запись: `docs/architecture/zapret-bootstrap-z3.md` §15.5.
15. **§12.3/§11.4 неисполнимы буквально для macOS (найдено в Z4).** §12.3 требует установить launchd-джобу
    «один раз, до первого `start`», а §11.4 — чтобы `start` записал документ в
    `ZapretSystemPaths::strategy_file()`. Измерено на пине `v0.2.0`: каталог данных создаётся `root:wheel 0755`
    при работе от root, поэтому непривилегированный процесс физически не может записать туда документ; а
    загрузить джобу раньше, чем существует документ, нельзя, потому что демон читает стратегию **до** того, как
    свяжет сокет, и его собственный default — не наш, так что загруженная первой джоба падает и launchd
    перезапускает её в throttle-цикле. Решение и его цена — `ADR-0029` (наши собственные plist'ы; документ
    стейджится в run-каталог вызывающего и отдаётся абсолютным путём; установка ленивая, на первом `start`).
    `ZapretSystemPaths::strategy_file()` сознательно **не существует**. Запись:
    `docs/architecture/zapret-bootstrap-z4.md` §7, gap `z4-install-timing`.
16. **Контракт recovery описан только в процессных терминах (найдено в Z4).** Журнал рантайма и его
    восстановление определены через pid, process-start identity и config path — этого достаточно для четырёх
    плоскостей, которые являются дочерними процессами, и для raw-tier на Linux. На macOS raw-tier — системный
    `LaunchDaemon`, и процессное прочтение записи не просто бесполезно, а **неверно в обе стороны**: launchd
    перезапускает `KeepAlive`-джобу и та перечитывает стратегию, названную в plist, поэтому успешный `kill`
    **возвращает** датапас, отчитавшись `stopped: 1`; а сам `kill` требует `sudo -n /bin/kill`, который без
    кэшированного тикета падает закрыто и превращает «вы упали с включённым zapret» в «приложение не
    запускается». `recovery::stop_raw_tier` поэтому снимает плоскость через собственный протокол демона на
    macOS и возвращает `None` (неизменённый pid-путь) для всех остальных слотов и платформ. Измерено, а не
    предположено: сокет `0660 root:admin` (`internal/ctl/proto.go:45`, `internal/ctl/server.go:769`), `stop` —
    команда верхнего уровня, снимающая датапас **не** выгружая джобу (`internal/ctl/proto.go:64`,
    `internal/ctl/server.go:449`). Запись: `docs/architecture/zapret-bootstrap-z4.md` §5 и §7, gap
    `recovery-mechanism`.
17. **§1 п.11 ссылается на флаг `zapretd`, которого не существует (найдено при планировании доставки).** Строка
    §1 п.11 отдаёт macOS «интерфейс-aware» режим на основании того, что `zapretd` «получает явный список
    исключаемых интерфейсов … через флаг `--exclude-if`». Измерено на пине `v0.2.0`: строки `exclude-if` нет
    **во всём репозитории**, а полный набор флагов, который биндит `zapretd` (`cmd/zapretd/main.go:114-136`), —
    это `--data`, `--strategy`, `--transport`, `--proxy-port`, `--utun-unit`, `--iface`, `--block-quic`,
    `--no-exempt-root`, `--allow-vpn`, `--verbose`, `--foreground`, `--socket`, `--socket-group`, `--anchor`,
    `--tun-local`, `--tun-peer`, `--log`, `--probe-addr`, `--pf-conf`, `--hosts`, `--dry-run`. Реальный гейт
    демона — другой и про маршрут, а не про интерфейсы: `internal/transport/divert/divert.go:436-446` отказывается
    стартовать, когда туннель держит IPv4 default route, если не передан `--allow-vpn`; а `transport=auto` при
    этом молча уходит на **proxy**-датапас (`cmd/zapretd/daemon.go:1116-1124`), который не умеет `fake`/`rst`/
    `seqovl`. Наш собственный TUN-профиль компилируется с `auto_route: true`
    (`crates/neko-runtime/src/singbox/compiler.rs:253`), то есть является ровно этим случаем — значит
    «разрешающая» ветка macOS лицензировала именно тот молчаливый деград, который §9.3 запрещает своими словами.
    Решение: **исключение единое и явное на всех трёх платформах**, `ADR-0030`; строка §1 п.11 исправлена на
    месте, `ADR-0027` решение 5 и `zapret-bootstrap-z3.md` §5 несут пометки об отмене. Отложено (не решено
    здесь): split-tunnel TUN + `--allow-vpn` + `--iface`.

---

## 8. Первые шаги исполнителя (предлагаемый порядок)

1. ~~Перенести Handbook в `docs/architecture/`, завести ветку `feat/zapret-bootstrap`.~~ **Выполнено (перенос).**
   Ветка не создавалась — работа ведётся в текущем рабочем дереве.
2. **Z0 — выполнен.** `neko-domain::zapret` (все типы §6) → 4 новых `ErrorCode`/`GroupKind::Zapret`/`OperationKind`/`Event`
   → миграция `0004_zapret.sql` → `neko-store::zapret` + команды в `DbMsg` → юнит/store-тесты.
   Отчёт, отклонения от §6.3 и регрессии: `docs/architecture/zapret-bootstrap-z0.md`.
3. **Z1:** `neko-import::zapret::batconv` на фикстурах Flowseal (пин `1.10.3`) → `codec` + `assets`
   (SHA-256, `AppPaths::zapret_catalog_dir()`) → ветка в `detector` → round-trip тест.
4. **Z2:** `compiler::to_toml` + golden против `zapret-for-mac` `v0.2.0` `strategies/*.toml` (нормализация TOML,
   не строковое сравнение) → заполнить `CapabilityMask`/`EngineCompat` по `docs/limits.md` (v5 §2.3).
   **Выполнено.** `CapabilityTier`/`PlatformMask` заполнены выводом в Z0; `EngineCompat` осознанно пуст (см. §7
   и `docs/architecture/zapret-bootstrap-z2.md` §8). Найдено измерением, что Flowseal `1.10.3` и опубликованные
   TOML — **не** совпадающая пара: документы сгенерированы из `3b6023c`, поэтому закоммичен второй корпус
   `fixtures/zapret/bat-parity/`.
5. **ADR-0027** (до Z3) и **ADR-0028** (до Z4) — по образцу `docs/adr/ADR-0004`/`ADR-0014`.
   **Выполнено, с перенумерацией:** `ADR-0027-zapret-raw-tier-planes.md` принят; номер `0028` занят решением о
   **добыче движка** (`ADR-0028-zapret-engine-acquisition.md`), поэтому ADR, требуемый §4 до Z4, — `ADR-0029-*.md`.
6. Далее по §4: Z3 (Linux) → Z4 (macOS) → Z5 (TUI/API/Windows) → Z6 (packaging/CI/doctor).
   **Z3 — пункты 1–5 выполнены, живой путь закрыт** (`docs/architecture/zapret-bootstrap-z3.md` §15: ассеты
   материализуются, правило `queue num $QNUM bypass` создаётся и снимается), **пункт 6 (интеграционный тест за
   флагом) — нет**, и выходной критерий не продемонстрирован: на этой машине нет раннера с `CAP_NET_ADMIN`.
   Пункт 5 §4 выполнен **отклонением** от буквы: движок не собирается из исходников, а скачивается готовым по
   пину — см. `ADR-0028`.
   **Z4 — реализован, критерий не прогнан** (`docs/architecture/zapret-bootstrap-z4.md`): `zapret_daemon` +
   `ctl` + `engines::zapretd` + rebasing ассетов, затем `HostEngine` на macOS стал реальным типом, §9.5
   сообщается через запись движка, а recovery raw-tier идёт через сокет демона. Пункт 5 §4 (тест на
   `macos-15`/arm64) не написан и с этой машины не запускается вообще — установка джобов, их bootstrap и `use`
   пересекают границу привилегий.
   Следующий шаг — **Z5**; первое, что в нём пришлось решить, — где выбирается per-platform `CompileTarget`
   (в продакшене его не выбирал никто, поэтому `Enable` до движка не доходил).
   **Решено:** `CompileTarget::host()` — единственное место, где платформа выбирает цель; его ветви повторяют
   ветви `HostEngine`, и он намеренно **не** спрашивает, установлен ли движок (на Windows он отвечает
   `WinwsArgv`, пока `HostEngine` отказывает со ссылкой на Z5: цель известна, отсутствует именно движок).
   Совпадение двух половин решения закреплено тестом `the_host_compile_target_feeds_the_engine_this_build_runs`,
   потому что ответы лежат в разных файлах, а расхождение падает тихо: `compile` прошёл бы, а `HostEngine::new`
   отказал бы с `InvalidArgument` («сборка запускает X, а резолвер вернул Y»), что читается как сломанная
   установка, а не как неверная цель. Смежные швы проверены, а не предположены: несовпадение конфигурации и
   движка уже отклоняется до стейджинга (`NfqwsEngine::command_line`), а добыча движка, на которой держится
   «one-click» путь ADR-0028, уже реализована (`just zapret-engines`). Остальное в Z5 — вертикальный срез
   каталог → `Enable` → движок и арм Windows.

На каждом шаге: `python3 scripts/verify-static.py` + `just verify-fast` до коммита.
