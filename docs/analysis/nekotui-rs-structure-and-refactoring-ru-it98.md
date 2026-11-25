# nekotui-rs: анализ структуры и план рефакторинга

**Дата:** 2026-11-25  
**Коммит:** `f80924b` (ветка `main`, рабочее дерево чистое)  
**Объём:** 212 `.rs`-файлов, ~195 600 строк, 13 членов workspace  
**Инструменты:** `rust-file-map` (AST-карты файлов), `rs_metrics.py`, `check_structure.py`, `cargo tree`, `cargo check --timings`-замеры, `git log --numstat`

Документ отвечает на три вопроса:

1. **Что именно раздулось** — с числами и точными диапазонами строк.
2. **Какая структура архитектурно правильна** для этого проекта, не ломая его handbook и 250 ADR.
3. **В каком порядке рефакторить**, чтобы первые этапы дали максимум результата на единицу усилий.

Все артефакты и скрипты — в `tmp/refactor-analysis/` (см. `README.md` там же). Карты файлов с точными диапазонами — `tmp/refactor-analysis/filemaps/`.

---

## 0. TL;DR

1. **Крейты разбиты правильно, файлы — нет.** Границы `domain → store/import/platform → runtime → control → api → tui` соответствуют handbook. Проблема внутри крейтов: 59% production-кода живёт в 32 файлах ≥1000 строк, а три файла (`neko-control/src/app.rs`, `neko-tui/src/app.rs`, `neko-store/src/actor.rs`) — это 23 422 production-строки, или 17,5% всего production-кода (31 327 строк вместе с тестами).
2. **Главный анти-паттерн — god-impl и god-match, а не «много строк».** `impl AppService` — 6 415 строк и 125 методов; `impl UiState` — 1 959 строк и 101 метод; `handle_modal_key` — 2 147 строк и 344 ветки; `modal::render` — 1 590 строк (тело 1 574) и 171 ветка; `perform_action` — 803 строки.
3. **Треть кода — тесты, и они лежат внутри production-файлов.** 61 623 строки (31,5%) — `#[cfg(test)]`-модули. Механический вынос тестов (84 модуля, 46 449 строк) уменьшает крупнейшие файлы на 25–45% без единого изменения логики. Это лучший результат/усилие во всём плане.
4. **God-интерфейс повторяет god-файл.** 101 публичный метод `AppService`, 102 метода `Client`, 82 HTTP-маршрута. Это не ошибка сама по себе (это RPC-фасад), но у него нет внутренних швов: любая фича трогает один и тот же `impl`.
5. **Слои уже дрейфуют.** `neko-tui` содержит 702 текстовые ссылки на `neko_domain`, 117 на `neko_control` и 31 на `neko_platform` (включая `net` и `transfer`, а не только clipboard/terminal). Handbook говорит «TUI ходит через `neko_api::Client`».
6. **Компиляция — не узкое место.** Тёплый `cargo check --workspace` — 13,4 с; правка `neko-domain` + `--all-targets` — 8,5 с. Разбиение файлов **не ускорит** сборку: rustc компилирует крейт целиком. Ускорение дают только feature-гейты и границы крейтов — и то умеренное.
7. **Порядок работ:** (0) guard-rails → (1) вынос тестов → (2) разбиение трёх god-impl по фичам → (3) разбиение `UiState` → (4) сужение интерфейсов и слоёв → (5) решение по `warp`-фиче → (6) новые крейты только по измеренной необходимости.

---

## 1. Методика

### 1.1 Что считалось

| Метрика | Как считалась | Почему так |
|---|---|---|
| production-строки | всего минус реальные границы `#[cfg(test)] mod … { }` | «от первого `cfg(test)` до конца файла» врёт: в `neko-control/src/zapret.rs` `cfg(test)` стоит на методе в строке 425, а тестовый модуль — только с 3763. Такой файл выглядел бы «92% тестов» вместо 26%. |
| тестовые модули | сканер с учётом строк, raw-строк, char-литералов и комментариев | обычный подсчёт скобок ломается на `"{"` и `r#"…"#` |
| функции | `fn`/`async fn` | достаточно для динамики; точные метрики — в `rust-file-map` |
| god-функции | длина тела по скобкам, ветки/вложенность — из `rust-file-map` | AST-точность там, где она важна |
| impl'ы | диапазон + число методов | `impl AppService` — 125 методов, `impl UiState` — 101 |
| churn | `git log --numstat` | показывает, какие файлы реально болят |

### 1.2 Ограничения

- Числа строк — «физические», включая комментарии и doc-комментарии. В этом проекте комментарии — ценность (они несут решения), поэтому «сжать» код за счёт комментариев не предлагается.
- `rust-file-map` не разрешает типы: call-graph — на уровне имён. Для планирования швов этого достаточно, для «кто кого вызывает» — нет.
- Замеры сборки сделаны на прогретом `target/` (21 ГБ). Холодная сборка не измерялась: она зависит от сети и кэша и не является предметом этого анализа.
- `project.json` в корне устарел (iteration 30, workspaceVersion 0.1.70), поэтому как источник данных не использовался.

---

## 2. Текущая структура

### 2.1 Workspace

```
crates/
  neko-domain      данные, ID, DTO, ошибки          10 607 prod / 24 файла
  neko-store       SQLite, миграции, DbActor         7 580 prod / 11 файлов
  neko-import      парсинг/нормализация/экспорт     13 957 prod / 21 файл
  neko-platform    ОС-адаптеры                       9 215 prod / 21 файл
  neko-runtime     движки, процессы, планы          31 735 prod / 69 файлов
  neko-control     use-cases, AppService            27 848 prod / 25 файлов
  neko-api         HTTP/SSE + Client                 3 680 prod / 5 файлов
  neko-tui         Ratatui                           22 037 prod / 20 файлов
bins/
  nekotui, nekotuid, nekotui-helper, nekotui-win-helper
tools/xtask
```

### 2.2 Граф зависимостей (фактический)

```text
neko-domain
 ├── neko-store
 ├── neko-import
 └── neko-platform

neko-runtime  -> neko-domain, neko-platform
neko-control  -> neko-domain, neko-store, neko-import, neko-runtime, neko-platform
neko-api      -> neko-domain, neko-control
neko-tui      -> neko-domain, neko-api, neko-control, neko-platform

bins/* собирают всё; библиотеки не зависят от bins и xtask.
```

Соответствует handbook §3.2, включая запреты `runtime → store` и `import → platform`. Циклов в production-графе нет (совпадения `neko_*::` в `domain`/`platform` — только упоминания в doc-комментариях).

### 2.3 Размеры по крейтам

| Крейт | Файлов | Всего | production | тесты | тесты % | fn | pub | unwrap |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `neko-runtime` | 69 | 48 940 | 31 735 | 17 205 | 35,2% | 1 669 | 628 | 754 |
| `neko-tui` | 20 | 38 075 | 22 037 | 16 038 | 42,1% | 1 106 | 280 | 255 |
| `neko-control` | 25 | 34 409 | 27 848 | 6 561 | 19,1% | 1 085 | 390 | 468 |
| `neko-import` | 21 | 20 683 | 13 957 | 6 726 | 32,5% | 733 | 202 | 284 |
| `neko-domain` | 24 | 15 829 | 10 607 | 5 222 | 33,0% | 557 | 483 | 137 |
| `neko-store` | 11 | 12 726 | 7 580 | 5 146 | 40,4% | 352 | 166 | 566 |
| `neko-platform` | 21 | 12 113 | 9 215 | 2 898 | 23,9% | 513 | 253 | 212 |
| `neko-api` | 5 | 4 136 | 3 680 | 456 | 11,0% | 226 | 192 | 25 |
| `bins/*` | 10 | 5 810 | 4 990 | 820 | 14,1% | 183 | 15 | 59 |
| `tools/*` | 3 | 2 874 | 2 323 | 551 | 19,2% | 84 | 14 | 43 |
| `benches/*` | 3 | 6 | 6 | 0 | 0% | 0 | 0 | 0 |
| **итого** | **212** | **195 601** | **133 978** | **61 623** | **31,5%** | **6 508** | **2 623** | **2 803** |

