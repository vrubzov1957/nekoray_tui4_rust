# NekoTUI — слепок состояния рантайма (runtime layer): supplement v2

**Статус:** основной research-документ по слепку. Заменяет `nekotui-snapshot-supplement-v1.md`. Дополняет `nekotui-chain-research-v3.md`, `ADR-0124`, `ADR-0045` и текущую архитектуру рантайма. Остальной проект не пересматривается.

**Базис.** Сборка и `cargo test` не выполнялись (в контейнере нет `cargo`). Выводы получены чтением репозитория `nekotui.zip` (workspace 0.1.2). В проходе v2 перепроверены ключевые утверждения v1 и разбора (см. §16). Внешние версии проверены по первичным страницам релизов там, где это было возможно; нерешённое вынесено в §14 и §15.

**Легенда.** **[К]** — проверено чтением кода или документа; **[Г]** — гипотеза или оценка; **[Н]** — не проверено, нужен спайк.

**Терминология.** В интерфейсе и текстах модалок слово **«слепок»** означает сохранённое состояние (одна ячейка в SQLite). Заказчик в постановке писал «слот» в этом же смысле; в v2 это заменено на «слепок», чтобы не путать с AUX-слотами. **AUX-слот** — номер 1…15, которому соответствует порт `base + slot` (`ports::aux_port`). Подтверждение термина — вопрос Q7.

---

## Changelog относительно v1

**Оставлено из v1:** отдельная таблица `runtime_layer` (не `desired_json`, не config backup); секреты не сохраняются, `DesiredRuntime.chain` остаётся `#[serde(skip)]`; один generation и один apply через координатор; трёхуровневая предполётная проверка; автоподъёма при старте нет ни в каком режиме; клавиши `Shift+F` и `f`; chain за feature-флагом; AUX-only допустим; WARP-сайдкары поднимает `apply`.

**Изменено:**

| Что | В v1 | В v2 | Основание |
|---|---|---|---|
| Кнопка Restore и модалка «слепка нет» | notice без модалки | модалка по требованию заказчика; кнопка во второй строке справа от `refresh all`, подсветка при наличии слепка, закреплена от сворачивания | требование заказчика; разбор M1, M2, R2 |
| Системный прокси при восстановлении | публичный `set_system_proxy(true)` | внутренний путь без `ensure_primary`; только если в целевом плане есть primary | `app.rs`: `ensure_primary` подставляет сервер из профиля (C2) |
| TUN и системный прокси без primary | не проверялось | пропуск с причиной в модалке | `compiler.rs:90` «TUN requires a Primary connection» (C3) |
| Слот AUX | смещение от `base`, порт из intent | порт из **applied**, смещение от `base` на момент сохранения; без поднятого порта слота нет | `aux_base` = порт primary, а не `base` (C6) |
| Откат | `apply(prev)` со старым поколением | новое поколение `applied + 1` и повторный подъём остановленных exit'ов | `coordinator.rs:1112` отвергает `generation <= applied` (C5) |
| zapret при chain | пропуск всех exit'ов (R17) | exit'ы восстанавливаются напрямую с предупреждением M-6 по CD-13; при включении chain tier останавливается целиком, как в `set_chain` | CD-13 принят в handbook; `set_chain` вызывает `zapret_disable()` (C10) |
| Новые проверки | нет | коллизия слота члена и exit'а; дубликат `server_id`; TUN и прокси без primary; несовпадение профиля; `Warned` в модалке; `chain = true` без primary | C4, C8, C3, C7, C12, C13 |
| ADR-0124, ADR-0045 | «уточнение» | `supersedes` с точной областью | ADR-0124 прямо отвергает персист сессии (C11) |
| Опора для маршрутизации команд | ADR-0122 | ADR-0003 (команды по HTTP) и ADR-0007 (общий `AppService`, owner-lock) | ADR-0122 описывает стартовый свип (C11) |
| Сохранение поверх слепка | не описано | подтверждение с описанием «было / станет» | C1; отказ при пустом desired не вводим (см. ниже) |
| Severity футера | `set_notice` | `set_error_flash` для неудач и частичного; `Success` для успеха | `state.rs`, `FlashSeverity` (M3) |
| API и совместимость демона | не описано | `api_minor` + capability `layer`; TUI проверяет до показа кнопки | `dto.rs` `InfoSnapshot` (M4) |
| Исправления v1 | `aux_port` возвращает порт; `ZapretExitTarget::Port(p)` | `aux_port` возвращает `Option<u16>`; `ZapretExitTarget::Port { port }` | `ports.rs`, `zapret.rs` (C9; ошибка самого v1) |
| Число ADR | четыре (0140–0143) | два (0140, 0141) | разбор §7, принято частично |

**Отклонено из разбора:** слот как смещение от порта primary (ломает закреплённые клавиши `Shift+N`, см. K8); отказ при сохранении из пустого `desired` (блокирует осознанное сохранение пустого состояния, заменено подтверждением); ADR-0080 как опора для маршрутизации (он описывает один актор `WarpEngine` на процесс); ссылка на ADR-0037 как на правило «состояние словами» дословно (в тексте ADR-0037 его нет, правило применяется в ADR-0137–0139, см. §8).

**Открыто, нужен отдельный spike или supplement:** sing-box 1.14.3 не подтверждён первичным источником (§14, V1); пин Xray отстаёт, статус stable у версий 26.4–26.7 не подтверждён, перепроверка F2 на новой версии (V2); бюджет `apply` на 15 членах (L0); поведение `prevalidate` при занятом порте; состав `applied` при частичном успехе; guard `refuse_while_switching` с новыми операциями; Caps Lock для клавиш; macOS и Windows; автопереключение профиля (Q6).

---

## 0. Решение в одном абзаце

Слепок — явный пользовательский документ, который описывает **намерение** рантайма: режим, профиль, primary и AUX с LAN-флагом и слотом, zapret-exit'ы, флаг цепочки и системный прокси. Он хранится в отдельной таблице, не в `runtime_state.desired_json`. Восстановление — одно намерение и один `apply_runtime`: порядок Primary → AUX → TUN обеспечивает координатор ([К] `coordinator.rs`, комментарий «Validate/start dependency order»). Control-слой добавляет то, чего координатор не знает: предполётную проверку, zapret-exit'ы (они занимают AUX-порты), системный прокси, откат и отчёт. Вся работа идёт в отложенном слоте `PendingWork` по образцу `PendingConnect`, чтобы не блокировать отрисовку. Клавиши: `Shift+F` сохраняет, `f` восстанавливает.

---

## 1. Решения, которые меняются, и их оформление

Изменения оформляются как `supersedes`, а не как «уточнение»: в ADR-0124 и ADR-0045 есть явные формулировки «отвергнуто», и они прямо противоречат новой фиче.

