# neko-zapret — Implementation Foundation Handbook v1

**Статус:** архитектурная конституция bootstrap и последующей разработки модуля `neko-zapret`.
**Дата:** 2026-09-25
**Отношение к другим документам:**
- `docs/architecture/implementation-foundation-handbook-v1.md` (далее — **Base Handbook**) остаётся в силе
  целиком и не переписывается. Этот документ — его прямое расширение: везде, где здесь не сказано иное,
  действуют структуры, инварианты и правила Base Handbook (ID-типы, `PublicError`, `DbActor`, `AppService`,
  event-модель, perf-инварианты §1.1 Base Handbook и т.д.).
- `zaprs-foundation-research-v4.md` и `zaprs-foundation-research-v5.md` (далее — **v4**/**v5**) — обзорные
  research-документы, которые обосновывают решения. Здесь решения не обосновываются заново — только
  фиксируются в исполнимом виде. Если этот документ и v4/v5 расходятся в детали — **этот документ побеждает**,
  потому что он писался позже с целью снять оставшиеся развилки.
- Supplements к v5 учтены при написании там, где они детализировали capability-матрицу `zapretd` и протокол
  `internal/ctl`; отдельно не цитируются.

## 0. Как пользоваться этим документом

Документ самодостаточен для реализации модуля `neko-zapret`: следующий исполнитель (человек или LLM) не должен
заново выбирать между вариантами архитектуры research-документов. Там, где research оставлял развилку («A или
B», «требует эмпирической проверки», «управленческое решение»), здесь зафиксирован один прагматичный ответ с
кратким обоснованием trade-off — не выбор варианта из вопроса, а исполнимое решение.

Порядок чтения для bootstrap: §1 (зафиксированные решения) → §2 (scope) → §3 (repo tree) → §4 (bootstrap
sequence) строго по шагам → остальные разделы — по мере реализации соответствующего шага, не заранее.

Каждый раздел ниже соответствует одной из категорий, прямо запрошенных при постановке задачи. Раздел 25
(«правила, которые нельзя нарушать без ADR») — обязателен к прочтению перед любым отклонением от этого документа.

---

## 1. Зафиксированные решения (снимают все открытые развилки v4/v5)

| # | Развилка в research | Решение здесь | Trade-off, который принимается |
|---|---|---|---|
| 1 | Вариант 1/2/3 интеграции с `zapret-for-mac` (v5 §3) | **Вариант 2, доведённый до架 паритета с existing engine supervision**: `zapretd` — третий vendored raw-tier движок (`RawEngine::Zapretd`), собственный launchd-лейбл/сокет/анкор, свой JSON-lines ctl-клиент. Никакого «моста» к отдельно установленной копии, никакого rewrite на Rust. | Мы берём на себя долгосрочное сопровождение зависимости от юного (< 2 мес. на дату v5) апстрима — принято осознанно, альтернатива (rewrite) хуже по соотношению риск/объём для команды 1–2 человека. |
| 2 | Порядок первой ОС для raw-tier (v4 §13 п.7 — открыто) | **Linux — первый вертикальный срез raw-tier** (после общего IR/compiler-фундамента). Windows — второй. macOS (`zapretd`) — третий, но с независимым, более ранним стартом компилятора IR→TOML (§4, Bootstrap Z2), потому что он не требует raw-tier хоста для написания и golden-тестируется без root. | Linux выбран вместо Windows, потому что `nfqws` собирается из исходников на любом Linux CI-раннере без кросс-тулчейна (cygwin для `winws.exe` не нужен), а привилегии (`setcap`) уже реализованы для TUN в ADR-0014 — переиспользуется буквально. Windows требует внешнего pinned-бинаря (§22), что не блокирует, но добавляет шаг вендоринга, который дешевле сделать вторым. |
| 3 | `zapret://` кодек: CBOR+zstd (v4) или что-то ещё | **JSON + `flate2` deflate + `base64` (URL-safe)** — все три уже в `workspace.dependencies`. | Проигрывает CBOR+zstd на сотни байт при больших custom-payload; на типичном размере (метаданные стратегии, ≤64 KiB после декомпрессии) — не измеримо для UX (буфер обмена, не ручной ввод). |
| 4 | `GroupKind`/каталог: смешивать ли zapret-группы со схемой `ServerSummary`/`GroupSummary` | **`GroupKind::Zapret`** — новый третий вариант enum (не отдельная иерархия таблиц). `GroupSummary` получает один новый opt-in-по-содержанию столбец `zapret_strategy_count: u32` (0 для Manual/Subscription-групп), `server_count` аналогично 0 для zapret-групп. Группа с `kind = Zapret` может содержать только строки `zapret_strategies`, никогда `servers` — проверяется в `neko-store` на уровне транзакции, не только в UI. | Минимизирует blast radius: не переименовывает существующие поля/колонки, не создаёт параллельную иерархию `Group`/`ZapretGroup`. Цена — одно поле, не имеющее смысла для половины строк `groups`, что приемлемо (аналогично тому, как `traffic_up_total` не имеет смысла для `Subscription`-группы до первого refresh). |
| 5 | `ZapretStrategy` — вариант `ProtocolKind` или отдельная сущность (v4, уже решено) | Подтверждено: отдельная сущность, **`CatalogItemKind::Zapret`** — новый enum, который *не существовал* в кодовой базе до этого документа (проверено — см. v5 §пруф отсутствия). Вводится этим документом как часть контракта каталога (§8). | — |
| 6 | Наш собственный SOCKS5 Mode A (proxy-tier) — обязателен ли для MVP | **Не входит в MVP.** Место зарезервировано (`RawEngine::None` + `neko-zapret-proxy` заглушка модуля с `todo!()`, компилируется, не вызывается), реализуется post-MVP только если телеметрия покажет реальный спрос на Windows ARM64/Intel Mac/безправных Linux-контейнерах (§2.2). | На старте продукт честно показывает «нет поддержки» для этих сред вместо частичной, легко ломающейся реализации, отвлекающей ресурс команды от Linux/Windows/macOS-путей с полным паритетом. |
| 7 | Изоляция от независимо установленной пользователем копии `zapret-for-mac` | Собственные константы: launchd-лейбл `dev.nekotui.zapretd`, сокет `/var/run/nekotui-zapretd.sock`, pf-анкор `nekotui-zapret`, каталог данных `/Library/Application Support/NekoTUI-Zapret`. При обнаружении процесса/сокета/анкора апстрима на этих же путях — не трогаем, только предупреждение в UI (§9.5). | Нулевой шанс автоматически «подружить» два независимых root-демона в MVP; ручное сосуществование остаётся возможным (§12.3). |
| 8 | TOML-схема `zapretd` — источник истины или ещё один compile target | **Ещё один compile target.** Источник истины — наш собственный нейтральный IR (`ZapretStrategySpec`, неизменный из v4/v5, §6). Компилятор `IR → TOML` — новый модуль, не замена парсера IR. | Позволяет Windows/Linux compile targets жить в одном IR без привязки к Go-специфичной схеме `zapret-for-mac`; цена — держим третий backend компилятора, не переиспользуем `internal/strategy` Go-парсер напрямую. |
| 9 | Формат передачи одной стратегии для one-click UX | `zapret://v1/<b64url(deflate(json(spec)))>#name` через буфер обмена — единственный канал для одной стратегии в MVP. Импорт папки (`strategies/`+`lists/`+`fakes/`) — второй, deferred-до-post-MVP канал (§2.2, §14.4). | Deferred-канал не входит в MVP не потому что сложен, а потому что первый канал (буфер обмена) полностью покрывает заявленный one-click UX; второй канал добавляется, когда появится конкретный пользовательский сценарий («у меня уже есть чекаут `zapret-for-mac`»). |
| 10 | golden-тесты компилятора — против чего именно | Против **двух** фикстур одновременно: нормализованный `.bat` (Flowseal, зафиксированный релиз/коммит) и опубликованный `strategies/general-altN.toml` (`zapret-for-mac`, зафиксированный тег). Расхождение между двумя — блокирующая ошибка CI, не предупреждение. | — |
| 11 | Mutual exclusion TUN ⇄ raw-tier: явный запрет или интерфейс-aware исключение | **Явный запрет на всех платформах** (ADR-0030): нельзя одновременно активировать TUN-профиль и любой raw-tier engine; UI/API возвращают `ErrorCode::ZapretMutualExclusionTun` (см. §9.6; расхождение с `RuntimeConflict` из этой строки записано в `zapret-bootstrap-z3.md`). **macOS: интерфейс-aware** — ~~`zapretd` получает явный список исключаемых интерфейсов (наш `utunN`, если TUN активен) через флаг `--exclude-if` при старте/`caps`-обновлении, оба режима могут работать одновременно.~~ **ИСПРАВЛЕНО, см. ADR-0030: флага `--exclude-if` в закреплённом апстриме (`naladwepo/zapret-for-mac` v0.2.0) не существует вовсе, а реальный гейт демона — «туннель держит IPv4 default route», каковым является наш собственный TUN-профиль (`auto_route: true`). Поэтому исключение сделано единым и явным на всех трёх платформах.** | Технически можно было бы сделать interface-aware исключение и для Windows/Linux (WinDivert/NFQUEUE это позволяют фильтрами), но это отдельный, не тривиальный объём работы для двух движков, которые мы не пишем сами (`winws`/`nfqws` принимают `--wf-tcp`/`--wf-udp`, а не exclude-by-interface напрямую) — оставлено deferred, простой запрет достаточен для MVP. |

### 1.1 Дополнительные perf/качество инварианты для zapret (поверх Base Handbook §1.1)

- Переключение активной стратегии (`use`) не должно блокировать TUI event loop дольше, чем существующий
  `RuntimeApply` для sing-box (тот же бюджет — операция асинхронная, прогресс идёт через `OperationProgress`).
- Тест доступности стратегии (§9.4) **обязан** соблюдать rate-limit/jitter с первого коммита, не «после MVP» —
  это не perf-инвариант в смысле Base Handbook §1.1, а требование безопасности пользователя (сигнатура для DPI),
  и трактуется с той же строгостью: удаление rate-limit требует ADR.
- Каталог стратегий (`zapret_strategies` + content-addressed assets) не участвует в perf-бюджете «100k строк»
  Base Handbook — реалистичный размер каталога стратегий на пользователя — единицы-десятки, не тысячи. Явный
  non-goal: оптимизация под большой каталог стратегий (§2.3).

---

## 2. MVP, deferred scope, explicit non-goals

### 2.1 MVP — vertical slice, готовый к внутреннему релизу

1. Доменные типы `ZapretStrategy*`, `CatalogItemKind`, миграция БД, `DbActor`-команды (§6, §7).
2. Нейтральный IR + компилятор `.bat → IR` (наш собственный конвертер, не Go `batconv`) + golden-тесты против
   двух источников (§1 п.10, §14.2).
3. Компилятор `IR → TOML` (`zapretd`) — реализуется **первым** среди платформенных компиляторов (§1 п.2).
4. `neko-runtime::zapret` supervisor для **Linux** (`nfqws`, vendored, собран из исходников) — первый живой
   raw-tier движок под управлением продукта (§11).
5. `neko-runtime::zapret` supervisor + ctl-клиент для **macOS** (`zapretd`, vendored, собран из исходников) —
   второй живой raw-tier движок (§11, §12.3).
6. Windows (`winws.exe`, vendored pinned binary) — третий, реализуется по готовому шаблону первых двух (§11,
   §22.1).
7. Тестер доступности с обязательным rate-limit/jitter (§9.4).
8. `zapret://` кодек + детектор буфера обмена + экспорт (§14).
9. TUI: отдельная группа-каталог (`GroupKind::Zapret`), бейдж, действия Enable/Disable/Test/Share/Edit/Duplicate/
   Export, честное отображение capability-предупреждений (§15).
10. Local API + SSE события для всего вышеперечисленного (§13).
11. `nekotui doctor` проверки для zapret-подсистемы (§16.5).
12. Packaging: vendoring всех трёх движков + content-addressed asset pack (§20).

### 2.2 Deferred scope (не в первом релизе, но спроектировано так, чтобы не требовать переделки фундамента)

- Собственный `neko-zapret-proxy` (Mode A / fallback) — модуль-заглушка присутствует с первого дня (§1 п.6), но
  не реализуется, пока нет измеримого спроса.
- Импорт папки `strategies/`+`lists/`+`fakes/` (checkout/клон `zapret-for-mac`-подобной раскладки) — §14.4.
- Windows on ARM64 fallback.
- macOS Intel (amd64) — зависит от появления сборки `zapretd` под amd64 у апстрима; наш build pipeline (§20.4)
  параметризован по `GOARCH`, но CI не собирает и не тестирует amd64-таргет, пока апстрим его не публикует.
- Version-2 `zapret2` backend — не проектируется, `engine_compat` в IR оставляет для этого поле (§6.5), но
  никакой код под `zapret2` не пишется.
- Встроенный (не офлайн) bruteforce-подборщик стратегий.
- Смешанные группы, где часть строк — сервера, часть — стратегии (осознанно исключено §1 п.4).
- FTS/оптимизация поиска по каталогу стратегий (§1.1).

### 2.3 Explicit non-goals

- **Не** переписывать `winws`/`nfqws`/`zapretd` на Rust — ни целиком, ни частично, кроме тонкого IPC/argv слоя.
- **Не** вводить `unsafe` в `neko-runtime`/`neko-platform` ради zapret-функциональности — если какая-то
  платформенная операция требует `unsafe` (сырые сокеты, ioctl), она либо не реализуется нами (используем
  vendored движок), либо явно выносится в отдельный крейт вне workspace-lints с отдельным ADR-обоснованием
  (ожидается, что таких случаев не будет вообще в рамках MVP — см. §25).
- **Не** поддерживать одновременно активными несколько raw-tier движков на одной машине (например, `nfqws` +
  наш собственный Mode A) — ровно один активный raw-tier механизм на профиль.
- **Не** гарантировать эффективность конкретной стратегии против конкретного ТСПУ — продукт исполняет и
  тестирует connectivity, не эффективность обхода конкретной цензурной системы.
- **Не** реализовывать GUI/graphical strategy builder — только импорт/конвертация существующих Flowseal-подобных
  стратегий и ручное редактирование IR через существующий TUI form-паттерн (§15.13).

---

## 3. Repository tree и границы подсистем

Ниже — то, что добавляется/меняется в дереве nekotui-rs. Всё, что не упомянуто, не трогается.

```text
nekotui-rs/
├── crates/
│   ├── neko-domain/
│   │   └── src/
│   │       ├── zapret.rs                 # NEW: ZapretStrategyId/Summary/Spec/Profile/Technique/
│   │       │                             #      CapabilityMask/RawEngineKind/CatalogItemKind/EngineCompat
│   │       ├── group.rs                  # MOD: GroupKind::Zapret, GroupSummary.zapret_strategy_count
│   │       ├── operation.rs              # MOD: OperationKind::ZapretApply/ZapretTest
│   │       ├── event.rs                  # MOD: Event::ZapretStrategyChanged/ZapretEngineChanged
│   │       ├── error.rs                  # MOD: 4 новых ErrorCode (см. §9.6)
│   │       └── lib.rs                    # MOD: re-export zapret module
│   │
│   ├── neko-store/
│   │   ├── migrations/
│   │   │   └── 000N_zapret.sql           # NEW: N = следующий свободный номер на момент реализации
│   │   └── src/
│   │       ├── zapret.rs                 # NEW: StoredZapretStrategy + CRUD/summary queries
│   │       ├── migrations.rs             # MOD: include_str! новой миграции, CURRENT_SCHEMA_VERSION += 1
│   │       └── actor.rs                  # MOD: новые типизированные команды DbHandle (см. §7.6)
│   │
│   ├── neko-import/
│   │   └── src/
│   │       ├── zapret/                   # NEW module directory
│   │       │   ├── mod.rs
│   │       │   ├── codec.rs              # zapret:// encode/decode (JSON+deflate+base64url)
│   │       │   ├── batconv.rs            # .bat → IR конвертер (наш, не Go)
│   │       │   └── assets.rs             # content-addressed asset store (SHA-256)
│   │       ├── detector.rs               # MOD: ветка zapret://
│   │       └── export.rs                 # MOD: zapret_share_uri()
│   │
│   ├── neko-runtime/
│   │   └── src/
│   │       ├── zapret/                   # NEW module directory, зеркалит singbox/ и xray/
│   │       │   ├── mod.rs
│   │       │   ├── compiler.rs           # IR → argv (winws/nfqws) | IR → TOML (zapretd)
│   │       │   ├── capabilities.rs       # ZapretEngineResolver/Info/Capabilities (зеркалит singbox)
│   │       │   ├── supervisor.rs         # process/daemon lifecycle, единый контракт для 3 движков
│   │       │   ├── engines/
│   │       │   │   ├── mod.rs
│   │       │   │   ├── winws.rs          # Windows: argv-процесс
│   │       │   │   ├── nfqws.rs          # Linux: argv-процесс + setcap-копия
│   │       │   │   └── zapretd.rs        # macOS: launchd-демон + ctl-клиент (только #[cfg(target_os="macos")])
│   │       │   ├── ctl.rs                # JSON-lines протокол-клиент (только macOS)
│   │       │   ├── proxy.rs              # NEW, STUB ONLY: Mode A заглушка (§2.2)
│   │       │   └── tester.rs             # connectivity-пробы стратегии, rate-limit/jitter
│   │       └── coordinator.rs            # MOD: пятый runtime slot `zapret`
│   │
│   ├── neko-platform/
│   │   └── src/
│   │       ├── zapret_daemon.rs          # NEW: install/uninstall/status privileged zapretd/WinDivert
│   │       ├── elevation.rs              # MOD: zapret_engine_install_command()/zapret_engine_run_command()
│   │       └── paths.rs                  # MOD: AppPaths::zapret_catalog_dir(); NEW: ZapretSystemPaths::resolve()
│   │
│   ├── neko-control/
│   │   └── src/                          # MOD: AppService получает Zapret* команды (§9.1), CatalogService
│   │                                     #      получает вторую активную проекцию (§8.1)
│   │
│   ├── neko-api/
│   │   └── src/                          # MOD: /v1/zapret/* endpoints (§13.3)
│   │
│   └── neko-tui/
│       └── src/                          # MOD: рендер бейджа/колонок для CatalogItemKind::Zapret,
│                                         #      новые хоткеи/модалки (§15)
│
├── tools/xtask/
│   └── src/main.rs                       # MOD: Command::ZapretEngine{ target }, fetch/build per platform
│
├── upstream/
│   ├── zapret-linux.toml                 # NEW: pin nfqws source (zapret1 tag), build recipe
│   ├── zapret-windows.toml               # NEW: pin winws.exe+WinDivert+cygwin1.dll release asset, SHA-256
│   └── zapret-macos.toml                 # NEW: pin zapret-for-mac tag, go build recipe
│
├── docs/adr/
│   └── ADR-0027-zapret-raw-tier-planes.md            # NEW, обязателен до Bootstrap Z3 (см. §4)
│   └── ADR-0028-zapret-macos-vendored-daemon.md      # NEW, обязателен до Bootstrap Z4
│
└── docs/architecture/
    └── zaprs-implementation-foundation-handbook-v1.md  # этот документ
```

### 3.1 Границы подсистем (расширение Base Handbook §3.1)

- **`neko-domain::zapret`** — чистые типы, без I/O, без знания о SQLite/процессах/TOML. `ZapretStrategySpec` —
  единственный источник истины (IR); ничто вне `neko-domain` не определяет альтернативную модель стратегии.
- **`neko-store::zapret`** — персистентность IR (как JSON-блоб, аналогично `spec_json` у серверов) + компактные
  summary-колонки для списочного рендера. Не знает про TOML/argv/движки.
- **`neko-import::zapret`** — единственное место, где IR получается извне (буфер обмена, `.bat`-конвертация) и
  отдаётся вовне (`zapret://`-строка). Не знает про `neko-runtime`/движки.
- **`neko-runtime::zapret`** — единственное место, где IR превращается в исполняемую конфигурацию движка и где
  движки супервизируются. Не знает про SQLite/HTTP/TUI.
- **`neko-platform::zapret_daemon`/`elevation`** — единственное место, где принимаются решения об OS-привилегиях
  для zapret-движков. `neko-runtime` вызывает эти функции, не реализует привилегированные операции сам.
- **`neko-control`** — единственное место, где операции секвенируются (DB → runtime → platform → event). Ни
  `neko-tui`, ни `neko-api` не вызывают `neko-store`/`neko-runtime` напрямую для zapret-операций — только через
  `AppService` (Base Handbook §9.1, без изменений в принципе, расширяется набором команд).

### 3.2 Направление зависимостей (расширение Base Handbook §3.2)

```text
neko-domain  ←  neko-store  ←  neko-control  ←  neko-api
     ↑              ↑               ↑              ↑
     └───────  neko-import   neko-runtime  ←  neko-platform
                                    ↑
                                neko-tui (только через neko-control/neko-api, как и раньше)
```

`neko-runtime::zapret` зависит от `neko-domain` (типы) и `neko-platform` (привилегии/сервисы), не зависит от
`neko-store`/`neko-import`. Это то же правило, что уже действует для `singbox`/`xray` подмодулей — не вводится
новое исключение.

---

## 4. Bootstrap sequence

Нумерация `Z0..Z6` — отдельный трек поверх Base Handbook Bootstrap 0-7 (Base Handbook уже реализован; zapret —
последующая фича-ветка). Каждый шаг — это то, что должно компилироваться, тестироваться и мержиться независимо;
шаги не распараллеливаются раньше Z2 (Z0/Z1 — общий фундамент, без них ничего дальше не имеет смысла).

### Bootstrap Z0 — домен и хранилище

1. `neko-domain::zapret` — все типы §6, включая `CatalogItemKind`.
2. `GroupKind::Zapret`, `OperationKind::Zapret*`, `Event::Zapret*`, 4 новых `ErrorCode` (§9.6).
3. `neko-store` миграция + `StoredZapretStrategy` + summary-запрос + `DbHandle` команды (§7).
4. Юнит-тесты домена + store-тесты (round-trip IR JSON, summary-запрос не выбирает `spec_json`, §7.4-аналог).

**Выходной критерий Z0:** можно программно создать `GroupKind::Zapret`-группу, вставить `ZapretStrategySpec`,
прочитать `ZapretStrategySummary`-список, удалить — всё через `neko-store` без runtime/import/UI.

### Bootstrap Z1 — IR-компилятор фундамент + `.bat`-конвертер + `zapret://`

1. `neko-import::zapret::batconv` — конвертер `.bat` → `ZapretStrategySpec`. Golden-тесты против ALT9/ALT11
   (нормализованный `.bat`) — **до** golden-тестов против TOML `zapret-for-mac` (тот источник появляется в Z3).
2. `neko-import::zapret::codec` — `zapret://` encode/decode, включая content-addressed asset store
   (`neko-import::zapret::assets`).
3. `neko-import::detector` — ветка `zapret://`.
4. `neko-import::export::zapret_share_uri`.

**Выходной критерий Z1:** `.bat`-файл Flowseal конвертируется в IR, IR сериализуется в `zapret://`-строку,
строка детектируется и декодируется обратно в тот же IR (round-trip тест).

### Bootstrap Z2 — компилятор `IR → TOML` (macOS target, без живого macOS-хоста)

1. `neko-runtime::zapret::compiler::to_toml`.
2. Golden-тест против опубликованных `strategies/general-altN.toml` из зафиксированного тега `zapret-for-mac`
   (фикстуры коммитятся в репозиторий, не тянутся из сети во время теста).
3. `neko-domain::zapret::CapabilityMask`/`EngineCompat` заполняются по факту разбора capability-матрицы v5 §2.3.

**Выходной критерий Z2:** для каждой сконвертированной в Z1 стратегии (ALT2..ALT12, SIMPLE FAKE, FAKE TLS AUTO,
EXP — все 15+ вариантов из архива заказчика) компилятор выдаёт TOML, побайтово (после нормализации форматирования
TOML, не строкового сравнения) эквивалентный опубликованному `zapret-for-mac`-файлу для тех же стратегий, где
такой файл существует, и разумный TOML для тех, где не существует.

**Требуется до начала Z3:** `ADR-0027-zapret-raw-tier-planes.md` (см. §25.1) — фиксирует три raw-tier плоскости
как решение уровня архитектуры, а не имплементационную деталь одного PR.

### Bootstrap Z3 — Linux raw-tier (первый живой движок)

1. `neko-runtime::zapret::compiler::to_argv` (Linux ветка — `nfqws`).
2. `neko-runtime::zapret::engines::nfqws` — supervised процесс + `setcap`-копия по ADR-0014 паттерну.
3. `neko-platform::elevation::zapret_engine_run_command()` (Linux ветка).
4. `neko-runtime::coordinator` — пятый runtime slot `zapret`, mutual exclusion с TUN (явный запрет, §1 п.11).
5. `xtask::Command::ZapretEngine{target: Linux}` — сборка `nfqws` из исходников зафиксированного тега `zapret1`.
6. Интеграционный тест (за флагом, требует Linux CI-раннера с `CAP_NET_ADMIN`): реальный запуск `nfqws` под
   тестовой стратегией против локального TLS-сервера (§19.5-аналог).

**Выходной критерий Z3:** на Linux CI-раннере активация IR-стратегии реально поднимает `nfqws`, тестер (Z5)
подтверждает connectivity к локальному TLS-эндпойнту, деактивация останавливает процесс и снимает nft-правило.

### Bootstrap Z4 — macOS raw-tier (`zapretd`)

**Требуется до начала:** `ADR-0028-zapret-macos-vendored-daemon.md` (§25.1).

1. `neko-runtime::zapret::ctl` — JSON-lines клиент (протокол §11.4).
2. `neko-runtime::zapret::engines::zapretd` — supervisor поверх `neko-platform::zapret_daemon`.
3. `neko-platform::zapret_daemon` — установка/удаление launchd-job под собственным лейблом (§1 п.7), обёртка
   вокруг `neko-platform::elevation` для одноразовой привилегированной установки.
4. `xtask::Command::ZapretEngine{target: MacOS}` — `go build` из зафиксированного тега `zapret-for-mac`
   (`CGO_ENABLED=0 GOOS=darwin GOARCH=arm64`).
5. Интеграционный тест на `macos-15`/`macos-latest` GitHub Actions arm64-раннере: демон стартует под нашим
   лейблом/сокетом, отвечает на `status`/`version`, `use <toml>` переключает стратегию, `stop` останавливает.
   Реальный обход DPI не тестируется в CI (тот же принцип, что Base Handbook §19.9 для native-тестов).

**Выходной критерий Z4:** то же, что Z3, но на Apple Silicon macOS через `zapretd`/`divert`-транспорт.

### Bootstrap Z5 — тестер, Windows, TUI/API

1. `neko-runtime::zapret::tester` — connectivity-пробы + rate-limit/jitter (§9.4).
2. `neko-runtime::zapret::compiler::to_argv` (Windows ветка) + `engines::winws` + vendored pinned binary (§22.1).
3. `neko-control` — Zapret-команды (§9.1), вторая активная проекция каталога (§8.1).
4. `neko-api` — `/v1/zapret/*` (§13.3), SSE-события.
5. `neko-tui` — рендер, хоткеи, модалки (§15).

**Выходной критерий Z5:** полный vertical slice доступен из TUI на всех трёх платформах: импорт стратегии из
буфера обмена → каталог показывает её в отдельной группе с бейджем → `Test` даёт статус connectivity → `Enable`
поднимает соответствующий движок → `Share` кладёт `zapret://`-строку в буфер.

### Bootstrap Z6 — packaging/release hardening

1. `THIRD_PARTY_NOTICES` дополнение (§20.5).
2. `nekotui doctor` zapret-проверки (§16.5).
3. CI: расширение `native.yml`/`extended.yml`/`release.yml` (§21).
4. Manual release matrix smoke-тест (§19.9-аналог): реальная проверка на живых Windows/Linux/macOS машинах
   против реального ТСПУ — вне CI, чек-лист в release-процессе (§20.9).

---

## 5. Runtime startup/shutdown flow для zapret

Расширяет Base Handbook §5 (`nekotui --auto`, `nekotuid run`, TUI shutdown), не заменяет.

### 5.1 Старт (embedded или daemon)

```text
AppService::start()
  ├─ (как раньше) resolve sing-box/xray, restore runtime desired state
  ├─ NEW: ZapretEngineResolver::probe_all()                     # неблокирующий, короткий таймаут (2s/движок)
  │        → ZapretCapabilities { linux: Available|Missing,
  │                                windows: Available|Missing,
  │                                macos: Available|NotInstalled|WrongArch }
  ├─ NEW: если сохранённое `desired zapret state` (§7 runtime_journal-аналог) существует и
  │        capability для целевой платформы = Available → повторная активация той же стратегии
  │        (аналог TUN reconnect-after-crash, тот же supervisor-паттерн)
  └─ (как раньше) UI/API становятся ready
```

Capability-проба **не** требует root/Administrator: для Linux — проверка наличия `nfqws`-бинаря + `CAP_NET_ADMIN`
через `getcap`-эквивалент (не пытается поднять правило); для macOS — проверка наличия установленного launchd-job
под нашим лейблом ИЛИ возможности его установить (наличие бинаря `zapretd`, Apple Silicon); для Windows —
проверка наличия `winws.exe`+`WinDivert.dll` и (best-effort) архитектуры хоста (не ARM64).

### 5.2 Остановка

```text
AppService::shutdown()
  ├─ (как раньше) stop Primary/TUN/AUX
  ├─ NEW: если zapret-движок активен — Stop(), симметрично TUN-shutdown: подтверждение остановки
  │        перед завершением процесса нашего supervisor'а, timeout = readiness_timeout_secs (§6.6)
  └─ (как раньше) persist final snapshot
```

Демон `zapretd` (launchd-job) **не** останавливается при выходе из `nekotuid`/TUI — он системный сервис, живущий
между сессиями (аналог WinDivert-сервиса, не аналог TUN sidecar-процесса). `Stop()` в контексте shutdown означает
«вернуть в состояние idle через ctl-сокет» (`use none`/`stop`-команда протокола), не «убить launchd-job».
Удаление launchd-job — отдельная операция `nekotui doctor --repair` / деинсталляция продукта (§16.5, §20.3).

---

## 6. Core IDs, структуры, контракты

### 6.1 ID

```rust
#[repr(transparent)] pub struct ZapretStrategyId(Uuid);   // UUIDv7, как остальные ID Base Handbook §6.1
```

Отдельного `ZapretGroupId` нет — zapret-группа использует существующий `GroupId` (`GroupKind::Zapret` различает
семантику, не тип).

### 6.2 `CatalogItemKind` — новый контракт каталога

```rust
// neko-domain::zapret
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CatalogItemKind {
    Server(ServerSummary),
    Zapret(ZapretStrategySummary),
}
```

Любая строка в UI-таблице/API-списке активной группы — `CatalogItemKind`. Группа с `kind = Manual|Subscription`
производит только `Server`-варианты; группа с `kind = Zapret` — только `Zapret`-варианты. Смешение — программная
ошибка (assert в debug, `ErrorCode::Internal` в release), не пользовательский сценарий.

### 6.3 `ZapretStrategySummary`/`ZapretStrategySpec` (без изменений по существу из v4 §7.1, воспроизведено как контракт)

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretStrategySummary {
    pub id: ZapretStrategyId,
    pub group_id: GroupId,
    pub name: String,
    pub tier: CapabilityTier,          // ProxyOnly | RawSupported | RawRequired
    pub platforms: PlatformMask,       // bitflags: Windows | Linux | MacosDivert | MacosProxy
    pub active: bool,                  // включена ли эта стратегия сейчас на этой машине
    pub last_test: Option<TestOutcome>,
    pub update_rev: u64,               // как servers.update_rev — инкрементируется тестом, не структурной правкой
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestOutcome { Unknown, Testing, Reachable, Unreachable, Error }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretStrategySpec {
    pub id: ZapretStrategyId,
    pub name: String,
    pub description: Option<String>,
    pub profiles: Vec<ZapretProfile>,        // ordered, соответствует цепочке --new
    pub hostlists: Vec<AssetRef>,            // content-addressed, SHA-256
    pub payloads: Vec<AssetRef>,             // .bin-шаблоны, content-addressed
    pub provenance: StrategyProvenance,      // источник: BatConvert{source_file, upstream_tag} | Manual | Imported
    pub engine_compat: Vec<EngineCompat>,    // ["zapret1@>=72", "zapretd@>=0.2.0"]
    pub ir_schema_version: u32,              // текущее значение: 1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetRef { pub sha256: [u8; 32], pub name: String, pub size: u64 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineCompat { pub engine: RawEngineKind, pub version_req: String }  // semver-like string, "1", ">=72" и т.п.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RawEngineKind { Winws, Nfqws, Zapretd }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretProfile {
    pub name: String,                        // "p1-udp-443" — из batconv, для diff-friendly вывода
    pub filter: FilterSet,
    pub ops: Vec<Technique>,                  // ordered, ПОВТОРЫ РАЗРЕШЕНЫ (см. ALT11 --dpi-desync-fake-tls x2)
    pub cutoff: Option<String>,               // "n3", "n2" — передаётся как строка, не парсится в число (см. §6.4)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterSet {
    pub proto: Proto,                         // Tcp | Udp
    pub ports: Vec<PortSpec>,                 // "443" | "50000-50100"
    pub l7: Vec<String>,                      // "discord", "stun" — строки, не closed enum (forward-compat)
    pub hostlist: Vec<AssetRef>,
    pub hostlist_exclude: Vec<AssetRef>,
    pub hostlist_domains: Vec<String>,        // инлайновые домены (короткий список, не файл)
    pub ipset: Vec<AssetRef>,
    pub ipset_exclude: Vec<AssetRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Technique {
    Fake { repeats: u8, any_protocol: bool, fake: FakePayloads },
    FakeKnown { repeats: u8 },
    Rst { ack: bool },
    SynData,
    Block,
    FakedSplit { repeats: u8 },
    FakedDisorder { repeats: u8 },
    HostFakeSplit { repeats: u8, fooling: Vec<Fooling>, any_protocol: bool, host_mod: String },
    Multisplit { seqovl: Option<u32>, split_pos: Option<u32>, pattern: Option<AssetRef>, fooling: Vec<Fooling>, repeats: u8 },
    Multidisorder { seqovl: Option<u32>, split_pos: Option<u32>, pattern: Option<AssetRef> },
    Tamper,
    TlsRec,
    Udplen,
    IpFrag1,
    IpFrag2,
    HopByHop,
    DestOpt,
    WsSize { size: u32, shift: Option<u32> },
    IpId { mode: IpIdMode },                  // Zero | Seq
    /// Forward-compat: неизвестная опция сохраняется дословно, компилятор пробрасывает её как есть
    /// в argv/TOML и явно помечает в side-effect manifest, не отбрасывает молча.
    Unknown { key: String, value: String },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FakePayloads {
    pub tls: Option<AssetRef>,
    pub http: Option<AssetRef>,
    pub quic: Option<AssetRef>,
    pub discord: Vec<AssetRef>,
    pub stun: Vec<AssetRef>,
    pub unknown_udp: Vec<AssetRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fooling { Ts, Md5Sig, BadSeq, BadSum, DataNoAck, HopByHop }
```

**Правило, обязательное для компилятора (§11.2):** `Technique::Unknown` не является ошибкой импорта — стратегия
с `Unknown`-опцией импортируется и сохраняется, но компилятор для конкретного движка обязан либо (а) пробросить
значение как есть в argv/TOML без интерпретации, либо (б) если движок этого не принимает — вернуть
`IncompatibleField`, не тихо отбросить. `cutoff` намеренно хранится строкой (`"n3"`), а не парсится в
`{unit, value}` — v5 отметил семантическую неопределённость повторных `--dpi-desync-fake-tls` в ALT11; та же
осторожность применяется здесь: IR не домысливает семантику, которую не может подтвердить построчным разбором
источника, и передаёт её дальше как непрозрачный токен там, где парсинг не даёт дополнительной пользы компилятору.

### 6.4 `CapabilityMask`/`CapabilityTier`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CapabilityTier {
    ProxyOnly,      // исполнима нашим будущим Mode A (deferred, §2.2) — таких стратегий в MVP-каталоге нет
    RawSupported,   // может деградировать до proxy-класса операций без потери ключевой техники
    RawRequired,    // содержит fake/seqovl/hostfakesplit/UDP-fake — обязателен raw-tier движок
}

bitflags::bitflags! {
    #[derive(Serialize, Deserialize)]
    pub struct PlatformMask: u8 {
        const WINDOWS      = 0b0001;
        const LINUX        = 0b0010;
        const MACOS_DIVERT = 0b0100;   // полный паритет через zapretd/divert
        const MACOS_PROXY  = 0b1000;   // деградация через zapretd/proxy (TCP-only)
    }
}
```

`PlatformMask` для конкретной стратегии вычисляется компилятором из набора техник (§11.2), не задаётся вручную
при импорте — источник истины один: если стратегия использует `Multisplit{seqovl: Some(_)}` или любой вариант
`Technique::Fake`/`HostFakeSplit`, `MACOS_PROXY`-бит не выставляется (v5 §2.3, capability-матрица `zapretd`).

### 6.5 `EngineCompat`, схема версий IR

`ir_schema_version` начинается с `1`. Любое изменение полей `ZapretStrategySpec`, ломающее обратную
совместимость десериализации (не только добавление опционального поля), обязано инкрементировать это число и
писать миграцию IR (аналог ADR-0006/ADR-0022 паттерна для остальных парсеров) — не входит в scope этого
документа, фиксируется как правило на будущее (§25).

---

## 7. Persistent storage и миграции

### 7.1 Новая миграция

Файл: `crates/neko-store/migrations/000N_zapret.sql`, где `N` — следующий свободный номер (на дату этого
документа в кодовой базе уже существуют `0001_initial.sql`, `0002_group_sort_order.sql`,
`0003_runtime_backend.sql` → `N = 4`; исполнитель обязан проверить актуальный `CURRENT_SCHEMA_VERSION` в
`neko-store/src/migrations.rs` перед добавлением файла и не менять номера существующих миграций).

```sql
CREATE TABLE zapret_strategies (
    id                  TEXT PRIMARY KEY,
    group_id            TEXT NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
    name                TEXT NOT NULL,
    tier                TEXT NOT NULL CHECK(tier IN ('proxy_only','raw_supported','raw_required')),
    platform_mask       INTEGER NOT NULL DEFAULT 0,
    active              INTEGER NOT NULL DEFAULT 0 CHECK(active IN (0,1)),
    test_outcome        TEXT NOT NULL DEFAULT 'unknown'
                            CHECK(test_outcome IN ('unknown','testing','reachable','unreachable','error')),
    last_test_at        INTEGER,
    sort_order          INTEGER NOT NULL,
    search_key          TEXT NOT NULL,
    update_rev          INTEGER NOT NULL DEFAULT 1,
    ir_schema_version   INTEGER NOT NULL,
    ir_json             TEXT NOT NULL,          -- ZapretStrategySpec, аналог spec_json у servers
    provenance_json      TEXT NOT NULL,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
) STRICT;

CREATE INDEX idx_zapret_strategies_group_order
    ON zapret_strategies(group_id, sort_order, id);
CREATE INDEX idx_zapret_strategies_group_name
    ON zapret_strategies(group_id, name);
CREATE UNIQUE INDEX idx_zapret_strategies_one_active
    ON zapret_strategies(active) WHERE active = 1;   -- ровно одна активная стратегия на всю машину, не на группу

CREATE TABLE zapret_assets (
    sha256          BLOB PRIMARY KEY,     -- 32 bytes
    name            TEXT NOT NULL,
    size            INTEGER NOT NULL,
    kind            TEXT NOT NULL CHECK(kind IN ('hostlist','ipset','payload')),
    source          TEXT NOT NULL CHECK(source IN ('catalog_pack','custom_inline','imported')),
    created_at      INTEGER NOT NULL
) STRICT;
-- Содержимое ассетов НЕ хранится в SQLite: sha256 указывает на файл в
-- AppPaths::zapret_catalog_dir()/assets/<hex(sha256)>. Таблица — только индекс/метаданные для
-- быстрой проверки "уже материализовано" без обращения к файловой системе на каждый импорт.

CREATE TABLE zapret_engine_state (
    id                  INTEGER PRIMARY KEY CHECK(id = 1),
    active_strategy_id  TEXT REFERENCES zapret_strategies(id) ON DELETE SET NULL,
    engine              TEXT CHECK(engine IN ('winws','nfqws','zapretd')),
    generation          INTEGER NOT NULL DEFAULT 0,
    pid                 INTEGER,
    status              TEXT NOT NULL DEFAULT 'idle'
                            CHECK(status IN ('idle','starting','running','stopping','failed')),
    last_error          TEXT,
    updated_at          INTEGER NOT NULL
) STRICT;
```

Дизайн-решения, зафиксированные этой схемой (не открытые для повторного обсуждения):
- **Ровно одна активная стратегия на всю машину** (`idx_zapret_strategies_one_active`), не на группу и не на
  профиль — потому что raw-tier движок физически один процесс/демон на систему (WinDivert перехватывает по
  фильтру глобально, `zapretd` — один pf-анкор). Мульти-стратегийная одновременная активация — non-goal (§2.3).
- `ir_json` хранит `ZapretStrategySpec` целиком, аналогично `spec_json` у `servers` — summary-запрос (§7.4-аналог
  Base Handbook) не селектит эту колонку.
- `zapret_assets` — только метаданные; байты — в файловой системе, не в БД (в отличие от `spec_json`, ассеты
  могут быть сотни килобайт, раздувание SQLite-файла нежелательно, а content-addressed файлы и так неизменяемы,
  что делает файловую систему более естественным хранилищем, чем BLOB-колонка).

### 7.2 `StoredZapretStrategy` и запросы (`neko-store::zapret`)

```rust
pub struct StoredZapretStrategy {
    pub summary: ZapretStrategySummary,
    pub spec: ZapretStrategySpec,          // читается только по прямому запросу get_spec, не в списке
}

impl DbHandle {
    pub async fn zapret_list_summaries(&self, group_id: GroupId) -> Result<Vec<ZapretStrategySummary>, PublicError>;
    pub async fn zapret_get_spec(&self, id: ZapretStrategyId) -> Result<ZapretStrategySpec, PublicError>;
    pub async fn zapret_insert(&self, group_id: GroupId, spec: ZapretStrategySpec, provenance: StrategyProvenance) -> Result<ZapretStrategyId, PublicError>;
    pub async fn zapret_delete(&self, id: ZapretStrategyId) -> Result<(), PublicError>;
    pub async fn zapret_set_active(&self, id: Option<ZapretStrategyId>) -> Result<(), PublicError>;  // None = деактивировать всё
    pub async fn zapret_record_test(&self, id: ZapretStrategyId, outcome: TestOutcome) -> Result<u64, PublicError>; // -> new update_rev
    pub async fn zapret_asset_known(&self, sha256: &[u8; 32]) -> Result<bool, PublicError>;
    pub async fn zapret_asset_register(&self, asset: AssetRef, kind: AssetKind, source: AssetSource) -> Result<(), PublicError>;
}
```

Каждый метод — типизированная команда в `DbActor` (Base Handbook §7.6), не произвольная замыкание-сообщение.
`zapret_insert`/`zapret_delete` инкрементируют `groups.revision` в той же транзакции (Base Handbook §7.5, тот же
принцип: структурное изменение состава группы — revision++; `zapret_record_test` инкрементирует только
`zapret_strategies.update_rev`, аналогично тому, как latency/speed-тест у серверов не трогает `groups.revision`).

### 7.3 Правила миграции (без отклонений от Base Handbook §7.7)

Применяются как есть: backup перед миграцией, forward-only, `migration-report.json` не нужен (нет legacy Go
источника для zapret-данных — это новая фича, не миграция существующих данных).

---

## 8. Active catalog state и large-list flow для zapret

### 8.1 Вторая активная проекция

`neko-control::CatalogService` (Base Handbook §8.1) расширяется: помимо `ActiveCatalog` (сервера активной
не-zapret-группы), добавляется независимая проекция для активной zapret-группы:

```rust
struct ActiveZapretCatalog {
    group_id: GroupId,
    revision: u64,
    rows: Vec<ZapretStrategySummary>,
    by_id: HashMap<ZapretStrategyId, usize>,
}
```

**Почему отдельная структура, а не generic `ActiveCatalog<T>`:** количество строк здесь — единицы-десятки
(§1.1), обновление всегда полная замена (bulk invalidate), нет нужды в O(1) patch-пути, который оправдывает
сложность `ActiveCatalog` для серверов (десятки тысяч строк, частые latency/speed патчи). Введение общей
generic-абстракции ради двух похожих, но разных по нагрузочному профилю структур — не оправданная сложность
(критерий из постановки задачи: минимально необходимая сложность).

Пользователь может одновременно иметь активную **сервер**-группу (для VPN-маршрута) и активную **zapret**-группу
(для активного движка) — это независимые понятия («какая группа сейчас показывается/редактируется в этой
вкладке каталога» vs «какой процесс сейчас работает»), не конфликтуют.

### 8.2 UI-проекция

`neko-tui` получает `UiZapretCatalog`, зеркалящий `UiCatalog` (Base Handbook §8.2), с той же дисциплиной курсора
(сохранение по ID, ближайшая выжившая строка при удалении). Поиск/сортировка (Base Handbook §8.3/8.4) применяются
без изменений, но по факту размера каталога (§1.1) debounce/generation-механизм скорее всего никогда не сработает
на практике — код не упрощается, потому что использует ту же уже написанную инфраструктуру, а не потому что
zapret-каталог этого специально требует.

---

## 9. Application operations и conflict behavior

### 9.1 Command boundary — новые команды `AppService`

Расширяет Base Handbook §9.1 (`AppService` остаётся единственным местом секвенирования):

```rust
pub enum ZapretCommand {
    ImportFromClipboard { text: String, target_group: GroupId },
    ImportFromBat { bytes: Vec<u8>, filename: String, target_group: GroupId },
    CreateZapretGroup { name: String },
    Enable { id: ZapretStrategyId },              // деактивирует предыдущую активную, если была
    Disable,                                      // деактивирует текущую активную, движок → idle
    Test { id: ZapretStrategyId },                 // → OperationKind::ZapretTest
    Share { id: ZapretStrategyId },                 // -> zapret:// строка, кладётся в буфер платформенным clipboard.rs
    Edit { id: ZapretStrategyId, spec: ZapretStrategySpec },
    Duplicate { id: ZapretStrategyId },
    Delete { id: ZapretStrategyId },
    ExportGroup { group_id: GroupId },             // -> nekotui-export-<stamp>.json + .assets.json (§14.5)
}
```

Каждая команда — один `AppService::handle(ZapretCommand) -> Result<OperationId | ZapretStrategySummary, PublicError>`,
секвенирующий DB → runtime → platform → event ровно как существующие `Server`-команды. TUI/API не вызывают
`neko-store`/`neko-runtime::zapret` напрямую — то же правило Base Handbook §9.1, без исключений для zapret.

### 9.2 Optimistic revision policy (без отклонений)

`Edit` принимает `update_rev` вызывающей стороны; расхождение → `ErrorCode::StaleRevision`, тот же контракт, что
и у серверов (Base Handbook §9.2).

### 9.3 Семантика `Enable`/`Disable` (аналог Base Handbook §9.3 «Two-step Primary selection»)

В отличие от Primary (два нажатия Enter: выбор → подключение), `Enable` — одно действие, но с обязательным
**capability preflight**:

```text
Enable(id)
  1. load spec
  2. resolve current platform's ZapretEngineResolver → EngineCapabilities
  3. compute required PlatformMask bit for this OS/arch
  4. if spec.platforms lacks that bit:
       - RawRequired tier + bit missing → ErrorCode::ZapretCapabilityUnsupported (жёсткий отказ, не тихая деградация)
       - RawSupported tier + только MACOS_PROXY доступен → предупреждение в ответе (см. TUI §15.13), но продолжаем
  5. compile IR → engine-specific config
  6. supervisor.start(config) — при конфликте с активным TUN на Windows/Linux → ErrorCode::RuntimeConflict (§1 п.11)
  7. DB: zapret_set_active(Some(id)) в той же логической операции, что и запуск процесса
     (если запуск процесса упал — активная стратегия в БД не меняется; используется тот же
     "apply then persist on success" порядок, что Base Handbook §11.4 для runtime plan)
  8. Event::ZapretEngineChanged
```

**Явно НЕ реализуется**: автоматический молчаливый fallback с `RawRequired` на `proxy`-транспорт `zapretd`. Если
активная стратегия требует `fake`/`seqovl`/`hostfakesplit`, а доступен только `proxy`-транспорт (например,
`divert` не поднялся из-за конфликта pf) — `Enable` завершается ошибкой с точным указанием, какая техника не
покрывается, а не молча включает деградированный режим, который выглядит «работающим», но не даёт заявленного
обхода (прямое требование v5 §2.3: «не притворяться, что паритет достижим»).

### 9.4 Тестер — семантика и rate-limit

```rust
pub struct ZapretTestConfig {
    pub targets: Vec<TestTarget>,          // из хардкод-набора для MVP: youtube.com, discord.com/api, +2-3 домена
    pub min_interval_per_strategy: Duration,   // 60s — повторный Test той же стратегии раньше этого интервала
                                                // возвращает закэшированный TestOutcome, не новый network I/O
    pub jitter: Duration,                  // 0..=5s случайной задержки перед первым пробным соединением
}
```

`Test` — асинхронная `OperationKind::ZapretTest`, прогресс через `OperationProgress` (Base Handbook §9.1
контракт), не блокирует UI. Rate-limit **не** обходится повторным нажатием — `min_interval_per_strategy`
проверяется в `neko-runtime::zapret::tester`, не в UI (UI может лишь скрыть кнопку до истечения интервала как
UX-подсказку, но защита — на уровне сервиса).

### 9.5 Конфликт с независимо установленной копией `zapret-for-mac`

При старте `neko-runtime::zapret::engines::zapretd::probe()`:

```text
если существует /Library/LaunchDaemons/io.zapretmac.zapretd.plist ИЛИ отвечает
/var/run/zapret-mac.sock (чужой, не наш путь):
    → ZapretEngineInfo.foreign_install_detected = true
    → это НЕ ошибка и не блокирует наш supervisor (свои лейбл/сокет/анкор изолированы, §1 п.7)
    → UI показывает информационное предупреждение при первом обращении к zapret-каталогу в сессии
      ("обнаружена независимая установка zapret-for-mac; наш модуль работает независимо от неё")
```

Не реализуется: попытка остановить/переиспользовать чужую установку. Это осознанный non-goal (§2.3).

### 9.6 Error contract — новые `ErrorCode`

Расширяет Base Handbook §9.10:

```rust
ZapretCapabilityUnsupported,   // требуемая техника недоступна на текущей платформе/tier — Enable отказан
ZapretEngineUnavailable,       // движок не установлен/не собран для этой платформы/архитектуры
ZapretAssetMissing,            // ссылка на asset по SHA-256 не материализована локально и не найдена в pack
ZapretMutualExclusionTun,      // попытка включить raw-tier при активном TUN на Windows/Linux (§1 п.11)
```

Все четыре — не retryable по умолчанию (`retryable: false`), кроме `ZapretAssetMissing`, если ошибка возникла
из-за временной недоступности catalog-pack (тогда `retryable: true` с сообщением «обновите каталог стратегий»).

### 9.7 Deletion conflicts (аналог Base Handbook §9.9)

Удаление активной стратегии (`Delete` для `id`, где `zapret_engine_state.active_strategy_id == id`) сначала
выполняет неявный `Disable`, затем удаление — в одной логической операции, не двух отдельных, которые
пользователь может прервать между шагами (та же защита, что уже применяется для удаления Primary-сервера при
подключённом Primary — если такой паттерн уже есть в существующем `AppService`, переиспользовать его форму, не
изобретать новую).

---

## 10. Concurrency и event model

### 10.1 Владение (расширение Base Handbook §10.1)

`neko-runtime::zapret::supervisor` — один owner-actor per raw-tier engine slot (как Primary/TUN/AUX уже
независимо supervised в `coordinator.rs`, Base Handbook §11.1). Zapret-slot — **пятый**, не пересекается по
владению процессом ни с одним из четырёх существующих.

### 10.2 Каналы

```rust
// coordinator.rs, расширение существующего Command enum
enum Command {
    // ... существующие Apply/Stop ...
    ZapretApply { config: CompiledZapretConfig, reply: oneshot::Sender<Result<ZapretEngineSnapshot, PublicError>> },
    ZapretStop  { reply: oneshot::Sender<Result<ZapretEngineSnapshot, PublicError>> },
}
```

Та же очередь `RUNTIME_QUEUE = 64` (Base Handbook `coordinator.rs`, без отдельной новой константы — если
измеренная нагрузка когда-либо потребует отдельной очереди для zapret-команд, это отдельный ADR с замерами, не
предположение на старте).

### 10.3 Health-poll

Существующий `health.tick()` (интервал 500ms, `coordinator.rs`) расширяется: для `RawEngine::Zapretd` health —
это активный запрос `status` по ctl-сокету (не пассивное наблюдение за exit-кодом, как для `winws`/`nfqws`), но
интервал и место в event loop — то же самое, никакой отдельный таймер не заводится.

### 10.4 События (уже определены в §6.2 через `neko-domain::event`, здесь — семантика доставки)

```rust
// neko-domain::event, добавление к Event enum
ZapretStrategyChanged { id: ZapretStrategyId, update_rev: u64, outcome: Option<TestOutcome> },
ZapretEngineChanged { snapshot: ZapretEngineSnapshot },
```

`ZapretStrategyChanged` — точечный патч (аналог `ServerPatched`), не инвалидация всего каталога, для случая
«тест завершился» — тот же O(1)-патч принцип, что Base Handbook §8.1 «Patch flow». `ZapretEngineChanged` —
аналог `RuntimeChanged`, снимок состояния движка целиком (он один на машину, снимок маленький).

### 10.5 Отмена

`Test`-операция отменяема через существующий `OperationId`-based cancellation (Base Handbook §10.4), тот же
`CancellationToken`-паттерн. `Enable`/`Disable` не отменяемы посреди выполнения (они короткие: compile + spawn/kill,
не сетевой I/O) — как и `RuntimeApply` для sing-box сегодня.

---

## 11. Runtime architecture — три raw-tier движка

### 11.1 Пятая плоскость

```text
Primary | privileged TUN sidecar | AUX | System proxy | Zapret raw-tier   ← НОВОЕ
```

Zapret raw-tier — supervised процесс/демон, не зависящий от Primary/TUN/AUX по владению сокетом/портом (WinDivert/
NFQUEUE/pf работают на уровне пакетов ниже уровня, на котором существует понятие «прокси-порт»). Единственная
связь — mutual exclusion с TUN (§1 п.11, §9.3 шаг 6).

### 11.2 Компилятор (`neko-runtime::zapret::compiler`)

```rust
pub struct CompileError { pub incompatible: Vec<IncompatibleField> }
pub struct IncompatibleField { pub profile: String, pub op: String, pub reason: String }

pub fn compile(spec: &ZapretStrategySpec, target: CompileTarget) -> Result<CompiledZapretConfig, CompileError>;

pub enum CompileTarget { WinwsArgv, NfqwsArgv, ZapretdToml }

pub enum CompiledZapretConfig {
    Argv(Vec<OsString>),
    Toml(String),   // готовый TOML-файл, компилятор не пишет файл на диск сам — это задача supervisor'а
}
```

Компилятор — чистая функция, без I/O (Base Handbook-стиль: как `neko-runtime::singbox::compiler::compile_plan`).
Возвращает **все** несовместимости сразу (`Vec<IncompatibleField>`), не первую найденную — вызывающая сторона
(`Enable`, §9.3) решает, отказывать или предупреждать, компилятор только сообщает факты.

### 11.3 `ZapretEngineResolver`/`Info`/`Capabilities` — зеркалирование `SingBoxResolver`

```rust
// neko-runtime::zapret::capabilities — структурно идентично singbox::capabilities.rs
pub struct ZapretEngineInfo {
    pub kind: RawEngineKind,
    pub path: PathBuf,           // путь к vendored бинарю/демону
    pub version: String,
    pub available: bool,
    pub unavailable_reason: Option<String>,   // "wrong architecture", "not installed", "unsigned driver missing"
}

pub struct ZapretEngineResolver { pub install_root: PathBuf }
impl ZapretEngineResolver {
    pub fn resolve(&self, kind: RawEngineKind) -> Result<ZapretEngineInfo, PublicError>;
    pub fn probe_all(&self) -> Vec<ZapretEngineInfo>;   // используется в §5.1 старте
}
```

Реализация `resolve()` для каждого `kind` использует ровно тот же паттерн поиска бинаря, что
`SingBoxResolver::resolve` (bundled path → env override в dev-режиме → явная ошибка в release), включая
`std::fs::canonicalize` перед возвратом абсолютного пути (та же защита от относительных путей, что уже есть).

### 11.4 Supervisor — единый контракт для трёх движков

```rust
#[async_trait::async_trait] // либо ручной trait object без макроса — решает исполнитель по месту, не архитектурное решение
pub trait ZapretEngineSupervisor: Send {
    async fn start(&mut self, config: CompiledZapretConfig) -> Result<(), PublicError>;
    async fn stop(&mut self) -> Result<(), PublicError>;
    async fn health(&mut self) -> ZapretEngineHealth;
}

pub enum ZapretEngineHealth { Running, Degraded { reason: String }, Stopped, Failed { error: PublicError } }
```

- `engines::winws`/`engines::nfqws` реализуют `start`/`stop` через `tokio::process::Command` + argv из
  `CompiledZapretConfig::Argv`, `health` — через exit-status polling (тот же механизм, что уже используется для
  sing-box в `supervisor.rs`).
- `engines::zapretd` реализует `start` как «записать TOML файл на диск (путь: `ZapretSystemPaths::strategy_file()`,
  §12.3) + отправить `use <path>` по ctl-сокету», `stop` — «отправить `stop` по ctl-сокету», `health` — активный
  `status`-запрос. Сам launchd-job уже должен быть установлен (§12.3) до первого `start` — установка job'а не
  часть `start()`, это отдельная одноразовая операция (`nekotui doctor --repair`/первый запуск мастера, §16.5).

### 11.5 `zapret::ctl` — JSON-lines протокол-клиент (macOS)

```rust
pub struct ZapretCtlClient { socket_path: PathBuf, timeout: Duration }
impl ZapretCtlClient {
    pub async fn version(&self) -> Result<String, PublicError>;
    pub async fn status(&self) -> Result<ZapretdStatus, PublicError>;
    pub async fn use_strategy(&self, toml_path: &Path) -> Result<(), PublicError>;
    pub async fn stop(&self) -> Result<(), PublicError>;
    pub async fn caps(&self) -> Result<ZapretdCaps, PublicError>;
}
```

Реализация: `tokio::net::UnixStream` + построчный `AsyncBufReadExt::read_line` + `serde_json`, ровно один запрос
на соединение (клиент открывает новое соединение на каждый вызов — тот же stateless-паттерн, что у самого
`internal/ctl/client.go` апстрима, воспроизводится намеренно, не изобретается заново). Каждый вызов проверяет
`version()` перед первым `use_strategy`/`status` в рамках новой сессии supervisor'а и сверяет с пином из
`upstream/zapret-macos.toml` (§22.1) — расхождение → `ZapretEngineHealth::Degraded` с явным сообщением о
несовпадении версии, не тихая работа с потенциально несовместимым протоколом.

### 11.6 `neko-runtime::zapret::proxy` (заглушка, §1 п.6)

```rust
/// Not implemented in MVP. See handbook §2.2/§9.3 — Enable() never selects this backend
/// while CapabilityTier::ProxyOnly strategies do not exist in the shipped catalog.
pub struct ProxyEngineSupervisor;
impl ZapretEngineSupervisor for ProxyEngineSupervisor {
    async fn start(&mut self, _: CompiledZapretConfig) -> Result<(), PublicError> {
        Err(PublicError::new(ErrorCode::ZapretEngineUnavailable, "proxy-tier engine is not implemented yet"))
    }
    // stop/health аналогично
}
```

Модуль существует и компилируется с первого дня, чтобы `CompileTarget`/`RawEngineKind` уже сегодня учитывали
будущий четвёртый вариант без миграции enum'ов позже (форма готова, реализация — нет).

---

## 12. Platform-specific layer

### 12.1 Общий контракт (расширение Base Handbook §12.1)

`neko-platform` остаётся единственным местом, принимающим решения об OS-привилегиях. Ничего в `neko-runtime`
не проверяет `cfg!(target_os)` для решения «нужны ли права» — только «какой вариант конфигурации собрать»
(аргументы vs TOML). Разница уровня привилегий инкапсулирована в `neko-platform::elevation`/`zapret_daemon`.

### 12.2 Linux

- Vendored `nfqws`, собранный `xtask` из зафиксированного тега `zapret1` (`upstream/zapret-linux.toml`).
- Привилегии: **буквально переиспользуется** механизм ADR-0014 (`prepare_linux_tun_capability_binary`-паттерн) —
  приватная копия `nfqws` под `runtime_dir`, `setcap cap_net_admin,cap_net_raw=ep`, повторное использование копии,
  пока штамп источника (путь/размер/mtime) не изменился. Не пишется новая функция с нуля — расширяется
  существующая (параметризуется по бинарю, а не хардкодит сингбокс-путь, если она была хардкожена; если нет —
  вызывается как есть с другим `binary`/`config` аргументом).
- `neko-platform::elevation::zapret_engine_run_command(engine: RawEngineKind, argv_config: &Path, runtime_dir: &Path)`
  — новая функция, Linux-ветка отражает `tun_command()` (§ выше в elevation.rs), Windows/macOS-ветки — см. ниже.
- Side effects: nft-таблица/цепочка, номер очереди — записываются в side-effect manifest (аналог `runtime_journal`
  таблицы, переиспользуется `zapret_engine_state` §7.1, поле `status`/`last_error` покрывает диагностику;
  отдельной nft-manifest-таблицы не заводится в MVP — если понадобится точный откат конкретных nft-правил при
  crash recovery сверх того, что делает сам `nfqws --daemon`/скрипт очистки, это отдельный тикет post-MVP).

### 12.3 macOS

**Ключевое архитектурное отличие от Linux/Windows:** `zapretd` — не sidecar-процесс, а системный демон
(LaunchDaemon, root, между сессиями), поэтому он **не** управляется существующим `service.rs` (тот файл — про
user-level `LaunchAgent` для `nekotuid`, другой класс привилегий). Заводится новый модуль:

```rust
// neko-platform::zapret_daemon
pub struct ZapretSystemPaths {
    pub data_dir: PathBuf,      // /Library/Application Support/NekoTUI-Zapret
    pub socket_path: PathBuf,   // /var/run/nekotui-zapretd.sock
    pub plist_path: PathBuf,    // /Library/LaunchDaemons/dev.nekotui.zapretd.plist
    pub label: &'static str,    // "dev.nekotui.zapretd"
    pub anchor: &'static str,   // "nekotui-zapret" — передаётся zapretd как --anchor при install
}
impl ZapretSystemPaths {
    pub fn resolve() -> Self { /* константы §1 п.7, не читает окружение пользователя — системные пути фиксированы */ }
    pub fn strategy_file(&self) -> PathBuf { self.data_dir.join("active-strategy.toml") }
}

