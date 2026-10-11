# NekoTUI — Snapshot (layer) Handbook v1

**Статус:** архитектурная конституция фичи «слепок состояния рантайма» и инструкция для реализации. После утверждения это единственный источник решений по фиче. Документ самодостаточен: исполнитель не должен заново проектировать систему и не должен принимать архитектурных решений, которых здесь нет.

**Что это за фича.** Пользователь одной клавишей сохраняет текущее состояние рантайма (профиль, режим SOCKS/TUN, системный прокси, primary и AUX-каналы с их портами и LAN-флагами, zapret-exit'ы, флаг цепочки). Другой клавишей это состояние восстанавливается транзакционно.

**База.** Репозиторий `nekotui.zip` (workspace 0.1.2), `implementation-foundation-handbook-v1.md`, `nekotui-implementation-chain-handbook-v1.md`, `nekotui-snapshot-supplement-v2.md`. Всё, что противоречит фактическому коду, исправлено здесь, а не в коде.

**Нормативные слова.** MUST / MUST NOT — обязательно / запрещено. SHOULD — рекомендовано, отступление требует записи в журнал решений. MAY — допустимо.

**Правило изменения.** Если реализация выявила логическую ошибку или противоречие, исполнитель MUST NOT менять поведение молча. Он MUST остановиться, описать проблему и предложить правку handbook (раздел 1, журнал). Тесты являются оракулом: тест, который падает из-за расхождения с этим документом, означает либо ошибку в коде, либо ошибку в документе; решает владелец фичи, не исполнитель.

**Обозначения.** **[К]** — проверено по коду в этой сессии; **[Г]** — решение или оценка; **[Н]** — не проверено, есть поведение по умолчанию (раздел 18).

---

## 1. Изменения относительно supplement v2 и журнал самопроверки

Этот раздел фиксирует, что изменено по сравнению с v2, и почему. Всё ниже обязательно к исполнению; v2 в части, противоречащей разделу, утратил силу.

### 1.1 Решения v2, подтверждённые без изменений

Отдельная таблица `runtime_layer`, а не `runtime_state.desired_json` и не config backup. Секреты (порт и пароль chain, ключи и порты WARP-сайдкаров) не сохраняются. Восстановление — одна транзакция через координатор с одним `apply_runtime`. Автоподъёма при старте нет ни в каком режиме. Клавиши `Shift+F` (сохранить) и `f` (восстановить). Chain-восстановление за гейтом. Слот AUX — смещение от `base`, а не от порта primary.

### 1.2 Решения, принятые в v2-handbook (уточнены)

| Тема | v2 | Здесь | Основание |
|---|---|---|---|
| Пароль TUN при восстановлении (Q3 v2) | запрос пароля в модалке | **пароль не запрашивается никогда внутри восстановления**; TUN без готовой авторизации пропускается с причиной | исполнение в фоновой операции не может безопасно показать системный запрос; ADR-0058 [К] |
| Отчёт восстановления | в `message` операции | то же, плюс отдельная категория итога через код ошибки операции (раздел 10.4) | `OperationSnapshot` не несёт результата [К] |
| Partial в футере | severity Error | `Finished` с ошибкой `LayerPartial`; severity определяется наличием `error`, а не только `state` (раздел 13.7) | `apply_backend_event` берёт severity только из `state` [К] |
| Capture | `OperationKind::LayerSave` | **без операции**: синхронный вызов, итог во флеш-сообщении | одна операция вместо двух; capture короткий, кроме чтения контейнера с бюджетом (раздел 7) |
| Chain-гейт | в v2 неясно, как он выглядит в коде | две константы возможностей, передаются в `plan_restore` явно (раздел 8.3) | тесты обязаны проверять оба состояния гейта без правки кода |
| Кнопка Restore | подсветка | подсветка + маркер `●` + закрепление от сворачивания (раздел 13.2) | ADR-0037 в том виде, как его применяют ADR-0137–0139 [К] |

### 1.3 Исправления после самопроверки по коду

Каждое пункт — ошибка, найденная при сверке логики с кодом. Тесты в разделе 16 привязаны к этим пунктам по имени.

| ID | Ошибка в v2 | Исправление в этом документе |
|---|---|---|
| F-01 | Chain в слепке с `chain = true` и отключённым гейтом: AUX поднимаются **напрямую**, то есть без цепочки, которую пользователь включил именно для того, чтобы их не было (нарушение fail-closed, CD-12). | При отключённом chain-гейте все AUX-члены слепка с `chain = true` пропускаются (`ChainNotRestored`). Primary поднимается сам по себе. Zapret — напрямую с M-6 (CD-13). Раздел 8.2, правило P10. |
| F-02 | Системный прокси: если прокси уже включён **нами** (журнал `enabled_by_us`), повторный вызов включения записывает наш же прокси как «состояние до» и при выключении возвращает на наш старый адрес. | Если прокси наш, сначала выключается (восстанавливается исходное OS-состояние), затем включается заново на новом primary. Раздел 9.5, SP-2. |
| F-03 | Откат после неудачной **проверки** (а не apply): apply уже поднял поколение `applied`, поэтому откат с `applied + 1` совпадает с уже применённым. | Поколение отката вычисляется в момент отката: `applied.generation + 1` от текущего значения. Раздел 9.4, RB-1. |
| F-04 | Восстановление выполняет публичные мутаторы (`set_system_proxy`, `zapret_enable_at`), которые будут проверять занятость гейта, и само себя заблокирует. | Внутри транзакции вызываются только внутренние функции (раздел 11.3). Публичные мутаторы проверяют гейт, внутренние — нет. |
| F-05 | Порт AUX, занятый **чужим** процессом, приводил к откату всей транзакции на этапе apply. | Занятость порта проверяется на preflight. Член (или exit) с занятым чужим портом пропускается с причиной `PortBusy`. Откат остаётся только для ошибок, возникших во время apply. Раздел 8.2, правило P12. |
| F-06 | Проверка результата (`verify`) сравнивала порты члена, которые для незакреплённых AUX неизвестны заранее. | Сравниваются: поколение; набор `(server_id, роль)`; закреплённые порты; готовность слотов тем же критерием, что `runtime_slot_is_ready`. Раздел 9.3. |
| F-07 | Таймаут вокруг apply: координатор может продолжать работу после таймаута, откат поверх неё — гонка. | Таймаута вокруг apply нет. Координатор сериализует команды и сам ограничивает свои операции (раздел 11.5). |
| F-08 | Флаг `tier_armed` мог оказаться вместе с `chain = true`, хотя `set_chain` при включении цепочки останавливает zapret-tier целиком. | `tier_armed` при `chain = On` всегда `false`. Раздел 8.2, правило P15. |
| F-09 | Слепок с `chain = true` и без primary в слепке объявлялся инвариантом невалидным. Но такое состояние возникает законно (primary отказал после включения цепочки), и заказчик требует его сохранить и отказать при восстановлении. | `chain = true` без primary — **допустимое** состояние слепка. Отказ происходит на восстановлении (`PrimaryMissingForChain`), а не на сохранении. Раздел 5.3. |
| F-10 | Цепочка, в которой после пропусков не осталось ни одного AUX, становилась «цепочкой из primary», что ломает смысл режима. | Если после пропусков AUX не осталось, цепочка восстанавливается как выключенная, с предупреждением `ChainNoAuxLeft`. Раздел 8.2, правило P10. |
| F-11 | Цель без членов (`socks = false`) считалась проблемой `normalize`. | Проверено: `DesiredRuntime::normalize` при `socks_enabled = false` очищает `connections` и `tun_enabled` и возвращает `Ok`. Отдельного пути для пустого слепка не нужно. Раздел 9.1, T5. |
| F-12 | Отмена (`cancel`) после начала apply не имела определённого поведения. | Отмена принимается до начала apply (T6), включая точки T2 и T5 с откатом T4. После начала apply операция отмене не подлежит, cancel API отвечает `RuntimeBusy`. |
| F-13 | Сохранение при неответе контейнерного CLI не имело правила, оставляло неполный слепок. | Сохранение **отказывает** по таймауту (`Timeout`), слепок не перезаписывается. Отсутствие контейнерного рантайма — нормальное состояние «нет exit'ов», а не ошибка. Раздел 7.2. |
| F-14 | Ошибки `LayerRolledBack` и `LayerRecoveryNeeded` выводились по подстроке сообщения. | Введены отдельные коды ошибок; UI решает только по коду (раздел 10.4). |
| F-15 | Восстановление с падением одного члена во время apply: в v2 не было явного правила. | Откат всей транзакции. Partial возможен только по итогам preflight, а не по сбою runtime. Раздел 9.4. Это сознательный компромисс (раздел 18, O-10). |
| F-16 | Esc на главном экране объявлен (`Action::Cancel`), но ничего не делает. | Esc на главном экране отменяет идущее восстановление, если отмена ещё принимается. Раздел 13.1. |
| F-17 | Закрытие TUI (`q`) во время восстановления в embedded-режиме убивало бы процесс посреди apply. | Выход запрещён, пока идёт восстановление (embedded). В daemon-режиме выход разрешён: демон продолжает операцию. Раздел 13.3. |

### 1.4 Ограничения, которые остаются

Удаление слепка в v1 не предусмотрено: только замена. Крах процесса во время восстановления не имеет журнала прогресса: повторный запуск восстановления сходится к той же цели (раздел 11.6). Переименование или удаление серверов, на которые ссылается слепок, не чистит слепок (раздел 8.4).

---

## 2. Цели, не-цели, критерии успеха

**Цели.** Сохранение и восстановление одной точкой; никаких скрытых побочных эффектов; восстановление, которое либо полностью успешно, либо откатывается к предыдущему состоянию, либо честно сообщает, что осталось незавершённым.

**Не-цели v1.** Несколько именованных слепков. Автосохранение и автовосстановление. Включение в config backup. Сохранение ключей, портов сайдкаров, пароля chain. Импорт серверов из слепка. Восстановление без подтверждения при любых пропусках. Вариант «восстановить без занятого порта» (только честный пропуск).

**Критерии успеха.** Все тесты раздела 16 зелёные. Live-спайки L1, L3, L6 пройдены на пиненных бинарниках. Никакая кнопка и никакая клавиша не вызывает apply во время восстановления. Ни один путь не записывает пароль или порт chain на диск. Цвет нигде не является единственным сигналом.

---

## 3. Глоссарий

| Термин | Значение | Где в коде |
|---|---|---|
| **Слепок** (snapshot, layer) | Единственная сохранённая запись `RuntimeLayer`. В UI — слово «слепок». В коде — `layer`. | `neko_domain::layer::RuntimeLayer`, таблица `runtime_layer` |
| **Intent** | Намерение рантайма: `DesiredRuntime`. Состав слепка берётся из intent. | `runtime_state.desired_json`, `RuntimeSnapshot.desired` |
| **Fact** | Фактическое состояние: `AppliedRuntime`. Порты слотов берутся из fact. | `RuntimeSnapshot.applied` |
| **AUX-номер (слот)** | Целое 1…15. Закреплённый порт `base + n`. | `neko_domain::ports::{AUX_SLOTS, aux_port}`; `aux_port` возвращает `Option<u16>` [К] |
| **Primary** | Один член с ролью primary; порт назначает координатор. | `RuntimeConnection.primary` |
| **Exit (zapret-exit)** | Контейнерный zapret, занимающий AUX-порт (ADR-0042, ADR-0047). Вне `DesiredRuntime`. | `ZapretService`, `ZapretExit`, `ZapretExitTarget` |
| **Tier (zapret-tier)** | Состояние движка zapret: `Idle`, `Armed`, `Starting`, `Running`, `Stopping`, `Failed`. | `ZapretEngineStatus` [К] |
| **Цель (target)** | `DesiredRuntime`, построенный из слепка для одного apply. | раздел 9.1 |
| **Verdict** | Результат чистой функции `plan_restore`: отказ или план с пропусками. | раздел 8 |
| **Гейт (layer gate)** | Один `tokio::sync::Mutex` на процесс, защищающий операции слепка и мутации рантайма. | раздел 11.2 |

---

## 4. Репозиторий: дерево, границы, зависимости

### 4.1 Фактические границы [К]

Граф зависимостей крейтов, как он есть:

- `neko-domain` — без зависимостей от других крейтов проекта.
- `neko-store` → `neko-domain`.
- `neko-platform` → `neko-domain`.
- `neko-import` → `neko-domain`.
- `neko-runtime` → `neko-domain`, `neko-platform`, `neko-import`.
- `neko-control` → `neko-domain`, `neko-store`, `neko-import`, `neko-runtime`, `neko-platform`.
- `neko-api` → `neko-domain`, `neko-control`.
- `neko-tui` → `neko-domain`, `neko-api`, `neko-control` (только типы представления и `ZapretExitStatus`, см. ниже), `neko-platform` (только буфер обмена).
- `AppService` создаётся **только** в `bins/nekotui/src/main.rs` и `bins/nekotuid/src/main.rs`.
- Все `impl AppService` сейчас находятся в `neko-control/src/app.rs` (7337 строк).

### 4.2 Правила границ для этой фичи

| Правило | Формулировка |
|---|---|
| B-1 | `neko-domain::layer` MUST NOT содержать I/O, `tokio`, `cfg(target_os)`, зависимости от `neko-platform`. |
| B-2 | `neko-control::layer` MAY вызывать `neko-store`, `neko-runtime` (через `AppService`-внутренности) и `neko-platform`. MUST NOT вызывать `neko-api` и `neko-tui`. |
| B-3 | `neko-api` MUST только переводить HTTP в вызовы `AppService` и обратно. Логики слепка в API нет. |
| B-4 | `neko-tui::layer_view` MUST быть чистым: функции от DTO `neko-domain` к строкам. Никаких вызовов `Client`. |
| B-5 | Вызовы `Client` из TUI MUST идти только через обработчики в `neko-tui/src/app.rs` и `PendingWork`. |
| B-6 | Новые типы для TUI MUST жить в `neko-domain` (DTO), а не в `neko-control`. Существующая зависимость TUI от `neko-control` для zapret не расширяется. |
| B-7 | `bins/*` MUST NOT содержать логики слепка. Изменения там допустимы только если меняется конструктор `AppServiceConfig`. |
| B-8 | Заимствования приватных полей `AppService` из другого модуля MUST быть `pub(crate)` и минимальными (раздел 11.3). |

### 4.3 Дерево файлов (целевое состояние)

Пометки: **NEW** — создаётся; **MOD** — меняется; без пометки — не трогается.

```text
crates/
  neko-domain/src/
    layer.rs                    NEW   типы слепка, RestoreFacts, RestoreVerdict, RestorePlan, plan_restore (чистая функция), LAYER_LOG_*
    lib.rs                      MOD   pub mod layer; реэкспорт
    operation.rs                MOD   OperationKind::LayerRestore
    error.rs                    MOD   ErrorCode::LayerRefused, LayerPartial, LayerRolledBack, LayerRecoveryNeeded
    dto.rs                      MOD   LayerSummary, LayerPreview; BootstrapSnapshot.layer (serde default)
  neko-store/
    migrations/0020_runtime_layer.sql   NEW
    src/migrations.rs           MOD   CURRENT_SCHEMA_VERSION 19 -> 20; MIGRATION_20
    src/layer.rs                NEW   чтение/запись runtime_layer, загрузка спецификаций серверов
    src/actor.rs                MOD   варианты DbMsg и методы DbHandle
    src/lib.rs                  MOD   mod layer
  neko-platform/src/
    net.rs                      MOD   port_is_free(addr) -> bool
    elevation.rs                MOD   tun_ready() -> bool (по ОС, раздел 12.2)
  neko-control/src/
    layer.rs                    NEW   чистые построители + impl AppService: capture, preview, restore_start, restore_task
    app.rs                      MOD   layer_gate, layer_stage; ensure_runtime_free(); внутренние варианты (раздел 11.3)
    operation_registry.rs       MOD   finish_with_error, finish_cancelled
    lib.rs                      MOD   mod layer; реэкспорт
  neko-api/src/
    server.rs                   MOD   маршруты; ApiErr::into_response — явные ветки новых кодов; api_minor = 2
    wire.rs                     MOD   тела запросов
    client.rs                   MOD   методы Client с ветками Embedded и Remote
  neko-tui/src/
    action.rs                   MOD   Action::LayerCapture, Action::LayerRestore; реестр клавиш
    input.rs                    MOD   F, f; тесты раскладки
    state.rs                    MOD   ModalState: четыре варианта слепка; UiState.layer
    layer_view.rs               NEW   чистые тексты модалок, футера, подсказки кнопки
    app.rs                      MOD   PendingWork.layer; обработчики; правило severity; guard; Esc
    render.rs                   MOD   BarHint с pinned; фильтр футера по LayerRestore
    modal/mod.rs                MOD   рендер модалок слепка
  neko-control/tests/layer_slice.rs     NEW   интеграционные тесты control-слоя
scripts/verify-static.py        MOD   check_layer_invariants
docs/adr/ADR-0140…0141              NEW
README.md, CHANGELOG.md             MOD
```

Не меняются: `neko-runtime` (координатор, компилятор, supervisor), `neko-import`, `neko-platform/src/system_proxy.rs`, `neko-platform/src/owner_lock.rs`, `bins/*` (кроме конструкторов при необходимости).

---

## 5. Домен: типы и инварианты

Все типы `neko-domain::layer` сериализуются через `serde`. Секретов в них нет по конструкции: нет полей для пароля, порта chain, ключей, учётных данных WARP.

### 5.1 Слепок

```rust
pub const LAYER_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeLayer {
    pub schema_version: u32,
    pub saved_at_ms: i64,
    pub profile_id: ProfileId,
    pub profile_name_hint: String,
    pub socks: bool,
    pub tun: bool,
    pub system_proxy: bool,
    /// Флаг цепочки. Порт и пароль chain-сессии не хранятся (ADR-0124, R11).
    pub chain: bool,
    /// Zapret-tier был армирован (`Armed`) без exit'ов. Только при `chain = false` (F-08).
    pub tier_armed: bool,
    pub primary: Option<LayerMember>,
    pub aux: Vec<LayerMember>,
    pub zapret: Vec<LayerExit>,
    /// База блока портов на момент сохранения. Нужна для пересчёта слотов (раздел 5.4).
    pub saved_base_port: u16,
    /// Информационно: сколько членов было поднято на момент сохранения.
    pub saved_running: u16,
    /// Информационно: сколько членов было запланировано.
    pub saved_planned: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerMember {
    pub group_id: GroupId,
    pub group_name_hint: String,
    pub server_id: ServerId,
    pub server_name_hint: String,
    /// `Some(1..=AUX_SLOTS)` для AUX, если канал имел поднятый порт; `None` иначе. Для primary всегда `None`.
    pub slot: Option<u16>,
    pub share_lan: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerExit {
    /// Slug стратегии (ADR-0085). Идентичность стратегии.
    pub strategy: String,
    pub name_hint: String,
    /// `Some(1..=AUX_SLOTS)`, если exit опубликован на порту блока; иначе `None`.
    pub slot: Option<u16>,
    pub share_lan: bool,
}
```

### 5.2 Инварианты слепка

Проверяются функцией `RuntimeLayer::integrity()` до любого решения и на сохранении (захват MUST гарантировать инварианты; нарушение на захвате — внутренняя ошибка, а не сохранение).

| ID | Инвариант | Нарушение означает |
|---|---|---|
| I-1 | `schema_version == LAYER_SCHEMA_VERSION` | `UnknownSchema` на восстановлении |
| I-2 | `primary` не более одного; `primary.slot == None`; `primary.is_some()` ⇒ `socks == true` | `CorruptLayer` |
| I-3 | Каждый `server_id` встречается не более одного раза среди `primary` и `aux` (ADR-0138) | `CorruptLayer` |
| I-4 | Каждый `Some(slot)` (членов и exit'ов) лежит в `1..=AUX_SLOTS`, и **никакие два** члена или exit'а не имеют одинаковый slot | `CorruptLayer` |
| I-5 | Повторение стратегии допустимо, если её slot'ы различны; одинаковые `(strategy, slot)` запрещены I-4 | — |
| I-6 | `socks == false` ⇒ `aux.is_empty()`, `primary.is_none()`, `tun == false`. Exit'ы от SOCKS не зависят (ADR-0048) и этим правилом не ограничиваются | `CorruptLayer` |
| I-7 | `chain == true` ⇒ `tier_armed == false` | `CorruptLayer` |

Чего **нет** среди инвариантов: `chain == true` без primary — допустимо (F-09); `tun == true` без primary — допустимо, восстановление пропустит TUN; `system_proxy == true` без primary — допустимо.

### 5.3 Почему `chain` без primary допустимо

Пользователь мог включить цепочку, после чего primary упал или был удалён. Заказчик требует сохранить такое состояние и **отказать** при восстановлении: «критически нужный компонент отсутствует». Если бы захват отказывал, пользователь потерял бы возможность сохранить текущее (ошибочное) состояние, а старый хороший слепок при этом был бы защищён только отказом — что тоже неверно. Поэтому захват сохраняет как есть, восстановление отказывает.

### 5.4 Слоты

Слот — это смещение фактического порта AUX-члена от **базы на момент сохранения**, если результат лежит в `1..=AUX_SLOTS`:

```text
slot = applied_port - saved_base_port,   если 1 <= slot <= AUX_SLOTS
slot = None                              иначе
```

Фактический порт берётся из **applied**: найти в `applied.connections` запись с тем же `server_id`, что у члена intent; её `socks_addr.port()`. Если такой записи нет (член не поднят) — `slot = None`. Порт primary в слепок не попадает.

Почему от базы, а не от primary: закреплённые клавиши `Shift+N` ставят `base + N` [К]; смещение от primary сломало бы их и не переживало бы смену базы. Исполнитель MUST NOT использовать смещение от primary.

При восстановлении закреплённый порт члена — `base_now + slot`. Это переживает смену `NEKOTUI_BASE_PORT`.

Незакреплённый член (`slot = None`) получает порт координатором автоматически (`find_available_port` после primary [К]). Это штатное поведение. Для такого члена отчёт не утверждает совпадения порта: сохранённого порта в слепке нет, сравнивать не с чем.

---

## 6. Персистентность

### 6.1 Схема

```sql
-- 0020_runtime_layer.sql
CREATE TABLE IF NOT EXISTS runtime_layer (
    id             INTEGER PRIMARY KEY CHECK (id = 1),
    schema_version INTEGER NOT NULL,
    saved_at_ms    INTEGER NOT NULL,
    payload_json   TEXT    NOT NULL
);
```

Миграция MUST быть аддитивной: новая таблица, без изменения существующих. [К] `migrations.rs` при `current >= CURRENT_SCHEMA_VERSION` выходит без проверки «схема новее известной»: старый бинарник откроет БД версии 20 и не тронет таблицу, которую не знает. Это безопасно только при аддитивности, поэтому правило закреплено тестом `migration_20_is_additive`.

### 6.2 Правила чтения и записи

- Запись MUST идти одной транзакцией `INSERT ... ON CONFLICT(id) DO UPDATE` с `schema_version` и `saved_at_ms`, дублирующими значения в payload.
- Чтение: если колонка `schema_version > LAYER_SCHEMA_VERSION` — `UnknownSchema`, payload не парсится.
- Ошибка парсения payload — `CorruptLayer`. Файл MUST NOT удаляться автоматически. Повторный захват может заменить его по явному подтверждению.
- Слепок не участвует в `ConfigBackupV1` и не переносится между установками (раздел 13, не-цели).

### 6.3 Методы хранилища (`DbHandle`)

| Метод | Назначение |
|---|---|
| `load_runtime_layer() -> Result<Option<RuntimeLayer>, PublicError>` | читает и парсит строку |
| `save_runtime_layer(layer: RuntimeLayer) -> Result<(), PublicError>` | пишет одной транзакцией |
| `load_server_specs(ids: Vec<ServerId>) -> Result<HashMap<ServerId, ServerSpec>, PublicError>` | спецификации для проверки `chain_support` и существования |
| `load_server_names(ids: Vec<ServerId>) -> ...` | имена и группы для `name_hint` (можно объединить с предыдущим) |

Очередь `DB_QUEUE_CAPACITY = 128` [К] не меняется. Каждая операция слепка делает не более трёх вызовов `DbHandle`.

---

## 7. Захват (сохранение)

### 7.1 Алгоритм

Вход: `capture(replace: bool) -> Result<LayerSummary, PublicError>`.

| Шаг | Действие | Отказ |
|---|---|---|
| C-1 | `layer_gate.try_lock_owned()`. Занято — `RuntimeBusy`. Гейт держится до конца шага C-8 | `RuntimeBusy` |
| C-2 | Прочитать `load_runtime_layer`. Если слепок есть и `replace == false` — `Conflict` с текстом «слепок уже сохранён; подтвердите замену» | `Conflict` |
| C-3 | Снимок рантайма: `runtime.snapshot()` (watch, атомарно). `intent = snapshot.desired` (если `None` — пустой intent: `socks = false`). `fact = snapshot.applied` | — |
| C-4 | Профиль: `active_profile()`; `profile_name_hint` из него | `NotFound`, если активного профиля нет |
| C-5 | Контейнер: `zapret_exits()` с бюджетом **10 с** (`tokio::time::timeout`). Ответ с `runtime = None` — нормально: `exits = []`. Истечение бюджета — `Timeout`, слепок не пишется | `Timeout` |
| C-6 | Члены: для каждого `c` в `intent.connections`: имена из `load_server_names`; `slot` по правилу 5.4 из `fact`; `primary` — флаг `c.primary` | — |
| C-7 | Exit'ы: для каждого exit из C-5: `strategy` slug, `name_hint`, `slot` по тому же правилу относительно `saved_base_port` (порт exit'а = `host_port`), `share_lan` | — |
| C-8 | `tier_armed = (engine status == Armed) && exits.is_empty() && !intent.chain`; `chain = intent.chain.is_some()`; `tun = intent.tun_enabled`; `socks = intent.socks_enabled`; `system_proxy = system proxy status == Enabled`; `saved_base_port = base`; счётчики из `fact`. Затем проверка инвариантов 5.2 и запись | `CorruptLayer` при нарушении (внутренняя ошибка) |
| C-9 | Запись `save_runtime_layer`. Итог: `LayerSummary` | `DatabaseError` |

Захват MUST NOT менять `generation`, процессы, `runtime_state`, журнал системного прокси.

### 7.2 Отказы захвата

- Бюджет контейнера истёк (F-13): `Timeout`, слепок не меняется. Сообщение: «контейнер zapret не ответил; слепок не сохранён, повторите».
- Контейнерного рантайма нет: это **не** отказ. Exit'ов нет, слепок сохраняется без них.
- Пустое состояние сохраняется как валидный слепок (`socks = false`).

### 7.3 Что видит пользователь

Итог захвата — флеш-сообщение (раздел 13.6). Список того, что сохранено, показывается в модалке «было / станет» при повторном захвате, а не отдельным экраном.

---

## 8. Восстановление: проверка до подтверждения

### 8.1 Фабрика фактов (control)

`plan_restore` — чистая функция. Все факты собирает control и передаёт в `RestoreFacts`:

| Факт | Источник |
|---|---|
| `active_profile_id`, `profile_exists` | `active_profile()`, `list_profiles` [К] |
| `servers: HashMap<ServerId, ServerFacts>` | `load_server_specs` для всех членов слепка; `ServerFacts { group_id, chain_support }`, где `chain_support` вычисляется так же, как в `chain_preflight` [К] |
| `strategies: HashSet<String>` | каталог zapret (`zapret_catalog()`) [К] |
| `container_runtime: bool` | `zapret_exits().runtime.is_some() && daemon` [К] |
| `tun_ready: bool` | `neko_platform::elevation::tun_ready()` (раздел 12.2) |
| `system_proxy_free: bool` | журнал системного прокси: `!(enabled_by_us && status == ExternallyModified)` и OS-состояние не чужое |
| `busy_ports: HashSet<u16>` | для каждого порта целевого набора: `port_is_free(addr)` (раздел 12.3); порты, принадлежащие нашему текущему рантайму, исключаются |

Бюджет фабрики: `zapret_exits()` — 10 с, остальное — по штатным таймаутам БД.

### 8.2 Правила `plan_restore`

Порядок проверок фиксирован. Первое условие отказа останавливает проверку. Пропуск (skip) не останавливает.

| # | Условие | Результат |
|---|---|---|
| P1 | Слепок отсутствует | вне `plan_restore`: `NotFound` (в TUI — модалка «слепка нет», запрос не отправляется) |
| P2 | `schema_version` неизвестна | `Refused(UnknownSchema)` |
| P3 | `integrity()` нарушен (5.2) | `Refused(CorruptLayer { reason })` |
| P4 | Профиль отсутствует | `Refused(NoProfile)` |
| P5 | `profile_id != active_profile_id` | `Refused(ProfileMismatch { wanted, active })` (решение v2 Q6, O-6) |
| P6 | `chain == true` и `primary` отсутствует в слепке | `Refused(PrimaryMissingForChain)` |
| P7 | `chain == true` и primary отсутствует в каталоге (`servers`) | `Refused(PrimaryMissingForChain)` |
| P8 | Член отсутствует в каталоге (`servers` не содержит id) | пропуск: `Skipped::Aux { reason: ServerGone }` или `Skipped::Primary { reason: ServerGone }` |
| P9 | Primary пропущен, `chain == false` | AUX-only допустимо (ADR-0064). Остальные AUX восстанавливаются. Зависимые пункты (TUN, системный прокси) пропускаются по P13/P14 |
| P10 | `chain == true` | см. ниже отдельную таблицу 8.2a |
| P11 | Exit: стратегии нет в `strategies` | пропуск: `Skipped::Exit { reason: StrategyGone }` |
| P11a | Exit: `container_runtime == false` | пропуск: `Skipped::Exit { reason: ContainerMissing }` |
| P12 | Закреплённый порт (член или exit) занят чужим процессом (`busy_ports`) | пропуск: `reason: PortBusy { port }` (F-05) |
| P13 | `tun == true` | пропуск, если: primary в плане отсутствует (`NeedsPrimary`); либо слепок имеет `chain == true` и `!caps.tun_with_chain` (`ChainTunDisabled`); либо `!tun_ready` (`NotAuthorized`) |
| P14 | `system_proxy == true` | пропуск, если: primary в плане отсутствует (`NeedsPrimary`); либо `!system_proxy_free` (`ExternallyModified`) |
| P15 | `tier_armed` | восстанавливается (армируется), только если итоговый chain = `Off` и итоговый список exit'ов пуст. Иначе `false` (F-08) |
| P16 | Итог: если `skipped` пуст — полное восстановление; иначе частичное | `Ready(plan)` с `skipped` |

**Таблица 8.2a. Chain.**

| Условие | Результат |
|---|---|
| `caps.chain_restore == true` | AUX с `Unsupported` пропускаются (`Unsupported { protocol_hint }`); `Warned` поднимаются с предупреждением `WarnedChainNode`. Если AUX не осталось — `chain = Off` и предупреждение `ChainNoAuxLeft` (F-10). Иначе `chain = On` |
| `caps.chain_restore == false` (текущее состояние по умолчанию) | **все** AUX пропускаются (`ChainNotRestored`) (F-01). Primary поднимается сам. `chain = NotRestored` (отличается от `Off` для отчёта) |

Цепочка, помеченная `NotRestored`, не равна `Off`: в отчёте она выводится как «цепочка не восстановлена: ждёт проверки» и не меняет клавишу, которой пользователь её включает.

### 8.3 Возможности (capabilities)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreCapabilities {
    /// Восстанавливать ли chain (гейт F2 и live-S-R12 закрыты).
    pub chain_restore: bool,
    /// Восстанавливать ли TUN вместе с chain (гейт S-TUN закрыт).
    pub tun_with_chain: bool,
}
```

Control объявляет константу `pub(crate) const RESTORE_CAPS: RestoreCapabilities = RestoreCapabilities { chain_restore: false, tun_with_chain: false };`. Тесты MUST вызывать `plan_restore` с обоими значениями явно, а не менять константу. Так регрессия поведения при открытии гейта ловится тестом без правки продакшен-кода.

### 8.4 Устаревшие ссылки

Слепок не чистится каскадно. Если сервер удалён или стратегия переименована, это проверяется только на восстановлении (P8, P11). `name_hint` показывает, что было. Пользователь может перезаписать слепок захватом.

### 8.5 Verdict

```rust
pub enum RestoreVerdict {
    Refused(RestoreRefusal),
    Ready(RestorePlan),
}