`neko-tui` — самый «тестовый» крейт (42%), `neko-store` — 40%, `neko-platform` — 24%. У `neko-store` при этом 566 `unwrap/expect` — больше, чем у любого другого крейта, и почти все в тестах.

### 2.4 Крупнейшие файлы

| production | тесты | всего | fn | pub | файл |
|---:|---:|---:|---:|---:|---|
| 9 878 | 1 402 | 11 280 | 316 | 128 | `crates/neko-control/src/app.rs` |
| 8 453 | 3 955 | 12 408 | 291 | 4 | `crates/neko-tui/src/app.rs` |
| 5 091 | 2 548 | 7 639 | 229 | 101 | `crates/neko-store/src/actor.rs` |
| 3 762 | 1 344 | 5 106 | 158 | 97 | `crates/neko-control/src/zapret.rs` |
| 3 641 | 3 212 | 6 853 | 255 | 142 | `crates/neko-tui/src/state.rs` |
| 2 919 | 588 | 3 507 | 83 | 18 | `crates/neko-runtime/src/coordinator.rs` |
| 2 582 | 1 438 | 4 020 | 143 | 31 | `crates/neko-import/src/zapret/batconv.rs` |
| 2 518 | 375 | 2 893 | 81 | 35 | `crates/neko-control/src/warp.rs` |
| 2 475 | 1 854 | 4 329 | 153 | 29 | `crates/neko-runtime/src/zapret/compiler.rs` |
| 2 471 | 3 088 | 5 559 | 133 | 7 | `crates/neko-tui/src/modal/mod.rs` |
| 2 315 | 919 | 3 234 | 99 | 42 | `crates/neko-runtime/src/zapret/carrier.rs` |
| 2 106 | 915 | 3 021 | 74 | 18 | `crates/neko-control/src/layer.rs` |
| 1 929 | 716 | 2 645 | 88 | 87 | `crates/neko-domain/src/zapret.rs` |
| 1 871 | 138 | 2 009 | 113 | 105 | `crates/neko-api/src/client.rs` |
| 1 871 | 1 212 | 3 083 | 161 | 32 | `crates/neko-control/src/dns.rs` |
| 1 856 | 367 | 2 223 | 49 | 22 | `crates/neko-platform/src/elevation.rs` |
| 1 841 | 2 144 | 3 985 | 101 | 7 | `crates/neko-runtime/src/singbox/compiler.rs` |
| 1 755 | 1 821 | 3 576 | 98 | 1 | `crates/neko-tui/src/render.rs` |

**Файлов ≥1000 production-строк: 32, в них 78 952 строки — 59% всего production-кода.** Это и есть «раздулся».

Доля одного файла в крейте:

| Крейт | Крупнейший файл | Доля крейта (production) |
|---|---|---:|
| `neko-store` | `actor.rs` | **67%** |
| `neko-tui` | `app.rs` | **38%** |
| `neko-control` | `app.rs` | **35%** |
| `neko-import` | `zapret/batconv.rs` | 19% |
| `neko-runtime` | `coordinator.rs` | 9% |
| `neko-api` | `client.rs` | 51% |

### 2.5 Где живут подсистемы

По путям файлов (production-строки):

| Подсистема | Строк | Где |
|---|---:|---|
| Zapret | ~23 600 | `runtime/zapret/*` (11 836), `import/zapret/*` (6 074), `domain/zapret.rs` (1 929), `control/zapret.rs` (1 160), `bins/nekotui/zapret.rs` (1 787) |
| TUI | ~22 000 | `neko-tui/*` |
| Chain / layer / mega | ~10 200 | `runtime/chain.rs`, `control/layer.rs`, `control/chain.rs`, `domain/layer.rs`, `tui/layer_view.rs`, `chain_view.rs` |
| WARP | ~8 800 | `runtime/warp/*` (3 825), `control/warp.rs` (3 064), `domain/warp*.rs` (922), `store/warp.rs` (641) |
| DNS | ~6 200 | `runtime/dns/*`, `control/dns.rs`, `platform/dns_*`, `domain/dns.rs` |
| Движки (sing-box/xray/sidecar) | ~4 800 | `runtime/singbox/*`, `runtime/xray/*`, `runtime/sidecar/*` |

Вывод: подсистемы **уже вертикально разложены по крейтам**, но внутри крейтов они сходятся в общие god-файлы (`control/app.rs`, `tui/app.rs`, `tui/state.rs`, `store/actor.rs`). Это главный структурный дефект.

### 2.6 Тесты

- 1 946 `#[test]` + 237 `#[tokio::test]` + 13 integration-файлов (6 816 строк).
- 61 623 строки тестов внутри production-файлов.
- 84 тестовых модуля ≥200 строк; их сумма — 46 449 строк.
- Крупнейшие: `tui/app.rs` — 24 модуля / 3 955 строк; `tui/state.rs` — 16 / 3 212; `modal/mod.rs` — 12 / 3 088; `store/actor.rs` — 1 / 2 548; `singbox/compiler.rs` — 1 / 2 144; `store/migrations.rs` — 1 / 2 084.

Модули `store/actor.rs`, `singbox/compiler.rs`, `migrations.rs`, `zapret/compiler.rs`, `batconv.rs` — это **один** тестовый модуль на файл. Их вынос — одна операция на файл.

### 2.7 Публичная поверхность

| Что | Сколько |
|---|---:|
| `AppService` публичных методов | **101** |
| `Client` публичных методов | **102** |
| HTTP-маршрутов `/v1/*` | **82** |
| `pub`-элементов всего | 2 623 |
| `neko-tui` публичных модулей | **16** (снаружи используются только `run` и `RunOutcome`) |
| `neko-control` публичных модулей | 13 |
| `cfg(feature = "warp")` мест | **277** в 8 манифестах |

---

## 3. Диагноз

### 3.1 God-файлы: три файла = 17,5% production-кода

`control/app.rs` (9 878) + `tui/app.rs` (8 453) + `store/actor.rs` (5 091) = 23 422 production-строки, 17,5% от 133 978. С тестами — 31 327 строк, 16% всего кода в трёх файлах.

Churn подтверждает, что болят именно они:

| Файл | Коммитов, трогавших файл | Изменено строк с 2026-10-01 |
|---|---:|---:|
| `tui/app.rs` | 86 из 225 (38%) | 13 441 |
| `control/warp.rs` | — | 9 771 |
| `control/app.rs` | 86 из 225 (38%) | 8 020 |
| `tui/state.rs` | 72 | 5 749 |
| `tui/modal/mod.rs` | 64 | 5 519 |
| `store/actor.rs` | 47 | 4 402 |

38% коммитов трогают `tui/app.rs` и столько же — `control/app.rs`. Это не «большой файл, который редко меняют», это ежедневная точка конфликтов и регрессий.

### 3.2 God-impl и god-функции

`rust-file-map` даёт точные цифры:

| Объект | Строк | Методов/веток | Где |
|---|---:|---:|---|
| `impl AppService` | **6 415** | **125 методов** | `control/app.rs:444` |
| `handle_modal_key` | **2 147** | **344 ветки**, вложенность 10 | `tui/app.rs:5564` |
| `impl UiState` | **1 959** | **101 метод** | `tui/state.rs:1464` |
| `Client` (весь impl) | **1 648** | **102 метода** | `api/client.rs:166` |
| `modal::render` | **1 590** (тело 1 574) | **171 ветка**, вложенность 10 | `modal/mod.rs:487` |
| `impl DbHandle` | **1 169** | **86 методов** | `store/actor.rs:497` |
| `perform_action` | **803** | 113 веток | `tui/app.rs:3617` |
| `RuntimeManager::spawn` | 331 | 1 ветка, но 331 строка | `runtime/coordinator.rs:128` |
| `run_blocking` | 409 | 53 ветки | `tui/app.rs:693` |
| `handle_msg` | 370 | 84 ветки | `store/actor.rs:1680` |
| `migrate` | 599 | — | `store/migrations.rs:112` |
| `append_protocol_fields` | 387 | — | `tui/server_details.rs:100` |
| `normalize_for_sing_box` | 488 | — | `import/normalize.rs:118` |
| `plan_restore` | 340 | — | `domain/layer.rs:816` |

Важная деталь из call-graph `tui/app.rs`: **247 из 291 элемента — одна слабо связная компонента (84,7% файла)**. То есть «естественных» кластеров, которые можно разрезать по вызовам, нет: файл процедурно монолитен. Резать нужно **по намерению пользователя** (модалка, действие, событие), а не по графу вызовов. Это же верно для `control/app.rs` и `store/actor.rs`.

### 3.3 Тесты внутри production-файлов

- 31,5% кода — тесты; в `tui/app.rs` — 32%, в `tui/state.rs` — 47%, в `modal/mod.rs` — 56%.
- `control/zapret.rs` после корректного подсчёта — 1 344 строки тестов (26%), а не 92%, как показал бы наивный скрипт. Это иллюстрация, почему важен AST/сканер.
- В `tui/app.rs` 24 тестовых модуля с разными именами (`reset_tests`, `zapret_sweep_tests`, `tests`, …). Они не складываются в один `tests/`, поэтому навигация по файлу — это ещё и 24 точки входа.

Вынос тестов **не меняет поведение**: `mod name;` внутри `app.rs` ищет `app/name.rs`, а `use super::…` в подмодуле означает тот же родитель. Экстрактор проверен на `chain_view.rs`: 480 тестов прошли после переноса.

### 3.4 Плоские модули и «всё pub»

- `neko-tui/src/lib.rs`: 16 `pub mod`. Снаружи (`bins/nekotui`) используются только `neko_tui::run` и `RunOutcome`. Всё остальное — случайная публичная поверхность, которая провоцирует обход правила «TUI ходит через API».
- `neko-tui` имеет 20 файлов в одном каталоге, кроме `modal/`. `neko-control` — 18 файлов в одном каталоге. `neko-store` — 11. Подкаталогов по фичам нет.
- `UiState` — 53 публичных поля. Это не инкапсуляция, а «публичная структура данных»; на `state.rs` приходится 66 текстовых ссылок из остальных файлов крейта, так что любая правка поля — потенциальная правка всего UI.

### 3.5 Дрейф слоёв

Handbook §3.1–3.2:

> `neko-tui` … All side effects go through `neko_api::Client` or the platform clipboard adapter.

Фактически:

| Направление | Текстовых ссылок | Что именно |
|---|---:|---|
| `neko-tui → neko_domain` | 702 | типы DTO (это нормально, handbook разрешает domain) |
| `neko-tui → neko_control` | 117 | `ZapretExitStatus`, `ZapretCatalog`, `ZapretExitRow`, `runtime_log_level`, `user_groups`, `container_router_guidance` |
| `neko-tui → neko_platform` | 31 | `net::lan_interface`, `net::lan_addresses`, `transfer::save_private_json_export`, `transfer::read_json_import_source`, `terminal::InputModeGuard` |

`clipboard` и `terminal` разрешены. `net` и `transfer` — уже side effects, которые handbook отправляет через control/api. `runtime_log_level` — вообще функция форматирования лога, живущая в control, но нужная view.

Это не «сломанная архитектура»: типы control'а действительно стали частью UI-контракта, потому что `Client` их возвращает. Но правило и код разошлись, и это надо либо зафиксировать ADR, либо сузить.

### 3.6 God-интерфейс

101 метод `AppService` / 102 метода `Client` / 82 маршрута — это один плоский RPC-фасад. У него есть достоинство: embedded и remote идут через один тип (handbook §25 п. 26). Но:

- нет feature-шва: добавление фичи = правка `app.rs`, `client.rs`, `server.rs`, `wire.rs`;
- тесты TUI не могут подменить одну подсистему: `Client` — это enum `Embedded(AppService) | Remote(RemoteClient)`, а `AppService` — конкретный тип;
- `neko-tui` тянет `neko-api`, который тянет `axum` (нужен только демону) — 264 крейта в дереве TUI.

Правильное решение — не «разрезать `AppService` на 10 сервисов и сломать правило одного backend'а», а:

- оставить `AppService` единственной публичной точкой входа;
- разложить его **реализацию** по `services/<feature>.rs` (inherent impl в разных модулях крейта — легально);
- внутри завести `CatalogService`, `ConnectionService`, `TestService`, `RuntimeService`, `TrafficService`, `LayerService` — по образцу уже существующих `ZapretService`, `WarpService`, `DnsService`;
- при желании — фасадные trait'ы по подсистемам для тестов, реализуемые `Client`.

### 3.7 Цена feature-флагов

`warp` — 277 `#[cfg(feature = "warp")]` в 8 манифестах. Комментарии честно говорят: чтобы выключить, надо править 8 манифестов. При этом фича включена по умолчанию и, по ADR-0105, «канал снова имеет работу».

Это означает, что 277 атрибутов и 8 манифестов платят **всегда**, а выигрыш получают только в гипотетической сборке без WARP, которую никто не собирает. Это архитектурный долг: либо фича нужна — и её надо перестать `cfg`-ить, либо не нужна — и её надо выключать одной командой (`--no-default-features` на workspace-уровне через `dep:`/optional-зависимости).

### 3.8 Компиляция: измерение и вывод

| Сценарий | Время |
|---|---:|
| `cargo check --workspace`, всё прогрето | **13,4 с** |
| touch `neko-domain/src/lib.rs` + `cargo check --workspace --all-targets` | **8,5 с** |
| touch `neko-{domain,store,runtime,control,tui}/src/lib.rs`, `check -p <crate> --all-targets` | 3,7 / 4,2 / 6,5 / 6,2 / 5,8 с |
| touch `neko-tui/src/app.rs`, `cargo test -p neko-tui --no-run` | 11,8 с |
| Крейтов в дереве `neko-tui` | 264 |
| Дублирующихся версий крейтов (`cargo tree -d`) | 21 |

**Вывод:** сборка уже быстрая. Разбиение файлов **не** ускорит её: единица компиляции — крейт, и правка `app.rs` всё равно перекомпилирует `neko-tui` целиком. Реальные рычаги:

1. Убрать `axum`/`hyper`/`http` из сборки TUI: `ApiServer` нужен только `nekotuid` (единственный потребитель). Feature `server` на `neko-api` + `default-features = false` в TUI.
2. Решить судьбу `warp` (см. 3.7): 277 атрибутов — это и время чтения, и риск.
3. `cargo nextest` для времени **прогона** 2 183 тестов, не для компиляции.
4. `lto = "thin"` + `codegen-units = 1` в release — это цена релиза, не dev-цикла; трогать не нужно.

То есть запрос «чтобы компиляция была быстрее» упирается не в размер файлов, а в фичи и зависимости. Об этом стоит сказать прямо, чтобы не потратить недели на файловый рефакторинг ради нулевого выигрыша в сборке.

### 3.9 Документация и метаданные

