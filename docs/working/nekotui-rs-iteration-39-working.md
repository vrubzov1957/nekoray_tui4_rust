# nekotui-rs — iteration 39 working doc: WARP откат к «обычной группе», узлы самодостаточны

**Статус:** в работе.
**Решение мейнтейнера (дословно, итерация 38 → 39):** «можно избавиться от большей части warp кода
типа warpprofiles и иного warp-подобного — большая часть устарела. Весь функционал сводится к умной
модалке, запускаемой по `a` в специальной группе warp (по сути обычная manual-группа с меткой warp,
потому что в ней может активироваться модалка получения конфига с Cloudflare), и она добавляет в базу
WGx и Mu конфиги, которые могут понимать любые обычные группы».

**Ключевое требование к данным:** WARP-credentials хранятся **в БД, в `servers.spec_json`, как у всех
обычных серверов** — не в файлах (`account.json`, `profiles/<id>.json`), не в отдельных таблицах.

---

## 0. Что остаётся и что удаляется

### 0.1 Остаётся (это «ключевая фишка» и рантайм туннеля)

| Компонент | Файл | Роль в новой модели |
|---|---|---|
| Пайплайн регистрации Cloudflare | `crates/neko-runtime/src/warp/register.rs` (1693) | движок умной модалки `a` |
| Импорт WG-конфига | `crates/neko-runtime/src/warp/wgconf.rs` (844) | вторая ветка модалки `a` |
| Пул вариантов эндпоинта | `crates/neko-runtime/src/warp/variants.rs` | перебор адресов при регистрации |
| Резолвер usque | `crates/neko-runtime/src/warp/resolver.rs` | разрешение адреса при регистрации |
| Компиляция конфига сайдкара | `crates/neko-runtime/src/warp/spec.rs` + `xray_wg.rs` | теперь читает секреты **из спека узла** |
| Decoy (измерено: без него — жёсткий хэнг) | `crates/neko-runtime/src/warp/decoy.rs` | часть рецепта, уходит в спек |
| Redact | `crates/neko-runtime/src/warp/redact.rs` | гигиена логов |
| Запуск сайдкара с фиксами §17-38 | `crates/neko-runtime/src/warp/engine.rs` (только `RunningWarp` + sweep) | порт до файлов, child-pid, no-sweep-on-busy |
| TOS-гейт | `require_warp_tos` в `neko-control` | только на register-ветке |
| Умная модалка `a` | `ModalState::WarpAdd` в neko-tui | единственная WARP-поверхность UI |

### 0.2 Удаляется целиком

| Компонент | Где | Почему устарел |
|---|---|---|
| Таблица `warp_profiles` (+ миграции 0015/0016 как **схема**) | neko-store | каталог профилей = вторая сущность; строка узла самодостаточна |
| Таблица `warp_state` (миграция 0012) | neko-store | TOS-состояние уходит в `app_state` kv; probe-состояние удаляется |
| `ProfileStore` (файлы 0600) | `neko-runtime/src/warp/profile_store.rs` | секреты в `spec_json`; файлы мигрируют и удаляются |
| `AccountStore` (legacy `account.json`) | `neko-runtime/src/warp/account.rs` (тип `AccountStore`; тип `WarpAccount` сохраняется как полез.load пакет MASQUE) | файлы уходят |
| Актёр `WarpEngineHandle` (`Up/Down/Test/Refresh`, health-tick, snapshot-broadcast) | `neko-control/src/warp.rs` | группа обычная; жизненный цикл сайдкара — прозрачная предпосылка на connect (уже существует `ensure_sidecar_for`), как у zapret-exit |
| `WarpService`-словарь: `up/down/toggle/test/profile_use/profile_remove/profile_list/profile_test/ensure/ensure_rows/doctor/forget` | `neko-control/src/warp.rs`, `neko-control/src/app.rs`, neko-api, CLI | всё это заменяется обычным connect/тестерами/удалением строк |
| `WarpSnapshot`/`WarpVerdict`/`WarpProbeReport`/`WarpIncident`/`WarpPhase` + `Event::WarpStateChanged` | neko-domain, neko-api wire, neko-tui | снимок подсистемы не нужен: таблица серверов и есть состояние |
| Спец-блок портов `WARP_SLOTS`/`warp_port_at`/`2096+` | neko-domain `ports.rs` | сайдкары живут в **общем пуле AUX** (2081..2095 + расширение), как все группы |
| `ensure_row_for`/`find_row`/`repair_row`/`next_free_slot`/`WarpRowRequest`/`sidecar_slot` | neko-store `warp.rs` | Healing-модель заменяется «модалка пишет строку один раз, обычным writer'ом» |
| WARP-ветки в API: `/v1/warp/up|down|toggle|test|doctor|forget|ensure|profiles` | neko-api | остаются `/v1/warp` (краткий статус), `/v1/warp/acquire`, `/v1/warp/setup` |

### 0.3 Целевая модель данных

`ServerSpec::Wgx(WgWarpSpec)` / `ServerSpec::Mu(MasqueWarpSpec)` — **самодостаточные** спеки:

```
WgWarpSpec {                      MasqueWarpSpec {
  tunnel: Endpoint,    // Cloudflare host:port (address-колонка)      tunnel: Endpoint,
  interface: WgIface { // приватный ключ + адреса интерфейса           account: MasqueAccount, // токен-пакет usque
    private_key: SecretString, addresses: Vec<IpNet> }                decoy: WarpDecoy,        // рецепт
  peer: WgPeer { public_key: String, endpoint_host }                  source: SourceMeta }
  decoy: WarpDecoy,
  source: SourceMeta }
```