**ADR-0124 (chain — intent и fact, сессия не персистится).** Отменяется в одной части: Decision 3 и раздел «Alternatives rejected» запрещают сохранять сессию. Теперь флаг `chain` попадает в слепок, но только по явному `Shift+F`. Live-поле `DesiredRuntime.chain` остаётся `#[serde(skip)]`. Порт и пароль chain не сохраняются никогда (R11, R-L9). Автоматического подъёма chain при старте нет. Причина: требование заказчика восстановить режим одной точкой, а решение о сохранении принимает пользователь, а не рантайм.

**ADR-0045 (zapret не запоминает стратегию).** Отменяется в одной части: память стратегии возвращается только внутри слепка. Подстановка из `zapret.last_strategy_id` и из строки активного режима запрещена (R-L10, тест `restore_never_reads_last_strategy`).

**CD-12 (handbook, fail-closed): отклонение.** `set_chain` отказывает целиком, если любой AUX `Unsupported` (`chain_preflight`). Восстановление пропускает такой член как partial с именем протокола. Это не нарушает смысл CD-12: член не уходит напрямую, он просто не поднимается. Отклонение записывается в ADR-0141 со ссылкой на CD-12.

**CD-13 (handbook, zapret и chain): согласовано, не отклонение.** CD-13 говорит: включение chain останавливает все zapret-exit; подключение zapret при `chain = on` показывает M-6 и подключает zapret напрямую. v1 исключал exit'ы при chain полностью, что строже CD-13 без основания. В v2 восстановление следует CD-13.

**ADR-0019 и ADR-0021 (config backup).** Не меняются. Слепок не входит в `ConfigBackupV1`, он ссылается на `server_id` и `group_id`, которые backup восстанавливает. Вопрос Q4.

**ADR-0118 (порты сайдкаров WARP выбирает ОС).** Не меняется. Порты сайдкаров в слепке не хранятся.

**ADR-0037 (интерфейс не заявляет состояния, которого нет).** Применяется как правило «цвет не единственный сигнал», как его используют ADR-0137, ADR-0138 и ADR-0139. Отсюда требование к кнопке Restore в §8.

---

## 2. Почему не `desired_json` и не config backup

`runtime_state.desired_json` перезаписывается каждым `apply` ([К] `app.rs`, `save_runtime_desired`). Это «последний план», а не точка возврата. Embedded очищает desired при старте, демон переигрывает его ([К] `app.rs` ≈270–335). Пользовательский слепок не должен ни исчезать сам, ни переигрываться сам, поэтому у него отдельная таблица.

Config backup v1 ([К] ADR-0019, ADR-0021) — строгая, заморожённая схема. Его восстановление заменяет таблицы групп, серверов и профилей. Слепок ссылается на эти таблицы и не должен менять их, поэтому в backup v1 его не включаем.

---

## 3. Состав слепка

| Данные | В слепке | Основание |
|---|---|---|
| Режим SOCKS, TUN | да | `DesiredRuntime.socks_enabled`, `tun_enabled` [К] `neko-domain/src/runtime.rs` |
| Системный прокси вкл/выкл | да | восстанавливается только если сейчас не `ExternallyModified` (ADR-0008) и есть primary |
| Профиль (`profile_id`) | да | см. проверку 5 в §6 |
| Primary: `group_id`, `server_id`, `share_lan` | да | `connect_primary` берёт `share_lan` с applied primary [К] |
| Порт primary | нет | порт назначается координатором: `find_available_port(base, PRIMARY_PORT_SPAN)` [К] |
| AUX: `group_id`, `server_id`, `slot`, `share_lan` | да | `slot` — из applied, см. §4.3 |
| Zapret-exit: стратегия (slug), `slot`, `share_lan` | да | slug — идентичность стратегии (ADR-0085); exit — AUX-only (ADR-0042) |
| Zapret: «tier был включён» | да, флагом | `Armed` без стратегии сам по себе не восстанавливается |
| Цепочка: флаг | да | см. §1, ADR-0124 |
| Порт и пароль `chain-in` | нет | сессия создаётся заново при восстановлении |
| Порты сайдкаров WARP, ключи и учётные данные WARP | нет | ADR-0118, R11; узлы ссылаются по `server_id` |
| `zapret.last_strategy_id` как источник | нет | ADR-0045 |
| Имена серверов и групп (`name_hint`) | да | модалка называет удалённый сервер, которого уже нет в каталоге |
| «Поднято N из M» на момент сохранения | да, информационно | футер и модалка |

---

## 4. Модель данных

### 4.1 Типы

Модуль `crates/neko-domain/src/layer.rs` без I/O, как весь `neko-domain` (ADR-0139 D2).

```rust
pub const LAYER_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeLayer {
    pub schema_version: u32,
    pub saved_at_ms: i64,
    pub profile_id: ProfileId,
    pub profile_name_hint: String,
    pub socks: bool,
    pub tun: bool,
    pub system_proxy: bool,
    pub chain: bool,                  // флаг, без порта и пароля
    pub primary: Option<LayerMember>, // slot всегда None
    pub aux: Vec<LayerMember>,        // slot = Some(1..=AUX_SLOTS) или None
    pub zapret: Vec<LayerExit>,       // slot = Some(1..=AUX_SLOTS) или None
    pub saved_base_port: u16,         // база на момент сохранения; нужна для пересчёта слотов
    pub saved_running: u16,           // «поднято N» на момент сохранения
    pub saved_planned: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayerMember {
    pub group_id: GroupId,
    pub group_name_hint: String,
    pub server_id: ServerId,
    pub server_name_hint: String,
    pub slot: Option<u16>,
    pub share_lan: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayerExit {
    pub strategy: String,   // slug, ADR-0085
    pub name_hint: String,
    pub slot: Option<u16>,
    pub share_lan: bool,
}

/// Факты из хранилища (не из UI-кэша: ADR-0139 D5 — кэш одной группы не отвечает
/// на вопрос «существует ли сервер»).
pub struct RestoreFacts {
    pub active_profile_id: ProfileId,
    pub profile_exists: bool,
    pub servers: HashMap<ServerId, ServerFacts>, // group_id, protocol, chain_supported
    pub strategies: HashSet<String>,
    pub tun_privileged: bool,
    pub container_runtime: bool,
    pub system_proxy_free: bool,
}

pub enum RestoreVerdict {
    Refused(RestoreRefusal),
    Ready {
        members: Vec<LayerMember>,
        exits: Vec<LayerExit>,
        chain: bool,
        tun: bool,
        system_proxy: bool,
        skipped: Vec<Skipped>,       // пусто — полное восстановление
        warnings: Vec<Warning>,      // например, QUIC в chain (Warned)
    },
}

pub enum RestoreRefusal {
    UnknownSchema(u32),
    CorruptLayer { reason: String },        // дубликат server_id в ролях, коллизия слотов
    NoProfile,
    ProfileMismatch { wanted: String },     // активный профиль другой (Q6)
    PrimaryMissingForChain { name_hint: String },
}

pub enum Skipped {
    Member { name_hint: String, group_hint: String, reason: MemberGone },
    Exit { strategy: String, reason: ExitSkip },
    Tun(TunSkip),         // нет primary | нет привилегий | chain (S-TUN не закрыт)
    SystemProxy(ProxySkip), // нет primary | чужой прокси (ADR-0008)
}

/// Чистая функция. Вызывается дважды: в `GET /v1/layer/preview` (для модалки) и внутри
/// `restore_layer` (повторно, чтобы не доверять устаревшему ответу).
pub fn plan_restore(layer: &RuntimeLayer, facts: &RestoreFacts) -> RestoreVerdict;
```