- `CHANGELOG.md` — **673 КБ**. Это уже не changelog, а архив; его никто не читает целиком, а diff'ы в нём конфликтуют.
- 250 ADR в одном каталоге без индекса. Найти «какое решение сейчас действует по WARP» можно только grep'ом.
- `project.json` (91 КБ) устарел: `iteration: 30` при фактической 98, `workspaceVersion: 0.1.70` при `0.1.98`, `rustVersion: 1.98.0` при toolchain 1.99.1. Любой инструмент, который его читает, врёт.
- `docs/adr` и `docs/iteration_reports` — сильная сторона проекта; их надо не сокращать, а индексировать.

### 3.10 Что в порядке (не трогать)

- **Границы крейтов** и направление зависимостей — соответствуют handbook.
- **Отсутствие `unsafe`** в production (workspace `forbid(unsafe_code)`).
- **Дублирование кода низкое**: 81 совпадающее 10-строчное окно на 195 тыс. строк; крупнейшее — `warp/xray_masque.rs` ↔ `warp/xray_wg.rs` (25 окон, два рендерера одного движка) и composition root двух бинарей (17 окон). Это не проблема.
- **Тесты быстрые** (480 тестов TUI — 0,18 с), интеграционные — отдельно.
- **`neko-domain` действительно чистый**: 18 зависимостей, без tokio/ratatui/rusqlite/axum.
- **Feature `warp` уже `cfg`-гейтит модули, маршруты и ключи** — если решим оставить фичу, менять почти нечего.

---

## 4. Целевая структура

### 4.1 Принципы

1. **Крейты остаются.** Не добавляем новые крейты, пока не доказано измерением, что это нужно.
2. **Внутри крейта — вертикальные срезы по фичам.** Один каталог = одна подсистема: `zapret/`, `warp/`, `dns/`, `chain/`, `layer/`, `testing/`, `traffic/`. Не «`models.rs` + `handlers.rs` + `utils.rs`».
3. **`AppService` остаётся единственным фасадом.** Разбивается только его реализация. Публичные сигнатуры на этапах 1–2 не меняются.
4. **Один файл — одна причина для изменения.** Ориентир: production ≤ 1 000 строк (допустимо до 1 500), тестовый модуль ≤ 400, функция ≤ 150–200, impl ≤ 400–600.
5. **Тесты живут рядом с кодом, но не внутри него.** `foo.rs` + `foo/tests/<feature>.rs` или `foo/tests.rs`.
6. **Публичность — по необходимости.** Внутренние модули `pub(crate)`; наружу — только `run`/`RunOutcome` (TUI) и `AppService`/`Client` (control/api).
7. **Никаких поведенческих изменений в структурных этапах.** Каждый этап заканчивается зелёными `cargo test` и `scripts/verify-static.py`.

### 4.2 `neko-control` — целевое дерево

```text
crates/neko-control/src/
  lib.rs                     # pub use app::{AppService, AppServiceConfig}; сервисы — pub(crate)
  app/
    mod.rs                   # struct AppService, Inner, new(), bootstrap(), status(); ~300 строк
    lifecycle.rs             # events, layer_stage, ensure_runtime_free, info, service_*
    profiles.rs              # профили и правила
    groups.rs                # группы, подписки, reorder/delete
    catalog.rs               # server details, update/delete/reorder/dedupe/drop
    import.rs                # preview/apply/import, refresh subscription
    export.rs                # export_json_v1, import_json_v1, group_uris, dedupe_all, diagnostics
    connect.rs               # select/connect/toggle_aux/toggle_mega/close_group
    network.rs               # LAN, TUN, system proxy, proxy journal
    runtime.rs               # apply_runtime, set_chain, plan, service, operations
    testing.rs               # latency/speed/progress/colo
    supervisors.rs           # spawn_*/supervise_*/heal_*
    traffic.rs               # TrafficGraphSampler + collector
    helpers.rs               # чистые функции: json, join_host_port, flow parsing
  zapret.rs / zapret/app.rs  # ZapretService + impl AppService (zapret_*)
  warp.rs / warp/app.rs      # WarpService + impl AppService (warp_*)
  dns.rs / dns/app.rs        # DnsService + impl AppService (dns_*)
  layer.rs                   # уже отдельный
  chain.rs, groups.rs, backup.rs, ...  # уже отдельные
```

`Inner` перестаёт быть свалкой: `catalog`, `imports`, `http`, `parse_jobs` становятся `pub(crate)` (это не публичный API), а в перспективе переезжают в соответствующие сервисы.

### 4.3 `neko-tui` — целевое дерево

```text
crates/neko-tui/src/
  lib.rs                  # pub use app::{run, RunOutcome}; всё остальное pub(crate)
  app/
    mod.rs                # run(), RunOutcome, TerminationExit, TerminalGuard
    loop.rs               # run_blocking, is_backend_action, show_error
    pending.rs            # PendingWork + все Pending*/Intent/Outcome
    connect.rs            # connect/aux/plane
    exit.rs               # PendingExit/ExitPlan/exit_*/share
    mega.rs               # mega_gesture/perform_mega/reset_confirmation
    zapret.rs             # zapret_* (view, toggle, sweep, aux/lan)
    warp.rs               # warp_* (panel, scan, transition)
    dns.rs                # dns_toggle_disables, describe_dns_line
    router.rs             # router check, flows
    layer.rs              # request_layer/apply_pending_layer
    groups.rs             # switch_group*, group manager, protected rows
    profiles.rs           # rules, ports, router settings
    actions/mod.rs        # perform_action-диспетчер
    actions/{catalog,runtime,testing,zapret,warp,group,layer,import}.rs
    events.rs             # apply_backend_event, upsert_operation, runtime snapshot
    modal/
      mod.rs              # dispatch: handle_modal_key -> family
      key/{group,profile,server,warp,zapret,layer,share,import,connection,confirm}.rs
      render/{group,profile,server,warp,zapret,layer,share,import,connection,confirm}.rs
      text.rs             # edit_text, target_ports, cycle_port, normalize_domain_pattern
    tests/                # бывшие 24 inline-модуля
  state/
    mod.rs                # UiState = композиция 10 субструктур
    nav.rs, catalog.rs, runtime.rs, zapret.rs, dns.rs,
    layer.rs, logs.rs, traffic.rs, modal.rs, ui.rs
  render.rs, table.rs, layout.rs, theme.rs, effects.rs, ...
```

### 4.4 `neko-store`

```text
actor/
  mod.rs        # поток, DbHandle, recv/send_reply, ошибки
  msg.rs        # DbMsg -> enum { Groups, Catalog, Profiles, Tests, Runtime, Warp, Zapret, Layer, System }
  handle.rs     # match msg { ... => groups::handle(conn, m), ... }
  groups.rs, catalog.rs, profiles.rs, tests.rs, runtime.rs, warp.rs, zapret.rs
  tests.rs      # 2 548 строк тестов
migrations.rs   # migrate() разбить на диапазоны (0001-0010, 0011-..., ...) или таблицу шагов
```

`DbHandle` остаётся одним типом с `impl DbHandle` в нескольких модулях — как `AppService`.

### 4.5 `neko-runtime`

```text
coordinator/
  mod.rs        # RuntimeHandle, RuntimeManager, очередь
  spawn.rs      # RuntimeManager::spawn
  apply.rs      # apply() -> apply/{primary,tun,aux,mega,shuffle}.rs
  zapret.rs     # ZapretPlane, zapret_apply, teardown
  ports.rs      # assign_*, find_available_port, validate
  bypass.rs     # BypassWatch, sync_container_bypass
  exit.rs       # detect_runtime_exit, poll_exit
  tests.rs
```

`runtime/zapret/*`, `runtime/warp/*`, `runtime/dns/*` уже разложены — их не трогаем.

### 4.6 `neko-api`

- `client.rs` (1 648 строк, 102 метода) → `client/{catalog,runtime,testing,zapret,warp,dns,layer,import,system}.rs` — `impl Client` в нескольких модулях.
- `server.rs` (82 маршрута) → `server/{groups,servers,profiles,runtime,testing,zapret,warp,dns,layer}.rs`, роутер собирается в `server/mod.rs`.
- Feature `server` (axum/http/bytes) — только для `nekotuid`; TUI собирается без него.