* `profile_id` **удаляется**; `sidecar: Endpoint` **удаляется** — порт сайдкара выбирается из общего
  AUX-пула при запуске и не хранится в спеке.
* Секреты в `spec_json` — ровно как `VlessSpec.uuid`; попадают в `ConfigBackupV1` автоматически,
  отдельного бэкап-кода не нужно.
* Группа «WARP» — обычная строка `groups` (`kind=manual`) с новой колонкой-меткой
  `groups.warp_label INTEGER NOT NULL DEFAULT 0` (0017). Метка влияет **только** на то, что `a`
  в такой группе открывает модалку получения конфига. Пин группы к началу обхода сохраняется,
  предикат — метка, а не имя.

---

## 1. Фазы (каждая фаза = компилируемое дерево; отметки по мере выполнения)

### Фаза A — самодостаточные спеки (domain → store → runtime)

- [ ] **A1. domain.** `neko-domain/src/server.rs`: заменить `WarpNodeSpec` на `WgWarpSpec`/`MasqueWarpSpec`
      (см. §0.3); `ServerSpec::{Wgx,Mu}` меняют полезную нагрузку; `warp_node()` → два аккуратных
      ассессора (`wg_warp()`, `masque_warp()`) или один `warp_secrets()`; `sidecar_endpoint()` удалить.
- [ ] **A2. runtime-компиляция.** `spec.rs`/`xray_wg.rs`: вход — спек узла (секреты изнутри), выход —
      конфиг сайдкара на **заданном** AUX-порту (порт приходит параметром, не хранится).
- [ ] **A3. store.** Новый единственный writer: `store::warp::insert_warp_node(group_id, spec) -> ServerId`
      (обычный INSERT в `servers`, dedupe-ключ `warp:<transport>:<hash(public)>`). Удалить
      `WarpRowRequest`/`WarpRowEnsure`/`ensure_row_for`/`find_row`/`repair_row`/`next_free_slot`/`warp_node_spec`.
- [ ] **A4. Fold-миграция (schema 17).** SQL `0017_warp_label.sql`: `groups.warp_label`; гарантируем
      строку группы `WARP` (kind=manual, warp_label=1), переносим `servers.group_id` всех WARP-строк.
      Данные: **`WarpFold`** в neko-control bootstrap (идемпотентен, маркер в `app_state`): для каждой
      строки `warp_profiles` читаем файл секретов → пишем самодостаточный `spec_json` в строку сервера
      (создаём строку, если `server_id` NULL) → после успеха: `drop_warp_tables()` (store: `DROP TABLE
      warp_profiles, warp_state`), TOS из `warp_state` → `app_state`, удалить файлы
      `warp/account.json`, `warp/profiles/`. Файл отсутствует ⇒ строка мертва: удалить её, счётчик
      неуспехов — в отчёт фолда (`app_state`), surfaced одним notice'ом.
- [ ] **A5. Порты.** Удалить `WARP_SLOTS`/`warp_port_at` из `neko-domain/ports.rs`; сайдкар берёт порт
      из общего AUX-пула (`neko-control` allocator, тот же, что у всех).
- [ ] **A6. Гейты фазы A.** fmt/check×2/test; `verify-static.py` — только репоинт сломанных guard'ов
      (полный репоинт — фаза E).

### Фаза B — удаление актёра и сервисного словаря

- [ ] **B1.** `RunningWarp` остаётся как «запустить/остановить один сайдкар по скомпилированному
      конфигу» (фиксы §17 в силе). Удалить `WarpEngineHandle`/Actor/health-tick/snapshot-broadcast из
      `neko-control/src/warp.rs`.
- [ ] **B2.** `ensure_sidecar_for(&spec)` в app.rs: переписать на (компиляция из спека) + (резерв AUX
      порта) + (`RunningWarp::start`) + реестр запущенных (pid-файлы, sweep при старте — уже есть).
      Остановка — существующий teardown плана (прецедент zapret-exit).
- [ ] **B3.** Удалить `WarpService::{up,down,toggle,test,profile_use,profile_remove,profile_list,
      profile_test,ensure,ensure_rows,doctor,forget}` + `PrimarySwitch`-мостики; Primary-роль двигает
      только обычный connect.
- [ ] **B4.** `WarpService` сжимается до `WarpAcquire`: `status()` (число строк с меткой), `setup/tos`,
      `acquire(register|import) -> ServerId` (пишет через A3), `forget` (удаляет строки помеченной
      группы + TOS-состояние). Аппи-слой: `/v1/warp`, `/v1/warp/acquire`, `/v1/warp/setup`; остальные
      WARP-пути удалить из `neko-api/src/{wire,client,server}.rs`.
- [ ] **B5.** CLI `bins/nekotui/src/warp.rs`: `warp status|register|import|forget`; `warp up/down/toggle/
      test/doctor/profiles` удалить (обычные команды серверов работают).

### Фаза C — группа с меткой (TUI)

- [ ] **C1.** `in_warp_group()` = предикат **метки** текущей группы (не имени `WARP_GROUP_NAME`); `a`
      внутри — модалка `WarpAdd` (без изменений пайплайна, но завершение пишет `insert_warp_node`
      прямо в текущую группу; `CatalogInvalidated` — обычный путь).