pub enum DaemonStatus { NotInstalled, Installed { running: bool } }
pub fn status(paths: &ZapretSystemPaths) -> DaemonStatus;
pub fn install(zapretd_binary: &Path, paths: &ZapretSystemPaths) -> Result<(), PublicError>;   // требует elevation
pub fn uninstall(paths: &ZapretSystemPaths) -> Result<(), PublicError>;                          // требует elevation
```

`install()` вызывается через `neko-platform::elevation::zapret_engine_install_command()` (новая функция,
аналог `tun_command()`, но одноразовая, не «на каждый TUN-старт»): генерирует plist со **своими** Label/Program-
Arguments (`--data <data_dir> --socket <socket_path> --anchor <anchor>`, следуя точной команде из
`packaging/README.md` апстрима, но с нашими путями), запускает через `sudo -A`/`launchctl bootstrap system` —
переиспользуется существующий askpass-механизм ADR-0014 macOS-ветки (не пишется новый способ спросить пароль).
После установки job живёт до явного `uninstall()`/деинсталляции продукта — не привязан к времени жизни
`nekotui`/`nekotuid` процесса, в отличие от TUN sidecar.

**Foreign install detection** — §9.5, реализуется в этом же модуле (`fn foreign_install_detected() -> bool`,
проверяет пути апстрима, не наши).

### 12.4 Windows

- Vendored `winws.exe` + `WinDivert.dll`/`WinDivert64.sys` + `cygwin1.dll` — **не собираются нашей CI**, а
  фетчатся как pinned release-asset (§1 п.2 обоснование, §22.1 детали).
- WinDivert требует Administrator на всё время работы процесса (v4, без изменений) — `winws.exe` запускается как
  privileged sidecar-процесс, тем же общим шаблоном, что и TUN на Windows (Base Handbook §12.6, «per-session
  elevated helper... named pipe с ACL текущего SID»), не системным сервисом (в отличие от macOS-варианта, потому
  что WinDivert driver сам по себе устанавливается один раз как kernel driver/service через `sc.exe`/встроенный
  инсталлятор driver'а из архива Flowseal — это одноразовая привилегированная установка, а сам `winws.exe`
  процесс — sidecar, поднимаемый и опускаемый вместе с активацией стратегии, ровно как TUN sidecar).
- `neko-platform::elevation::zapret_engine_run_command` Windows-ветка отражает существующую Windows TUN-ветку
  `tun_command()` (named pipe/`nekotui-win-helper`-паттерн, Base Handbook §12.6) один в один, с заменой
  бинаря/argv на `winws.exe`+сгенерированный `argv`.
- Windows ARM64: `resolve()` возвращает `available: false, unavailable_reason: "no signed WinDivert driver for ARM64"`
  — не пытается запустить, `Enable` для `RawRequired`-стратегий на этой архитектуре сразу
  `ZapretEngineUnavailable` (§9.3 шаг 4).

### 12.5 Clipboard (расширение Base Handbook §12.7)

Никаких изменений в самом clipboard-механизме — `Share`-команда (§9.1) использует существующий
`neko-platform::clipboard::set_text`, только с содержимым `zapret://...` вместо `vless://...`.