### 4.7 Раскладка тестов

- Модуль ≥200 строк → отдельный файл (`foo/tests/<name>.rs`).
- Один файл `foo/tests.rs` — если модуль один.
- Integration-тесты (`crates/*/tests/*.rs`) остаются как есть: они проверяют публичный контракт.
- `test_state()` и другие общие фикстуры — в `#[cfg(test)] pub(crate) mod test_support;`, а не между тестовыми модулями.

---

## 5. План этапов

### 5.0 Сводка: результат / усилия / риск

| Этап | Что делает | Строк затронуто | Усилия | Риск | Эффект |
|---|---|---:|---:|---|---|
| **0** | guard-rails + базовые метрики | 0 | 0,5 дня | нет | новый god-файл не появится незаметно |
| **1** | вынос 84 тестовых модулей | **46 449** | 1–2 дня | **очень низкий** | крупнейшие файлы −25…45%, навигация, merge-конфликты |
| **2a** | `control/app.rs`: 4 готовых impl-блока в свои модули | ~1 640 | 0,5–1 день | низкий | `app.rs` −15%, паттерн доказан |
| **2b** | `control/app.rs`: главный impl → 13 модулей | ~6 400 | 3–4 дня | средний | крупнейший god-impl исчезает |
| **2c** | `tui/app.rs`: `handle_modal_key` (2 147) и `perform_action` (803) → файлы по семействам | 2 950 | 3–4 дня | средний | две самые большие функции исчезают |
| **2d** | `modal/mod.rs`: `render` → 9 файлов | 1 590 | 1–2 дня | низкий | модалки становятся независимыми |
| **2e** | `store/actor.rs`: `DbMsg`/`DbHandle`/`handle_msg` | ~2 600 | 2–3 дня | средний | store перестаёт быть чёрным ящиком |
| **2f** | `runtime/coordinator.rs`: `apply`/`spawn` | ~1 100 | 1–2 дня | средний | runtime-план читается по частям |
| **3** | `UiState` → 10 субструктур | ~3 500 | 1–2 недели | высокий | 53 поля → 10, fan-in падает |
| **4a** | `api/client.rs` + `server.rs` по фичам | ~2 900 | 2–3 дня | низкий | API читается по подсистемам |
| **4b** | `neko-tui`: `pub(crate)` + узкие traits | ~200 | 1–2 дня | средний | случайная связность исчезает |
| **5** | решение по `warp`-фиче | 277 мест | 1–2 дня | средний | −277 атрибутов или честная опциональность |
| **6** | (опционально) новые крейты | — | 1–2 недели | высокий | только по измерению |

**Лучшее соотношение результат/усилия:** этапы **0 + 1 + 2a + 2d**. Это ~4–6 дней и убирает 16–25% строк из самых горячих файлов без изменения логики. Следом — 2b и 2c: они дают качественный скачок, но требуют аккуратности.

### 5.1 Этап 0 — guard-rails (0,5 дня)

1. Положить `rs_metrics.py`, `check_structure.py`, `extract_test_modules.py` в `scripts/`.
2. Добавить в `justfile` цели:
   ```make
   structure:   # python3 scripts/check_structure.py --root .
   structure-strict: # ... --strict
   ```
3. Вставить `structure` в `just static-check` (или в `verify-fast`), но **с allowlist'ом** текущих исключений, чтобы CI не падал в первый день.
4. Правило в `CONTRIBUTING.md`: «новый код не добавляется в файлы из `ALLOWLIST`; новый тестовый модуль >200 строк — отдельным файлом».
5. Allowlist уменьшается на каждом этапе. Это измеримый прогресс.

### 5.2 Этап 1 — вынос тестов (1–2 дня)

```sh
python3 scripts/extract_test_modules.py --dry-run --min-lines 200 --all   # 84 модуля, 46 449 строк
python3 scripts/extract_test_modules.py --min-lines 200 --all             # выполнить
cargo fmt
cargo test --workspace
```

Ожидаемые размеры после:

| Файл | Было | Станет |
|---|---:|---:|
| `tui/app.rs` | 12 408 | ~8 450 |
| `tui/state.rs` | 6 853 | ~3 640 |
| `tui/modal/mod.rs` | 5 559 | ~2 470 |
| `store/actor.rs` | 7 639 | ~5 090 |
| `store/migrations.rs` | 3 108 | ~1 024 |
| `runtime/singbox/compiler.rs` | 3 985 | ~1 841 |
| `runtime/zapret/compiler.rs` | 4 329 | ~2 475 |
| `tui/render.rs` | 3 576 | ~1 755 |
| `import/zapret/batconv.rs` | 4 020 | ~2 582 |

Ограничение: `client.rs` и `zapret/carrier.rs` используют `include_str!` — их тесты переносятся вручную с заменой пути на `../<file>`.

**Приёмка:** `cargo test --workspace` зелёный; число тестов не изменилось; `git diff` не содержит изменений в телах тестов (только отступы и заголовок).

### 5.3 Этап 2 — god-impl по фичам

#### 2a. `control/app.rs`: готовые блоки (0,5–1 день)

В файле уже есть четыре отдельных `impl AppService`:

| Диапазон | Методы | Куда |
|---|---|---|
| 6868–6987 | `dns_*`, `emit_dns` | `dns.rs` (или `dns/app.rs`) |
| 6987–7732 | `warp_*`, sidecar-хелперы | `warp.rs` (или `warp/app.rs`) |
| 7732–7954 | `disconnect_primary`, `close_group`, `current_primary` | `connect.rs` / `groups.rs` |
| 7954–8505 | `zapret_*`, sweep | `zapret.rs` |

Нужно только `pub(crate)` на `Inner::catalog` (единственное приватное поле, которое используется за пределами `app.rs`), `mod`-декларации и `use`. Сигнатуры не меняются. Это самая дешёвая часть этапа 2 и хороший тест паттерна.

#### 2b. `control/app.rs`: главный impl (3–4 дня)

Целевые модули и размеры (по текущим диапазонам методов):

| Модуль | Методы | ~строк |
|---|---|---:|
| `app/lifecycle.rs` | `new`, `events`, `layer_stage`, `set_layer_stage`, `ensure_runtime_free`, `info`, `bootstrap`, `status` | 330 |
| `app/profiles.rs` | `profiles`, `set_active_profile`, `set_routing_off`, `create/update/delete_profile`, `split_rules`, `replace_split_rules` | 225 |
| `app/groups.rs` | `groups`, `catalog`, `set_current_group`, `create/rename/update/delete_group`, `subscriptions`, `reorder_groups` | 204 |
| `app/catalog.rs` | `server_details`, `update_server_from_text`, `delete_server`, `reorder_servers`, `dedupe_group`, `drop_unavailable` | 212 |
| `app/import.rs` | `preview_import`, `load_import_source`, `parse_import_body`, `apply_import`, `refresh_subscription*` | 400 |
| `app/export.rs` | `dedupe_all`, `group_uris`, `export_json_v1`, `import_json_v1`, `diagnostics` | 300 |
| `app/connect.rs` | `select_server`, `connect_primary`, `toggle_aux`, `toggle_mega`, `release_aux_exit`, `close_group` | 825 |
| `app/network.rs` | LAN, TUN, system proxy, proxy journal | 905 |
| `app/runtime.rs` | `apply_runtime`, `set_chain`, `plan_profile`, `service_*`, `operation*`, `stop_runtime*` | 690 |
| `app/testing.rs` | latency/speed/progress/colo | 1 241 |
| `app/supervisors.rs` | `spawn_*`, `supervise_*`, `heal_*`, `probe_live_sidecars` | 828 |
| `app/traffic.rs` | `spawn_traffic_collector` + `TrafficGraphSampler` + rates | 285 |
| `app/helpers.rs` | json-хелперы, `parse_runtime_flow`, `stable_flow_id`, `join_host_port`, … | 985 |