Нормализация: `plan_restore` не строит `DesiredRuntime`. Этим занимается control, потому что `chain` требует материализации сессии (§7).

### 4.2 SQLite

`crates/neko-store/migrations/0020_runtime_layer.sql`, `CURRENT_SCHEMA_VERSION` 19 → 20 в `migrations.rs`:

```sql
-- One named slot in v1 (the snapshot). The CHECK keeps the door shut on a second row
-- until a multi-slot decision is made; widening it is a schema change, not a data change.
CREATE TABLE IF NOT EXISTS runtime_layer (
    id             INTEGER PRIMARY KEY CHECK (id = 1),
    schema_version INTEGER NOT NULL,
    saved_at_ms    INTEGER NOT NULL,
    payload_json   TEXT    NOT NULL
);
```

JSON-блоб, а не нормализованные таблицы: слепок читается и пишется целиком, версионируется как `ConfigBackupV1`, ссылочную целостность проверяет `plan_restore`. Миграция аддитивна и ничего не меняет в существующих таблицах. Это важно для отката версии: [К] `migrations.rs` при `current >= CURRENT_SCHEMA_VERSION` просто выходит, без проверки «схема новее известной». Старый бинарник откроет БД версии 20 без ошибки и не тронет таблицу, которую не знает. Правило фиксируем: миграции слепка только аддитивны (R-L15).

### 4.3 Слот: откуда он берётся

Это исправление v1 (C6). Порт primary не всегда `base`: `find_available_port(base, PRIMARY_PORT_SPAN)` [К], и если `base` занят, primary оказывается на `base + k`. AUX без закреплённого порта получают порт `find_available_port(primary_port + 1, …)` [К], то есть они не привязаны к `base`. Закреплённый `Shift+N` ставит `base + N` ([К] K8).

Поэтому при сохранении:

- **Порт** берётся из **applied** (`socks_addr` фактического соединения), а не из intent. Intent может не содержать порта (после неудачного apply порт не записывается).
- **Слот** = фактический порт − `saved_base_port`, если результат в `1..=AUX_SLOTS`; иначе `None`.
- **Член без поднятого порта** сохраняется без слота. Восстановление назначит ему свободный порт автоматически, и это указывается в отчёте.
- **Смещение от порта primary не используется.** Закреплённые слоты — это смещения от `base`, так устроены `Shift+N` и `aux_port(base, slot)`. Вариант с отсчётом от primary сломал бы их.

При восстановлении `base_now + slot` даёт закреплённый порт; это и есть переживание смены `NEKOTUI_BASE_PORT`.

---

## 5. Сохранение (`Shift+F`)

1. Клавиша отправляет `Action::LayerCapture`. Если в полёте есть `connect`, `plane`, `warp` или `layer`-операция, действие отклоняется guard'ом `refuse_while_switching` (ADR-0121). Включение `layer` в guard — проверка V6, см. §14.
2. Если слепок уже есть, открывается модалка подтверждения «было / станет» (§8.3). Подтверждение обязательно даже тогда, когда текущее состояние пустое: пустое состояние валидно, и после перезапуска desired пуст по построению ([К] embedded очищает desired), поэтому без подтверждения одно нажатие уничтожит хороший слепок.
3. Control читает `runtime.snapshot()`: intent (`desired`) задаёт состав, applied даёт порты и счётчики. Если последний apply упал, слепок всё равно хранит то, что пользователь хотел поднять.
4. Control вызывает `zapret_exits()` ([К] `app.rs`). Это спавн CLI контейнера, поэтому шаг идёт в `PendingWork`, а не на потоке отрисовки (ADR-0139 D6).
5. Control собирает `RuntimeLayer`, имена берёт из store, сериализует и пишет одной транзакцией `INSERT … ON CONFLICT(id) DO UPDATE`.
6. Результат: футер через `set_flash_with_severity` (`Success` или `Error`), `OperationKind::LayerSave` в состоянии `Finished` или `Failed`.

Сохранение не трогает процессы, не меняет `generation` и не пишет в `runtime_state`.

Если слепка нет, а пользователь нажал `F` или `f`-сохранение через Caps Lock, слепок создаётся без подтверждения. Это безопасно, потому что терять нечего, и футер сообщает о сохранении.

---

## 6. Восстановление (`f`): проверка до подтверждения

### 6.1 Порядок проверок

Проверки идут по порядку. Первый отказ останавливает проверку. Всё выполняется чтением SQLite, процессов не трогаем.

| # | Проверка | Результат при провале |
|---|---|---|
| 1 | Слепок есть | нет → **модалка** «Слепка нет. Сначала сохраните текущее состояние: Shift+F» [Закрыть] (требование заказчика) |
| 2 | `schema_version` поддерживается | `UnknownSchema` → отказ |
| 3 | Слепок не повреждён: нет повтора `server_id` в ролях, нет двух членов или exit'ов на одном слоте | `CorruptLayer` → отказ. Слепок, созданный кодом сохранения, таким быть не может |
| 4 | Профиль из слепка существует | `NoProfile` → отказ |
| 5 | Профиль из слепка совпадает с активным | `ProfileMismatch` → отказ с подсказкой «переключите профиль на «P» и повторите» (вариант (а) разбора; Q6) |
| 6 | `chain = true`: primary в слепке есть и существует в группах | нет → `PrimaryMissingForChain` → **отказ** (требование заказчика). Включает случай `chain = true` без primary в самом слепке |
| 7 | Каждый член существует в своей группе | нет → `Skipped::Member` (partial) |
| 8 | При `chain = true` каждый AUX проходит `chain_support` | `Unsupported` → `Skipped::Member` (partial, с именем протокола; отклонение от CD-12, §1). `Warned` → член поднимается, предупреждение в модалке (разбор C12) |
| 9 | Zapret-стратегия есть в каталоге и есть container runtime | нет → `Skipped::Exit` с подсказкой `container_router_guidance` ([К] `zapret.rs`) |
| 10 | Восстановление zapret при `chain = true` | exit'ы **не** пропускаются: восстанавливаются напрямую с M-6 (CD-13) |
| 11 | `tun = true`: есть primary в целевом плане (C3); есть привилегии; нет chain (S-TUN не закрыт, R-L5) | любое нарушение → `Skipped::Tun` с причиной |
| 12 | `system_proxy = true`: есть primary в целевом плане и `system_proxy_free` (ADR-0008) | нет → `Skipped::SystemProxy` с причиной |
| 13 | Коллизия порта exit'а с членом (C4) | уже покрыта проверкой 3 для слотов; для портов, которые заняты посторонним процессом, — `Skipped::Exit` с причиной «порт занят» |