---

## 13. Local API и daemon protocol

### 13.1 Новые endpoints (расширение Base Handbook §13.3)

```text
GET    /v1/zapret/capabilities                 -> ZapretEngineInfo[] (probe_all результат, §11.3)
GET    /v1/zapret/groups/{group_id}/strategies -> ZapretStrategySummary[]
GET    /v1/zapret/strategies/{id}              -> ZapretStrategySpec
POST   /v1/zapret/strategies/import            { text | bat_base64, target_group } -> ZapretStrategySummary
POST   /v1/zapret/strategies/{id}/enable       -> OperationId
POST   /v1/zapret/strategies/disable           -> OperationId
POST   /v1/zapret/strategies/{id}/test         -> OperationId
GET    /v1/zapret/strategies/{id}/share        -> { "uri": "zapret://..." }
PUT    /v1/zapret/strategies/{id}              { spec, update_rev } -> ZapretStrategySummary
POST   /v1/zapret/strategies/{id}/duplicate    -> ZapretStrategySummary
DELETE /v1/zapret/strategies/{id}
POST   /v1/zapret/groups                       { name: string, kind: "zapret" } -> GroupSummary
```

Все endpoint'ы следуют существующим правилам Base Handbook §13 (discovery/auth без изменений — тот же
loopback-токен; snapshot rules §13.4 без изменений — `GET .../strategies` не включает `ir_json`, только summary
поля, зеркалируя правило «summary query не селектит spec_json», §7.4).