`testing.rs` (1 241) и `helpers.rs` (985) — следующие кандидаты на подразбиение, но уже не god-объекты.

**Приёмка:** `grep -c '^    pub fn' app/*.rs` в сумме = 101; `cargo test -p neko-control` зелёный; `scripts/verify-static.py` зелёный; публичный API `AppService` не изменился.

#### 2c. `tui/app.rs`: `handle_modal_key` и `perform_action` (3–4 дня)

Функция — это `match` по 38 вариантам `ModalState`. Естественные семейства и текущие диапазоны:

| Семейство | Варианты | ~строк |
|---|---|---:|
| `modal/key/group.rs` | `NewGroup`, `EditGroup`, `GroupDeleteConfirm`, `GroupDeleteRefused`, `GroupClose`, `GroupManager` | ~350 |
| `modal/key/profile.rs` | `ProfileManager`, `ProfileEdit`, `SplitRuleEdit` | ~450 |
| `modal/key/server.rs` | `AddServers`, `ServerDetails`, `EditServer`, `ConfirmDelete` | ~200 |
| `modal/key/warp.rs` | `WarpAdd`, `WarpNotice` | ~350 |
| `modal/key/zapret.rs` | `ZapretAuxOnly`, `ZapretEngineUnavailable` | ~80 |
| `modal/key/layer.rs` | `Layer*` | ~120 |
| `modal/key/share.rs` | `Share` | ~120 |
| `modal/key/import.rs` | `ImportPreview`, `ConfigImportConfirm` | ~100 |
| `modal/key/connection.rs` | `Connections`, `Info`, `Chain`, `ChainIntercept` | ~250 |
| `modal/key/confirm.rs` | `Tun*`, `SystemProxy*`, `Mega*`, `ResetRuntimeConfirm`, `BackendTransition`, `Quit`, `Help`, `Error` | ~300 |
| `modal/key/text.rs` | `edit_text`, `target_ports`, `cycle_port`, `normalize_domain_pattern` | общие |

Диспетчер `handle_modal_key` остаётся ~50 строк: `match &mut modal { ... => group::key(...), ... }`.

Вторая половина 2c — `perform_action` (803 строки, 113 веток). Он режется по тем же семействам: `actions/catalog.rs`, `actions/runtime.rs`, `actions/testing.rs`, `actions/zapret.rs`, `actions/warp.rs`, `actions/group.rs`, `actions/layer.rs`, `actions/import.rs`; в `actions/mod.rs` остаётся `match` по `Action`.

Формат: `group::key(...)` и `catalog::act(...)` — это одинаковые по смыслу диспетчеры, но один обрабатывает `KeyEvent` в модалке, второй — `Action` на главном экране. Их не надо смешивать.

**Приёмка:** все функции, кроме `run_blocking` (event loop, ≤ 300 строк), < 250 строк; поведение подтверждено существующими 24 тестовыми модулями (после этапа 1 они уже в отдельных файлах).

#### 2d. `modal/mod.rs`: `render` (1–2 дня)

`render` — 1 590 строк (тело 1 574), 46 arm'ов в двух `match` (размер окна + отрисовка). Семейства и размеры (точные строки — в `filemaps/crates_neko-tui_src_modal_mod.rs.md`):

| Модуль | Arm'ы | ~строк |
|---|---|---:|
| `modal/render/warp.rs` | `WarpAdd`, `WarpNotice` | 394 |
| `modal/render/profiles.rs` | `ProfileManager`, `ProfileEdit`, `SplitRuleEdit` | 408 |
| `modal/render/connections.rs` | `Connections`, `Info` | 210 |
| `modal/render/groups.rs` | `GroupManager`, `GroupClose`, `NewGroup`, `EditGroup`, `GroupDelete*` | 163 |
| `modal/render/servers.rs` | `AddServers`, `ServerDetails`, `EditServer`, `ConfirmDelete` | 60 |
| `modal/render/help.rs` | `Help` | 56 |
| `modal/render/layer.rs` | `Layer*` | 40 |
| `modal/render/share.rs` | `Share` | 28 |
| `modal/render/confirm.rs` | `Tun*`, `SystemProxy*`, `Mega*`, `Reset*`, `BackendTransition`, `Chain*`, `Error`, `Zapret*`, `Import*` | 250 |

#### 2e. `store/actor.rs` (2–3 дня)

Естественные границы уже видны по именам функций:

| Диапазон | Что | Куда |
|---|---|---|
| 107–496 | `DbMsg` (84 варианта) | `actor/msg.rs` → 9 enum'ов + `DbMsg` |
| 497–1665 | `impl DbHandle` (86 методов) | `actor/{groups,catalog,profiles,runtime,zapret,warp}.rs` |
| 1675–2049 | поток, `handle_msg` | `actor/mod.rs`, `actor/handle.rs` |
| 2259–2624 | группы/подписки | `actor/groups.rs` |
| 2625–3570 | каталог/серверы | `actor/catalog.rs` |
| 3571–3941 | профили/правила | `actor/profiles.rs` |
| 3942–4451 | dedupe/runtime/traffic | `actor/runtime.rs` |
| 4452–5091 | zapret | `actor/zapret.rs` |
| 5092–7639 | тесты | `actor/tests.rs` (этап 1) |

`handle_msg` (370 строк, 84 ветки) превращается в 9 однострочных arm'ов, каждый вызывает `groups::handle(conn, m)` и т. п.

#### 2f. `runtime/coordinator.rs` (1–2 дня)

| Диапазон | Что | Куда |
|---|---|---|
| 128–458 | `RuntimeManager::spawn` (331) | `coordinator/spawn.rs` |
| 1178–1868 | `apply` (691) | `coordinator/apply.rs` → по `Command` |
| 1984–2270 | порты | `coordinator/ports.rs` |
| 667–1177 | zapret plane | `coordinator/zapret.rs` |
| 2465–2613 | bypass watch | `coordinator/bypass.rs` |
| 2629–2843 | детект выхода | `coordinator/exit.rs` |
| 2921–3507 | тесты | `coordinator/tests.rs` (этап 1) |

### 5.4 Этап 3 — `UiState` → композиция (1–2 недели)

53 поля — это не «много данных», это отсутствие границ. Целевое разбиение:

| Субструктура | Поля | Комментарий |
|---|---|---|
| `nav` | `focus`, `cursor_id`, `viewport_start`, `selected_id`, `sort`, `group_sort`, `zapret_cursor`, `zapret_viewport_start`, `zapret_view`, `warp_hidden`, `zapret_hidden`, `mega_control`, `chain_quic_warned` | всё, что двигает курсор и порядок |
| `catalog` | `groups`, `profiles`, `profile_rules`, `subscriptions`, `catalog`, `live`, `seen_endpoints`, `seen_labels` | снимок данных |
| `runtime` | `mode`, `base_port`, `status`, `service`, `runtime`, `backend_transition`, `restore_tier_hold` | backend-факты |
| `zapret` | `zapret`, `zapret_catalog`, `zapret_in_flight`, `zapret_exits`, `zapret_router_strikes` | подсистема |
| `dns` | `dns` | подсистема |
| `layer` | `layer` | подсистема |
| `logs` | `logs`, `log_scroll`, `log_follow`, `log_unseen_lines` | панель логов |
| `traffic` | `graph`, `traffic`, `traffic_connection`, `live_flows` | график/потоки |
| `modal` | `modal` (38 вариантов) | окно |
| `ui` | `flash`, `flash_severity`, `flash_expires_at`, `rows_formatted_this_frame`, `projection_dirty`, `effects_enabled`, `effects_tick`, `exit_requested`, `lan_interface` | мелкое состояние |