Почему 6 — отказ, а 7 — partial. Это точно соответствует формулировке заказчика. Отсутствие primary при выключенной цепочке не считается критичным: AUX-only допустим (ADR-0064). Это интерпретация, её надо подтвердить (Q1).

### 6.2 Модалка

Тексты — черновики на русском, их надо согласовать с заказчиком.

**Полное восстановление.**
> Все текущие соединения будут заменены восстановленными: primary «P» :2080, AUX :2081 «A», :2083 «B», zapret 1, режим: SOCKS. Продолжить?
> [Восстановить] [Отмена]

Если в плане есть TUN, добавляется строка: «Будет запрошен пароль для TUN».

**Частичное.**
> Некоторые элементы слепка не найдены и будут пропущены:
> • сервер «B» (группа «G») — удалён
> • zapret «discord-fix» — стратегии нет в каталоге
> Все текущие соединения будут заменены. Восстановить остальное?
> [Восстановить частично] [Отмена]

**Отказ: критичный компонент.**
> Восстановление невозможно: в группах отсутствует критически нужный компонент — primary «P» для цепного режима. Слепок сохранён с включённой цепочкой, а без её входа восстановить её нельзя.
> [Закрыть]

**Отказ: профиль.** «Профиль из слепка удалён. Восстановление невозможно.» [Закрыть]

**Отказ: профиль не активен.** «Слепок относится к профилю «P», сейчас активен «Q». Переключите профиль на «P» и повторите.» [Закрыть]

**Слепка нет.** «Слепка нет. Сначала сохраните текущее состояние: Shift+F.» [Закрыть]

Модалка открывается из `GET /v1/layer/preview` (только чтение). В подтверждение передаётся `expected_generation` из превью. Если к моменту подтверждения план сменился, это `StaleRevision` — тот же паттерн, что в `set_chain` ([К] `app.rs`). Вердикт пересчитывается заново при подтверждении.

---

## 7. Транзакция восстановления

### 7.1 Фазы

Операция `OperationKind::LayerRestore` проходит фазы; текущая видна в футере.