### 13.2 SSE

`Event::ZapretStrategyChanged`/`Event::ZapretEngineChanged` (§10.4) идут в тот же SSE-стрим, что и остальные
события (Base Handbook §13.6) — не заводится отдельный stream/endpoint для zapret-событий.

---

## 14. Import/parser foundation

### 14.1 Pipeline (расширение Base Handbook §14.1)

```text
буфер обмена / файл .bat
  → neko-import::detector: распознать zapret:// (префикс) или .bat (расширение файла, если путь известен)
  → neko-import::zapret::codec::decode | neko-import::zapret::batconv::convert
  → ZapretStrategySpec (валидированный: все Technique типизированы или явно Unknown, все AssetRef разрешены
     или зарегистрированы как "требуется материализация")
  → AppService::handle(ZapretCommand::ImportFromClipboard/ImportFromBat)
```

### 14.2 `.bat`-конвертер (`neko-import::zapret::batconv`) — собственная реализация

Не переиспользует Go `cmd/batconv` апстрима как зависимость (это Go-бинарь, не Rust-библиотека) — переиспользует
только его задокументированные **правила** конвертации (какой флаг `.bat` в какое поле `Technique`/`FilterSet`
превращается) как эталон для сверки в golden-тестах (§1 п.10). Конвертер строгий: неизвестный флаг → ошибка
конвертации с точным указанием файла/строки/флага, не молчаливый пропуск (то же правило строгости, что у
апстримного `batconv`, «anything unrecognised is an error», реализуется независимо, а не через прямую портацию
Go-кода).