`UiState` становится ~10 полей. Методы `impl UiState` переезжают в `impl ZapretState`, `impl CatalogState` и т. д. Компилятор ведёт по всем местам; делать по одной субструктуре, начиная с `zapret` и `dns` (наиболее изолированы), заканчивая `nav` и `catalog` (наиболее связаны).

Это единственный этап с высоким риском: большой механический diff + borrow-checker. Его нельзя делать «заодно»; только отдельной итерацией с зелёными тестами на каждом шаге.

### 5.5 Этап 4 — интерфейсы и слои

- **4a. `api/client.rs` и `server.rs` по фичам** — механически, как 2a/2b. 102 метода → 9 `impl Client`; 82 маршрута → 9 `Router`-функций.
- **4b. `neko-tui`:** `pub(crate) mod` для всех внутренних модулей, наружу — `run`, `RunOutcome`. Затем — вынести UI-нужные типы (`ZapretExitStatus`, `ZapretCatalog`, `ZapretExitRow`, `runtime_log_level`) в `neko-domain` или в новый тонкий `neko-view` (только если без него не обойтись). `net`/`transfer` из TUI убрать: LAN-адрес и сохранение JSON — через `Client`/control.
- **4c. Опционально:** фасадные trait'ы `CatalogApi`, `RuntimeApi`, `TestingApi`, `ZapretApi`, `WarpApi`, `DnsApi`, `LayerApi`, реализуемые `Client`. Это позволит тестам TUI подменять одну подсистему, а не поднимать весь `AppService`. Не делать, пока этапы 1–3 не завершены: иначе trait'ы зафиксируют текущий god-интерфейс.

### 5.6 Этап 5 — решение по `warp`

Два взаимоисключающих варианта, оба лучше текущего «277 атрибутов, которые всегда включены»:

| Вариант | Что делать | Усилия | Плюсы | Минусы |
|---|---|---:|---|---|
| **A. Оставить навсегда** | убрать `cfg(feature = "warp")`, оставить модули; убрать feature из 8 манифестов и `verify-static.py` | 1–2 дня | −277 атрибутов, проще чтение, честная архитектура | теряется возможность собрать без WARP |
| **B. Сделать настоящей опцией** | `optional = true` + `dep:` в 8 манифестах, один workspace-feature, CI-джоб `--no-default-features` | 2–3 дня | реальная экономия зависимостей (`p256`, `x25519-dalek`) и кода | сложнее манифесты, нужен CI-джоб |

Рекомендация: **A**, если WARP остаётся продуктовой фичей (а ADR-0105 говорит, что остаётся). Если бизнес-требование «сборка без WARP» реально существует — **B**, но тогда это надо проверять в CI, иначе это не опция, а декорация.

### 5.7 Этап 6 — новые крейты (только по измерению)

Кандидаты и их реальные размеры:

| Кандидат | production | Зачем | Почему не сейчас |
|---|---:|---|---|
| `neko-zapret` (из `runtime/zapret` + `import/zapret`) | ~17 900 | изоляция самой большой подсистемы | создаст зависимость `runtime → zapret` и обратно; сначала этапы 1–2 |
| `neko-wire` / `neko-client` / `neko-server` | 3 680 | убрать axum из TUI | feature `server` даёт 80% эффекта дешевле |
| `neko-view` (UI-DTO) | — | убрать control-типы из TUI | сначала 4b; возможно, хватит переноса в domain |

Правило: новый крейт добавляется только если (а) есть измерение `cargo check --timings`, показывающее выигрыш, и (б) он не создаёт цикл. Иначе это перекладывание строк.

---

## 6. Детальные карты разбиения

Точные диапазоны, списки методов, call-graph и кластеры — в `tmp/refactor-analysis/filemaps/`. Ниже — сводка по каждому крупному файлу.

### 6.1 `crates/neko-control/src/app.rs` (11 280; 9 878 prod)

- 4 отдельных `impl AppService` уже существуют: dns (119), warp (745), close (222), zapret (551). Перенести их — этап 2a.
- Главный impl: 444–6858, 6 415 строк, 125 методов → 13 модулей (таблица 5.3).
- Свободные функции 8505–9490 (~985 строк): `TrafficGraphSampler`, `parse_runtime_flow`, `stable_flow_id`, `connection_log_line`, `json_string`, `join_host_port`, `import_path`, `snapshot_fingerprint`, `upstream_heal_delay` и т. п. → `app/traffic.rs`, `app/flows.rs`, `app/helpers.rs`.
- Тесты: 3 модуля / 1 402 строки → `app/tests/`.
- Doc coverage 53,4% — после разбиения каждый модуль получает `//!`-документ; это поднимет покрытие без написания новых объяснений (они уже есть в комментариях).

### 6.2 `crates/neko-tui/src/app.rs` (12 408; 8 453 prod)

- 123 top-level `fn` (и ещё 145 объявлены внутри тел), 6 impl-блоков (PendingWork, DnsFlash, ConnectIntent, ProtectedRow, TerminalGuard, Fixture), 35 типов.
- Крупнейшие: `handle_modal_key` 2 147, `perform_action` 803, `run_blocking` 409, `apply_backend_event` 262, `apply_pending_warp` 226.
- 24 тестовых модуля / 3 955 строк.
- Карта: 5.3 (2c) + 4.3.
- `run_blocking` (409) — это event loop; его нельзя резать по функциям, но можно вынести в `app/loop.rs` и оставить там; это не god-функция в смысле «одна ответственность», а цикл. После выноса помощников он станет ~250–300 строк.

### 6.3 `crates/neko-tui/src/modal/mod.rs` (5 559; 2 471 prod)

- `render` 487–2084: 1 590 строк (тело 503–2084, 1 574), 46 arm'ов в двух `match`, 171 ветка, вложенность 10.
- 12 тестовых модулей / 3 088 строк.
- Семейства — таблица 2d. `share` уже вынесен в `modal/share.rs` — паттерн доказан.
- `group_manager_rows` (156) и `profile_manager_rows` (245) — самостоятельные view-модели; их можно вынести в `modal/model/`.

### 6.4 `crates/neko-tui/src/state.rs` (6 853; 3 641 prod)

- `impl UiState` 1 464–3 422: 1 959 строк, 101 метод.
- 16 тестовых модулей / 3 212 строк.
- 53 поля — таблица 5.4.
- `test_state()` (4 485) стоит между тестовыми модулями; после этапа 1 — в `state/test_support.rs`.

### 6.5 `crates/neko-store/src/actor.rs` (7 639; 5 091 prod)

- `DbMsg` 107–496: 84 варианта.
- `impl DbHandle` 497–1665: 86 методов, 1 169 строк.
- `handle_msg` 1 680–2 049: 370 строк, 84 ветки.
- 1 тестовый модуль / 2 548 строк.
- Doc coverage 28,9% — самый низкий из крупных файлов; после разбиения каждый модуль получает `//!`.
- SQL-файлы (`profiles.rs`, `groups.rs`, `catalog.rs`, `layer.rs`, `zapret.rs`, `warp.rs`) уже существуют — `actor.rs` их только вызывает. Разбиение actor'а — это приведение структуры в соответствие с уже существующим делением SQL.

### 6.6 `crates/neko-runtime/src/coordinator.rs` (3 507; 2 919 prod)

- `RuntimeManager::spawn` 128–458 (331).
- `apply` 1 178–1 868 (691, 54 ветки) — `match Command`.
- Порты 1 984–2 270; zapret plane 667–1 177; bypass 2 465–2 613; exit 2 629–2 843.
- 1 тестовый модуль / 588 строк.
- Это самый «связный» из крупных файлов: 83 функции, только 4 исходящих модульных ребра. Разбиение здесь — скорее гигиена, чем срочность.