| Шаг | Действие | Замечание |
|---|---|---|
| 1 | Preflight повторно: `plan_restore` на свежих фактах | Если вердикт изменился (`Refused` или набор пропущенных сместился), операция завершается без изменений, футер говорит об этом |
| 2 | Снимок отката: `prev = runtime.snapshot().desired.clone()` (включая chain-сессию в памяти), `prev_exits` (записи zapret-exit'ов), состояние zapret-tier | Нужно для отката |
| 3 | Подготовка zapret (§7.2): если `target.chain && !current.chain` и tier engaged — `zapret_disable()` целиком, как `set_chain` (C10). Иначе остановить exit'ы, которых нет в цели **по паре (slug, port)**: `zapret_exit_down(&ZapretExitTarget::Port { port })` | Совпавшие exit'ы не перезапускаются. Ошибка здесь — отмена до apply, без отката маршрутизации |
| 4 | Построить целевой `DesiredRuntime` с `generation = applied + 1`: primary (порт не задаётся) и AUX (закреплённые — по слоту, остальные — `None`); `tun_enabled` из вердикта; при `chain = true` — новая `new_chain_session()` (вынесена из `set_chain`) и `chain_preflight` | Вызова `set_chain` здесь нет: иначе будет два apply |
| 5 | Один `apply_runtime(target, profile)`. Координатор сам делает prevalidate и идёт Primary → AUX → TUN | Единственный apply в операции |
| 6 | Проверка факта: `applied.generation == target.generation`; множество `(server_id, роль, socks_port)` совпадает с целью (для членов без закреплённого слота порт сверяется с тем, что дал apply); `applied.chain.is_some() == target.chain`; TUN совпадает с вердиктом | Расхождение — ошибка, откат (7.3) |
| 7 | Поднять zapret-exit'ы из слепка, которые не совпали с текущими: `zapret_enable_at(selector, slot_port_or_None)`, затем при `share_lan` — `zapret_exit_lan(selector, true)`. Если `chain = true`, в отчёт и футер добавляется M-6 («подключён напрямую, не через цепочку») | Занятый порт здесь уже невозможен: слоты уникальны (проверка 3), а посторонний процесс даёт partial, не откат |
| 8 | Системный прокси (если в целевом плане есть primary и `system_proxy_free`): внутренний путь, который включает прокси, не вызывая `ensure_primary` (C2) | Отдельная функция, выделенная из `set_system_proxy`; ADR-0008 соблюдается |
| 9 | Отчёт: `Full`, `Partial { skipped }`, `RolledBack { reason }`, `RecoveryNeeded`, `Cancelled` | |

### 7.2 Почему маршрутизация атомарна, а остальное нет

Шаги 4–6 (маршрутизация) — всё или ничего. Это то, что пользователь понимает как «восстановился слепок». Полуподнятая цепочка хуже, чем отказ.

Шаги 7–8 (zapret и системный прокси) — best effort с отчётом. Сбой одного exit'а не должен откатывать рабочие соединения.

TUN восстанавливается внутри шага 5, потому что он привязан к `DesiredRuntime`. Если привилегии нет или primary в плане нет, TUN уже вычеркнут на этапе preflight (проверки 11) и apply его не пытается. Это также закрывает ошибку компилятора `TUN requires a Primary connection`.

Почему zapret после apply: `zapret_enable_at` с занятым портом вызывает `toggle_aux(holder, Some(port))` [К] (`app.rs` ≈5388–5400). Это вытесняет восстановленный член и делает второй apply. Поэтому zapret поднимается только после apply, а слоты проверены на уникальность заранее (C4).

### 7.3 Откат

Откат — это **новое поколение с содержимым предыдущего плана**, а не повторный apply со старым поколением.

Причина: [К] `coordinator.rs:1112` отвергает `desired.generation <= applied.generation`. Неудачный apply поколение не повышает ([К] `coordinator.rs:991`), поэтому `applied + 1` для отката корректен и повторяем.

- Сбой в шагах 4–6 → `apply_runtime(prev с generation = applied + 1)` **один раз**. После успеха повторно поднимаются exit'ы, остановленные на шаге 3 (из `prev_exits`). Итог `RolledBack { reason }`. Футер говорит о возврате предыдущего состояния только после того, как откат подтверждён (C5).
- Сбой отката → `RecoveryNeeded`. Пользователю пишется: «Восстановление и откат не удались. Сбросьте рантайм клавишей \ (ResetRuntime) и проверьте журнал». Клавиша `\` существует и вызывает `ResetRuntime` [К] `input.rs`; её подтверждает модалка.
- Сбой в шаге 3 (остановка exit'ов) → apply не выполняется; остановленные exit'ы поднимаются обратно из `prev_exits`; итог `Partial` или `RolledBack`.
- Сбой в шагах 7–8 → отката нет, итог `Partial`. Exit'ы, которые поднял шаг 7 и которые теперь не нужны, останавливаются.

### 7.4 Отмена

Отмена принимается только между фазами 1–2 и 7–8. Во время `apply` отмена отклоняется сообщением «дождитесь завершения». Причина: отменённый посередине apply оставит половину плана, а откат тогда будет вторым apply поверх неизвестного состояния. Итог отменённой операции — `Cancelled`, не `Failed`.

---

## 8. Интерфейс: кнопка, модалки, футер, журнал

### 8.1 Клавиши

`Shift+F` → `Action::LayerCapture`, `f` → `Action::LayerRestore`. [К] Оба свободны: в `input.rs` нет веток `'f'` и `'F'`. `normalize_russian_layout` уже мапит `а`→`f`, `А`→`F`.

Пары регистров в проекте уже есть (`l`/`L`, `s`/`S`, `x`/`X`, `w`/`W`), и Caps Lock при этом уже даёт тот же символ. Для слепка это опаснее, поэтому защита строится не на выборе клавиши, а на подтверждении при перезаписи (§5). Альтернатива без регистра, например сочетание с Ctrl, рассмотрена и отложена: Ctrl+буква в разных терминалах ведёт себя неодинаково. Решение — Q5.

### 8.2 Кнопка Restore во второй строке

Место: `group_bar_line` в `neko-tui/src/render.rs` ([К] строки ≈669–720). Сейчас там `[ ] G P N R ? (U)`. Restore ставится **справа от `R` (refresh all) и слева от `?`**.

Два требования заказчика:

- **Подсветка, если слепок есть.** Используем тот же стиль, что у активной кнопки во время теста. Если слепка нет, кнопка стоит как остальные.
- **Нет кнопки сохранения.** Сохранение видно только через футер и хоткей.

Два изменения к требованиям, оба из разбора:

- **Текстовый маркер (ADR-0037).** Подсветка — единственный сигнал, а проект требует, чтобы цвет не был единственным сигналом. Предлагаем префикс `●` к подписи при наличии слепка: `┤f├ ●restore`. Это знак, а не цвет, он работает без подсветки. Решение о внешнем виде — Q8.
- **Закрепление от сворачивания.** [К] Цикл в `group_bar_line` сворачивает правую часть с конца (`actions.pop()`), и сейчас первым сворачивается `?`. Restore, поставленный между `R` и `?`, при узкой ширине сворачивается раньше `R`. Поэтому пункт помечается как закреплённый: цикл удаляет последний **незакреплённый** пункт. Тест на ширину 60 и 80 столбцов.

Состояние `layer_present` хранится в `UiState`. Загружается при старте через `GET /v1/layer`, обновляется после сохранения и восстановления.

В режиме демона кнопка показывается только если у демона есть capability `layer` (§8.5). Иначе она скрыта, без фиктивного состояния.

### 8.3 Модалка «было / станет» при сохранении

> Слепок уже сохранён: 14 окт. 2026, primary «P», AUX 3, zapret 1, цепочка выкл.
> Заменить его текущим состоянием: primary «P», AUX 2, zapret 0, цепочка вкл.?
> [Заменить] [Отмена]

Если текущее состояние пустое, строка «станет» пишет «ничего не поднято». Пустое сохранение не запрещается: пользователь может осознанно сохранить «всё выключено».

### 8.4 Футер

Все строки — словами, без цвета как единственного сигнала. Severity назначается через `set_flash_with_severity` (M3): `Success` для успеха, `Error` для неудач и частичного результата.

| Событие | Строка | Severity |
|---|---|---|
| сохранено | `слепок сохранён: primary + 3 AUX, zapret 1, цепочка выкл` | Success |
| сохранение не удалось | `слепок не сохранён: <причина>` | Error |
| ход восстановления | `восстанавливаю слепок… 3/6: AUX :2083` | Neutral (показывается через `OperationKind`) |
| восстановлено полностью | `слепок восстановлен: 4 из 4, zapret 1 из 1` | Success |
| восстановлено частично | `слепок восстановлен частично: 3 из 4; пропущено: «B» (удалён из группы «G»)` | Error (Q9) |
| откат выполнен | `восстановление отменено: primary «P» не поднялся; предыдущее состояние возвращено` | Error |
| откат не удался | `восстановление и откат не удались: сбросьте рантайм (\) и проверьте журнал` | Error |
| отмена между фазами | `восстановление отменено до применения; состояние не изменено` | Neutral |

Прогресс идёт через `OperationKind::LayerSave` и `LayerRestore` в `status.operations`. [К] Сейчас `render_footer` показывает операции только для `LatencyTest | SpeedTest | ZapretTest` (`render.rs` ≈943). Без добавления новых видов прогресс не отобразится. Это обязательный шаг.

### 8.5 Совместимость демона и API

[К] `InfoSnapshot` содержит `api_major`, `api_minor` и `capabilities` (`neko-domain/src/dto.rs`). Повышаем `api_minor`, добавляем capability `layer`. TUI проверяет её до показа кнопки и клавиш `Shift+F`/`f` в режиме демона. Старый демон без этой capability не должен давать 404 без объяснения (R6).

### 8.6 Журнал

Константы `LAYER_LOG_SAVED`, `LAYER_LOG_RESTORE_STARTED`, `LAYER_LOG_RESTORED`, `LAYER_LOG_ROLLED_BACK`, `LAYER_LOG_RECOVERY_NEEDED` в `neko-domain/src/layer.rs`, эмит через `target: LAYER_LOG_TARGET`. Проверку в `scripts/verify-static.py` (тот же приём, что для `CHAIN_LOG_*`) добавляем во вторую очередь (разбор §7): она не блокирует поставку.

---

## 9. Риски и fallback

| ID | Риск | Признак | Митигация / fallback |
|---|---|---|---|
| R-L1 | Восстановление долгое: сайдкар WARP ждёт до `UP_BUDGET` = 40 с на вариант [К] (`neko-control/src/warp.rs`) | футер «N/M» не двигается | прогресс по фазам; отмена до apply; замер в L5. Fallback: восстановить без WARP-членов с пометкой в отчёте |
| R-L2 | Чужой процесс держит AUX-порт | `prevalidate` или `supervisor` падает | откат по умолчанию; вариант «без этого порта» — только по явному подтверждению, это v2 слепка |
| R-L3 | Откат сам не проходит | `RecoveryNeeded` | сообщение с `\`. Перед apply фиксируется, какие сайдкары предыдущего плана живы, и это входит в отчёт |
| R-L4 | Chain-члены падают из-за F2 (Reality в цепочке, открыт) или не работает S-R12 | verify (шаг 6) видит расхождение | отчёт по члену, а не «восстановление не удалось». Chain в восстановлении за флагом до закрытия F2 и live-S-R12 |
| R-L5 | TUN и chain: S-TUN не закрыт | TUN в `chain`-режиме не поднимается | TUN пропускается с причиной (проверка 11). Снимается, когда S-TUN пройден |
| R-L6 | Zapret-контейнер отсутствует | `container_runtime = false` | exit пропускается с подсказкой `container_router_guidance`. Не ошибка всей операции |
| R-L7 | Гонка с демоном: его старт-переигрывание и `f` одновременно | два apply с разными generation | `f` принимается только после `recovery_done`. В режиме демона команда уходит владельцу через HTTP API (ADR-0003), владелец один (ADR-0007, owner-lock), вторая копия не выполняет её самостоятельно |
| R-L8 | Слепок устарел: сервер удалён, стратегия переименована | отказ или partial в превью | каскадного удаления слепка нет. Устаревшие ссылки проверяются только при восстановлении; `name_hint` показывает, что было |
| R-L9 | Секрет попал в слепок | тест сериализации | в `RuntimeLayer` нет полей для пароля, порта chain, ключей WARP. Тест `a_secret_never_serialises` |
| R-L10 | Код читает `zapret.last_strategy_id` как источник | ревью, тест | тест `restore_never_reads_last_strategy` |
| R-L11 | Запрос пароля в фоне | ADR-0058 | восстановление инициируется только клавишей `f`, поэтому запрос привилегий допустим как foreground. В фоне — никогда. Модалка предупреждает о пароле заранее |
| R-L12 | Футер шумит или полагается на цвет | ревью | ADR-0037 (как его применяют ADR-0137–0139): состояние всегда написано словами; маркер `●` на кнопке |
| R-L13 | Caps Lock: `f` даёт `F` и сохраняет поверх слепка | пользователь видит модалку «было / станет» не там, где ждал | подтверждение при перезаписи (§5); без слепка сохранение безопасно. Решение по клавишам — Q5 |
| R-L14 | Перезапись слепка пустым состоянием после перезапуска | desired пуст, слепок есть | подтверждение с описанием «станет: ничего не поднято» (§8.3). Отказ не вводим |
| R-L15 | Откат версии приложения | старый бинарник открывает БД версии 20 | [К] проверка версии при открытии отсутствует, старый код таблицу не трогает. Безопасно, пока миграции слепка аддитивны. Правило записываем в ADR-0140 и тестом схемы |
| R-L16 | Кнопка Restore скрыта на узком терминале | кнопка не видна при нехватке ширины | закреплённый пункт (§8.2), тест при 60 и 80 столбцах |

---

## 10. Что, где и как реализовать

| Файл | Изменение |
|---|---|
| `crates/neko-domain/src/layer.rs` (новый) | типы §4.1, `plan_restore`, константы `LAYER_LOG_*`, тесты |
| `crates/neko-domain/src/lib.rs` | `pub mod layer;` и реэкспорт |
| `crates/neko-domain/src/operation.rs` | `OperationKind::LayerSave`, `LayerRestore` |
| `crates/neko-domain/src/dto.rs` | `api_minor` +1, capability `layer` |
| `crates/neko-store/migrations/0020_runtime_layer.sql` (новый) | §4.2 |
| `crates/neko-store/src/migrations.rs` | `MIGRATION_20`, `CURRENT_SCHEMA_VERSION = 20` |
| `crates/neko-store/src/layer.rs` (новый), `actor.rs` | `save_runtime_layer`, `load_runtime_layer`, `server_facts(ids)` по образцу `save_runtime_desired` |
| `crates/neko-control/src/layer.rs` (новый) | `capture_layer`, `restore_layer_preview`, `restore_layer` (§5–§7) |
| `crates/neko-control/src/app.rs` | вынести `new_chain_session()` из `set_chain`; `apply_runtime` сделать `pub(crate)`; выделить внутренний путь включения системного прокси без `ensure_primary` (C2); флаг `recovery_done` после стартовой переигровки |
| `crates/neko-control/src/operation_registry.rs` | регистрация видов операций |
| `crates/neko-api/src/server.rs` | `GET /v1/layer`, `POST /v1/layer/capture`, `GET /v1/layer/preview`, `POST /v1/layer/restore {expected_generation}` |
| `crates/neko-tui/src/input.rs` | `F`, `f`; тест русской раскладки |
| `crates/neko-tui/src/action.rs` | `Action::LayerCapture`, `Action::LayerRestore` |
| `crates/neko-tui/src/app.rs` | `PendingLayer` в `PendingWork` по образцу `PendingConnect`; отказ в `refuse_while_switching` и `connect_in_flight`; обработчик подтверждения по образцу `ResetRuntimeConfirm` |
| `crates/neko-tui/src/state.rs` | `ModalState::LayerRestoreConfirm`, `ModalState::LayerSaveConfirm`, `ModalState::LayerNoSnapshot`; `layer_present` в `UiState` |
| `crates/neko-tui/src/modal/mod.rs` | рендер модалок |
| `crates/neko-tui/src/render.rs` | Restore в `group_bar_line` с закреплением; фильтр операций футера (≈943) |
| `README.md` | строки клавиш `Shift+F`, `f`, кнопка Restore |
| `docs/adr/ADR-0140…0141` | §15 |
| `CHANGELOG.md` | запись |

**Можно вынести в отдельный PR без риска:** `new_chain_session()` (чистое выделение функции), `apply_runtime` → `pub(crate)`, миграция 0020 и store-методы. Ни одно из этого не меняет поведение.

---

## 11. План поставки для команды из двух человек

Оценка [Г], календарное время без ожидания live-спайков.

| Фаза | Содержание | Оценка | Выход |
|---|---|---|---|
| P0 | Домен: типы, `plan_restore`, тесты; миграция 0020; store-методы; `OperationKind`; спайк L0 | 2–3 дня | `cargo test -p neko-domain`; миграция проходит на БД версии 19 |
| P1 | Сохранение (`Shift+F`) с подтверждением; восстановление **без** chain, zapret и TUN (socks + primary + AUX + LAN); кнопка Restore; модалки; футер | 5 дней | L1, L3 зелёные; тест кнопки при 60 и 80 столбцах |
| P2 | Zapret-exit'ы (с M-6 при chain), системный прокси (внутренний путь), TUN с проверкой привилегий | 3 дня | L6 зелёный; zapret восстанавливается или пропускается с отчётом |
| P3 | Цепочка в восстановлении за флагом `layer-chain` | 3 дня + live | L4 зелёный только после F2 и live-S-R12 |
| P4 | ADR, README, CHANGELOG, отзыв заказчику; при желании verify-static | 2 дня | — |

Итого около трёх недель для двух человек, если live-спайки идут параллельно. P1 и P2 можно поставлять без P3: слепок с `chain = true` тогда сохраняет флаг, но восстановление пишет «цепочка не восстановлена: ждёт проверки» и поднимает остальное.

---

## 12. Тесты и приёмка

**Чистые тесты (без процессов, `neko-domain` и `neko-control`):**

- `layer::tests::a_secret_never_serialises`: слепок с живой `ChainSession`; пароль и порт не встречаются в JSON.
- `layer::tests::slots_are_base_relative_and_come_from_applied`: применённый порт 2083 при `base = 2080` даёт слот 3; при `base = 3080` восстанавливается на 3083.
- `layer::tests::member_without_applied_port_has_no_slot`: член без поднятого порта сохраняется без слота.
- `layer::tests::chain_on_without_primary_refuses`: модалка содержит «критически нужный компонент».
- `layer::tests::chain_on_with_deleted_primary_refuses`.
- `layer::tests::profile_mismatch_refuses`.
- `layer::tests::duplicate_server_in_roles_is_corrupt` (C8).
- `layer::tests::slot_collision_member_vs_exit_is_corrupt` (C4).
- `layer::tests::tun_without_primary_is_skipped` (C3).
- `layer::tests::system_proxy_without_primary_is_skipped` (C2).
- `layer::tests::warned_member_carries_a_warning` (C12).
- `layer::tests::missing_aux_is_partial_and_named`.
- `layer::tests::zapret_under_chain_restores_direct_with_m6` (CD-13).
- `layer::tests::unknown_schema_refuses`.
- `restore::tests::target_is_one_generation`: `generation = applied + 1`, `set_chain` не вызывается.
- `restore::tests::restore_never_calls_ensure_primary`: фейковый backend системного прокси не получает вызова `ensure_primary`.
- `restore::tests::rollback_uses_applied_plus_one` (C5).
- `restore::tests::rollback_reenables_stopped_exits` (C5).
- `restore::tests::chain_on_stops_whole_zapret_tier_first` (C10).
- `restore::tests::matching_exits_are_kept`: совпадающие по паре (slug, port) не перезапускаются.
- `restore::tests::second_restore_refused_while_in_flight` (по образцу `connect_intent_tests`, ADR-0121).
- `restore::tests::restore_never_reads_last_strategy`.
- `save::tests::save_over_existing_requires_confirmation` (C1); `save::tests::empty_save_over_snapshot_asks_confirmation` (§5, R-L14).
- `input::tests`: `F`, `А`, `f`, `а`.
- `render::tests::restore_button_survives_narrow_width` (60 и 80 столбцов).
- `schema::tests::migration_20_is_additive` (R-L15).
- Golden: слепок с `chain = off`, без zapret → `DesiredRuntime`, который совпадает с тем, что дали бы `connect_primary` и `toggle_aux` по шагам.

**Live-спайки** (по образцу `just chain-spikes`, на пиненных бинарниках):

| ID | Что проверяем | Приёмка |
|---|---|---|
| L0 | `apply_runtime` с целью из 15 членов укладывается в бюджет координатора | цифра для R-L1, без неё P1 не закрыть |
| L1 | Сохранить → закрыть → запустить → восстановить | совпадают члены, слоты, `share_lan` |
| L2 | Демон: сохранить, перезапустить демон | демон переигрывает **свой** desired, а не слепок; двойного apply нет |
| L3 | Чужой слушатель на AUX-порту → восстановление | `RolledBack`; PID предыдущих процессов те же; exit'ы подняты обратно |
| L4 | Chain-слепок с Xray-AUX | за флагом; ждёт F2 и S-R12 live |
| L5 | 15 AUX, 3 из них WARP | время восстановления; клавиши во время операции отвечают |
| L6 | TUN без привилегий | `Partial`, SOCKS и AUX подняты |
| L7 | Caps Lock: `f` и `F` на реальной клавиатуре и в терминалах | подтверждение срабатывает; без слепка сохраняется без вопроса |
| L8 | Закреплённая кнопка при узком терминале | Restore виден; `?` может свернуться раньше |

**Критерий приёмки слепка:** все тесты §12 зелёные; L1, L3, L6 пройдены на пиненных бинарниках; L4 либо пройден, либо явно вынесен за флаг; футер и модалки показывают тексты §6.2 и §8 без цвета как единственного сигнала.

---

## 13. Что не делаем в v2

- **Несколько именованных слепков.** Одна ячейка. Схема с `CHECK (id = 1)` делает расширение явным решением.
- **Автоматическое восстановление при старте** в любом режиме.
- **Автосохранение** по событиям. Слепок только по `Shift+F`.
- **Включение слепка в `ConfigBackupV1`** (ADR-0019, ADR-0021). Вопрос Q4.
- **Сохранение ключей WARP, портов сайдкаров, порта и пароля chain.**
- **Восстановление без подтверждения** при любом пропуске. Partial всегда показывается модалкой.
- **Смешивание с импортом.** Слепок не создаёт серверы.
- **Автоматическое переключение профиля.** Отказ с подсказкой (проверка 5). Вариант с переключением как явным побочным эффектом — только если заказчик решит иначе (Q6).
- **Вариант «восстановить без занятого порта»** (R-L2) — отдельная версия.

---

## 14. Открытые вопросы заказчику

- **Q1.** Primary отсутствует, цепочка выключена: восстанавливать AUX-only (partial) или отказывать? Предложение: partial. Отказ только при включённой цепочке, как сказано в требовании.
- **Q2.** Одна ячейка слепка в v1. Подтвердить или сразу нужны несколько именованных.
- **Q3.** TUN при `f`: запрашивать повышение прав в момент нажатия? Предложение: да, явной строкой в модалке (ADR-0056, ADR-0058).
- **Q4.** Слепок в backup v2 или нет. Предложение: нет, решение откладывается до появления v2.
- **Q5.** Клавиши: `Shift+F` сохранить, `f` восстановить, с подтверждением при перезаписи. Альтернатива — сочетание без регистра (например, с Ctrl), если заказчику важнее исключить Caps Lock полностью.
- **Q6.** Профиль в слепке не совпадает с активным: отказ с подсказкой (предложение) или автоматическое переключение с явной строкой в модалке.
- **Q7.** Термин: в интерфейсе «слепок» вместо «слот» (как в постановке). Подтвердить.
- **Q8.** Маркер `●` на кнопке при наличии слепка (проверка по ADR-0037) сверх подсветки. Предложение: да.
- **Q9.** Частичное восстановление — severity Error (предложение), либо нужен третий уровень «предупреждение»: в `FlashSeverity` его сейчас нет.

---

## 15. Предлагаемые ADR (не созданы, нужны для принятия)

- **ADR-0140 — Слепок — явный документ пользователя, а не побочный эффект рантайма.** `supersedes` ADR-0124 Decision 3 в части сохранения chain-флага и ADR-0045 в части памяти стратегии; оба — только для слепка. Остальное в ADR-0124 в силе: live-поле `#[serde(skip)]`, порт и пароль не персистятся, автоподъёма нет. Embedded по-прежнему очищает desired; демон переигрывает только себя. Миграции слепка аддитивны (R-L15).
- **ADR-0141 — Восстановление: одно поколение, один apply, слоты из applied, предполётная проверка.** Закрепляет §4.3, §6, §7. Записывает отклонения: CD-12 (член `Unsupported` при chain пропускается, а не отказывает целиком), согласование с CD-13 (zapret при chain — напрямую с M-6). Опора для команд в режиме демона: ADR-0003 и ADR-0007, не ADR-0122. Закрепляет API и capability `layer`.

Пять констант `LAYER_LOG_*` и проверку в `verify-static.py` в ADR не выносим: они не блокируют поставку.

---

## 16. Что проверено, а что нет

**Перепроверено в проходе v2 по коду и документам [К]:**

| Утверждение | Результат |
|---|---|
| `apply()` отвергает `generation <= applied` (`coordinator.rs:1112`), неудачный apply не повышает поколение (`:991`) | подтверждено (C5) |
| primary через `find_available_port(preferred, PRIMARY_PORT_SPAN)`, AUX стартуют от порта primary (`coordinator.rs:1703–1745`), `socks_port: None` при `+` (`app.rs`) | подтверждено (C6) |
| `aux_port` возвращает `Option<u16>`, `AUX_SLOTS = 15` (`ports.rs`) | подтверждено; ошибка v1 исправлена |
| `set_system_proxy(true)` вызывает `ensure_primary`, который подставляет `profile.selected_server_id` (`app.rs`) | подтверждено (C2) |
| `TUN requires a Primary connection` (`compiler.rs:90`) | подтверждено (C3) |
| `ZapretExitTarget::Port { port }` — struct-вариант (`zapret.rs`) | подтверждено (C9) |
| `zapret_enable_at` при занятом порте вызывает `toggle_aux` (`app.rs` ≈5388) | подтверждено (C4) |
| `set_chain` при включении chain вызывает `zapret_disable()` целиком (`app.rs` ≈3726+) | подтверждено (C10) |
| `chain_support` возвращает `Warned` и `Unsupported` (`neko-domain/src/chain.rs`) | подтверждено (C12) |
| `normalize` не проверяет повтор `server_id` (`neko-domain/src/runtime.rs`) | подтверждено по выборке (C8) |
| `active_profile()` читает активный профиль из БД (`app.rs` ≈3616) | подтверждено (C7) |
| ADR-0124 «Alternatives rejected» отвергает персист сессии | подтверждено (C11) |
| ADR-0045 «last chosen strategy is no longer remembered» | подтверждено (C11) |
| ADR-0122 — стартовый свип; ADR-0080 — один актор `WarpEngine` | подтверждено; ADR-0080 не подходит для маршрутизации (отклонено) |
| ADR-0003 — команды по HTTP; ADR-0007 — общий `AppService` и owner-lock | подтверждено; новые опоры |
| CD-12 (строка 40) и CD-13 (строка 41) в handbook | подтверждено |
| Клавиши `F`, `f` свободны; `а`→`f`, `А`→`F`; `\` → `ResetRuntime`; пары `l/L`, `s/S`, `x/X`, `w/W` | подтверждено |
| `group_bar_line`: закрывает правую часть с конца (`render.rs` ≈700); `R` до `?` | подтверждено (R2, §8.2) |
| Фильтр футера для `LatencyTest \| SpeedTest \| ZapretTest` (`render.rs` ≈943) | подтверждено |
| `FlashSeverity`, `set_error_flash`, `set_flash_with_severity` (`state.rs`) | подтверждено (M3) |
| `InfoSnapshot.api_major`, `api_minor`, `capabilities` (`dto.rs`) | подтверждено (M4) |
| Миграции: при `current >= CURRENT_SCHEMA_VERSION` выход без проверки (`migrations.rs`), `CURRENT_SCHEMA_VERSION = 19` | подтверждено (M7) |
| ADR-0139 D5: `UiCatalog` держит строки одной группы | подтверждено; ссылка в v1 корректна |
| ADR-0037 дословно говорит «не заявлять состояние, которого нет»; правило «цвет не единственный сигнал» — в ADR-0137–0139 | подтверждено; ссылка уточнена |
| Пины `upstream/sing-box.toml` (1.14.3) и `upstream/xray.toml` (26.3.27, sha256 пустой) | подтверждено по содержимому |

**Не проверено [Н]:**

- Сборка и тесты (нет `cargo`).
- Бюджет `apply_runtime` на 15 членах (L0).
- Поведение `prevalidate` при занятом порте (читалось, не исполнялось).
- Состав `applied` при частичном успехе (V5).
- Guard `refuse_while_switching` с новыми `Layer*`-операциями (V6).
- Работа на macOS и Windows.
- Живые гейты chain: S-R12, F2, S-TUN, S4.

---

## 17. Внешние версии (сверка по первичным источникам)

**sing-box, пин 1.14.3 (V1).** Первичная страница релизов `SagerNet/sing-box`, полученная в проходе v2, показывает `1.14.0` как Latest (31 августа) и не содержит `1.14.3`. Страница тега `v1.14.3` в результатах поиска не появилась, открыть её напрямую не удалось. Вторичное зеркало `DustinWin` пишет, что stable обновлён до `1.14.3` 9 октября. **Статус: не подтверждено первичным источником.** Перед сменой или фиксацией пина проверить тег, сверить sha256 пина с ассетом и прочитать release notes. Сам слепок от версии sing-box зависит только через компилятор конфига, поэтому текущий пин можно не трогать.

**Xray, пин 26.3.27 (V2).** Первичная страница `XTLS/Xray-core/releases` показывает версии 26.7.28, 26.7.11, 26.6.27 и далее как **Pre-release**. Вторичный агрегатор помечает 26.7.11 как Stable. Разбор ссылался на «stable» версии 26.4–26.7, но первичный источник этого не подтверждает. **Статус:** пин отстаёт; отметка stable для новых версий не подтверждена, поэтому пин в этом документе не меняется. Пин в `upstream/xray.toml` сам помечает фазу как «pre-stable», и это остаётся верным.

Сигнал для F2: в issue `XTLS/Xray-core#6477` пользователь сообщает, что после обновления сервера до 26.7.11 клиент mihomo перестаёт подключаться по REALITY, а откат до 26.6.27 помогает. Это не проверено и касается другого клиента, но для гейта F2 это повод перепроверить REALITY на новых версиях, а не опираться на результат 26.3.27.

Spike S-F2b: перепроверить F2 (Reality в цепочке) на 26.7.x, прежде чем считать дефект открытым для текущего пина. Это напрямую влияет на R-L4 и сроки P3.

---

## 18. Что ещё требует отдельного supplement или spike

| Тема | Почему отдельно | Блокирует |
|---|---|---|
| sing-box 1.14.3: тег, sha256, release notes (V1) | пин не подтверждён первичным источником | смену пина; не блокирует слепок |
| Xray: новые версии и F2 (V2, S-F2b) | пин отстаёт, stable не подтверждён | P3 |
| Бюджет `apply` на 15 членах (L0, V3) | не измерено | оценку P1 |
| `prevalidate` при занятом порте (V4) | читалось, не исполнялось | R-L2 |
| `applied` при частичном успехе (V5) | шаг 6 опирается на это | корректность проверки факта |
| Guard с `Layer*` (V6) | новые операции в `refuse_while_switching` | P1 |
| Caps Lock и выбор клавиш (Q5, L7) | заказчик не ответил | окончательные клавиши |
| macOS и Windows | пути zapret и TUN зависят от платформы | переносимость слепка |
| Автопереключение профиля (Q6) | отказ — предложение, но не решение | UX восстановления |