### 14.3 Content-addressed asset store (`neko-import::zapret::assets`)

```rust
pub fn materialize(catalog_dir: &Path, bytes: &[u8], name: &str) -> AssetRef;   // пишет по sha256, идемпотентно
pub fn resolve(catalog_dir: &Path, asset: &AssetRef) -> Result<PathBuf, PublicError>;  // ZapretAssetMissing если нет
pub fn verify(catalog_dir: &Path, asset: &AssetRef) -> Result<(), PublicError>;        // sha256 пересчитывается перед КАЖДЫМ Enable, не только при импорте
```

`verify()` вызывается компилятором (§11.2) непосредственно перед `Enable` — не только один раз при импорте.
Это защита от повреждения/подмены файла на диске между импортом и активацией (v4 §6.6, «hash-verify перед каждым
запуском»), не ослабляется этим документом.

### 14.4 Импорт папки (`strategies/`+`lists/`+`fakes/`) — deferred, §2.2

Модуль `neko-import::zapret::folder` **не реализуется в MVP**. Место в дереве зарезервировано (упоминается
здесь, чтобы будущая реализация не изобретала новое имя модуля/расположение): при реализации — детектирует
структуру `<dir>/strategies/*.toml|*.json`+`<dir>/lists/*.txt`+`<dir>/fakes/*.bin` и материализует через тот же
`assets::materialize`, что и обычный импорт.