### 6.7 `crates/neko-api/src/client.rs` (2 009; 1 871 prod)

- Один `impl Client`: 102 метода, 1 648 строк.
- 1 тестовый модуль / 138 строк, использует `include_str!("client.rs")` — при выносе путь менять на `../client.rs`.
- Разбить по фичам: `client/{catalog,runtime,testing,zapret,warp,dns,layer,import,system}.rs`.
- `Client` остаётся одним enum; меняется только расположение `impl`-блоков.

---

## 7. Скрипты

Сейчас скрипты лежат в `tmp/refactor-analysis/scripts/`; этап 0 переносит их в `scripts/` (пути в командах ниже — уже целевые).

| Скрипт | Назначение | Когда запускать |
|---|---|---|
| `scripts/rs_metrics.py` | таблица «крейт/файл: строки, тесты, fn, pub, unwrap» | перед и после каждого этапа |
| `scripts/check_structure.py` | падает на новых god-файлах/impl/функциях; allowlist сокращается | в `just static-check` и локально |
| `scripts/extract_test_modules.py` | вынос inline-тестов; `--dry-run`; пропускает `include*!` | этап 1 |
| `scripts/run_file_maps.sh` | перегенерирует `filemaps/` через `rust-file-map` | перед планированием следующего этапа |

`rust-file-map` — из `rust-file-map`, отдельный workspace, на этот проект не влияет. Он даёт то, чего не даёт grep: точные диапазоны, методы внутри impl, ветки, вложенность, call-graph, кластеры и рекомендации с номерами строк.

---

## 8. Критерии приёмки и метрики

### 8.1 Целевые пороги

| Метрика | Сейчас | После этапов 1–2 | Цель (после 3–5) |
|---|---:|---:|---:|
| Файлов > 1 500 production-строк | 22 | 16–18 | ≤ 8 |
| Файлов > 3 000 production-строк | 5 | 1–2 | 0 |
| Самый большой файл (production) | 9 878 | ~1 240 (`app/testing.rs`) | ≤ 1 500 |
| Тестовых строк в одном файле | 3 955 (`tui/app.rs`) | ≤ 2 550 (`actor/tests.rs`) | ≤ 1 000 |
| Самый большой тестовый модуль | 2 548 (`actor/tests`) | нет модулей > 800 | ≤ 800 |
| Самый большой `impl` (методов) | 125 | ≤ 27 | ≤ 60 |
| Самая большая функция | 2 147 | 409 (`run_blocking`) | ≤ 300 |
| `AppService` pub-методов | 101 | 101 (без изменений) | 101 (фасад) |
| `neko-tui` pub-модулей | 16 | 16 | 1 (`app`) + `run` |
| `warp` cfg-мест | 277 | 277 | 0 или честная опция |

`actor/tests.rs` после этапа 1 остаётся одним файлом на 2 548 строк; его стоит разбить по домену (`actor/tests/groups.rs`, `catalog.rs`, …) в рамках этапа 2e.

### 8.2 Проверки на каждом этапе

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings   # как в CI
cargo test --workspace
python3 scripts/verify-static.py
python3 scripts/check_structure.py --root .
git diff --stat   # ожидаемый масштаб
```

Для структурных этапов дополнительно:

- `git diff --color-moved=dimmed-zebra` — видно, что код переехал, а не переписан;
- сравнить число `pub fn` в `AppService` до/после (должно совпасть);
- сравнить число тестов (`cargo test --workspace -- --list | wc -l`) до/после;
- `cargo check --workspace` до/после — не должно замедлиться больше чем на 10%.

### 8.3 Как измерять эффект

- `rs_metrics.py` — те же таблицы до/после (файл `metrics-before.md` / `metrics-after.md`).
- `rust-file-map` — `Largest item`, `Largest containers`, `Refactoring recommendations` по тем же файлам.
- `git log --numstat` — churn по файлу: после разбиения изменения должны распределяться, а не сходиться в один файл.

---

## 9. Риски и как их снижать

| Риск | Вероятность | Снижение |
|---|---|---|
| Механический перенос ломает приватность (`private` поля/функции) | высокая на этапе 2 | компилятор ловит сразу; расширять до `pub(crate)` точечно, не до `pub` |
| `include_str!`/`#[path]` ломаются при переносе тестов | средняя | экстрактор пропускает такие модули; список — в `README.md` |
| Огромный diff невозможно ревьюить | высокая | один модуль = один коммит; `git mv`; `--color-moved`; без логики |
| Тесты «переехали, но перестали проверять» | низкая | число тестов до/после; `cargo test` зелёный; тесты не редактируются |
| `UiState`-разбиение задевает borrow-checker | высокая (этап 3) | по одной субструктуре; начинать с `zapret`/`dns`; не совмещать с фичами |
| Правило «один backend» нарушается при появлении сервисов | средняя | `AppService` остаётся единственным `pub`; сервисы `pub(crate)`; ADR на изменение |
| Новые крейты замедляют сборку | средняя (этап 6) | только по `--timings`; не больше одного крейта за итерацию |
| `verify-static.py` проверяет тексты файлов и сломается от переезда | **высокая** | `scripts/verify-static.py` читает `control/app.rs`, `tui/app.rs`, `store/actor.rs` и др. по путям; при разбиении обновить пути/поиск. Это надо сделать в том же коммите. |

Последний пункт особенно важен: `verify-static.py` (строки 418–440) читает конкретные файлы (`actor.rs`, `control/app.rs`, `coordinator.rs`, `tui/app.rs`, `state.rs`, `input.rs`, `modal/mod.rs`, ...) и ищет в них инварианты. После разбиения эти проверки должны искать по каталогу, а не по файлу. Иначе CI упадёт не из-за регрессии, а из-за переезда — и это будет выглядеть как «рефакторинг всё сломал».

---

## 10. Приложения

### 10.1 Полные таблицы

- `tmp/refactor-analysis/metrics.md` — крейты, топ-25 файлов, тестовые модули >600 строк.
- `tmp/refactor-analysis/files-accurate.json` — метрики по каждому файлу.
- `tmp/refactor-analysis/filemaps/*.md` — 17 AST-карт (точные диапазоны, методы, call-graph, кластеры, рекомендации).

### 10.2 Команды воспроизведения

```sh
cd ~/Dev/nekoray_tui4_rust
python3 tmp/refactor-analysis/scripts/rs_metrics.py --root . \
  --out tmp/refactor-analysis/metrics.md
python3 tmp/refactor-analysis/scripts/check_structure.py --root .
python3 tmp/refactor-analysis/scripts/extract_test_modules.py --dry-run --min-lines 200 --all
sh tmp/refactor-analysis/scripts/run_file_maps.sh
```

### 10.3 Что делать в ближайшую итерацию

1. **День 1:** этап 0 — скрипты в `scripts/`, allowlist, `just structure`, правило в `CONTRIBUTING.md`.
2. **День 2–3:** этап 1 — вынос тестов, начиная с `tui/app.rs`, `tui/state.rs`, `modal/mod.rs`, `store/actor.rs`, `migrations.rs`. После каждого файла — `cargo test -p <crate>`.
3. **День 4:** этап 2a — четыре готовых impl-блока `control/app.rs` в `dns.rs`, `warp.rs`, `zapret.rs`, `connect.rs`; `catalog` → `pub(crate)`.
4. **День 5:** этап 2d — `modal::render` по семействам (наименьший риск среди «содержательных» разбиений).
5. **Дальше:** 2b (`control/app.rs`) и 2c (`handle_modal_key`) — по одной итерации на модуль.

После этого проект перестаёт быть «три файла по 10 тысяч строк» и становится тем, чем он уже является по крейтам: набором подсистем с понятными границами.