pub struct RestorePlan {
    pub profile_id: ProfileId,
    pub socks: bool,
    pub tun: bool,
    pub system_proxy: bool,
    pub chain: ChainOutcome,
    pub primary: Option<LayerMember>,
    pub aux: Vec<LayerMember>,        // только поднимаемые; slot — из слепка
    pub zapret: Vec<LayerExit>,        // только поднимаемые
    pub tier_armed: bool,
    pub skipped: Vec<Skipped>,
    pub warnings: Vec<LayerWarning>,
}

pub enum ChainOutcome { Off, On, NotRestored }

pub enum RestoreRefusal {
    UnknownSchema { found: u32 },
    CorruptLayer { reason: String },
    NoProfile,
    ProfileMismatch { wanted: String, active: String },
    PrimaryMissingForChain { name_hint: String },
}

pub enum Skipped {
    Primary { name_hint: String, reason: SkipReason },
    Aux { name_hint: String, group_hint: String, reason: SkipReason },
    Exit { strategy: String, reason: SkipReason },
    Tun(SkipReason),
    SystemProxy(SkipReason),
    Chain(SkipReason),
}

pub enum SkipReason {
    ServerGone,
    StrategyGone,
    ContainerMissing,
    Unsupported { protocol_hint: String },
    ChainNotRestored,
    ChainTunDisabled,
    ChainNoAuxLeft,
    NeedsPrimary,
    PortBusy { port: u16 },
    NotAuthorized,
    ExternallyModified,
}