### 14.5 Экспорт

`neko-import::export::zapret_share_uri(spec) -> String` — единственная строка `zapret://...`. Групповой экспорт
(`nekotui-export-<stamp>.json` + `.assets.json`) реализуется как расширение существующего `neko-import::export`
пути для групп: для `GroupKind::Zapret`-групп сериализуются `CatalogItemKind::Zapret`-элементы вместо `Server`;
нестандартные (не входящие в catalog-pack, §20.5) ассеты выгружаются в companion-файл `*.assets.json` с
`{sha256, name, data_base64}` записями — как зафиксировано в v5 §8.2, без изменений здесь.

---

## 15. UI foundation и interaction model

### 15.1 Каталог: бейдж и колонки

Таблица каталога (Base Handbook §15.4/15.5, virtualized table) для `GroupKind::Zapret`-группы использует **другой
набор колонок**, не `latency_ms`/`speed_down_mbps`/`speed_up_mbps` (эти поля не существуют у `ZapretStrategySummary`):

| Колонка | Источник | Примечание |
|---|---|---|
| Имя | `name` | как у серверов |
| ZAPRET-бейдж | константа | тот же визуальный слот, что «протокол» у серверов (`VLESS`/`SS`/...), значение всегда `ZAPRET` |
| Tier | `tier` | `PROXY`/`RAW-OK`/`RAW-REQ` — короткие метки |
| Платформы | `platforms` | иконки/буквы для W/L/M(divert)/M(proxy), серым — недоступные на этой машине |
| Статус | `test_outcome` + `active` | активная стратегия — отдельный маркер строки, как Primary-маркер у серверов (§15.6-аналог) |