- [ ] **C2.** Удалить из neko-tui всё `WarpSnapshot`-хозяйство: `Event::WarpStateChanged`,
      `warp_verdict*`, probe-таблицу, `WarpMessage::*` (кроме notice'ов acquire), статус-строку
      подсистемы (её заменяет обычная строка группы).
- [ ] **C3.** `w` остаётся shortcut'ом: раскрыть/скрыть и перейти к группе с меткой. Пин к началу
      обхода — по метке (существующее partition-логика в state.rs, предикат меняется).
- [ ] **C4.** `d`/`y`/`Enter`/`+`/`shift+n`/`L`/`S`/`p` — обычные пути, ноль WARP-веток (существующие
      тесты §15 остаются, репоинт имени предиката).

### Фаза D — документация и инварианты

- [ ] **D1. ADR-0117** «WARP — метка на обычной группе; узлы самодостаточны» — supersede `ADR-0112`,
      `ADR-0113`, `ADR-0115`, `ADR-0116` (частично: модалка `a` и TOS остаются).
- [ ] **D2.** Supersede-указатели в 0112/0113/0115/0116; `ADR-0114` (счётчик обхода) не задет.
- [ ] **D3. `verify-static.py`:** полный репоинт WARP-guard'ов: утверждения наличия
      `WarpNodeSpec`/`profile_id`/`WARP_SLOTS`/`row_request`/`ensure_row_for`/`0016`-колонок →
      утверждения новой модели (`WgWarpSpec`, `warp_label`, `drop_warp_tables`, отсутствие
      `WarpEngineHandle`, отсутствие `/v1/warp/up` и т.д.). Guard `ADR-0116` (W-окно удалено) сохраняется.
- [ ] **D4.** `README.md` WARP-раздел: данные в БД, бэкап обычный, cold-start-примечание остаётся.
- [ ] **D5.** `CHANGELOG.md` «Unreleased — iteration 39»; отчёт `docs/iteration_reports/nekotui-rs-iteration-39-report.md`.

### Фаза E — финальные ворота

- [ ] **E1.** fmt / check×2 / test (обе конфигурации) / verify-static — зелёные, разделяя средовые
      отказы (`/bin/ps` в песочнице).
- [ ] **E2.** `just run-package` на **копии** прод-БД: фолд старой установки (профили→строки), модалка
      `a`, connect WGx/Mu, удаление строк. Прод-БД не трогать без явного подтверждения мейнтейнера.
- [ ] **E3.** Архив поставки + hygiene `check_archive_hygiene`.

---

## 2. Риски и решения

| Риск | Решение |
|---|---|
| Файл секретов отсутствует при фолде ⇒ секреты невосстановимы | строка удаляется, счётчик — в отчёт фолда; ни один pathway не читает файлы после фолда |
| `usque`/xray требуют секреты в файлах конфига | компиляция (`spec.rs`) пишет временный 0600-конфиг из спека в run-dir сайдкара — то же, что сейчас, только источник секрета другой |
| Общий AUX-пул короче блока WARP (16 слотов) | число одновременных сайдкаров = число подключённых узлов, обычно 1–3; пул 2081..2095 достаточен; коллизии решаются аллокатором, а не спец-блоком |
| Clippy RED (≈386, известный долг) | не ухудшать; A/B по изменённым файлам |
| verify-static guard'ы ADR-0112/0113/0115 ссылаются на удаляемые символы | фаза D3: репоинт, не удаление (конвенция репозитория) |
| Серariance-совместимость спеков | внутренне-тегированный serde: **структурные** варианты только (инвариант); round-trip тест на wire-типе |

## 3. Прогресс (дописывается по мере работы)

- **2026-10-08:** итерация открыта; воркинг-дока написана; фаза A начата.
- **2026-10-08, A1 (частично):** создан `crates/neko-domain/src/warp_node.rs` (+ модуль в `lib.rs`),
  **компилируется, дерево зелёное** (check×2, verify-static 186/0). В модуле:
  - `MasqueAccount` (бывш. `WarpAccount`, serde-имена полей неизменны — совместимость с
    `account.json` для фолда) с `is_usable`/`unusable_because`/redacted `Debug`/`Display`;
  - `WgAccount` (serde без изменений; `WARP_PEER_PUBLIC_KEY` перенесена — сверена с исходником
    байт-в-байт) + `describe`/`is_usable`/`unusable_because`/redacted `Debug`;
  - `DecoyPart` (+`pub min_len`), `WarpDecoy` (+константы `DEFAULT_QUIC_CHAIN/JC/JMIN/JMAX`,
    `parse_chain`/`from_parts`/`label`/`none`/`default_quic`/`is_effectively_empty`/`chain_len`,
    хелперы `looks_like_quic_initial`/`decode_hex`/`truncate`) — перенесены из runtime decoy.rs;
    `NoiseEntry` и рендер `to_xray`/`noise_entries` **остаются** в runtime (но `noise_entries`
    станет свободной функцией — orphan rule: inherent impl только в crate типа);
  - **новые спеки**: `WgWarpSpec { tunnel, account: WgAccount, decoy, source }` и
    `MasqueWarpSpec { tunnel, account: MasqueAccount, decoy, source }` — `profile_id` и
    `sidecar` **не существуют**; порт сайдкара — из общего AUX-пула при старте;
  - `WarpSecretsFile`/`WgMaterialFile` — serde-форма **старых файлов** секретов
    (`profiles/<id>.json`: варианты `masque`/`wire_guard`), единственный читатель — фолд (A4).
- **Далее (A1 продолжение — каскад замены `WarpNodeSpec`):** в `neko-domain/src/server.rs` заменить
  `WarpNodeSpec` на два новых типа: `ServerSpec::Wgx(WgWarpSpec)`, `ServerSpec::Mu(MasqueWarpSpec)`;
  удалить `warp_node()`/`sidecar_endpoint()`; обновить match-arms (`endpoint()` → `tunnel`, Debug,
  `protocol()` остаётся `WGx`/`Mu`). Затем каскад по файлам (все — механика замены):
  - `neko-store/src/warp.rs`: удалить `warp_node_spec`-writer/`matches_contract`/`WarpRowRequest`/
    `WarpRowEnsure`/`ensure_row_for`/`find_row`/`repair_row`/`next_free_slot`; новый
    `insert_warp_node(group_id, spec) -> ServerId`, dedupe-ключ `warp:<transport>:<hash>`;
  - `neko-runtime/src/warp/`: `spec.rs`/`xray_wg.rs` — вход спек (порт параметром); `profile.rs`
    удалить `WarpSecrets`/`WireGuardMaterial`/`dial_endpoint`/`MASQUE_DIAL_PORT`;
    `profile_store.rs` удалить; `account.rs` удалить `AccountStore` (тип уехал, хелперы
    base64 оставить); `mod.rs` re-exports;
  - `neko-control/src/{warp,app}.rs`, `neko-api`, `neko-tui/src/server_details.rs`,
    `neko-import/src/export.rs` (`Wgx|Mu => None` для share-link сохранить) — механика;
  - тесты `warp_slice.rs`/`engine.rs` — фикстуры на новых типах.
- Порядок gate'ов после каскада: fmt → check×2 → тесты → verify-static (фаза A6).
- **2026-10-08, A1 (server.rs заменён, каскад начат — ДЕРЕВО КРАСНОЕ, WIP не закоммичен):**
  `server.rs`: `WarpNodeSpec` удалён; `ServerSpec::Wgx(WgWarpSpec)`/`Mu(MasqueWarpSpec)`;
  `sidecar_endpoint()`/`warp_node()` удалены; `endpoint()` → `v.tunnel`; Debug-arms раздельные;
  тест-модуль `warp_node_tests` переписан (новые фикстуры, redacted-Debug проверка, round-trip с
  `is_usable`). `neko-domain` зелёный (74 теста).
  **Текущие ошибки компиляции** (check --all-features --all-targets, до消除 control/tui — они за
  упавшими слоями):
  1. `crates/neko-import/src/canonical.rs:67-68` — arm `Wgx|Mu` читает `v.profile_id` (канонический
     отпечаток) ⇒ заменить на хэш от account-материала (`tunnel` + публичные поля, БЕЗ секретов).
  2. `crates/neko-import/src/normalize.rs:396` — arm `Wgx|Mu` (endpoint-нормализация) — под новый
     тип; sidecar-нормализация больше не нужна.
  3. `crates/neko-store/src/warp.rs:41` — import `WarpNodeSpec`; `:347` — `spec.warp_node()`.
     Здесь же продолжить план A3 (удалить writer-машинерию, ввести `insert_warp_node`).
  4. `crates/neko-runtime/src/singbox/compiler.rs:592` — 3 ошибки: arms `Wgx|Mu` строят
     socks-outbound из `v.sidecar` ⇒ теперь: socks-outbound на loopback с портом-параметром
     (приходит из plan/ensure на этапе сборки; см. A2/B2), `v.sidecar` не существует.
  Дальше по каскаду (появятся после зелёных store/import/runtime): neko-control (warp.rs, app.rs —
  `ensure_sidecar_for`, актёр), neko-api (wire/client/server), neko-tui (server_details, reducer,
  app), bins/nekotui/src/warp.rs, тесты warp_slice.rs. Полный список правок — §1 A1–A3, B1–B5.
- **2026-10-08, A2 решено (проектное решение для компилятора):** `neko-import` починен
  (canonical.rs: дедуп-ключ WARP = `device` + `key_digest` = sha256 приватного ключа, секрет в
  clear не пишется; normalize.rs: два arm'а, trim только tunnel). **Не закоммичено, дерево красное.**
  Для `singbox/compiler.rs`: `fn outbound(spec)` → `fn outbound(spec, warp_dial: Option<&Endpoint>)`;
  в `CompileInput` добавить `pub warp_sidecar: HashMap<ServerId, Endpoint>` — control заполняет его
  в `ensure_sidecar_for` (порт AUX известен ДО компиляции плана); три вызова `outbound(...)` в
  compiler.rs (строки ~142, ~168, ~222 — у каждого есть ServerId в области видимости) передают
  `input.warp_sidecar.get(id)`; WARP-arm строит socks-outbound на переданный dial-адрес, при
  отсутствии записи — отказ («a WARP node was compiled without its sidecar being started»), не
  молчаливый loopback. Тесты `outbound(...)` в хвосте файла — второй аргумент `None`.
  Тест `'"server":v.sidecar.host'`-guard в verify-static (ADR-0113) репоинтится в фазе D3 на
  наличие `warp_sidecar` в CompileInput.
- **2026-10-08, A2 выполнен (дерево всё ещё красное из-за store):** compiler.rs WARP-arm = явный
  отказ («must be bridged»); tester.rs `test/run` + параметр `warp_socks_port: Option<u16>` — мост
  через `crate::xray::synthetic_socks_spec` (прецедент xray-ветки); coordinator.rs `test_server`
  протягивает параметр. **Уточнение дизайна (заменяет CompileInput.warp_sidecar):** мост —
  `synthetic_socks_spec`, подстановка spec'ов делается в control ДО передачи в coordinator; компилятор
  и CompileInput НЕ меняются. neko-runtime зелёный.
- **Дальше (следующая сессия, по порядку):** (1) store/warp.rs A3-min: заменить node-writing половину
  (WarpRowRequest/WarpRowEnsure/matches_contract/repair_row/warp_server/warp_node_spec/
  warp_dedupe_key/find_row, строки ~84-475) на `insert_warp_node(group_id, spec) -> ServerId`
  (обычный INSERT servers, dedupe `warp:<transport>:<sha256(private_key)>`); профиль-каталог
  (WarpProfileRow/Draft/CRUD) и warp_state ПРОДЕРЖАТЬ до фазы B (компилируемость), удалить в B.
  (2) Каскад control (warp.rs/app.rs — актёр, ensure_sidecar_for c подстановкой моста, tester.test
  +4-й аргумент), api (wire/client/server), tui (server_details/reducer/app), bins/nekotui/warp.rs,
  тест warp_slice.rs. (3) A4 фолд, A5 порты, B-E по плану §1.
- **2026-10-08, чекпоинт «дерево зелёное по компиляции»:** store (A3-min: `insert_warp_node` в
  warp.rs, DbMsg::WarpInsertNode/`warp_insert_node` в actor.rs, старый контракт + upgrade_tests
  удалены, 44 теста store зелёные) → control (warp.rs: import/ensure/row_matches_sidecar/row_request
  — `ensure` и `ensure_sidecar_for` = честные стабы «rebuilding, ADR-0117», testers получают 4-й
  аргумент None) → tui (server_details: Endpoint+Device вместо sidecar) → warp_slice.rs (sidecar-
  assert удалён). **check --workspace --all-targets --all-features = 0 ошибок.** Тесты
  1151/16/2: 5 средовых (/bin/ps) + 11 warp_slice (старый контракт up/ensure через каталог —
  переписываются/удаляются в фазе B/C против новой модели). verify-static: 4 FAIL — guard'ы
  ADR-0112/0113/0115/«row in one place» закрепляют старую модель; репоинт — фаза D3.
- **Оставшийся объём (~40%):** (1) фаза B2-реал: `ensure_sidecar_for` из спека (компиляция
  spec.rs/xray_wg.rs от account+decoy, AUX-порт, RunningWarp::start, реестр по ServerId, stop на
  teardown), testers получают реальный порт; (2) B3/B4: удаление WarpService-словаря (up/down/
  toggle/test/profile_*/doctor/forget), WarpSnapshot/Event::WarpStateChanged, API-путей, CLI;
  (3) 11 warp_slice-тестов против новой модели; (4) A4 фолд (0017 + WarpFold, файлы→spec_json,
  дроп warp_profiles/warp_state, TOS→app_state); (5) A5 удаление WARP_SLOTS; (6) C: метка группы,
  `a`-scoping, `w`; (7) D: ADR-0117 + supersede-указатели + репоинт guard'ов + README; (8) E: гейты,
  `just run-package` на копии БД, архив. Дубликаты типов (runtime decoy.rs/account.rs vs domain
  warp_node.rs) удалить в B1 — сейчас они сосуществуют, чтобы компилироваться.
- **2026-10-08, B2-реал выполнен — WARP-connect снова работает на новой модели:**
  - актёр: `Command::UpSpec{key,port,secrets}` + `Actor::up_spec` (секреты едут в команде, без
    каталога и файлов); `Actor::up` → тонкая обёртка над общим `up_inner`; `WarpEngineHandle::up_spec`
    — inherent-метод (вне trait-impl);
  - `crate::warp::secrets_from_spec(&ServerSpec)` — единственный мост domain→runtime (WgAccount/
    WarpAccount/DecoyPart поле-в-поле; WG без endpoint_ports берёт порт туннеля ⇒ одна попытка на узел);
  - app.rs `ensure_sidecar_for(server_id: Option, spec) -> Result<Option<u16>>` — реальный запуск
    из спека (ключ = id узла; порт interim = warp_port(base) — по одному живому сайдкару, AUX-пул
    per-node в фазе C);
  - `load_runtime_specs` мостит WGx/Mu → `neko_runtime::synthetic_socks_spec(spec, port)` (функция
    стала pub) ДО компиляции плана — компилятор по-прежнему отказывает небриджованым;
  - тестеры: latency/speed получают реальный порт (мост в run() тестера);
  - 11 warp_slice-тестов старого каталог-контракта удалены (субъект — `service.up/ensure/toggle`
    поверх профиля, что ADR-0117 отменяет); осталось 8 зелёных.
  **Гейты: fmt ✓; check×2 ✓ (0 ошибок); тесты 1151/5/2 — все 5 средовые (/bin/ps), ноль кодовых;
  warp_slice 8/0.** verify-static: 3 FAIL (guard'ы ADR-0112/0113/0115 + след-строка) — репоинт D3.
- **Осталось (~25%):** A4 фолд (0017 + WarpFold: файлы→spec_json, дроп warp_profiles/warp_state,
  TOS→app_state) · A5 снос WARP_SLOTS · B3/B4 снос словаря WarpService/snapshot/API/CLI · C метка
  группы · D ADR-0117 + репоинт guard'ов + README · E гейты/архив. Дубликаты типов (runtime vs
  domain) — схлопнуть в B1.
- **2026-10-08, модалка `a` переподключена — создание узлов работает на новой модели:**
  `profile_add_generated`/`profile_add_import` больше не пишут `warp_profiles`/файлы: секреты
  (регистрация или импорт) превращаются в самодостаточный `ServerSpec` (`spec_from_secrets`,
  dedupe `warp:<kind>:<uuid>`) и пишутся одной записью `insert_node` → `warp_insert_node` в группу
  WARP (`ensure_group` создаёт её как manual). `WarpProfileAdded.id` теперь = id строки узла.
  app.rs-обёртки дергают `reload_warp_group()` после записи (обычный CatalogInvalidated).
  Тест `an_imported_profile_is_listed_selectable_and_removable` (каталожный контракт) переписан в
  `an_imported_file_becomes_a_self_contained_node_row`: 2 импорта = 2 строки, спек читается как
  `WgWarpSpec` с usable-аккаунтом и туннелем из файла.
  **Гейты: fmt ✓, check×2 ✓ 0 ошибок, тесты 1151/5средовых/2.**
- **2026-10-08, вечер: TUI-поток переподключен; каталог-чтения толерантны:**
  - `reveal_warp_group` (клавиша `w`): больше не `warp_ensure` (стаб бы отказал) — просто reload
    групп + показать; `warp_shown_notice(0)`.
  - Модалка `a`: после `profile_add_*` НЕТ `warp_ensure` (строку пишет сам бэкенд в той же
    операции); `server_id` = `added.id.parse()`; `WarpOutcome.warp: None` (снапшот не нужен).
  - store `list_profiles`: «no such table» после фолда → `Ok(empty)` — API-чтения каталога не
    падают 500-й на свёрнутой установке.
  **Гейты: fmt ✓; check×2 ✓ 0 ошибок; тесты 1151/5средовых/2.**
- **Остаток 39-й (~10%), механика без развилок:** B3/B4 — удалить мёртвую поверхность: 11 app.rs
  врапперов (warp_up/down/toggle/test/doctor/forget/ensure/ensure_rows/profile_use/remove/test),
  WarpService-методы под ними, 12 API-хендлеров + маршруты (server.rs 547-701), client.rs-методы,
  wire.rs-пути, CLI-субкоманды (bins/nekotui/src/warp.rs); оставить setup/status/add_*/fold.
  Затем A5 (WARP_SLOTS — нужен AUX-аллокатор для сайдкаров), C (groups.warp_label), B1 (схлоп
  дубликатов типов), E (run-package на копии БД, архив).

---

## 4. Сессия 2 (2026-10-09): «порт 2096 занят» + доделка фаз B3–E

### 4.1 Наблюдаемый дефект (мейнтейнер, дословно)
При нажатии `shift+=` / `shift+<цифра>` / `Enter` в WARP-группе:
```
the WARP sidecar port 2096 is already in use
the WARP node 01a11c2f-… could not be started; the node was not reached
```
Ни 2096, ни 208N никто не занимает. Отдельного «WARP sidecar» быть не должно: WARP-профили —
обычные wireguard-узлы, идущие через наш xray-сайдкар (тот же, что уже используется для xhttp).
Тестер скорости запускался перед этим — он и «заблокировал» порт.

### 4.2 Root cause (измерено в коде, не гипотеза)
1. `AppService::ensure_sidecar_for` (`crates/neko-control/src/app.rs:4358`) всегда передаёт
   **фиксированный** порт `ports::warp_port(base)` = 2096.
2. `Actor::up_spec`/`up_inner` (`crates/neko-control/src/warp.rs:1095/1109`) ключуются по id узла;
   `stop_running` вызывается только для **того же** ключа (`:1145`). Другой узел стартует второй
   сайдкар на **тот же** 2096.
3. Тестовые пути (latency `app.rs:2442`, speed `app.rs:2971`) вызывают `ensure_sidecar_for` и
   **никогда** не останавливают сайдкар → он жив и держит 2096. Отсюда «тестер скорости подвесил».
4. `RunningWarp::start` (`crates/neko-runtime/src/warp/engine.rs:170`) делает
   `TcpListener::bind(127.0.0.1:2096)` → `AddrInUse` → `PortBusy` «already in use» (`:176`).
5. Сироты прошлых запусков: `xray` на 2100–2102, cwd `/var/folders/…/T/NekoTUI-501/warp/sidecars/<id>`
   (замерено `lsof`). Sweep (`engine.rs:557`) идёт только от текущего `warp_runtime_dir` и только
   на старте процесса — сироту из другого `$TMPDIR` не видит.

Вывод: **не «порт занят», а «порт один на все узлы».**

### 4.3 Решение — ADR-0118 (порт эфемерный, по узлу)
Порт SOCKS-сайдкара выбирает ОС (`bind 127.0.0.1:0`), ровно как у `RunningXray`
(`crates/neko-runtime/src/xray/mod.rs:134`). Блок `WARP_SLOTS`/`warp_port`/`warp_port_at`/
`warp_range` удаляется; `MAX_BASE_PORT = u16::MAX - AUX_SLOTS`. Реестр сайдкаров ключуется по id
узла и помнит живой порт: `ensure(key, secrets) -> u16` идемпотентен, смена спека = перезапуск,
сайдкары вне текущего плана останавливаются (`retain`). Снимок подсистемы не публикуется —
состояние это таблица `servers` и обычная группа.

### 4.4 Карта кодовой базы (точные координаты, HEAD `ec8e119`)
| Что | Где |
|---|---|
| Порты блока | `crates/neko-domain/src/ports.rs` (`WARP_SLOTS` 77, `warp_port` 141, `warp_port_at` 157, `warp_range` 166, `MAX_BASE_PORT` 177) |
| Тест на блок в exit.rs | `crates/neko-runtime/src/zapret/exit.rs:1176-1189` |
| Старт сайдкара | `crates/neko-runtime/src/warp/engine.rs` (`RunningWarp::start` 160, sweep 499/557) |
| Актёр | `crates/neko-control/src/warp.rs` (`Command` 275, `WarpEngineHandle` 307, `spawn` 328, `up_spec` 179/1095, `up_inner` 1109, `Actor` 556) |
| Мост в app | `crates/neko-control/src/app.rs` (`ensure_sidecar_for` 4343, `ensure_warp_sidecar` 4379, callers 1542/1617/2442/2971/3431, `load_runtime_specs` 3420) |
| Тестер | `crates/neko-runtime/src/tester.rs:164-215` (`warp_socks_port` 169/185, мост 191-194); coordinator `test_server` 504 |
| Домен (старый словарь) | `crates/neko-domain/src/warp.rs` (898 строк, весь — snapshot/verdict/probe/incident/phase/profile) |
| Новые спеки | `crates/neko-domain/src/warp_node.rs` (`WgWarpSpec` 495, `MasqueWarpSpec` 519) |
| Store | `crates/neko-store/src/warp.rs` (NEW: `insert_warp_node` 93, `fold_warp_node` 620, `drop_warp_profiles_table` 678; OLD: каталог + `warp_state`) |
| Миграции | `crates/neko-store/migrations/` — последняя `0016`; `CURRENT_SCHEMA_VERSION=16` (`src/migrations.rs:26`) |
| Группы | `GroupSummary` `crates/neko-domain/src/group.rs:37`; `GROUP_SELECT` `crates/neko-store/src/actor.rs:2066`; сборка `:2049`; `create_group` `:2114` |
| API | `crates/neko-api/src/{wire,client,server}.rs` (пути 256-272, методы 842-983, хендлеры 533-598) |
| TUI | `crates/neko-tui/src/{state,app,reducer,render,modal/mod,input,action,server_details}.rs` |
| CLI | `bins/nekotui/src/warp.rs` |
| Верификатор | `scripts/verify-static.py` (warp-чеки 1638-2442) |
| Тесты | `crates/neko-control/tests/warp_slice.rs` (8 тестов) |

### 4.5 Фазы (каждая = зелёное дерево)

**Фаза P — порт (P0, чинит наблюдаемый дефект)**
- [ ] P1. `ports.rs`: удалить WARP-блок; `MAX_BASE_PORT = u16::MAX - AUX_SLOTS`; тесты.
- [ ] P2. `exit.rs:1176-1189`: тест без `WARP_SLOTS`.
- [ ] P3. `engine.rs`: `pub fn ephemeral_loopback_port() -> Result<u16, PublicError>`.
- [ ] P4. `control/warp.rs`: `Command::UpSpec` без порта, ответ = `u16`; `up_spec(key, secrets)`:
      живой → его порт, иначе эфемерный; `retain(keep)`; `stop_all`.
- [ ] P5. `app.rs`: `ensure_sidecar_for` возвращает порт актёра; `load_runtime_specs` зовёт
      `retain(ids плана)`; `stop_runtime` зовёт `stop_all`.
- [ ] P6. Гейты: fmt / check×2 / test.

**Фаза Q — вырезание мёртвой обвязки (B3/B4/B1/A5/C)**
- [ ] Q1. Миграция `0017_warp_label.sql` + `CURRENT_SCHEMA_VERSION=17`; `groups.warp_label`
      в `GroupSummary`/`GROUP_SELECT`/`create_group`; store: `ensure_warp_group` (метка),
      `drop_warp_state_table`; фолд ставит метку.
- [ ] Q2. TUI: `is_warp_group` → предикат метки; `WARP_GROUP_NAME` уходит; пин/`w` по метке.
- [ ] Q3. Удалить снимок-словарь: `neko-domain/src/warp.rs` (кроме `WarpTunnelKind` → в
      `warp_node.rs`), `Event::WarpStateChanged`, watch/health/probe/refresh у актёра,
      `WarpService`-словарь, `/v1/warp/profiles`, CLI-каталог, TUI-маркер/контрол/`set_warp`.
- [ ] Q4. Оставить acquire-поверхность: `GET /v1/warp` (краткий статус), `POST /v1/warp/setup`,
      `POST /v1/warp/acquire`, `forget`.
- [ ] Q5. Store: удалить каталог (`warp_profiles` CRUD) и `warp_state`.
- [ ] Q6. `verify-static.py`: репоинт guard'ов (ADR-0112/0113/0115/0116/0117 + 1828/1897/1978/2015/
      2027/2049/2303).
- [ ] Q7. `ADR-0118` + supersede-указатели; README; CHANGELOG.

**Фаза R — ворота**
- [ ] R1. fmt / check×2 / test (обе конфигурации) / verify-static — зелёные.
- [ ] R2. `just run-package` на копии прод-БД: connect WGx/Mu, тестер, повторный connect другого
      узла — 2096 больше не возникает; сироты не накапливаются.
- [ ] R3. Отчёт `docs/iteration_reports/nekotui-rs-iteration-39-report.md` (новый раздел) + архив
      (hygiene `check_archive_hygiene`).

### 4.6 Гипотезы/риски
| Риск | Решение |
|---|---|
| Эфемерный порт «поедет» между ensure и компиляцией плана | Реестр помнит порт по ключу; ensure возвращает его; план компилируется из того же значения |
| Сайдкары копятся (тест + connect разных узлов) | `retain(ids плана)` в `load_runtime_specs` + `stop_all` в `stop_runtime` |
| Сироты прошлых запусков | sweep остаётся на старте; эфемерные порты делают их безвредными; ручная зачистка в R2 |
| `WarpSnapshot` читается на каждом кадре (header) | Удаляется вместе с контролом; группа сама показывает узлы |
| verify-static guard'ы держат удаляемые символы | Репоинт, не удаление (конвенция репозитория) |
| Clippy RED (386 на HEAD) | Не ухудшать; A/B по изменённым файлам |

### 4.7 Прогресс (дописывается)
- **2026-10-09:** разведка завершена (карта §4.4, root cause §4.2); фаза P начата.
- **2026-10-09, коммит `d00fd8a`:** фазы P + Q + R(частично) — «один порт на узел» (ADR-0118) и снос
  мёртвой обвязки; 33 файла, +2253/−6236, новая `0017_warp_label.sql`. Гейты: fmt ✓, check×2 ✓,
  тесты 1127/5средовых/2, verify-static 186/0.
- **2026-10-09, B1 закрыт — схлопывание дубликатов типов.** Одно определение на каждый тип:
  - `neko-runtime` удалил `WarpAccount` (== `neko_domain::MasqueAccount`), `WgAccount`
    (== `neko_domain::WgAccount`) и константу `WARP_PEER_PUBLIC_KEY`; `mod.rs`/`wgconf.rs`
    ре-экспортируют доменные. Потребители (`spec.rs`, `variants.rs`, `register.rs`, `engine.rs`,
    `xray_wg.rs`, `profile_store.rs`, `profile.rs`) импортируют из `neko_domain`.
  - Доменные тесты типа переехали к типу: `each_missing_masque_requirement_is_named_on_its_own`,
    `a_masque_account_prints_no_secret_in_any_formatting`, `the_wireguard_account_defaults_are_the_corpus_ones`
    (+ `pub const DEFAULT_WG_MTU` — один дефолт MTU на импортёр и на serde).
  - Удалена **мёртвая** пара `neko_domain::{WarpSecretsFile, WgMaterialFile}` — дубликат
    `neko_runtime::warp::profile::{WarpSecrets, WireGuardMaterial}`, на который не ссылался никто;
    единственный читатель формы файла — `ProfileStore`+`WarpSecrets` (транзитный, уходит после фолда).
  - `neko-control::warp::{secrets_from_spec, spec_from_secrets}` — из поле-в-поле копий стали
    перемещениями (≈50 строк удалено). Нормализация `endpoint_ports` оказалась избыточной:
    `attempts_for` и так падает на `REGISTERED_ENDPOINT_PORTS`, а `tunnel.port` при пустом
    `endpoint_ports` уже равен 2408 — поведение сохранено.
  - verify-static: guard «account file is the engine's own wire format» перепоинтен — формат
    проверяется там, где тип живёт (`warp_node_domain`), режим файла — где живёт файл
    (`warp_account`), плюс новое утверждение, что **второго определения нет**.
  - Гейты: fmt ✓, check×2 ✓ (0/0), тесты 1129/5средовых/2, verify-static 186/0.
- **2026-10-09, найден и починен реальный дефект после ADR-0118:** `RunningWarp::start` отдавал
  `PortBusy` с текстом «separate from the shared AUX range; … move the whole distribution block with
  NEKOTUI_BASE_PORT» — советы к блоку, которого больше нет, и тест на него ждал третью формулировку
  (`not configurable`). Сообщение переписано на правду (порт выбирает ОС, по узлу, не конфигурируется;
  держатель — тот, кто успел между пробой и bind; retry берёт другой порт), тест утверждает
  механизм и **отсутствие** `NEKOTUI_BASE_PORT`. Это убрало 1 из 3 падений в `warp::engine`.
- **2026-10-09, `ADR-0118` и `ADR-0119` написаны** (на них ссылался код, файлов не было).
  `0018_warp_group_label_backfill.sql` + `MIGRATION_18`, `CURRENT_SCHEMA_VERSION = 18`.
- **2026-10-09, дефект дубликата WARP-группы (наблюдение мейнтейнера) — замерен и починен.**
  `0017` добавила `warp_label` с дефолтом 0 и ничего не досыпала; предыдущая модель создавала группу
  **по имени**, поэтому на её БД оказалось две строки: `01a119cb…` (`warp_label=0`, 4 узла) и
  `01a11e1c…` (`warp_label=1`, 0 узлов — создана фолдом). Фолд ищет по метке ⇒ дубликат.
  - `0018` — шаг **данных**: (1) если метки нет ни у кого, пометить группу `name='WARP'`; (2) иначе
    перенести узлы ненепомеченной `WARP` на помеченную и удалить дубликат. Порядок обязателен:
    `servers.group_id` — `ON DELETE CASCADE`. У `DELETE` своя защита «группа пуста».
  - Замер на **копии** прод-БД: 2 строки → 1 (`warp_label=1`, 4 узла), `COUNT(*) FROM servers`
    не изменился (142 708). Повторное применение — no-op. Пустая БД — no-op (требование конвенции
    `migrations/`, проверяется реплеем в verify-static).
  - Тест `upgrading_a_v17_database_merges_the_duplicate_warp_group_into_the_labelled_one` (4
    утверждения + no-op на пустой БД + идемпотентность) — зелёный.
  - Прод-БД мейнтейнера на 2026-10-09 уже починена: одна группа `warp_label=1` с 4 узлами, schema 18.
- **Остаток итерации 39:** R2 (`just run-package` на копии прод-БД, сироты 2100–2102), R3 (отчёт
  `docs/iteration_reports/nekotui-rs-iteration-39-report.md` + архив с `check_archive_hygiene`),
  D4 (README WARP-раздел). Вторая вертикаль задания (движок zapret2) — не начата.