pub enum LayerWarning {
    WarnedChainNode { name_hint: String },
    ZapretDirectWhileChain { strategy: String },
    ChainNoAuxLeft,
}
```

`plan_restore` MUST быть детерминированной: один и тот же вход даёт тот же verdict. Порядок элементов в `skipped` и `aux` — порядок слепка.

---

## 9. Восстановление: транзакция

### 9.1 Построение цели (T5)

Цель строится **чистой функцией** в control из `RestorePlan`, `base_now` и новой chain-сессии. Исполнитель MUST NOT строить `DesiredRuntime` в другом месте.

```text
generation  = applied.generation + 1
profile_id  = plan.profile_id
socks       = plan.socks && (plan.primary.is_some() || !plan.aux.is_empty())
tun_enabled = plan.tun
connections:
   primary (если есть):   primary = true, socks_port = None,
                          share_lan = слепок.primary.share_lan
   для каждого AUX a:     primary = false,
                          socks_port = Some(base_now + a.slot), если slot есть
                          иначе None,
                          share_lan = a.share_lan
chain       = if plan.chain == On { Some(new_chain_session()) } else { None }
```

Если `plan.socks == false` или членов нет, `socks` становится `false`, и `normalize` очищает членов сам (F-11). Отдельного пути для пустого слепка нет.

`new_chain_session()` MUST быть вынесен из `set_chain` без изменения поведения [К] (`app.rs`, ≈3726).

### 9.2 Фазы

Операция `OperationKind::LayerRestore` проходит фазы; текущая фаза показывается прогрессом. Общее число шагов для прогресса вычисляется в T0.

| Фаза | Действие | Точка отмены | Отказ фазы |
|---|---|---|---|
| T0 | Синхронно в HTTP-обработчике: `try_lock_owned` гейта (занято — `RuntimeBusy`); `load_runtime_layer` (нет — `NotFound`); `applied.generation == expected_generation` иначе `StaleRevision`; факты; `plan_restore`; `Refused` — `LayerRefused`; `Ready` — `operations.begin(LayerRestore, total)`, передача гейта в задачу | — | см. код ошибки |
| T1 | Задача: повторная фабрика фактов и `plan_restore`. Если план отличается (состав членов, slot'ы, exit'ы, `tun`, `chain`, `system_proxy`) — `finish_with_error(StaleRevision, «состав изменился; повторите»)` | — | `StaleRevision` |
| T2 | Проверка отмены | **да** — `finish_cancelled` | — |
| T3 | Снимок отката: `prev_desired = runtime.snapshot().desired.clone()` (включая `chain` в памяти); `prev_applied_generation`; `prev_exits` (список exit'ов с портами и стратегиями); `prev_tier_status`; `prev_owned_proxy = journal.enabled_by_us`; `prev_chain_on = desired.chain.is_some()` | — | — |
| T4 | Подготовка zapret (9.6): если `plan.chain == On` и `!prev_chain_on` — `zapret_service().disable()`, затем выгрузка exit'ов, которых нет в цели (9.6) | **да** до T5 — откат T4 (RB-Z) | см. ниже RB-Z |
| T5 | Построение цели (9.1) | **да** — откат T4 (RB-Z), `finish_cancelled` | — |
| T6 | `apply_runtime(target, profile)` — внутренний путь без гейта, без таймаута (F-07). Далее отмена не принимается (9.2a) | **нет** | → RB |
| T7 | Проверка результата (9.3) | — | → RB |
| T8 | Поднять exit'ы из плана, которых ещё нет (9.6). Ошибка одного exit'а — предупреждение и `Skipped::Exit`, без отката | — | партиально |
| T9 | Системный прокси (9.5) | — | партиально |
| T10 | Армирование tier, если `plan.tier_armed` и exit'ов нет (`zapret_arm` внутренним путём) | — | предупреждение |
| T11 | Итог: если `skipped` пуст и нет предупреждений — `finish(message: «слепок восстановлен: …»)`; иначе `finish_with_error(LayerPartial, message)` | — | — |

#### 9.2a Отмена после T5

После T6 `layer_stage` переходит в «не отменяемо». Cancel API для операции `LayerRestore` в этой стадии отвечает `RuntimeBusy` с текстом «дождитесь завершения применения». Таймаута нет (F-07): операция завершится сама, потому что координатор ограничен собственно (раздел 11.5).

### 9.3 Проверка результата (T7)

После успешного `apply_runtime` MUST проверить, что факт совпадает с целью. Любое расхождение — откат (RB).

| ID | Проверка |
|---|---|
| V-1 | `applied.generation == target.generation` |
| V-2 | Для каждого члена цели есть запись в `applied.connections` с тем же `server_id`, тем же `primary` и тем же `share_lan` |
| V-3 | `applied.connections.len() == target.connections.len()` (нет лишних) |
| V-4 | Для закреплённого члена `applied.socks_addr.port() == base_now + slot` |
| V-5 | Готовность: для primary — `runtime_slot_is_ready(snapshot, Primary)`, если primary в цели; для AUX — `runtime_slot_is_ready(snapshot, Aux)`, если AUX в цели; для TUN — `runtime_slot_is_ready(snapshot, Tun)`, если `tun` в цели. Функция становится `pub(crate)` |
| V-6 | `applied.chain.is_some() == (plan.chain == On)` |

V-5 агрегирован по типу слота, а не по члену. Это известное ограничение (раздел 18, O-4): частичная неготовность одного AUX ловится по `status != Running` всего слота, а не по конкретному члену.

### 9.4 Откат (RB)

Откат запускается при провале T7 или при ошибке T6.

| ID | Действие |
|---|---|
| RB-1 | Вычислить поколение отката **в момент отката**: `gen = runtime.snapshot().applied.generation + 1` (F-03) |
| RB-2 | `prev_target = build_target(prev_desired, gen)`; если `prev_desired == None` — цель с `socks = false` |
| RB-3 | `apply_runtime(prev_target)` один раз |
| RB-4 | Проверка отката тем же набором V-1…V-6, относительно `prev_desired` (V-5 для всех типов, которые были в prev) |
| RB-Z | Откат T4 без apply (отмена в T5): восстановить exit'ы из `prev_exits`, остановленные в T4, и tier, если он был `Armed` и exit'ов нет. Итог: `finish_cancelled(«восстановление отменено; остановленные zapret возвращены»)` |
| RB-5 | При успехе — восстановить exit'ы из `prev_exits`, которые были остановлены в T4 (`zapret_service.enable_at`, затем `exit_share` при `share_lan`); восстановить tier, если `prev_tier_status == Armed` и exit'ов нет. Ошибки здесь — предупреждения, исход уже `RolledBack` |
| RB-6 | Итог: `finish_with_error(LayerRolledBack, «восстановление не применено; предыдущее состояние возвращено»)` |
| RB-7 | Если RB-3 или RB-4 провалились — `finish_with_error(LayerRecoveryNeeded, «восстановление и откат не удались: сбросьте рантайм клавишей \\ и проверьте журнал»)` |

RB-5 не выполняется при `LayerRecoveryNeeded`. Сообщение MUST содержать клавишу `\` (ResetRuntime [К]).

### 9.5 Системный прокси (T9, SP)

| ID | Действие |
|---|---|
| SP-1 | `journal = load_system_proxy_journal()` |
| SP-2 | Если `journal.enabled_by_us` — выключить **внутренним** путём: `disable_system_proxy_owned()` (восстанавливает исходное OS-состояние). Выполняется **всегда**, если прокси наш, независимо от цели (F-02) |
| SP-3 | Если `plan.system_proxy` и primary в `applied` и OS-состояние не чужое — `enable_system_proxy_on_applied_primary()` (внутренний путь без `ensure_primary`). Ошибка — `Skipped::SystemProxy(error)` и предупреждение, без отката |
| SP-4 | Если прокси чужой (`ExternallyModified`) — не трогать (ADR-0008), при желании включения — `Skipped::SystemProxy(ExternallyModified)` |

`enable_system_proxy_on_applied_primary()` — выделенная из `set_system_proxy(true)` часть после проверки primary. Публичный `set_system_proxy(true)` MUST оставаться прежним поведенчески: сначала `ensure_primary` при его отсутствии, затем эта же функция. Восстановление MUST NOT вызывать `ensure_primary` (зафиксировано тестом `restore_never_calls_ensure_primary`).

### 9.6 Zapret (T4, T8, RB-5)

| ID | Правило |
|---|---|
| ZT-1 | Exit «совпадает» с целевым, если у текущего тот же `strategy` и тот же `host_port`, что у целевого с закреплённым slot. Незакреплённый целевой exit (`slot = None`) не совпадает никогда — он создаётся заново |
| ZT-2 | Совпавший exit **не перезапускается**. Если различается `share_lan` — вызвать `zapret_service.exit_share(strategy, share_lan)` (не перезапуск) |
| ZT-3 | Не совпавший текущий exit — остановить `zapret_service.exit_down(ZapretExitTarget::Port { port })` (T4) |
| ZT-4 | Переход `chain: Off → On`: вызвать `zapret_service().disable()` (внутренний эквивалент `zapret_disable()`, как в `set_chain`). Проверено: `ZapretService::disable()` сначала вызывает `exit_down(All)`, то есть останавливает **все** exit'ы, и только потом выключает engine. Поэтому при `Off → On` совпадающие exit'ы не сохраняются: все поднимаются заново в T8, ZT-2 здесь не применяется. После `disable()` MUST проверить `zapret_exits()`; если exit'ы остались — `exit_down(ZapretExitTarget::All)`. Отказ `disable()` при отсутствии контейнерного рантайма — штатный успех (ошибку он не возвращает). |
| ZT-5 | Exit'ы из плана поднимаются после apply (T8): `zapret_service.enable_at(strategy, slot_port_or_None)`, затем `exit_share`, если `share_lan`. При `plan.chain == On` каждому exit'у — предупреждение `ZapretDirectWhileChain` (CD-13, M-6) |
| ZT-6 | Порт exit'а, занятый **членом плана**, невозможен: слоты уникальны (I-4). Порт, занятый текущим членом, который в цель не входит, освобождается apply (T6), поэтому ZT-5 после T6 безопасен |

Zapret-публичные мутаторы (`zapret_enable_at`, `zapret_exit_down`, `zapret_exit_lan`, `zapret_disable`, `zapret_arm`) MUST NOT вызываться из задачи восстановления: они проверяют гейт (F-04) и выполняют `toggle_aux`-эвикцию. Задача вызывает `zapret_service()` напрямую, а эвикцию не нужна, потому что конфликтов нет по построению.

---

## 10. Контракты API и DTO

### 10.1 Маршруты

| Метод и путь | Тело | Ответ | Ошибки |
|---|---|---|---|
| `GET /v1/layer` | — | `LayerSummary` или `null` | — |
| `POST /v1/layer/capture` | `{ "replace": bool }` (по умолчанию `false`) | `LayerSummary` | `Conflict` (409), `RuntimeBusy` (409), `Timeout` (408), `DatabaseError` (500) |
| `GET /v1/layer/preview` | — | `LayerPreview` | `NotFound` (404) |
| `POST /v1/layer/restore` | `{ "expected_generation": u64 }` | `OperationSnapshot` (сразу, без ожидания) | `NotFound` (404), `StaleRevision` (409), `RuntimeBusy` (409), `LayerRefused` (422) |

Восстановление возвращает операцию немедленно: клиент не ждёт время apply (до нескольких десятков секунд с WARP). Прогресс и итог приходят событиями; итог — в `OperationSnapshot` операции.

`GET /v1/layer/preview` не берёт гейт: это чтение. Ответ MUST содержать `expected_generation = applied.generation` на момент чтения.

### 10.2 DTO

```rust
// neko-domain/src/dto.rs
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerSummary {
    pub saved_at_ms: i64,
    pub profile_name_hint: String,
    pub primary_name_hint: Option<String>,
    pub aux_count: u16,
    pub zapret_count: u16,
    pub chain: bool,
    pub socks: bool,
    pub tun: bool,
    pub system_proxy: bool,
    pub saved_running: u16,
    pub saved_planned: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerPreview {
    pub summary: LayerSummary,
    pub expected_generation: u64,
    pub verdict: RestoreVerdict,
}

// BootstrapSnapshot получает поле:
#[serde(default)]
pub layer: Option<LayerSummary>,
```

`RestoreVerdict`, `RestorePlan`, `Skipped`, `SkipReason`, `LayerWarning`, `ChainOutcome` — `Serialize` и `Deserialize`.

### 10.3 Версия API и capability

- `InfoSnapshot.api_minor`: 1 → 2 [К] (`app.rs` ≈406 сейчас задаёт 1).
- `InfoSnapshot.capabilities` MUST содержать `"layer"`.
- TUI MUST проверить capability до показа кнопки и до реакции на `f`/`F` в режиме демона. Без неё клавиши ведут себя как неизвестные, без фиктивного состояния.

### 10.4 Коды ошибок

Добавляются четыре кода. Расширение списка из foundation §9.10 фиксируется здесь.

| Код | HTTP | Где возникает | Смысл |
|---|---|---|---|
| `LayerRefused` | 422 | ответ `POST /v1/layer/restore` при `Refused` | слепок не может быть восстановлен; `detail` — текст причины |
| `LayerPartial` | — (только в `OperationSnapshot.error`) | итог операции `Finished` с пропусками | восстановлено частично |
| `LayerRolledBack` | — (только в операции) | итог `Failed` после успешного отката | предыдущее состояние возвращено |
| `LayerRecoveryNeeded` | — (только в операции) | итог `Failed` при провале отката | требуется сброс `\` |

`LayerPartial`, `LayerRolledBack`, `LayerRecoveryNeeded` никогда не отдаются как HTTP-статус запроса. В `ApiErr::into_response` MUST быть явная ветка для каждого (409), чтобы они не упали в `_ => 500` (F-14). Тест `api_error_mapping_covers_layer_codes` проверяет все четыре.

### 10.5 `OperationKind`

Добавляется `OperationKind::LayerRestore` (сериализация `layer_restore`). Для захвата вида операции нет (раздел 1.2).

### 10.6 Реестр операций

Добавляются два метода `OperationRegistry`:
- `finish_with_error(id, message, error: PublicError)` — состояние `Finished`, `error = Some(error)`;
- `finish_cancelled(id, message)` — состояние `Cancelled`.

Существующие `finish` и `fail` не меняются.

### 10.7 Клиент

`neko-api/src/client.rs`: четыре новых метода `Client`. Каждый имеет две ветки `Embedded(AppService)` и `Remote(RemoteClient)` (как все остальные методы). Тест `client_parity_layer` проверяет, что обе ветки вызывают один и тот же путь в control, а не дублируют логику.

---

## 11. Конкурентность и события

### 11.1 Владельцы состояния

| Владелец | Что владеет | Примечание |
|---|---|---|
| `AppService.inner.layer_gate` | `Arc<tokio::sync::Mutex<()>>` | гейт операций слепка и мутаций рантайма |
| `AppService.inner.layer_stage` | `Arc<AtomicU8>` | стадия восстановления: `Planning`, `Stopping` (T4–T5, отменяемо), `Applying` (T6–T10, не отменяемо), `Done` |
| `OperationRegistry` | статус операции и токен отмены | существующий |
| `RuntimeHandle` (координатор) | desired/applied/observed, сериализация apply | очередь 64 [К], не меняется |
| `DbHandle` (актор) | SQLite | очередь 128 [К] |
| `EventHub` | sequence и replay | существующий |
| TUI `run_blocking` | `UiState`, `PendingWork.layer` | единственный владелец UI-состояния |

Общего `Arc<Mutex<AppState>>` MUST NOT появляться (foundation §10.1).

### 11.2 Гейт

| ID | Правило |
|---|---|
| G-1 | Захват держит гейт на всё время, включая синхронную часть (C-1…C-9). Восстановление держит гейт от T0 до конца задачи |
| G-2 | Публичные мутаторы рантайма вызывают `self.ensure_runtime_free()?` в начале. Список: `connect_primary`, `disconnect_primary`, `toggle_aux`, `toggle_lan`, `toggle_tun`, `set_chain`, `stop_runtime`, `set_system_proxy`, `zapret_enable`, `zapret_enable_at`, `zapret_arm`, `zapret_disable`, `zapret_exit_down`, `zapret_exit_lan`, `zapret_teardown`, `dns_enable`, `dns_disable`, а также все WARP-мутаторы под фичей. `ensure_runtime_free()` делает `layer_gate.try_lock()` и отпускает его: занято — `RuntimeBusy` |
| G-3 | Внутренние пути восстановления (раздел 11.3) гейт не проверяют |
| G-4 | Гейт MUST NOT ожидаться (`lock().await`) из синхронного HTTP-обработчика и из TUI. Только `try_lock` |
| G-5 | Гейт освобождается при завершении задачи, включая панику (guard дропается) |
| G-6 | Проверка гейта MUST стоять до любых побочных эффектов публичного метода |

G-2 — серверный барьер. TUI дополнительно скрывает и отказывает локально (раздел 13.3), но барьер не заменяет, потому что TUI может быть не единственным клиентом.

### 11.3 Внутренние варианты (видимость)

Восстановление вызывает только следующее. Каждое MUST иметь видимость `pub(crate)` или `pub(super)` и не иметь проверки гейта:

| Внутренний путь | Что делает | Откуда |
|---|---|---|
| `apply_runtime(desired, profile)` | `pub(crate)` [К] сейчас `async fn` без `pub` | T6, RB-3 |
| `runtime_slot_is_ready(snapshot, slot)` | `pub(crate)` [К] сейчас приватная | T7 |
| `zapret_service()` | `pub(crate)` [К] сейчас приватная | T4, T8, RB-5 |
| `active_profile()` | `pub(crate)` [К] сейчас приватная (`app.rs` ≈3616) | C-4, P5 |
| `ZapretService::exit_status()`, `enable_at`, `exit_share`, `exit_down`, `arm`, `disable` | публичные методы `ZapretService` [К] (`zapret.rs`); восстановление вызывает их через `zapret_service()` | T4, T8, RB-5, ZT-4 |
| `disable_system_proxy_owned()` | выделить из `stop_runtime`/`set_system_proxy(false)` | SP-2 |
| `enable_system_proxy_on_applied_primary()` | выделить из `set_system_proxy(true)` | SP-3 |
| `new_chain_session()` | выделить из `set_chain` [К] | T5 |
| `load_runtime_layer`, `save_runtime_layer`, … | методы `DbHandle` | C-2, T0, … |

`neko-control/src/layer.rs` — модуль-сосед `app.rs`. Доступ к `inner` даётся через `pub(crate) inner`. Никаких других расширений видимости в рамках фичи не допускается.

### 11.4 Таблица состояний TUI-слоя

| Состояние | Признак | Переходы |
|---|---|---|
| `Idle` | `PendingWork.layer == None`, нет `LayerRestore` в `Running` | F → `Capturing` или модалка подтверждения; f → `Previewing` или модалка «слепка нет» |
| `Capturing` | `PendingWork.layer = Capture` | итог → `Idle` с флешем |
| `Previewing` | `PendingWork.layer = Preview` | итог → модалка подтверждения восстановления, отказ, или ошибка |
| `ConfirmRestore` | `ModalState::LayerRestoreConfirm` | Enter → `Starting`; Esc → `Idle` |
| `Starting` | `PendingWork.layer = RestoreStart` | итог → `Running` (операция создана) или ошибка → `Idle` |
| `Running` | операция `LayerRestore` в состоянии `Running` в `UiState.operations` | событие итога → `Idle`; Esc → отмена, если стадия не `Applying` |

Вход в `Running` выводится из `UiState.operations`, а не из `PendingWork`: `PendingWork` освобождается сразу после старта. Потеря события при `ResyncRequired` приводит к тому, что TUI не видит `Running`; это допустимо, потому что гейт на стороне сервера всё равно вернёт `RuntimeBusy`.

### 11.5 Координатор и таймауты

Координатор сериализует команды (очередь 64). Таймаута вокруг `apply` в control нет (F-07). Ограничители, которые есть в системе и на которые опирается восстановление: серверный таймаут apply 3 мин (foundation §13.5), бюджеты supervisor'а и `UP_BUDGET` WARP-сайдкара. Восстановление не добавляет своего бюджета.

### 11.6 Идемпотентность и крах

- Восстановление идемпотентно по цели: повторный запуск с тем же слепком сходится к той же цели. Тест `restore_is_idempotent_on_second_run` проверяет, что второй план совпадает с первым и что второй apply не делает лишних перезапусков при неизменном состоянии (exit'ы совпадают по ZT-2, члены совпадают по `(server_id, port)`).
- Крах процесса посреди восстановления: гейт и стадия в памяти, после перезапуска их нет. Журнала прогресса в v1 нет (раздел 1.4). Пользователь повторяет восстановление.
- Embedded-режим: при крахе TUI дочерние процессы runtime могут остаться (известно по `ResetRuntime`, ADR-0033). Это существующее поведение, не новое.

### 11.7 События

Новых вариантов `Event` **не добавляется**. Используются существующие:

| Событие | Кто порождает | Кто потребляет |
|---|---|---|
| `OperationProgress` | задача восстановления через `operations.progress` | TUI футер (через `OperationKind::LayerRestore` в фильтре) |
| `OperationFinished` | `finish`, `finish_with_error`, `finish_cancelled` | TUI, итоговый флеш |
| `RuntimeChanged` | `apply_runtime` [К] | TUI runtime view |
| `ZapretEngineChanged`, `ZapretStrategyChanged` | zapret-пути | TUI |
| `SystemProxyChanged` | enable/disable | TUI |
| `LogBatch` | `EventHub::log` | лог TUI |

---

## 12. Платформенный слой

### 12.1 Принцип

Платформенное знание входит в фичу **только** фактами в `RestoreFacts`. `layer.rs` в `neko-domain` и `neko-control` не содержит `cfg(target_os)`. Всё ОС-специфичное живёт в существующих модулях `neko-platform` и в новых функциях, описанных ниже.

### 12.2 `tun_ready()` [Н для Windows]

Новая функция `neko_platform::elevation::tun_ready() -> bool`:

| ОС | Значение |
|---|---|
| Linux | `helper_is_privileged()` [К] (setuid-helper с uid 0 и битом 4000) |
| macOS | `helper_is_privileged()` [К]. Работа через `sudo` без helper **не** считается готовой: для неё нужен системный запрос, а восстановление его не делает (раздел 1.2) |
| Windows | `win_helper_path().is_some()` [К] (helper рядом с приложением). Точная семантика привилегии на Windows не проверена (спайк L9, O-3) |

`helper_is_privileged()` на Windows всегда `false` [К], поэтому эту функцию для Windows использовать нельзя.

### 12.3 `port_is_free(addr)` [новая функция]

Новая функция `neko_platform::net::port_is_free(addr: SocketAddr) -> bool`: проба `bind` и немедленное закрытие. Адрес выбирается по `share_lan`: `0.0.0.0` при LAN, `127.0.0.1` иначе. `find_available_port` в координаторе приватная и не переиспользуется (раздел 5.4).

Порты, которые уже принадлежат нашему текущему рантайму (applied-порты членов и exit'ов), исключаются из `busy_ports`: проба на них вернула бы «занят» из-за нас самих.

### 12.4 Системный прокси

Бэкенды `NativeSystemProxy` по ОС не меняются. Слепок использует существующий путь: `snapshot`, `apply_socks`, `restore`, журнал `SystemProxyPersistedState` [К]. Новых ОС-веток нет.

### 12.5 Контейнерный zapret

Зависимость от контейнерного рантайма (Docker, Podman, colima и т. п.) скрыта за `zapret_exits()`. Фича видит только `runtime: Option<String>` и `daemon: bool`. Исключение — не добавлять ОС-специфичных проверок в слепок.

### 12.6 Тесты

Каждая новая платформенная функция имеет тест под своей ОС (foundation §19.9). Для Windows `tun_ready` и `port_is_free` проверяются на нативной машине в CI; до этого статус L9 — «не проверено», и поведение по умолчанию описано в разделе 18.

---

## 13. UI: основа и взаимодействие

### 13.1 Клавиши

Источник истины — `input.rs` и реестр `action.rs`, а не foundation §15.12 (он устарел). Новые клавиши добавляются в реестр; справка и футер берутся из реестра автоматически.

| Клавиша | Действие | Условие |
|---|---|---|
| `Shift+F` (`F`) | `Action::LayerCapture` | всегда, кроме идущего восстановления |
| `f` | `Action::LayerRestore` | всегда, кроме идущего восстановления; capability `layer` |
| `Esc` на главном экране | `Action::Cancel` (существующее действие, F-16) | если идёт `LayerRestore` в стадии `Stopping`; иначе как сейчас |

Русская раскладка уже нормализуется: `а`→`f`, `А`→`F` [К]. Тесты `F`, `А`, `f`, `а` обязательны.

Caps Lock даёт тот же символ, что и Shift (`l`/`L`, `s`/`S`, `x`/`X` уже такие же [К]). Защита от случайной перезаписи — подтверждением (раздел 13.5), а не выбором клавиши (O-5).

### 13.2 Кнопка Restore во второй строке

Место: `group_bar_line` в `neko-tui/src/render.rs`. Правая часть строки сейчас — список `(key, label)` [К], сворачиваемый с конца.

**Изменения (MUST):**

1. Тип подсказки: `struct BarHint { key: &'static str, label: &'static str, pinned: bool }`. Существующие подсказки `pinned: false`.
2. Restore вставляется **между** `R` (refresh all) и `?`: `BarHint { key: "f", label: "restore", pinned: true }`.
3. Цикл сворачивания удаляет **последнюю незакреплённую** подсказку. Закреплённая не удаляется никогда; если даже она не помещается при левой части — подсказка не выводится, и это проверено тестом на ширине 60 (раздел 16).
4. Состояние: если слепок есть (`UiState.layer.is_some()`), подпись получает префикс `●` и применяется стиль активной тестовой подсказки (тот же, что `operation_matches_action`). Если слепка нет — подпись без префикса и обычный стиль.
5. Если capability `layer` отсутствует — подсказка не выводится.

Маркер `●` — знак, а не цвет: решение ADR-0037 (раздел 1.2). Q8 v2 принят.

Кнопки сохранения на строке нет (требование заказчика). Сохранение видно в футере и по `F`.

### 13.3 Правила TUI-операций

| ID | Правило |
|---|---|
| UI-1 | Во время `Running` восстановления следующие действия отказывают с уведомлением «идёт восстановление слепка…»: `+`, `Enter`, `_`, `t`, `o`, `z`, `w`, `H`, `Shift+Enter`, `\`, `F`, `f`, `Shift+C` (chain) и все прочие клавиши, которые меняют рантайм. Отказ — через `refuse_while_switching` [К] (к нему добавляется проверка `Running`) |
| UI-2 | Выход (`q`, Ctrl+C) в embedded-режиме при `Running` — отказ с уведомлением. Модалка `QuitRuntime` не открывается (F-17). В daemon-режиме выход разрешён |
| UI-3 | Уведомления и флеши не блокируют рендер. Каждый вызов `Client` — через `PendingWork.layer` и `rt.spawn` (B-5), кроме строго синхронного чтения из `UiState` |
| UI-4 | Двойное подтверждение (второй Enter, пока модалка закрывается) игнорируется: модалка закрывается при первом подтверждении (foundation §15.13) |
| UI-5 | Модалки слепка не открываются, если capability `layer` отсутствует |

### 13.4 PendingWork

```rust
// neko-tui/src/app.rs
struct PendingLayer {
    handle: tokio::task::JoinHandle<LayerOutcome>,
    intent: LayerIntent,
}

enum LayerIntent { Capture { replace: bool }, Preview, RestoreStart { expected_generation: u64 } }

enum LayerOutcome {
    Captured(Result<LayerSummary, PublicError>),
    Previewed(Result<LayerPreview, PublicError>),
    RestoreStarted(Result<OperationSnapshot, PublicError>),
}
```

`PendingWork` получает поле `layer: Option<PendingLayer>`. `layer_in_flight()` добавляется в `refuse_while_switching`. Результат применяется в `run_blocking` тем же паттерном, что `apply_pending_connect` [К].

### 13.5 Модалки

Тексты строит `neko-tui/src/layer_view.rs` из DTO (B-4). Кнопки и клавиши:

**`LayerNoSnapshot`** — нет слепка (`f` без `layer`).
> Слепка нет. Сначала сохраните текущее состояние клавишей Shift+F.
> [Закрыть]

**`LayerSaveConfirm`** — `F` при существующем слепке.
> Слепок уже сохранён: {было}.
> Заменить его текущим состоянием: {станет}?
> [Заменить] [Отмена]

Строка «станет» при пустом состоянии: «ничего не поднято». Enter — Заменить, Esc — Отмена.

**`LayerRestoreConfirm`** — `Ready`, полное восстановление:
> Все текущие соединения будут заменены восстановленными: {перечень}. Продолжить?
> [Восстановить] [Отмена]

Если в плане есть TUN и он не готов, он уже в `skipped` (P13). Строка о пароле не выводится никогда: пароль не запрашивается (раздел 1.2).

**`LayerRestoreConfirm`** — `Ready`, частичное:
> Некоторые элементы слепка не найдены и будут пропущены:
> • {элемент}: {причина}
> Все текущие соединения будут заменены. Восстановить остальное?
> [Восстановить частично] [Отмена]

**`LayerRefused`** — `Refused`, одна кнопка:
> Восстановление невозможно: {причина}.
> [Закрыть]

Причины (по `RestoreRefusal`):
- `PrimaryMissingForChain`: «в группах отсутствует критически нужный компонент — primary «{name}» для цепного режима. Слепок сохранён с включённой цепочкой, а без её входа восстановить её нельзя».
- `NoProfile`: «профиль из слепка удалён».
- `ProfileMismatch`: «слепок относится к профилю «{wanted}», сейчас активен «{active}». Переключите профиль и повторите».
- `UnknownSchema`: «слепок создан более новой версией приложения».
- `CorruptLayer`: «слепок повреждён и не может быть использован».

### 13.6 Футер

Severity определяется по `FlashSeverity`. Итог операции — по правилу 13.7.

| Событие | Текст | Severity |
|---|---|---|
| захват успешен | `слепок сохранён: primary + {n} AUX, zapret {m}, цепочка {вкл/выкл}` | Success |
| захват не удался | `слепок не сохранён: {причина}` | Error |
| ход восстановления | `восстанавливаю слепок… {k}/{n}: {этап}` | Neutral (через `OperationProgress`) |
| восстановлено полностью | `слепок восстановлен: {n} из {n}, zapret {m} из {m}` | Success |
| восстановлено частично | `слепок восстановлен частично: {k} из {n}; пропущено: {перечень}` | Error |
| откат выполнен | `восстановление отменено: {причина}; предыдущее состояние возвращено` | Error |
| откат не удался | `восстановление и откат не удались: сбросьте рантайм (\\) и проверьте журнал` | Error |
| отмена до применения | `восстановление отменено; состояние не изменено` | Neutral |
| отмена после T4 с возвратом zapret | `восстановление отменено; остановленные zapret возвращены` | Neutral |
| отказ при восстановлении | `восстановление невозможно: {причина}` | Error |
| цепочка не восстановлена | `цепочка не восстановлена: ждёт проверки` (предупреждение внутри итога) | — (часть partial) |

Строк «слепка нет» в футере нет: для этого модалка (раздел 13.5).

### 13.7 Правило severity операции (исправление TUI)

Сейчас в `apply_backend_event` severity операции вычисляется по `state` [К]. Правило для всех операций:

```text
если snapshot.error.is_some()  → FlashSeverity::Error
иначе по state: Finished → Success; Failed → Error; Cancelled/Pending/Running → Neutral
```

Исполнитель MUST проверить, что ни один существующий путь не отправляет `Finished` с `error`. Если такой путь найден, правило MUST быть ограничено `kind == LayerRestore`, а расхождение записано в журнал (раздел 1). Тест `finished_with_error_is_error_severity`.

Фильтр футера (`render.rs` ≈943 [К]) дополняется `OperationKind::LayerRestore`.

### 13.8 Golden-тесты

Через `ratatui::TestBackend`: кнопка Restore при слепке и без; ширины 60, 80, 120; каждая модалка слепка при ширине 80; футерные строки по таблице 13.6. Проверяется ячейка с маркером `●` и стиль.

---

## 14. Операции, ошибки, конфликты

Таблица «состояние → действие → результат». Колонка «Ответ» — HTTP и код ошибки; «UI» — что видит пользователь.

| Ситуация | Действие | Ответ | UI |
|---|---|---|---|
| Слепка нет | `f` | — (запрос не уходит) | модалка «слепка нет» |
| Слепка нет | `GET preview` / `POST restore` | 404 `NotFound` | флеш Error |
| Слепка есть, `replace = false` | `POST capture` | 409 `Conflict` | модалка `LayerSaveConfirm` (TUI отправляет `replace = true` только после подтверждения) |
| Контейнер не ответил за 10 с | `POST capture` | 408 `Timeout` | флеш Error «слепок не сохранён» |
| Гейт занят (другой захват или восстановление) | любой `POST` слепка или мутатор рантайма | 409 `RuntimeBusy` | флеш Notice |
| `expected_generation` устарел | `POST restore` | 409 `StaleRevision` | флеш Error «состояние изменилось, повторите» |
| План `Refused` | `POST restore` | 422 `LayerRefused` | модалка `LayerRefused` |
| План `Ready` | `POST restore` | 200 `OperationSnapshot` (`Running`) | футер прогресса |
| T1 обнаружил изменение плана | задача | операция `Failed`, `StaleRevision` | флеш Error |
| Отмена до T5 | `Esc` / `POST cancel` | операция `Cancelled` | флеш Neutral |
| Отмена при `Applying` | `POST cancel` | 409 `RuntimeBusy` | уведомление «дождитесь завершения» |
| Итог полный | задача | `Finished`, без ошибки | флеш Success |
| Итог частичный | задача | `Finished`, `error = LayerPartial` | флеш Error (правило 13.7) |
| Итог откатан | задача | `Failed`, `LayerRolledBack` | флеш Error |
| Итог `RecoveryNeeded` | задача | `Failed`, `LayerRecoveryNeeded` | флеш Error с `\` |
| Прямой вызов мутатора во время восстановления | `POST connect` и т. п. | 409 `RuntimeBusy` | уведомление |

**Правило устойчивости.** Повтор того же `POST restore` с тем же `expected_generation`, пока восстановление идёт, MUST вернуть `RuntimeBusy`, а не запустить второе (гейт).

---

## 15. Логи и диагностика

Константы в `neko_domain::layer`:

```rust
pub const LAYER_LOG_TARGET: &str = "nekotui_layer";
pub const LAYER_LOG_CAPTURED: &str = "layer.captured";
pub const LAYER_LOG_CAPTURE_REFUSED: &str = "layer.capture_refused";
pub const LAYER_LOG_PREVIEWED: &str = "layer.previewed";
pub const LAYER_LOG_RESTORE_STARTED: &str = "layer.restore_started";
pub const LAYER_LOG_RESTORED: &str = "layer.restored";
pub const LAYER_LOG_PARTIAL: &str = "layer.partial";
pub const LAYER_LOG_ROLLED_BACK: &str = "layer.rolled_back";
pub const LAYER_LOG_RECOVERY_NEEDED: &str = "layer.recovery_needed";
pub const LAYER_LOG_CANCELLED: &str = "layer.cancelled";
```

Каждая константа используется вне домена (проверка в `verify-static.py`). Журнал пишет `tracing` с `target: LAYER_LOG_TARGET` и отдельной строкой `EventHub::log` для пользователя. Секреты и пути к ключам в журнал не попадают.

---

## 16. Тесты

Тесты — оракул. Имена ниже обязательны; их падение означает расхождение с документом.

### 16.1 Домен (`neko-domain/src/layer.rs`)

| Тест | Проверяет |
|---|---|
| `a_secret_never_serialises` | сериализация слепка с живой chain-сессией не содержит пароль и порт |
| `integrity_rejects_duplicate_server_in_roles` | I-3 |
| `integrity_rejects_duplicate_slots_across_members_and_exits` | I-4 |
| `integrity_rejects_socks_off_with_members` | I-6 |
| `integrity_rejects_tier_armed_with_chain` | I-7 |
| `chain_without_primary_saves_and_refuses_on_restore` | F-09 (захват разрешён, восстановление отказывает) |
| `chain_on_without_primary_refuses` | P6 |
| `chain_on_with_deleted_primary_refuses` | P7 |
| `chain_snapshot_without_chain_restore_skips_all_aux` | F-01 |
| `chain_snapshot_without_chain_restore_keeps_primary_and_zapret_direct` | F-01, CD-13 |
| `chain_on_without_remaining_aux_turns_off_with_warning` | F-10 |
| `busy_foreign_port_skips_member_not_refuses` | F-05 (P12) |
| `tun_without_primary_is_skipped` | P13 |
| `tun_with_chain_is_skipped_unless_capability` | P13 + `tun_with_chain` при обоих значениях |
| `tun_not_authorized_is_skipped_never_prompts` | P13, раздел 1.2 |
| `system_proxy_without_primary_is_skipped` | P14 |
| `system_proxy_externally_modified_is_skipped` | P14, ADR-0008 |
| `profile_mismatch_refuses` | P5 |
| `unknown_schema_refuses` | P2 |
| `tier_armed_only_when_chain_off_and_no_exits` | P15, F-08 |
| `unpinned_exit_is_never_matched` | ZT-1 |
| `missing_aux_is_partial_and_named` | P8 |
| `plan_is_deterministic` | §8.5 |
| `plan_restore_is_identical_for_both_capability_values_when_chain_absent` | при отсутствии chain значение caps не влияет на план |

### 16.2 Control: построители и внутренние пути (`neko-control/src/layer.rs`, юнит)

| Тест | Проверяет |
|---|---|
| `slot_is_base_relative_and_from_applied` | 5.4: applied 2083 при `base = 2080` → slot 3 |
| `slot_survives_base_port_change` | 5.4: при `base = 3080` закреплённый порт 3083 |
| `member_without_applied_port_has_no_slot` | 5.4 |
| `target_generation_is_applied_plus_one` | 9.1 |
| `empty_target_is_socks_off_and_normalizes` | F-11: `normalize` очищает членов |
| `target_chain_session_only_when_on` | 9.1 |
| `restore_never_calls_ensure_primary` | 9.5, F-04. Статическая проверка текста `layer.rs` на отсутствие `ensure_primary` |
| `restore_task_never_calls_public_mutators` | F-04. Статическая проверка: в `layer.rs` нет вызовов публичных мутаторов из списка G-2 (через `verify-static.py`) |
| `owned_system_proxy_is_disabled_before_reenable` | F-02: журнал `enabled_by_us` → сначала выключение, затем включение; «до» не равно нашему прокси |
| `system_proxy_disabled_when_target_false_and_owned` | 9.5: цель `false`, прокси наш — выключение |
| `zapret_matching_keeps_exit_and_updates_lan_flag` | ZT-2 |
| `zapret_mismatch_is_stopped_before_apply` | T4, ZT-3 |
| `zapret_chain_on_disables_engine_then_verifies_no_exits` | ZT-4 |

### 16.3 Control: слайс (`neko-control/tests/layer_slice.rs`)

Строятся по образцу `chain_slice.rs` (тестовые фикстуры рантайма и store). Обязательные сценарии:

| Тест | Проверяет |
|---|---|
| `capture_then_restore_round_trip_is_identical` | L1 на уровне control: тот же состав, slot'ы, share_lan |
| `capture_with_container_timeout_does_not_overwrite` | F-13 |
| `capture_without_container_runtime_saves_without_exits` | 7.2 |
| `second_capture_without_replace_is_conflict` | C-2 |
| `restore_rolls_back_on_member_apply_failure` | F-15, T6 → RB |
| `rollback_after_verify_failure_uses_applied_plus_one` | F-03: verify-провал после успешного apply; поколение отката = applied + 1 |
| `rollback_reenables_stopped_exits` | RB-5 |
| `recovery_needed_when_rollback_fails` | RB-7, код `LayerRecoveryNeeded` |
| `cancel_before_apply_restores_stopped_exits` | T4/T5 отмена → RB-Z, `Cancelled` |
| `cancel_after_apply_is_refused` | 9.2a, F-12 |
| `restore_is_idempotent_on_second_run` | 11.6 |
| `stale_expected_generation_is_refused` | T0 |
| `member_removed_between_preview_and_start_is_stale` | T1 |
| `concurrent_restore_is_busy` | G-1, §14 |
| `public_mutator_during_restore_is_busy` | G-2, пример `connect_primary` |
| `restore_runs_after_request_disconnect` | HTTP-клиент отключился; операция дошла до конца (10.1) |
| `profile_switch_between_capture_and_restore_refused` | P5 |

### 16.4 Store (`neko-store`)

| Тест | Проверяет |
|---|---|
| `migration_20_is_additive` | 6.1: миграция 19 → 20 не меняет существующие таблицы (сравнение схем до и после) |
| `save_then_load_round_trip` | 6.2 |
| `newer_schema_version_is_unknown_not_parsed` | 6.2 |
| `corrupt_payload_is_corrupt_layer_and_not_deleted` | 6.2 |
| `second_save_overwrites_singleton_row` | CHECK (id = 1) |

### 16.5 API и клиент

| Тест | Проверяет |
|---|---|
| `api_error_mapping_covers_layer_codes` | 10.4: каждый из четырёх кодов имеет явную ветку |
| `layer_refused_maps_to_422` | 10.1 |
| `client_parity_layer` | 10.7 |
| `bootstrap_carries_layer_summary` | 10.2 |
| `old_daemon_without_capability_hides_layer_ui` | 10.3, 13.3 UI-5 |
| `api_minor_is_two_and_declares_layer` | 10.3 |

### 16.6 TUI

| Тест | Проверяет |
|---|---|
| `f_and_F_map_to_layer_actions_russian_too` | 13.1: `f`, `F`, `а`, `А` |
| `finished_with_error_is_error_severity` | 13.7 |
| `restore_button_is_pinned_at_width_60_80_120` | 13.2 |
| `restore_button_marker_when_layer_present` | 13.2 |
| `refuse_while_restore_running_for_all_mutating_keys` | UI-1 |
| `quit_refused_in_embedded_while_restore_running` | UI-2, F-17 |
| `esc_cancels_restore_only_before_applying` | 13.1 |
| `layer_texts_match_templates` | 13.5, 13.6: строки из шаблонов |
| `double_confirm_is_ignored` | UI-4 |

### 16.7 Статические проверки (`scripts/verify-static.py`)

Функция `check_layer_invariants()` по образцу `check_chain_invariants()` [К] проверяет:

- `LAYER_LOG_*` определены и используются вне домена;
- `layer.rs` не содержит вызовов публичных мутаторов из G-2 и `ensure_primary`;
- `api_minor` равен 2 и в `capabilities` есть `"layer"`;
- в `migrations.rs` `CURRENT_SCHEMA_VERSION == 20`;
- в `neko-domain/src/layer.rs` нет `tokio::`, `std::fs`, `cfg(target_os`;
- `RESTORE_CAPS` объявлен с `chain_restore: false` и `tun_with_chain: false` (пока гейты не закрыты; смена значения — отдельный PR с записью в журнал).

### 16.8 Нативные и live-спайки

Выполняются на пиненных бинарниках (`just chain-spikes` — образец).

| ID | Что | Приёмка |
|---|---|---|
| L0 | `apply` с 15 членами укладывается в бюджет координатора | цифра записана; если > 3 мин — пересмотр |
| L1 | Сохранить → закрыть → запустить → восстановить | совпадают члены, slot'ы, share_lan |
| L2 | Демон: сохранить, перезапустить демон | демон переигрывает **свой** desired, двойного apply нет |
| L3 | Чужой слушатель на AUX-порту до восстановления | пропуск `PortBusy` (F-05), без отката; при гонке (порт занят после preflight) — откат и `RolledBack` |
| L4 | Chain-слепок | при закрытом гейте: все AUX пропущены, primary поднят; при открытом — ждёт F2 и S-R12 |
| L5 | 15 AUX, 3 WARP | время восстановления; клавиши отказывают с уведомлением |
| L6 | TUN без готовой авторизации | TUN пропущен, SOCKS и AUX подняты, пароль не запрошен |
| L7 | Caps Lock на реальной клавиатуре | `F` при существующем слепке — модалка подтверждения |
| L8 | Узкий терминал | кнопка видна при 60 столбцах |
| L9 | Windows: `tun_ready` и `port_is_free` | семантика подтверждена или зафиксирована как «не готово» |

---

## 17. Порядок реализации и критерии готовности

Каждый PR MUST проходить `just verify-fast` и `cargo test` для затронутых крейтов. Поведение, которое меняется по PR, указано в колонке «Поведение».

| PR | Содержание | Поведение | Готово, когда |
|---|---|---|---|
| PR-1 | `neko-domain::layer`: типы, инварианты, `plan_restore`, DTO; тесты 16.1 | нет (только домен) | все тесты 16.1 зелёные |
| PR-2 | миграция 0020, `neko-store::layer`, методы `DbHandle`; тесты 16.4 | нет | миграция проходит с 19; тесты 16.4 |
| PR-3 | `port_is_free`, `tun_ready`; тесты 12.6 | нет | юнит-тесты на своей ОС |
| PR-4 | рефакторинг `neko-control/app.rs`: видимость (11.3), выделение `enable_system_proxy_on_applied_primary`, `disable_system_proxy_owned`, `new_chain_session`, `ensure_runtime_free()` в мутаторах (G-2) | нет (тот же вызов) | существующие тесты control и chain/zapret/warp слайсов зелёные без изменений |
| PR-5 | `neko-control/src/layer.rs`: захват (C-1…C-9), предпросмотр; API `GET`, `POST capture`, `GET preview`; тесты 16.2 (часть), 16.3 (захват) | появляется захват | round-trip L1 на уровне control |
| PR-6 | восстановление: T0–T11, RB, SP, ZT; `finish_with_error`, `finish_cancelled`, `OperationKind::LayerRestore`; тесты 16.2, 16.3 | появляется восстановление (без UI) | все тесты 16.3 зелёные |
| PR-7 | API: `POST restore`, `ApiErr` ветки, `Client` parity, `BootstrapSnapshot.layer`, `api_minor = 2`, capability; тесты 16.5 | API доступно | тесты 16.5 |
| PR-8 | TUI: клавиши, `PendingLayer`, модалки, футер, кнопка, правило severity, guard, Esc, quit; тесты 16.6 | UI доступен | golden-тесты и 16.6 |
| PR-9 | `verify-static` (16.7), ADR-0140, ADR-0141, README, CHANGELOG | — | `verify-static` зелёный |
| PR-10 | live-спайки L0–L9; закрытие O-3, O-4 | — | протокол спайков приложен |

Chain-восстановление открывается отдельным PR после закрытия F2 и S-R12: меняется `RESTORE_CAPS.chain_restore`, добавляется журнал решения и тесты с обоими значениями (16.1).

---

## 18. Открытые пункты с поведением по умолчанию

Каждый пункт MUST иметь значение по умолчанию, которое исполнитель использует, пока владелец не решит иначе. Ни один пункт не блокирует реализацию PR-1…PR-9.

| ID | Вопрос | Поведение по умолчанию |
|---|---|---|
| O-1 | Пин sing-box 1.14.3: тег и sha256 не подтверждены первичным источником (проверено: страница релизов показывает 1.14.0 Latest; зеркало сообщает о 1.14.3) | пин не меняется; слепок не зависит от версии sing-box, кроме компилятора конфига |
| O-2 | Пин Xray 26.3.27; стабильность версий 26.4–26.7 не подтверждена (GitHub помечает 26.7.x как pre-release); сигнал по REALITY в issue #6477 не проверен | chain-восстановление выключено (`chain_restore = false`) |
| O-3 | Семантика `tun_ready` на Windows [Н] | `win_helper_path().is_some()`; если L9 покажет иное — TUN на Windows пропускается (`NotAuthorized`), остальное работает |
| O-4 | Точность V-5 (агрегатная готовность слотов) [Н] | принимается; если L3/L5 покажут ложные срабатывания — переход на проверку по членам |
| O-5 | Caps Lock и выбор клавиш (Q5 v2) | `Shift+F` и `f` с подтверждением при перезаписи |
| O-6 | Несовпадение профиля (Q6 v2) | отказ с подсказкой (P5) |
| O-7 | Severity частичного восстановления (Q9 v2) | Error |
| O-8 | Маркер `●` (Q8 v2) | включён |
| O-9 | Термин «слепок» вместо «слот» (Q7 v2) | «слепок» в UI |
| O-10 | Падение члена во время apply | откат всей транзакции (F-15). Альтернатива «частичное состояние после apply» не принята: координатор не даёт гарантий поднять план без члена |
| O-11 | Удаление слепка | не предусмотрено в v1, только замена |
| O-12 | Бюджет времени восстановления | без своего бюджета (F-07); прогресс виден по этапам |

---

## 19. Что проверено при составлении

Все перечисленные утверждения проверены чтением кода в этой сессии. Строки приблизительны.

- Граф зависимостей крейтов (раздел 4.1): `Cargo.toml` каждого крейта.
- `neko-tui` не создаёт `AppService`; `AppService::new` вызывается только в `bins/nekotui/src/main.rs` и `bins/nekotuid/src/main.rs`.
- `Client` — enum `Embedded(AppService) | Remote(RemoteClient)`; методы дублируются в обеих ветках.
- `DesiredRuntime::normalize`: при `socks_enabled = false` очищает `connections` и `tun_enabled`, возвращает `Ok`; при `socks_enabled = true` и пустом списке возвращает ошибку.
- `RuntimeConnection` не имеет поля слота; слот выводится из порта.
- `AppliedConnection { server_id, socks_addr, primary, share_lan }`; `AppliedRuntime { generation, connections, slots, chain, status, … }`.
- `runtime_slot_is_ready` приватна в `app.rs`; критерий: `applied == Running && observed.ready`.
- `apply_runtime` сохраняет `desired` в `runtime_state` до и после координатора; при ошибке сохраняет с текстом ошибки.
- `set_system_proxy(true)` вызывает `ensure_primary`, если primary не применён; сохраняет журнал `SystemProxyPersistedState`; `stop_runtime` выключает прокси, если `enabled_by_us`.
- `set_chain` при включении вызывает `zapret_disable()`, если tier engaged.
- `zapret_exit_down(&ZapretExitTarget)`, `zapret_exit_lan(selector, lan)`, `zapret_enable_at(selector, Option<u16>)`, `zapret_exits()`, `zapret_arm()`, `zapret_disable()` существуют.
- `ZapretEngineStatus`: `Idle`, `Armed`, `Starting`, `Running`, `Stopping`, `Failed`.
- `RuntimeStatus`: `Stopped`, `Starting`, `Running`, `Degraded`, `Failed`.
- `SystemProxyStatus`: `Disabled`, `Enabled`, `ExternallyModified`, `Unsupported`, `Error`.
- `OperationRegistry`: `begin(kind, total, message)`, `finish(id, message)`, `fail(id, error)`, `cancel(id)`, `progress(…)`.
- `OperationSnapshot` не содержит поля результата.
- `OperationFinished` в TUI: severity по `state` (`Finished` → Success).
- `Action::Cancel` объявлен, на главном экране не обрабатывается.
- `group_bar_line` сворачивает правую часть с конца; порядок `[ ] G P N R ? (U)`.
- `ApiErr::into_response` — явная таблица кодов; неизвестные уходят в 500.
- `InfoSnapshot.api_minor` задаётся как `1` в `app.rs` (≈406).
- `helper_is_privileged()` возвращает `false` на не-Unix; `win_helper_path()` существует только на Windows.
- `find_available_port` приватна в координаторе; публичной проверки занятости портов в `neko-platform` нет.
- Миграции: `current >= CURRENT_SCHEMA_VERSION` — выход без проверки новой схемы; `CURRENT_SCHEMA_VERSION = 19`.
- HTTP-таймаут клиента — 15 с для большинства запросов, 120 с для одного.
- WARP включён по умолчанию (`default = ["warp"]`) в восьми крейтах.

**Не проверено (см. раздел 18):** семантика привилегии TUN на Windows (O-3), агрегатная готовность слотов при частичном сбое (O-4), бюджет apply на 15 членах (L0), поведение `prevalidate` при занятом порте, состав `applied` при частичном успехе, актуальность пинов sing-box и Xray (O-1, O-2).

---

## 20. Отклонённые альтернативы

| Альтернатива | Почему отклонена |
|---|---|
| Сохранять сессию chain, чтобы она переживала перезапуск | ADR-0124 [К] запрещает; сессия несёт пароль (R11) |
| Вызывать публичные мутаторы из восстановления | F-04: они проверяют гейт, и восстановление заблокировало бы само себя |
| Вызывать `ensure_primary` при включении системного прокси во время восстановления | подменяет сервер профилем; ломает «один apply» (разбор v1, C2) |
| Смещение слота от порта primary | ломает закреплённые `Shift+N` [К] |
| Таймаут вокруг apply с откатом по таймауту | гонка с координатором (F-07) |
| Отдельная операция для захвата (`OperationKind::LayerSave`) | захват короткий и синхронный; лишняя операция усложняет футер без выигрыша |
| Новый вариант `Event` для слепка | существующие `OperationProgress`/`OperationFinished`/`RuntimeChanged` покрывают потребности |
| Cargo-фича для chain-гейта | требует правки восьми крейтов и `verify-static`; доменная константа с явными capabilities проще и тестируется |
| Запрос пароля TUN внутри восстановления | исполняется в фоне; системный запрос в середине транзакции небезопасен (ADR-0058 [К]) |
| Восстановление частичного состояния после падения члена во время apply | координатор не гарантирует поднять план без члена; откат — единственная проверяемая гарантия (O-10) |
| Сохранение, отказывающее при пустом состоянии | блокирует осознанное «всё выключено»; вместо отказа — подтверждение |
| Chain-сессия и AUX поднимаются напрямую при отключённом гейте | нарушает fail-closed CD-12 (F-01) |
| Очистка слепка при устаревших ссылках | каскадное удаление потеряло бы данные для восстановления позже; проверка только на восстановлении (8.4) |