Переключение между «сервер-колонками» и «zapret-колонками» — по `GroupKind` активной группы, не per-row (группа
целиком одного типа, §1 п.4) — рендер-код таблицы получает один `enum ColumnSet { Server, Zapret }`, выбранный
один раз при смене активной группы, не на каждую строку.

### 15.2 Хоткеи (расширение Base Handbook §15.12)

Новые действия для строки типа `Zapret` (недоступны/no-op для строк типа `Server`, и наоборот):

| Клавиша | Действие | Соответствует |
|---|---|---|
| `Enter` | `Enable` (одно нажатие, не два, §9.3) | — |
| `Backspace`/`Delete-hold`? — используется свободная от существующей раскладки клавиша `x` | `Disable` активной стратегии | новая, не конфликтует с существующими байндингами (проверить `?`-справку перед финальным выбором клавиши на этапе реализации — список должен быть свободен на момент Bootstrap Z5) |
| `t` | `Test` | переиспользует существующую семантику "test" клавиши, но роутится на `ZapretCommand::Test`, не `LatencyTest`, по типу строки под курсором |
| `y` (share/yank) | `Share` → буфер обмена | аналог существующего "скопировать ссылку" действия для серверов |
| `e` | `Edit` (открывает модалку §15.3) | |
| `c` (copy/duplicate) | `Duplicate` | |
| `D` | `Delete` | та же клавиша, что уже удаляет сервер — поведение зависит от типа строки под курсором, не новый байнд |
| `p` | Import (paste) | **та же клавиша**, что уже вставляет `vless://` и т.п. — детектор (§14.1) сам определяет, что это `zapret://`/`.bat`, пользователь не выбирает тип импорта вручную |

Явное решение: не вводить отдельный "режим" каталога, который нужно переключать вручную — принадлежность
строки к `Server`/`Zapret` определяется данными (`CatalogItemKind`), хоткей-обработчик читает тип строки под
курсором и роутит в соответствующую команду. Это устраняет необходимость в дополнительном UI-состоянии
"текущий режим таблицы".

### 15.3 Модалки (расширение Base Handbook §15.13)

- **Capability warning modal** — показывается перед `Enable`, если preflight (§9.3 шаг 4) вернул предупреждение
  (не жёсткий отказ): «эта стратегия использует hostfakesplit, на macOS доступен только proxy-транспорт — техника
  будет пропущена». Подтверждение — явное нажатие, не default-yes.
- **Edit modal** — форма редактирования `ZapretStrategySpec` на уровне `ZapretProfile`/`Technique`-списка,
  переиспользует существующий form-виджет паттерн TUI (тот же класс компонента, что редактирование
  `SplitRule`/профиля, а не новый виджет-фреймворк).
- **Create Zapret group modal** — минимальная форма (только имя), `kind` фиксирован как `Zapret`, не выбирается
  пользователем (создание zapret-группы — отдельный пункт меню/хоткей от создания обычной группы).

### 15.4 UI golden contract (Base Handbook §15.14, без отклонений)

Новые голден-снапшоты рендера добавляются для: пустой zapret-группы, группы с активной стратегией, строки с
capability-предупреждением — тем же механизмом, что существующие голден-тесты `neko-tui`.

---

## 16. Diagnostics, logging, failure visibility

### 16.1 `tracing`-политика (без отклонений от Base Handbook §16.1)

Новые spans: `zapret.compile`, `zapret.engine.start`/`.stop`/`.health`, `zapret.ctl.<command>` (macOS), `zapret.test`.
Поля — `strategy_id`, `engine`, `platform` — не логируются: содержимое `ir_json`/argv целиком (может содержать
путь к конкретным доменам из hostlist пользователя — не секрет, но избыточно для обычного log level; полный
argv/TOML доступен по явному запросу диагностики, не в стандартном логе).

### 16.2 Diagnostic counters (расширение Base Handbook §16.4)

- `zapret_engine_restarts_total` (по `engine`-лейблу)
- `zapret_test_rate_limited_total` — сколько раз `Test` был подавлен `min_interval_per_strategy` (§9.4) —
  видимость того, что защита реально работает, не просто существует в коде.
- `zapret_asset_verify_failures_total` — несовпадение sha256 при `verify()` (§14.3) — сигнал повреждения/подмены.

### 16.3 `nekotui doctor` — новые проверки (расширение Base Handbook §16.5)

```text
[zapret] engine availability          — per-platform resolve() результат
[zapret] macOS daemon installed       — status() из §12.3, отдельно от "running"
[zapret] macOS foreign install        — предупреждение, не ошибка (§9.5)
[zapret] active strategy consistency  — zapret_engine_state.active_strategy_id существует в zapret_strategies
[zapret] asset store integrity        — выборочная (не полная — потенциально сотни файлов) sha256-проверка
                                         N последних использованных ассетов
--repair:
  - переустановить наш launchd-job, если он отсутствует, но ожидался (macOS)
  - восстановить setcap-копию nfqws, если истёк штамп источника (Linux, тот же паттерн, что уже есть для TUN)
  - НЕ трогает чужую (foreign) установку zapret-for-mac
```

### 16.4 Panic/crash handling (без отклонений от Base Handbook §16.6)

Падение `neko-runtime::zapret::supervisor`-actor'а не должно приводить к падению всего `coordinator`-actor'а —
тот же изоляционный принцип, что уже действует для Primary/TUN/AUX (каждый — независимый supervised юнит).

---

## 17. Config foundation

`config-v1.json` (Base Handbook §17.1) получает один новый опциональный блок:

```json
{
  "zapret": {
    "preferred_engine_override": null,   // null | "winws" | "nfqws" | "zapretd" — dev-override, аналог NEKOTUI_SING_BOX
    "test_targets_override": null        // null | string[] — для внутреннего тестирования против нестандартных доменов
  }
}
```

Оба поля — `null` по умолчанию, не отображаются в обычном UI-редакторе конфига (dev/advanced-only, тот же класс,
что уже существующие env-override поля Base Handbook §17.2).

---

## 18. Build/dev tooling и `just`-рецепты

Расширение существующего `justfile` (не замена):

```just
zapret-engines: sing-box xray
    cargo run -p xtask --locked -- zapret-engine --target linux
    cargo run -p xtask --locked -- zapret-engine --target windows
    cargo run -p xtask --locked -- zapret-engine --target macos

zapret-engine-linux:
    cargo run -p xtask --locked -- zapret-engine --target linux

zapret-engine-windows:
    cargo run -p xtask --locked -- zapret-engine --target windows

zapret-engine-macos:
    cargo run -p xtask --locked -- zapret-engine --target macos

test-zapret:
    cargo test -p neko-runtime --locked zapret::
    cargo test -p neko-import --locked zapret::
    cargo test -p neko-store --locked zapret::

test-zapret-golden:
    cargo test -p neko-runtime --locked zapret::compiler:: -- --include-ignored

zapret-golden-refresh:
    # Перегенерирует нормализованные .bat/.toml фикстуры из зафиксированных upstream-тегов.
    # Ручной запуск при обновлении пина Flowseal/zapret-for-mac, не часть обычного test-запуска.
    cargo run -p xtask --locked -- zapret-refresh-fixtures
```

`run`/`dev`/`upstreams`-рецепты (существующие) **не** дополняются `zapret-engines` по умолчанию — сборка
zapret-движков не нужна для обычной разработки не-zapret функциональности, включение в `just upstreams` замедлило
бы каждый `just dev` для всех, кто не работает над этой фичей прямо сейчас. Явный, отдельный рецепт — осознанный
выбор в пользу быстрого обычного dev-цикла.

### 18.1 `xtask` — новая подкоманда

```rust
enum Command {
    // ... существующие SingBox/Xray/GeneratePerf/Package/UpstreamCheck ...
    ZapretEngine { target: ZapretTarget },       // Linux | Windows | MacOS
    ZapretRefreshFixtures,
}
```

`ZapretEngine{Linux}`/`{MacOS}` — build-from-source (вызов `cc`/`make` и `go build` соответственно, через
`std::process::Command`, тем же стилем, что уже используется в `xtask` для прочих shell-вызовов).
`ZapretEngine{Windows}` — `fetch_upstream`-подобная функция (переиспользует существующую генерику для скачивания
+ проверки SHA-256 релизного ассета, параметризованную `upstream/zapret-windows.toml`, не пишется новый механизм
скачивания с нуля).

---

## 19. Test architecture

Расширение Base Handbook §19 (test pyramid не меняется, добавляются zapret-специфичные слои):

| Слой | Что покрывает | Where |
|---|---|---|
| Unit/invariant | `Technique`/`FilterSet` (де)сериализация, `CapabilityMask` вычисление из техник | `neko-domain::zapret` |
| Store | `zapret_strategies` CRUD, `idx_zapret_strategies_one_active` constraint, summary не селектит `ir_json` | `neko-store::zapret` (§7.4-аналог) |
| Parser/golden | `.bat` → IR против нормализованных фикстур Flowseal; IR → TOML против опубликованных `zapret-for-mac` TOML (§1 п.10) | `neko-import::zapret`, `neko-runtime::zapret::compiler` |
| Codec round-trip | `zapret://` encode → decode → тот же IR (включая случай с дублирующимися опциями, forward-compat `Unknown`) | `neko-import::zapret::codec` |
| Runtime (за флагом) | реальный `nfqws`/`zapretd` старт/стоп на CI-раннере с нужными правами против локального TLS-сервера | `neko-runtime::zapret` (Base Handbook §19.5-аналог) |
| API parity | `/v1/zapret/*` контракт стабилен между embedded/daemon режимами | `neko-api` (Base Handbook §19.6) |
| TUI golden | новые снапшоты §15.4 | `neko-tui` |
| Native (manual) | реальный обход DPI на живых машинах — вне автоматического CI (Base Handbook §19.9) | manual release matrix (§20.9) |

Golden-фикстуры (`.bat` и `.toml`) коммитятся в репозиторий как тестовые данные с явным указанием исходного тега
в комментарии файла — не тянутся из сети во время `cargo test`, только во время `just zapret-golden-refresh`
(ручной, редкий рецепт, §18).

---

## 20. Packaging и release

### 20.1 Bundle layout (расширение Base Handbook §20.2)

```text
<install root>/
├── bin/
│   ├── sing-box[.exe]
│   ├── xray[.exe]
│   ├── winws.exe            # Windows only
│   ├── WinDivert.dll        # Windows only
│   ├── WinDivert64.sys      # Windows only
│   ├── cygwin1.dll          # Windows only
│   ├── nfqws                # Linux only
│   └── zapretd, zaprctl     # macOS only
├── zapret-catalog/
│   ├── strategies/          # наши сконвертированные IR-стратегии (JSON), не TOML
│   ├── assets/<hex-sha256>  # content-addressed hostlist/.bin, версионируемый catalog-pack (v5 §8.4)
│   └── catalog.version
└── ... (остальное без изменений)
```

### 20.2 Vendoring/pin файлы

`upstream/zapret-linux.toml`, `upstream/zapret-windows.toml`, `upstream/zapret-macos.toml` — формат зеркалит
`upstream/sing-box.toml`/`upstream/xray.toml` (пин тега/коммита, ожидаемые SHA-256, целевые триплеты).

### 20.3 SBOM/`THIRD_PARTY_NOTICES` (расширение Base Handbook §20, дополнение v4/v5 §9)

Добавляются записи: `zapret1` (MIT, bol-van), `zapret-discord-youtube`/Flowseal-каталог (MIT), `WinDivert`
(LGPL-3.0-or-later | GPL-2.0), `cygwin1.dll` (LGPL + linking exception), `zapret-for-mac` (MIT, Egor Kulishov),
`github.com/BurntSushi/toml` (MIT), `golang.org/x/sys` (BSD-3-Clause). Реализация — расширение существующего
генератора notices (если он есть в `xtask`/`scripts`) новым списком записей, не новый генератор.

### 20.4 Собственное зеркало

CI хранит зеркало зафиксированных тегов `zapret1`/`Flowseal/zapret-discord-youtube`/`naladwepo/zapret-for-mac` —
реализуется как git submodule или отдельный internal mirror-repo (решение по конкретному механизму — на
усмотрение инфраструктурной части команды, не архитектурное решение этого документа; требование — мирroring
должен существовать до Bootstrap Z3, не после).

### 20.5 Обновление

Три независимых канала (v5 §9, без изменений): движки (редко, с релизом), IR-каталог стратегий (часто),
asset catalog-pack (синхронизирован с каталогом, физически отдельный архив).

---

## 21. CI/CD

Расширение существующих workflow-файлов (новые файлы не заводятся — минимизация количества мест конфигурации):

- **`ci.yml`** (`verify` job): добавить `just test-zapret` в шаг `cargo test` (Linux-раннер, юнит+store+codec+
  golden-тесты, ничего требующего root).
- **`extended.yml`** (`supply-chain-and-upstreams` job): добавить `just zapret-engines` + проверку SHA-256 пинов
  трёх новых `upstream/zapret-*.toml`.
- **`native.yml`** (`native` matrix): добавить шаг «zapret runtime smoke» на существующих Linux x86_64/arm64 и
  macOS Apple Silicon раннерах (за флагом, требует `CAP_NET_ADMIN`/`sudo` — то же ограничение, что уже действует
  для существующих native TUN-тестов этого workflow); Windows/macOS Intel/Linux без root — шаг пропускается
  (`resolve()` вернёт `unavailable`, тест на это и проверяет).
- **`release.yml`**: шаг vendoring трёх движков добавляется в `preflight`/платформенные джобы аналогично
  существующим `sing-box`/`xray` шагам.

Все workflows остаются `workflow_dispatch`-only (без изменений философии — CI не гоняется автоматически на
каждый push, ручной запуск перед мержем/релизом, Base Handbook §21 без отклонений).

---

## 22. Upstream strategy

### 22.1 Три независимых апстрима, три разных режима вендоринга

| Апстрим | Режим | Почему |
|---|---|---|
| `bol-van/zapret` (source), `Flowseal/zapret-discord-youtube` (release `bin/`) | Windows: **fetch pinned release asset** (`winws.exe`+WinDivert+cygwin1.dll), SHA-256 pin | Кросс-сборка через cygwin не оправдана для команды 1–2 человека (§1 п.2) |
| `bol-van/zapret` (source, `nfq/`) | Linux: **build from source** в CI из зафиксированного тега | Тривиально на Linux-раннере (`make`/`gcc` уже есть), даёт supply-chain контроль дёшево |
| `naladwepo/zapret-for-mac` (source) | macOS: **build from source** в CI (`go build`, `CGO_ENABLED=0`) из зафиксированного тега | Тривиально документировано апстримом, Go toolchain на CI-раннере — стандартный шаг |
| `Flowseal/zapret-discord-youtube` (стратегии `.bat`, hostlist, `.bin`) | Наш собственный конвертер (§14.2), не апстримный `batconv`-бинарь | Не тянем Go-зависимость в Rust-пайплайн ради одной разовой конвертации; фикстуры коммитятся |

### 22.2 Политика обновления пинов

Обновление любого из трёх engine-пинов — отдельный PR, не bundled с фича-работой, обязательно прогоняет
`just zapret-golden-refresh` + полный `test-zapret`/native smoke до мержа. Governance-риск `zapret-for-mac`
(v5 §10 риск №1) означает: если апстрим не отвечает на issues/не публикует релизы > 6 месяцев, следующий шаг —
не автоматический форк, а явное решение команды (продолжать пин последней рабочей версии / начать поддерживать
собственный форк) — фиксируется как пункт для будущего ADR, не решается заранее.

---

## 23. Security rules (дополнение к Base Handbook §23)

- **Unsafe/FFI (§23.6 Base Handbook, ужесточение для zapret):** ни один новый файл в `neko-runtime::zapret`/
  `neko-platform::zapret_daemon` не содержит `unsafe` — вся низкоуровневая работа с пакетами делегирована
  vendored движкам (§25.1, правило, которое MUST NOT нарушаться без ADR).
- **Command execution (§23.4):** argv для `winws`/`nfqws` строится из типизированных полей `CompiledZapretConfig::Argv`,
  никогда из конкатенации строк/шаблонов с пользовательским вводом; TOML для `zapretd` пишется через `toml`-крейт
  сериализацию структуры, не строковую интерполяцию.
- **Local API (§23.5):** `/v1/zapret/strategies/import` принимает произвольный текст/байты от локального
  аутентифицированного клиента — тот же trust boundary, что уже принят для остального API (loopback + токен),
  не новый.
- **Asset materialization:** путь материализации ассета всегда `<catalog_dir>/assets/<hex(sha256)>` — имя файла
  из данных пользователя (`AssetRef.name`) никогда не используется как часть файловой системы пути (защита от
  path traversal через имя, которое приходит из внешнего `.bat`/`zapret://`).

---

## 24. Implementation milestones и exit-критерии

Соответствуют Bootstrap Z0-Z6 (§4) — здесь только exit-критерии верхнего уровня, детальные — в §4 при каждом шаге.

- **MZ0** (после Z0-Z1): домен+хранилище+кодек+конвертер работают программно, без runtime/UI.
- **MZ1** (после Z2-Z3): Linux — первый живой end-to-end путь (импорт → каталог → Enable → реальный `nfqws`).
- **MZ2** (после Z4): macOS — второй живой путь через `zapretd`.
- **MZ3** (после Z5): Windows живой путь + полный TUI/API поверх всех трёх.
- **MZ4** (после Z6): packaging/release-hardening, готово к тому же релизному циклу, что и остальной продукт.

---

## 25. Архитектурные правила, которые нельзя нарушать без ADR

Дополняет список Base Handbook §25.1 теми же по духу, но zapret-специфичными пунктами:

1. **Ни один raw-tier движок (`winws`/`nfqws`/`zapretd`) не переписывается на Rust** без отдельного ADR,
   содержащего измеренное свидетельство, что апстрим заброшен (§22.2) и что альтернативы (продолжать пин /
   финансировать апстрим) рассмотрены и отклонены.
2. **`unsafe_code = "forbid"` не ослабляется** ради zapret-кода нигде в существующих крейтах workspace. Если
   когда-либо потребуется низкоуровневый код (сырые сокеты, ioctl) — он выносится в новый, отдельно
   аудируемый крейт вне workspace-lints, с отдельным ADR, обосновывающим, почему vendored-движок для этого
   случая не подошёл.
3. **Ровно одна активная zapret-стратегия на машину** (§7.1 `idx_zapret_strategies_one_active`) — снятие этого
   ограничения (поддержка нескольких одновременно активных raw-tier движков) требует ADR с обоснованием
   конкретного продуктового сценария, не «для гибкости».
4. **`GroupKind::Zapret`-группа никогда не содержит `Server`-строк и наоборот** — инвариант проверяется в
   `neko-store` на уровне транзакции (§6.2), не только в UI; ослабление — ADR.
5. **`Enable` не деградирует молча** с `RawRequired` на `proxy`-транспорт (§9.3) — любое изменение этого
   поведения в сторону автоматического silent fallback требует ADR с UX-обоснованием, почему пользователь не
   будет введён в заблуждение мнимо работающим обходом.
6. **Content-addressed asset verify() вызывается перед каждым `Enable`**, не только при импорте (§14.3) —
   удаление этой проверки ради производительности требует ADR с измерением реальной стоимости на целевом
   размере каталога ассетов.
7. **Rate-limit/jitter тестера** (§9.4) — обязателен с первого коммита; удаление или ослабление интервала
   требует ADR (та же строгость, что зафиксирована v4/v5 и повторена в §1.1 этого документа).
8. **macOS zapretd-демон использует собственные лейбл/сокет/анкор**, никогда не переиспользует пути апстрима
   `zapret-for-mac` по умолчанию (§1 п.7) — смена этой политики (например, ради «переиспользовать уже
   установленную копию пользователя») требует ADR, разбирающего риск конфликта владения из v5 §3.2.
9. Всё, что уже перечислено в Base Handbook §25.1 (perf-инварианты, DB actor boundary, runtime ownership,
   command boundary через `AppService`) — действует для zapret-кода без исключений.

---

## 26. Definition of Done для zapret v1

- Все exit-критерии Bootstrap Z0-Z6 (§4) выполнены.
- `just verify` (существующий рецепт, без изменений состава для zapret — `test-zapret` включён в `just test`
  через обычный workspace test discovery) проходит с добавленными zapret-крейтами/модулями без ослабления
  существующих clippy/deny правил.
- Golden-тесты компилятора проходят против **обеих** зафиксированных фикстур (§1 п.10) для всех 15+ стратегий
  Flowseal из архива заказчика, не только ALT9/ALT11.
- `nekotui doctor` содержит и проходит все проверки §16.3 на чистой машине без предустановленного `zapret-for-mac`
  и на машине с предустановленным (foreign install detection не ломает основной поток).
- Manual release matrix (§19, §20.9) подтверждает реальную connectivity через все три движка минимум на одной
  реальной машине на платформу — не только CI-smoke.
- `THIRD_PARTY_NOTICES` и SBOM обновлены и проверены человеком, ответственным за compliance (v4/v5, без
  изменений — юридическая проверка остаётся вне периметра архитектурного документа).
