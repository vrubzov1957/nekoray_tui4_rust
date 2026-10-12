# NekoTUI — LAN share: implementation handbook v1

| Поле | Значение |
| --- | --- |
| Статус | Конституция bootstrap и последующей разработки LAN-шаринга. Меняется только через ADR (§13). |
| Дата | 2026-10-13 |
| Основание | Код `nekotui.zip` (проверен чтением; сборка и запуск в среде не выполнялись). Research v2 как история решений. |
| Самодостаточность | Для реализации не нужны research v1/v2 и review. Ссылки на существующие документы проекта даны только там, где их правила действуют и здесь не повторяются. |
| Соотношение | `implementation-foundation-handbook-v1.md` — общие правила проекта, действуют. Этот документ уточняет его §9.5 (см. D-19). `nekotui-snapshot-handbook-v1.md` — снимки, LAN-флаг в снимке действует по нему. ADR-0047, ADR-0053, ADR-0121, ADR-0129 — действуют. |

---

## 0. Как пользоваться

- Если код и handbook расходятся, код приводится к handbook. Если handbook неверен, его меняют через ADR, а не правкой текста.
- Каждое решение имеет ID `D-xx`. Каждое правило имеет ID `R-xx` (§13). Ссылки в PR и коммитах используют эти ID.
- Открытых вариантов в этом документе нет. Там, где research оставлял выбор, выбрано одно решение, и рядом коротко записан trade-off.
- Порядок чтения для исполнителя: §1, §2, §4, §5 (bootstrap), затем раздел по текущему шагу.

---

## 1. Продуктовая цель и критерии

**Цель.** Пользователь за несколько действий делает так, что телефон или другой компьютер в той же локальной сети использует SOCKS-прокси NekoTUI. Ему не нужно знать, что такое `0.0.0.0`.

**Критерии готовности продукта:**

1. Выбор соединения, включение LAN, адрес с именем интерфейса, ссылка и QR проходят через один путь.
2. Адрес, который показан, физически достижим из локальной сети. Туннельный адрес (`utun`, `tun`, `wg` и т.п.) не показывается никогда.
3. Модалка показывает состояние из `applied`, а не из намерения. Она не говорит «включено», пока рантайм не применил изменение.
4. Ни одно действие не выключает LAN неожиданно. `Esc` никогда не меняет шаринг.
5. Сложность ограничена: один экран, один метод control, один чистый резолвер адреса, одна новая зависимость, один ADR.

**Антицели.** Не строить второй рантайм. Не добавлять аутентификацию в MVP. Не делать живое обновление адреса. Не реализовывать mDNS. Не трогать шаринг zapret-exit.

---

## 2. Зафиксированные решения

| ID | Решение | Почему и trade-off |
| --- | --- | --- |
| D-01 | Вход в модалку — клавиша **`n`**, `HotkeyContext::Global`, `footer = false`. В окне `m` подсказка `n share`. Русская `т` работает через нормализацию. | `c` отклонён: её фиксирует тест `chain_is_shift_c_in_both_layouts_and_plain_c_stays_free` и ADR-0136, отмена потребует двух ADR. `h` отклонён: `Shift+H` = DNS и меняет план, соседство опасно. `r` отклонён: в окне `m` это refresh. `n` свободен по реестру, соседний `Shift+N` (New group) не переключает рантайм. Цена: mnemonic слабый, компенсируется подсказкой в `m` и в `?`-справке. |
| D-02 | `_` сохраняет смысл «переключить намерение». Реализован как `set_lan(id, !desired.share_lan)`. | Существующее поведение, пользователи его знают. Цена: после неудачи `_` может выключить то, что пользователь только что пытался включить. Это принятое поведение `_`, модалка от него не зависит (D-03). |
| D-03 | Модалка всегда шлёт абсолютное намерение: `set_lan(id, true)` или `set_lan(id, false)`. | Исправляет замечание C1 (приложение C): повторное «Enter» после неудачи снова включает, а не выключает. |
| D-04 | Единственный путь записи `share_lan`: `AppService::set_lan` / `toggle_lan`, оба идут через одну внутреннюю функцию `lan_move` (§6.2). | Один инвариант в одном месте, а не в TUI. |
| D-05 | Гейт `move_gate` (`tokio::sync::Mutex<()>`) в `AppService` захватывается на весь read-modify-write. Порядок: `layer_gate` (только `try_lock`) → `move_gate`. `move_gate` никогда не берётся, пока держится `layer_gate`. | Закрывает замечание C6 (гонка `_` с включением TUN). Цена: два move сериализуются, второй ждёт первого. Допустимо, потому что TUI и так не шлёт параллельных move (F9). |
| D-06 | Стадии модалки вычисляются из `applied`, pending-слота и `ShareState`. Стадия не хранится как поле. | Меньше состояний, которые могут разойтись (стадии вычисляются, §9.2). |
| D-07 | Ошибка и отказ при операции из модалки идут в `ShareState.error`, а не в глобальный `ModalState::Error`. Операция, стартованная клавишами `Enter`/`+`/`_`, как раньше идёт через `show_error`. | Исправляет замечания C3 и C4: модалка не закрывается и не зависает. Цена: `PendingConnect` получает поле `origin`. |
| D-08 | Адрес считается функцией `resolve_lan`. Фолбэк на route lookup — **только** при `Err` от перечисления интерфейсов. Сэмплирование — при открытии модалки и по `r`, в обработчике клавиши, никогда в `draw`. | Исправляет замечания C8 (баг в коде, нарушает ADR-0053) и C5 (фриз). Цена: адрес не обновляется сам, если сеть сменилась, пока пользователь не нажал `r`. |
| D-09 | Канонический URI: `socks5://<ip>:<port>`, без логина и пароля. Строится только `neko_domain::lan::share_uri`. | `socks://` отклонена: в проекте внутренне неоднозначна (экспорт V4, импорт V5, C9). Цена: совместимость с клиентами ещё не доказана, см. приложение D (S3). |
| D-10 | QR: крейт `qrcode` 0.14.1, `default-features = false`, уровень коррекции **M**, цвета модулей и фона задаются явно `Color::Rgb(0,0,0)` и `Color::Rgb(255,255,255)`. Размер 37×19. | Уровень M вмещает URI до 29 байт в версии 3. Явные цвета делают инверсию ненужной (замечание C12). Условие: проверка V1 (приложение D) проходит до добавления зависимости. Если не проходит, модуль `qr.rs` заменяется на `qrcode-rs` 2.0 с тем же контрактом `qr_matrix(&str) -> Vec<Vec<bool>>`. |
| D-11 | Копирование: `neko_platform::clipboard::write_text`. При ошибке URI выводится в модалке. OSC 52 не делаем. | OSC 52 нужна только по SSH, там же обычно нет и TUI-клиента на удалённой машине. Цена: по SSH копирование не работает, URI виден и выделяется мышью. |
| D-12 | `Esc` не меняет шаринг никогда. Поведение по стадиям — §9.4. | Защита пользователя от случайного выключения и от застревания. |
| D-13 | Открытый SOCKS на `0.0.0.0` без credentials **принят** как продуктовое решение. Фиксируется в ADR-0145 со ссылкой на ADR-0129. | Без этого LAN-шаринг без пароля нельзя. ADR-0129 запрещает LAN-открытый `chain-in`, а пользовательский SOCKS — другой listener. Обоснование (любой хост сети пользуется туннелем) то же, поэтому решение записывается явно. Строка риска есть в подсказке (§9.6). |
| D-14 | LAN-пароль в MVP **не делается**. Если его добавят позже, секрет приходит через env при старте daemon, не сохраняется в БД и конфиге, не попадает в логи и `diagnostics`, требуется отдельный ADR. | Экономит сложность MVP. Переменные окружения видны тому же пользователю (`/proc/<pid>/environ` на Linux) — это компромисс, он записан в ADR. |
| D-15 | Изменение `share_lan` перезапускает **слот** (Primary или AUX), а не весь рантайм. Текст в UI, без диалога подтверждения. | Слот — граница, которую даёт `apply_slot` по хэшу (F15). Диалог не нужен: операция обратима, инициирована пользователем, и текст честно называет последствие. Цена: `tun-bridge-in` живёт в конфиге Primary, поэтому при TUN перезапуск Primary рвёт и TUN-трафик (F16). Это записано, а не скрыто. |
| D-16 | AUX с `share_lan` внутри активной цепочки разрешён. LAN-клиенты ходят через Primary. Текст подсказки говорит об этом. | Так решено в handbook цепочки (таблица открытых вопросов Q-07 в handbook цепочки). Запрет дал бы пользователю тупик. |
| D-17 | API: новая capability `lan_share`, `api_minor` 2 → 3, маршрут `POST /v1/runtime/lan/set` с телом `{server_id, enabled}`. Старый маршрут `POST /v1/runtime/lan` остаётся. TUI показывает Share только если daemon объявил `lan_share`. | Аддитивное изменение по правилам API (список capabilities: `neko-control/src/app.rs:504`, минорная версия: `api_minor: 2` там же). Старый TUI с новым daemon работает, новый TUI со старым daemon скрывает функцию, а не ломается. |
| D-18 | Нормализация русской раскладки применяется **только** к командным клавишам модалок Share и Connections. Общего входа нормализации в `handle_modal_key` нет. | Текстовый ввод (`edit_text`) использует сырой `key.code` и дописывает символы в строку. Общая нормализация сломала бы ввод кириллицы в полях (`edit_text`, `app.rs:4940`). |
| D-19 | Уточнение foundation §9.5. Вместо «restarts only the affected runtime plane» фиксируется: перезапускается **слот**, а `tun-bridge-in` входит в слот Primary, пока не выделен отдельно (отдельный ADR). | Сейчас текст foundation расходится с кодом. Расхождение записано, а не спрятано. |
| D-20 | Номер поколения новой записи: `desired.generation = max(applied.generation, desired.generation) + 1`, вычисляется **внутри** `move_gate` после чтения снимка. | Текущий `toggle_lan` берёт `applied + 1`. После неудачи это даёт повтор номера. Координатор отклоняет `desired.generation <= applied.generation` (`coordinator.rs:1112`), поэтому повтор безопасен, но `max` делает номера строго возрастающими в пределах процесса. Конфликт `conflict: runtime generation is stale` при нормальной работе означает нарушение гейта (баг), а не UX-случай. |
| D-21 | Адрес в окне `m` и в модалке считается одной функцией `resolve_lan`. Окно `m` уже печатает `This machine on the LAN` через `lan_interface`, менять его не нужно, кроме фикса D-08. | Один источник истины для адреса. |
| D-22 | Порты всегда берутся из `applied.connections[].socks_addr`. Примеры в тексте используют порт по умолчанию 2080. | Порт зависит от `NEKOTUI_BASE_PORT` (`neko-domain/src/ports.rs`), хардкод даст неверный адрес. |
| D-23 | Share использует существующий слот `PendingWork.connect`. Новых слотов не вводится. Share не вызывает `block_on`. | Один слот — один инвариант «одна смена рантайма за раз» (R-04). `zapret_lan_toggle` с `block_on` не копируется. |
| D-24 | Клавиша `n` внутри модалки Share: не используется. Следующий адрес — `Tab`. Ключ `c`, `h`, `r` этой фичей не назначаются. | Исключает путаницу «n открывает и n переключает адрес» (вопрос U2, приложение B). |

---

## 3. Scope

### 3.1 MVP

1. Action `Share` (`n`), модалка `ModalState::Share`, открывается из основного экрана и из окна `m` (`n` в `Connections` тоже).
2. Стадии Pick → Enabling → Ready (§9.2) с адресом, интерфейсом, URI, QR, подсказкой.
3. `set_lan(id, enabled)` в control с гейтом `move_gate`, `toggle_lan` переписан через `lan_move`.
4. Резолвер адреса `resolve_lan` и `lan_candidates`, исправление фолбэка.
5. `share_uri` в `neko-domain`.
6. QR-рендер половинчатыми блоками, уровень M, явные цвета.
7. Копирование URI через буфер; при ошибке URI в модалке.
8. API: capability `lan_share`, route `POST /v1/runtime/lan/set`, `Client::set_lan` для обеих веток.
9. Тексты интерфейса §9.6, включая риск открытого SOCKS и текст о перезапуске.
10. Нормализация русской раскладки в командных клавишах Share и Connections.
11. Guard `check_lan_share_invariants` в `scripts/verify-static.py`.
12. ADR-0145, правки комментариев и документов из §11.

### 3.2 Deferred (явно не делаем сейчас)

| Что | Почему отложено | Что нужно, чтобы взять |
| --- | --- | --- |
| LAN-пароль / credentials | Продуктовое решение, не MVP (D-14) | Отдельный ADR, env-контракт, redaction, verify-static |
| Шаринг zapret-exit в этой модалке | Другой механизм: пересоздание контейнера (ADR-0047, решение 3) | ADR по публикации exit в модалку |
| Живое обновление адреса по таймеру | Сеть меняется редко, `r` достаточно (D-08) | Таймер по схеме `request_flows`, без `await` в draw |
| mDNS-имя `<host>.local` | Android и часть приложений не резолвят | Тест на матрице клиентов |
| OSC 52 копирование | Нужно только по SSH (D-11) | Решение о безопасности буфера в удалённой сессии |
| Инверсия QR (`i`) | Снята: цвета явные (D-10) | Только если S1 покажет нечитаемый QR на конкретном сканере |
| Отдельное разделение TUN-bridge из слота Primary | Изменит apply-модель рантайма (D-15) | ADR и отдельный bootstrap рантайма |
| Альтернативный формат ссылки (base64-userinfo, `#remark`) | Совместимость клиентов не проверена (S3) | Результат S3 и отдельный ADR о формате |
| Share из окна zapret-представления | Там `_` относится к exit (§10) | ADR |

### 3.3 Explicit non-goals (не будут сделаны)

- Аутентификация SOCKS5 в LAN-шаринге в рамках этого handbook.
- Второй процесс или демон только для шаринга. Рантайм один (foundation, «Runtime ownership»).
- Изменение значения `_` или замена его модалкой (D-02).
- Публичный IPv6-шаринг. Адрес только IPv4 (`share_uri` принимает `Ipv4Addr`).
- Автоматическая смена адреса на устройствах клиента или интеграция с роутером (DHCP-резервирование вне продукта).
- Отдельная «настройка» LAN в конфиге. Флаг живёт в `desired`, как у остальных соединений.

---

## 4. Структура репозитория и границы подсистем

### 4.1 Дерево изменений

Пути относятся к корню репозитория. `(new)` — файл создаётся, `(mod)` — меняется.

```text
Cargo.toml                                    (mod)  workspace.dependencies: qrcode
crates/neko-domain/src/
  lib.rs                                      (mod)  pub mod lan;
  lan.rs                                      (new)  share_uri, CAP_LAN_SHARE, LAN_SHARE_API_MINOR
crates/neko-platform/src/
  net.rs                                      (mod)  resolve_lan, lan_candidates, фикс фолбэка, тесты
crates/neko-control/src/
  app.rs                                      (mod)  move_gate, lan_move, set_lan, toggle_lan через lan_move,
                                                     capability lan_share, api_minor 3, комментарий ConnectIntent
crates/neko-api/src/
  wire.rs                                     (mod)  LAN_SET_PATH, LanSetAction
  server.rs                                   (mod)  route + handler set_lan
  client.rs                                   (mod)  Client::set_lan (Embedded и Remote)
crates/neko-tui/
  Cargo.toml                                  (mod)  qrcode
  src/action.rs                               (mod)  Action::Share, binding "n" (Global, footer=false)
  src/input.rs                                (mod)  n → Share (т → n уже работает через normalize)
  src/state.rs                                (mod)  ModalState::Share(ShareState), ShareStage, share_stage,
                                                     подсказка окна m
  src/app.rs                                  (mod)  PendingConnect.origin, ConnectOrigin, ConnectIntent::LanSet,
                                                     try_request_lan, маршрутизация ошибок, handle_modal_key
                                                     (Share и Connections), Action::Share
  src/modal/share.rs                          (new)  рендер стадий Share
  src/modal/mod.rs                            (mod)  геометрия (74, 96) для Share, футер окна m
  src/qr.rs                                   (new)  qr_matrix и half-block рендер с явными цветами
scripts/verify-static.py                      (mod)  check_lan_share_invariants()
docs/adr/ADR-0145-lan-share-is-a-modal-over-the-existing-lan-flag.md   (new)
docs/architecture/implementation-foundation-handbook-v1.md             (mod) §9.5, ссылка на этот файл
docs/architecture/nekotui-implementation-chain-handbook-v1.md          (mod) §7.1, строка `y`/`n`
```

Файлы, которые **не трогаем**: `crates/neko-runtime/**` (sing-box compiler, coordinator, apply_slot), `crates/neko-store/**` (схема не меняется, `share_lan` уже хранится в `desired_json`), `crates/neko-platform/src/clipboard.rs`, `bins/**`.

Причина: сам флаг и apply уже работают. Новая логика нужна в control, platform-резолвере и UI. Любое изменение runtime-слоя для этой фичи — признак неверного решения и требует ADR.

### 4.2 Ответственность crates

| Crate | Что делает | Чего не делает |
| --- | --- | --- |
| `neko-domain` | Чистые типы и функции: `share_uri`, ID, DTO, снимки | Не делает I/O, не знает про TUI и сеть |
| `neko-platform` | ОС-специфичное: перечисление интерфейсов, буфер, пробы портов, firewall-связанные helper'ы | Не решает, что шарить; не знает про рантайм |
| `neko-store` | SQLite через `DbActor`, хранит `desired_json` | Не знает про LAN |
| `neko-runtime` | Компилирует конфиги sing-box, применяет слоты, координатор | Не знает про `set_lan` и UI |
| `neko-control` | Единая точка команд `AppService`: держит `desired`, гейт, вызывает apply | Не рисует, не знает про клавиши |
| `neko-api` | Wire-типы, HTTP-сервер, клиент `Client` (Embedded/Remote) | Не содержит бизнес-логики LAN |
| `neko-tui` | Reducer, `UiState`, рендер, клавиши, `PendingWork` | Не вызывает `runtime`, `store`, sing-box; не пишет `share_lan` напрямую |

### 4.3 Направление зависимостей

```text
neko-tui ──► neko-api::Client ──► neko-control::AppService ──► neko-runtime
    │                                    │                           │
    └──► neko-platform (только      neko-store                 neko-platform
         net, clipboard)                 │
                                    neko-domain  ◄── все crates
```

Правила:

- TUI мутирует состояние только через `Client`. Прямой вызов `AppService` из TUI разрешён только в Embedded-варианте `Client`, внутри `neko-api`.
- TUI может вызывать `neko_platform::net::lan_candidates` и `neko_platform::clipboard::write_text`. Эти функции чистые относительно состояния рантайма.
- `neko-domain` не зависит ни от одного crate проекта.
- Цикл зависимостей запрещён. Существующая структура его не содержит, менять её не нужно.

---

## 5. Последовательность bootstrap

Каждый шаг завершается, когда выполнены его критерии. Следующий шаг не начинается, пока предыдущий не принят.

### B0 — базовая линия

Что сделать: зафиксировать состояние `main` до изменений.

Команды:

```bash
python3 scripts/verify-static.py          # ожидается: N passed, 0 failed
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo deny check
```

Критерий: все четыре команды зелёные. Если что-то красное до старта, это отдельный баг, не часть этой фичи.

### B1 — домен

Что сделать:

- `crates/neko-domain/src/lan.rs`: `share_uri`, `CAP_LAN_SHARE = "lan_share"`, `LAN_SHARE_API_MINOR = 3`.
- Экспорт в `lib.rs`.

Тесты (`neko-domain`):

- `share_uri(192.168.3.202, 2080) == "socks5://192.168.3.202:2080"`.
- Порт 2081 и 65535 формируются без потери цифр.
- IPv6-адрес не принимается: функция принимает `Ipv4Addr`, у неё нет IPv6-варианта.

Критерий: тесты зелёные, `verify-static` не падает на новом модуле.

### B2 — платформа: адрес

Что сделать в `neko-platform/src/net.rs`:

- Выделить `resolve_lan(enumerated: std::io::Result<Vec<if_addrs::Interface>>, hint: impl FnOnce() -> Option<Ipv4Addr>) -> Option<LanInterface>` по §6.3.
- `lan_candidates(...) -> Vec<LanInterface>` возвращает ранжированный список.
- `lan_interface()` = `resolve_lan(if_addrs::get_if_addrs(), route_hint)`.
- `local_ipv4()` без изменений в поведении через `lan_interface()`.
- Комментарий в шапке модуля и у `lan_interface` выровнять с ADR-0053.

Тесты (чистые, без сети и без реальных интерфейсов):

| Вход | Ожидание |
| --- | --- |
| `Ok([utun4 172.19.0.1/1])`, hint `Some(172.19.0.1)` | `None` (C8) |
| `Ok([en0 192.168.3.202/24, utun4 172.19.0.1/1])` | `en0` |
| `Err(..)`, hint `Some(10.0.0.5)` | `LanInterface { name: "the default route", address: 10.0.0.5 }` |
| `Err(..)`, hint `None` | `None` |
| `Ok([])` | `None` |
| `Ok([docker0 172.17.0.1/16])` | `None` (контейнерный бридж — виртуальный) |
| `lan_candidates` на `[en0 + utun4 + docker0]` | список содержит только `en0` |

Тест `asking_for_the_lan_address_is_infallible` оставить как проверку «не паникует». Как проверку корректности не считать.

Критерий: тесты зелёные. `lan_interface()` на машине с TUN больше не возвращает туннельный адрес.

### B3 — control: гейт и `set_lan`

Что сделать в `neko-control/src/app.rs`:

- В `Inner` добавить `move_gate: tokio::sync::Mutex<()>`.
- Внутренняя функция `lan_move(&self, server_id, intent: LanIntent) -> Result<RuntimeSnapshot, PublicError>`, где `enum LanIntent { Set(bool), Flip }` (§6.2).
- `pub async fn set_lan(&self, id, enabled: bool)` → `lan_move(id, LanIntent::Set(enabled))`.
- `pub async fn toggle_lan(&self, id)` → `lan_move(id, LanIntent::Flip)`.
- Capability `"lan_share"` в `InfoSnapshot.capabilities`, `api_minor: 3` (там же, где `api_minor: 2` сейчас).
- Комментарий у `ConnectIntent::Lan` исправить с `=` на `_`.

Тесты (`neko-control`, в `crates/neko-control/tests/` или `#[cfg(test)]` рядом с `app.rs`):

| Тест | Что проверяет |
| --- | --- |
| `set_true_is_idempotent_when_applied` | `applied.share=true`, `desired.share=true`, вызов `set_lan(true)` возвращает текущий снимок, `generation` не растёт |
| `set_true_after_failed_apply_applies` | неудачный apply оставил `desired=true`, `applied=false`; `set_lan(true)` реально применяет (C1, а) |
| `set_false_clears_stale_intent` | после неудачи `set_lan(false)` делает `desired=false` и применяет (C1, б) |
| `flip_uses_desired_intent` | `toggle_lan` при `desired=true` даёт `false` (D-02) |
| `two_moves_do_not_lose_updates` | два `set_lan` параллельно с разными `server_id` (C6, V12): оба результата в `desired` |
| `lan_move_waits_for_move_gate_not_error` | второй move ждёт гейт, а не получает ошибку |
| `connect_primary_after_failed_share_keeps_applied_flag` | смена Primary после неудачного включения переносит `share_lan` из applied (§7.5) |
| `lan_move_is_refused_during_restore` | при удержанном `layer_gate` `lan_move` возвращает `RuntimeBusy`, гейт не берётся (§8.2) |
| `generation_is_strictly_increasing_after_failure` | номер после неудачи строго больше предыдущего `desired.generation` (D-20) |
| `not_connected_server_is_runtime_conflict` | `set_lan` для id вне `desired` → `RuntimeConflict` «server is not connected» |
| `busy_snapshot_operation_is_refused` | при удержанном `layer_gate` → `RuntimeBusy` (существующее поведение сохраняется) |

Критерий: тесты зелёные. `toggle_lan` больше не вызывает `apply_runtime` напрямую, только через `lan_move`.

### B4 — API

Что сделать:

- `neko-api/src/wire.rs`: `pub const LAN_SET_PATH: &str = "/v1/runtime/lan/set";` и `#[derive(Serialize, Deserialize)] pub struct LanSetAction { pub server_id: ServerId, pub enabled: bool }`.
- `neko-api/src/server.rs`: `.route(LAN_SET_PATH, post(set_lan))`, handler вызывает `s.app.set_lan(v.server_id, v.enabled)`. Маршрут `/v1/runtime/lan` не трогать.
- `neko-api/src/client.rs`: `pub async fn set_lan(&self, id, enabled) -> Result<RuntimeSnapshot, PublicError>` с ветками `Embedded(a) => a.set_lan(..)` и `Remote` → `POST LAN_SET_PATH`.

Тесты:

- Round-trip по HTTP для `RemoteClient` и `Embedded` даёт одинаковый результат на том же сценарии.
- Запрос без bearer-токена → 401 (существующее поведение, тест фиксирует его для нового маршрута).
- Ответ на неизвестный `server_id` → 409 `runtime_conflict` (по таблице HTTP из foundation §9.10).

Критерий: `RemoteClient` и `Embedded` ведут себя одинаково; маршрут описан в `wire.rs` константой, без литералов в `server.rs`.

### B5 — TUI: логика

Что сделать:

- `action.rs`: `Action::Share`, binding `"n"`, `HotkeyContext::Global`, `footer = false`.
- `input.rs`: `KeyCode::Char('n') => Some(Action::Share)`. Русская `т` попадает сюда через `normalize_russian_layout` (уже есть, F35).
- `state.rs`: `ModalState::Share(ShareState)` (§6.4), `PendingConnect { handle, origin }` с `ConnectOrigin` (§6.5).
- `app.rs`:
  - `try_request_lan(state, pending, client, id, enabled) -> Result<(), String>`: проверяет `connect_in_flight()`, `layer_restore_running()`, `plane_in_flight()`, `capability("lan_share")`. При отказе возвращает причину.
  - `apply_pending_connect`: успех — `replace_runtime`; ошибка при `origin == Share` → `share.error = Some(message)`, модалка остаётся; иначе `show_error`.
  - `handle_modal_key`: ветки `ModalState::Share` и `ModalState::Connections` (только клавиша `n` и нормализация). Esc — по §9.4.
  - `Action::Share` в `perform_action`: открывает `ModalState::Share` с сэмплированными адресами. Если capability нет — `set_notice("LAN sharing needs an updated daemon")`.

Тесты (`neko-tui`, в `app.rs` tests рядом с существующими):

| Тест | Что проверяет |
| --- | --- |
| `enter_while_connect_in_flight_stays_in_pick` | C3: Pick не переходит в Enabling, есть причина |
| `share_error_stays_in_modal` | C4: ошибка `set_lan` для origin Share попадает в `share.error`, `state.modal` не становится `Error` |
| `key_error_still_uses_show_error` | регрессия: ошибка от `Enter` на сервере идёт в `show_error` |
| `n_opens_share_from_servers_and_connections` | `n` работает на основном экране и в `m` |
| `russian_keys_work_in_share` | `н` → copy, `к` → refresh, `т` → открыть Share в основном экране |
| `text_entry_keeps_raw_characters` | в редакторе поля `н` попадает в строку как `н`, не как `y` (D-18) |
| `esc_never_changes_sharing` | ни одна ветка Esc не вызывает `set_lan` |
| `ready_stop_sends_absolute_false` | `_` в Ready шлёт `set_lan(id, false)`, а не `toggle` (D-03) |
| `stage_is_derived_from_applied` | при `applied.share=true` стадия Ready без повторного запроса |
| `no_capability_hides_share` | без `lan_share` в `InfoSnapshot` Share не открывается |

Критерий: тесты зелёные. В `app.rs` нет новых вызовов `block_on` (проверяется guard, §12.3).

### B6 — TUI: рендер

Что сделать:

- `qr.rs`: `pub fn qr_matrix(uri: &str) -> Option<Vec<Vec<bool>>>` (крейт `qrcode`, уровень M). `pub fn half_block_lines(matrix) -> Vec<Line<'static>>` с явными RGB-цветами, quiet zone 4 с каждой стороны.
- `modal/share.rs`: рендер стадий Pick, Enabling, Ready по тексту §9.6. Расчёт видимости QR по inner `Rect`.
- `modal/mod.rs`: `ModalState::Share(_) => (74, 96)` в `render`; строка футера окна `m` дополняется `n share`.

Тесты (TestBackend):

- 80×24: QR не рисуется, строка «Terminal too small for the QR code (needs 37×19)…» присутствует, адрес виден.
- 80×30: QR нарисован (37 колонок, 19 строк), текст подсказки виден частично (сворачивается).
- 120×40: QR и полная подсказка.
- Футер окна `m` содержит `n share`.

Критерий: рендер проходит на трёх размерах. Размер QR в тестах совпадает с константами из `qr.rs`.

### B7 — документы и guard

Что сделать:

- ADR-0145 (черновик в Приложении A).
- `implementation-foundation-handbook-v1.md` §9.5: заменить «restarts only the affected runtime plane» на «restarts the affected slot; see `nekotui-lan-share-implementation-handbook-v1.md` D-15 and D-19». Не переписывать остальной §9.
- `nekotui-implementation-chain-handbook-v1.md` §7.1: строку «Enter, Esc, y, n в модалке» заменить на «Enter подтверждает, Esc отменяет; `y` и `n` в модалках этим проектом не назначены как подтверждение».
- `app.rs` (комментарий у `ConnectIntent::Lan`): `=` → `_`.
- `scripts/verify-static.py`: `check_lan_share_invariants()` по §12.3, вызов в `main()`.

Критерий: `verify-static.py` даёт `N passed, 0 failed` с новой проверкой, ADR-0145 существует и номер свободен.

### B8 — ручная матрица и релиз

Выполняется по §12.4. Релиз без пройденных блокирующих пунктов запрещён.

---

## 6. Структуры и контракты

### 6.1 Домен (`neko-domain/src/lan.rs`)

```rust
use std::net::Ipv4Addr;

/// Имя capability в `InfoSnapshot.capabilities`. Строка — контракт с TUI.
pub const CAP_LAN_SHARE: &str = "lan_share";

/// Минорная версия API, в которой появился `lan_share` (аддитивное изменение, R-09).
pub const LAN_SHARE_API_MINOR: u32 = 3;

/// Канонический URI для шаринга. Единственное место, где строится такая строка.
#[must_use]
pub fn share_uri(ip: Ipv4Addr, port: u16) -> String {
    format!("socks5://{ip}:{port}")
}
```

### 6.2 Control (`neko-control/src/app.rs`)

```rust
/// Намерение LAN-операции. Вычисляется внутри гейта, поэтому `Flip` всегда читает свежий `desired`.
#[derive(Debug, Clone, Copy)]
enum LanIntent {
    /// Абсолютное намерение: модалка и API.
    Set(bool),
    /// `_`: переключить относительно `desired` (D-02).
    Flip,
}

pub struct Inner {
    // ... существующие поля ...
    /// Гейт read-modify-write для runtime-move. Порядок: layer_gate (try) → move_gate.
    move_gate: tokio::sync::Mutex<()>,
}

impl AppService {
    pub async fn set_lan(&self, server_id: ServerId, enabled: bool)
        -> Result<RuntimeSnapshot, PublicError>
    {
        self.lan_move(server_id, LanIntent::Set(enabled)).await
    }

    pub async fn toggle_lan(&self, server_id: ServerId)
        -> Result<RuntimeSnapshot, PublicError>
    {
        self.lan_move(server_id, LanIntent::Flip).await
    }

    async fn lan_move(&self, server_id: ServerId, intent: LanIntent)
        -> Result<RuntimeSnapshot, PublicError>
    {
        self.ensure_runtime_free()?;                       // try_lock layer_gate, как сейчас
        let _move = self.inner.move_gate.lock().await;     // read-modify-write
        let profile = self.active_profile().await?;
        let current = self.inner.runtime.snapshot();
        let not_connected = || PublicError::new(
            ErrorCode::RuntimeConflict, "server is not connected");
        let mut desired = current.desired.clone().ok_or_else(not_connected)?;
        let conn = desired.connections.iter_mut()
            .find(|c| c.server_id == server_id).ok_or_else(not_connected)?;
        let target = match intent {
            LanIntent::Set(v) => v,
            LanIntent::Flip => !conn.share_lan,
        };
        let applied_share = current.applied.connections.iter()
            .find(|c| c.server_id == server_id).map(|c| c.share_lan);
        if conn.share_lan == target && applied_share == Some(target) {
            return Ok(current);                            // no-op: ничего не применяем
        }
        conn.share_lan = target;
        let base = current.applied.generation
            .max(current.desired.as_ref().map_or(0, |d| d.generation));
        desired.generation = base.saturating_add(1);       // D-20
        let snapshot = self.apply_runtime(desired, profile).await?;
        // лог: warn при включении (local network peers), info при выключении
        Ok(snapshot)
    }
}
```

Замечания для исполнителя:

- `_move` держится до конца функции, включая `apply_runtime`. Внутри `apply_runtime` и его путях нельзя брать `move_gate` повторно (мьютекс не реентрантный). Restore-пути вызывают внутренние функции, как сейчас (`layer.rs`).
- `layer_gate` не удерживается во время `lan_move`. Проверка `ensure_runtime_free` остаётся `try_lock`-проверкой, как сейчас.

### 6.3 Платформа (`neko-platform/src/net.rs`)

```rust
/// Единственная точка выбора адреса. Фолбэк на route lookup только при сбое перечисления (R-06).
#[must_use]
pub fn resolve_lan(
    enumerated: std::io::Result<Vec<if_addrs::Interface>>,
    hint: impl FnOnce() -> Option<Ipv4Addr>,
) -> Option<LanInterface> {
    match enumerated {
        Ok(list) => choose_lan(&candidates(&list), hint()),
        Err(_) => hint().map(without_name),
    }
}

/// Ранжированный список физических кандидатов. Первый элемент совпадает с `choose_lan`.
#[must_use]
pub fn lan_candidates(
    enumerated: std::io::Result<Vec<if_addrs::Interface>>,
    hint: impl FnOnce() -> Option<Ipv4Addr>,
) -> Vec<LanInterface>;

#[must_use]
pub fn lan_interface() -> Option<LanInterface> {
    resolve_lan(if_addrs::get_if_addrs(), route_hint)
}
```

`route_hint` (UDP connect trick) сохраняется. Он используется ровно в двух местах: как подсказка ранжирования внутри `Ok` и как фолбэк при `Err`. Во втором случае адрес помечается именем «the default route» и никогда не попадает в список кандидатов для Tab.

Для `lan_candidates` в случае `Err` список содержит один элемент, если есть hint, и пуст иначе.

### 6.4 Wire (`neko-api/src/wire.rs`)

```rust
pub const LAN_SET_PATH: &str = "/v1/runtime/lan/set";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanSetAction {
    pub server_id: ServerId,
    pub enabled: bool,
}
```

`Client::set_lan` в `neko-api/src/client.rs`:

```rust
pub async fn set_lan(&self, server_id: ServerId, enabled: bool)
    -> Result<RuntimeSnapshot, PublicError>
{
    match self {
        Self::Embedded(a) => a.set_lan(server_id, enabled).await,
        Self::Remote(r) => r.request(Method::POST, LAN_SET_PATH,
            Some(serde_json::to_value(LanSetAction { server_id, enabled })?)).await,
    }
}
```

Точная форма `request` и преобразование ошибки сериализации повторяют существующие методы клиента. Исполнитель копирует шаблон `toggle_lan`, а не изобретает новый.

### 6.5 TUI (`neko-tui/src/state.rs`)

```rust
/// Состояние модалки Share. Стадия НЕ хранится (D-06), вычисляется функцией `share_stage`.
#[derive(Debug, Clone, Default)]
pub struct ShareState {
    /// Курсор в списке соединений (стадия Pick).
    pub cursor: usize,
    /// Выбранное соединение. `None` — стадия Pick.
    pub selected: Option<ServerId>,
    /// Адреса, сэмплированные при открытии и по `r`. Не обновляются в draw.
    pub addresses: Vec<LanInterface>,
    /// Индекс текущего адреса для `Tab`.
    pub address_index: usize,
    /// Текст последней ошибки Share или причины отказа. Очищается при следующем действии.
    pub error: Option<String>,
    /// Если открыто из окна `m`: scroll окна `m`, к которому вернуться по Esc (U5).
    pub return_scroll: Option<u16>,
    /// Кэш QR: (uri, матрица). Пересчёт только при смене URI.
    pub qr: Option<(String, Vec<Vec<bool>>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareStage {
    Pick,
    Enabling { enabled: bool },
    Ready,
}

/// Чистая функция: стадия из `applied`, pending и состояния. Нет скрытых переходов.
pub fn share_stage(share: &ShareState, applied: &AppliedRuntime, pending: Option<&ConnectOrigin>) -> ShareStage {
    if let Some(ConnectOrigin::Share { enabled }) = pending {
        return ShareStage::Enabling { enabled: *enabled };
    }
    match share.selected {
        Some(id) if applied.connections.iter().any(|c| c.server_id == id && c.share_lan) => ShareStage::Ready,
        _ => ShareStage::Pick,
    }
}
```

Поле `ModalState::Share(ShareState)` добавляется в `enum ModalState`. `Connections` остаётся как есть.

### 6.6 TUI: ожидание операции (`neko-tui/src/app.rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectOrigin {
    /// Enter, `+`, `shift+<n>`, `_`: ошибка идёт в `show_error`.
    Key,
    /// Модалка Share: ошибка идёт в `ShareState.error`.
    Share { enabled: bool },
}

pub struct PendingConnect {
    pub handle: tokio::task::JoinHandle<Result<RuntimeSnapshot, PublicError>>,
    pub origin: ConnectOrigin,
}

/// Намерение для `run_connect`. `LanSet` добавляется рядом с существующим `Lan`.
pub enum ConnectIntent {
    // ... существующие варианты ...
    /// Модалка Share: абсолютное включение или выключение.
    LanSet { server_id: ServerId, enabled: bool },
}
```

`run_connect` для `LanSet` вызывает `client.set_lan(server_id, enabled)`. Вариант `Lan(id)` (клавиша `_`) продолжает вызывать `client.toggle_lan(id)`.

---

## 7. Поток состояния

### 7.1 Что означает каждое поле

| Поле | Роль для LAN | Кто читает |
| --- | --- | --- |
| `desired.connections[].share_lan` | Намерение пользователя | control (`lan_move`) |
| `applied.connections[].share_lan` | Правда: что реально слушает | UI, модалка, окно `m` |
| `applied.connections[].socks_addr` | Правда: порт и интерфейс привязки | UI, URI |
| `observed.ports` | Наблюдение за портами | диагностика |

Правило R-01: UI никогда не показывает `desired` как состояние шаринга. Если `desired` и `applied` расходятся, UI показывает `applied`, а рядом может показать «applying…» из pending.

### 7.2 Включение

1. Пользователь нажимает `n`, выбирает соединение, нажимает Enter.
2. TUI: `try_request_lan(id, true)` проверяет отказы (§10.2). При успехе создаёт `PendingConnect { origin: Share { enabled: true }, handle }` через `rt.spawn(run_connect(LanSet))`. Стадия становится `Enabling`.
3. `Client::set_lan` → `AppService::set_lan` → `lan_move(Set(true))`.
4. `lan_move`: `ensure_runtime_free`, захват `move_gate`, чтение `current`, проверка no-op, `desired.share_lan = true`, `generation = max + 1`, `apply_runtime`.
5. Координатор: хэш слота изменился (listen `127.0.0.1` → `0.0.0.0`), `apply_slot` перезапускает слот. При ошибке старта откат на `previous_plan` (F18).
6. Координатор публикует `RuntimeChanged { snapshot }` (EventHub). TUI через `replace_runtime` получает новый `applied`.
7. Pending-слот опустошается. `share_stage` видит `applied.share_lan = true` и возвращает `Ready`.

### 7.3 Выключение

Идентично, с `Set(false)` (кнопка `_` в Ready). Стадия проходит Enabling с текстом «Disabling…», затем Pick, потому что `share_stage` больше не видит `share_lan` для выбранного соединения.

### 7.4 Ошибка

1. `apply_runtime` возвращает ошибку. Координатор записывает `desired` с новым флагом (намерение, F3) и оставляет `applied` прежним (F3, F4).
2. `run_connect` возвращает `Err`. `apply_pending_connect` видит `origin == Share`, пишет `share.error`, `pending` очищается.
3. `share_stage` возвращает `Pick` (потому что `applied.share` не изменился). Модалка показывает текст ошибки.
4. Следующий Enter шлёт абсолютное `Set(true)` (D-03), и применение повторяется. Пользователь не застревает.

### 7.5 Смена Primary при включённом шаринге

`connect_primary` переносит `socks_port` и `share_lan` из applied на нового Primary (F5). Порт сохраняется, поэтому устройства пользователя продолжают работать. Оговорка, которую нужно знать разработчику: `share_lan` берётся из applied, а состав соединений из desired. После неудачи эти два могут разойтись. Это тот же класс риска, что C1. Закрывается тестом `connect_primary_after_failed_share_keeps_applied_flag` (добавляется в B3).

### 7.6 Восстановление снимка (`F`/`f`)

Снимок хранит `share_lan` (F46). При restore план строится из снимка, а после apply сверка `applied` с целевым (проверка `V-2` в `layer.rs`) проверяет флаг. Пользователь, который сохранил снимок с расшаренным соединением, получит его расшаренным после `f`. Дополнительного кода для этого не нужно. Тест: `restore_brings_back_share_lan` (уже есть в `layer.rs` в виде `share_lan: true` в фикстурах, добавить сквозной тест).

---

## 8. Конкурентность и модель событий

### 8.1 Владельцы

| Владелец | Что владеет | Новое в этой фиче |
| --- | --- | --- |
| `DbActor` (поток) | SQLite | Ничего |
| `RuntimeCoordinator` (задача) | desired/applied/observed и сериализация apply | Ничего |
| `AppService.Inner.move_gate` | read-modify-write LAN и других move | Новый |
| `UiReducer` (цикл TUI) | `UiState`, `ShareState`, рендер | Новые поля |
| `PendingWork.connect` (слот) | Одна смена рантайма за раз | Используется Share (D-23) |
| `EventHub` (задача) | Последовательность событий, replay | Ничего, `RuntimeChanged` уже есть |

### 8.2 Правила

- **R-02.** Все записи `share_lan` идут через `lan_move`. Прямая запись в `desired` вне `lan_move` запрещена.
- **Порядок блокировок.** `layer_gate` (только `try_lock`) → `move_gate`. Нельзя брать `move_gate` при удержанном `layer_gate`. Нарушение даёт взаимную блокировку при restore. Проверяется тестом `lan_move_is_refused_during_restore` (B3).
- **Отмена.** Esc и закрытие модалки не отменяют операцию. Операция завершается и попадает в `applied`. Это то же правило, что для HTTP-клиента (foundation §10.4): мутация владеется реестром операций, а не клиентом.
- **Не блокировать draw.** `lan_candidates` вызывается только в обработчике клавиши (открытие, `r`). В `render` вызовов нет (R-05).
- **Не `block_on`.** Share не вызывает `rt.block_on`. Операция идёт через `PendingWork.connect`, как `Enter` на сервере (R-05).
- **Дедупликация запросов.** Пока `PendingConnect` занят, `try_request_lan` отказывает (§10.2). Двойной Enter не порождает второй запрос.
- **Генерации.** Номер поколения вычисляется внутри гейта (D-20). Конфликт `stale generation` при нормальной работе означает нарушение гейта, и его надо чинить, а не маскировать.

### 8.3 Ёмкости каналов

Используются существующие значения из foundation §10.3: очередь runtime-команд 64 (backpressure, сериализованный reconcile), очередь UI-событий 512 (не теряются). Новых каналов нет. Share добавляет одну операцию в очередь runtime-команд, а не отдельный канал.

### 8.4 События

- `RuntimeChanged` публикуется координатором при каждом успешном apply (уже есть). TUI применяет его через `replace_runtime`.
- Журнал: при включении — `warn` «LAN sharing enabled for <id>; local network peers can use this SOCKS port» (это правило уже есть в foundation §9.5). При выключении — `info`. Журнал не содержит секретов (R-13).

---

## 9. UI foundation и модель взаимодействия

### 9.1 Модалки

В TUI одна модальная позиция: `state.modal: Option<ModalState>`. Share занимает её целиком. Открытие из окна `m` сохраняет scroll окна в `ShareState.return_scroll`. По Esc окно `m` открывается заново с этим scroll; его данные (flows, адрес) читаются заново по существующим правилам окна.

### 9.2 Стадии

| Стадия | Условие (`share_stage`) | Что показано |
| --- | --- | --- |
| Pick | `selected == None`, или выбранное не расшарено и нет pending | список соединений PRIMARY/AUX; если есть `error`, строка с ошибкой |
| Enabling | pending с `origin == Share` | «Enabling…» или «Disabling…» с предупреждением о перезапуске |
| Ready | выбранное расшарено в `applied` | адрес, интерфейс, URI, QR, подсказка |

Ошибка не является стадией. Это поле `error`, которое выводится поверх Pick. Так исчезает скрытый переход «Error → Pick» (C4).

### 9.3 Клавиши по стадиям

| Клавиша | Pick | Enabling | Ready |
| --- | --- | --- | --- |
| `↑` `↓`, `j` `k` | курсор | — | — |
| `Enter` | выбрать соединение (§7.2) | — | — |
| `y` (или `н`) | — | — | скопировать URI |
| `Tab` | — | — | следующий адрес (`address_index` по кругу) |
| `r` (или `к`) | — | — | пересэмплировать адреса, сбросить `address_index` |
| `_` | — | — | `Set(false)` на выбранное соединение (D-03) |
| `Esc` | §9.4 | §9.4 | Pick |
| прочие | игнорируются, модалка поглощает | игнорируются | игнорируются |

Модалка поглощает все клавиши (F33). Незанятые клавиши не проваливаются в основной экран.

Нормализация русской раскладки (D-18) применяется к `y`, `r`, `n`. Остальные клавиши — сырые.

### 9.4 Esc

| Стадия | Esc |
| --- | --- |
| Pick | закрыть. Если `return_scroll` задан, открыть окно `m` с этим scroll |
| Enabling | закрыть модалку. Операция продолжается, результат попадает в `applied` и журнал |
| Ready | перейти в Pick (`selected = None`), модалка остаётся открытой |

Esc никогда не вызывает `set_lan`. Тест `esc_never_changes_sharing` проверяет это для всех стадий.

### 9.5 Геометрия и QR

- Модалка Share: `centered(74, 96)`. Для остальных модалок геометрия не меняется.
- QR: 37 колонок × 19 строк половинчатых блоков (29 модулей + quiet zone 4 с каждой стороны; `ceil(37/2) = 19`).
- Порог: QR рисуется, если inner `Rect` (после рамки) не меньше 37×19. Иначе строка «Terminal too small for the QR code (needs 37×19). The address is shown above.».
- Цвета: модуль `Color::Rgb(0,0,0)` на фоне `Color::Rgb(255,255,255)`. Quiet zone — фон.
- Кэш: `ShareState.qr` хранит матрицу; пересчёт только при изменении URI.
- Минимальный терминал приложения остаётся 80×24 (`render.rs:27`). Рекомендуемый для Share: 80×30.

Ориентиры для проверки: при 80×30 inner около 26 строк (QR 19 + 6 строк текста). При 80×24 inner около 21 строки, QR помещается, полная подсказка — нет, сворачивается до ключевых строк. Точные значения фиксируются TestBackend (B6).

### 9.6 Тексты интерфейса

Тексты — английские, короткие. Исполнитель не переформулирует их без ADR, потому что часть из них — юридически и поддерживающе значимый риск.

Заголовок: ` Share over LAN `

Pick:
```
Choose a connection to share with devices on your local network.
↑↓ select   Enter share   Esc close
```

Pick, нет соединений:
```
Connect a server first, then share it.
```

Pick, отказ (`error` или причина):
```
Wait for the current connection change to finish, then try again.
```
```
A plane switch is in progress. Try again when it finishes.
```

Enabling, PRIMARY:
```
Enabling LAN sharing for PRIMARY. Connections through PRIMARY restart for a moment.
```

Enabling, AUX:
```
Enabling LAN sharing restarts all AUX channels for a moment.
```

Disabling:
```
Disabling LAN sharing for PRIMARY…
```

Ready, адрес найден:
```
Share this address with devices on your local network:

  socks5://192.168.3.202:2080
  interface: en0 (192.168.3.202)   address 1 of 2  (Tab: next)

[ QR code ]

y copy address   _ stop sharing   r refresh   Esc back
```

Ready, адреса нет:
```
No local network address was found. Connect to Wi-Fi or Ethernet,
then reopen this window.
```

Подсказка (под адресом, сворачивается при нехватке места, порядок строк фиксирован):
```
How to use this address
• It works only on your local network: the same Wi-Fi or router. It is not
  reachable from the internet.
• In your device or app, add a SOCKS5 proxy with this address. No username
  or password is needed. This address has no password.
• Switching the Primary server keeps this port, so devices already set up
  keep working without changes. Other AUX servers use their own ports while
  their connection is running.
• If the address changes (for example, after you reconnect to Wi-Fi), reopen
  this window and set the new address on your devices.
• Anyone on this network who can reach the address can use this connection.
• Traffic from devices uses your current PRIMARY or AUX server. If the chain
  is on, AUX traffic goes through PRIMARY.
• Some guest or hotspot networks isolate devices from each other. Sharing
  will not work on those.
• If it does not connect, your firewall may be blocking sing-box from accepting
  incoming connections. Allow sing-box when the firewall asks. On Windows, the
  Public network profile blocks incoming connections by default.
```

Сообщения после действий:
```
address copied: socks5://192.168.3.202:2080
clipboard unavailable: select the address above manually
```

Футер окна `m`: `n share`.

Примечания: «for a moment» не обещает длительность, пока S4 не измерен. Примеры адресов используют порт по умолчанию (D-22). Строка про firewall называет sing-box, потому что слушает он (review C17).

### 9.7 Что нельзя делать в UI

- Показывать `desired` как состояние шаринга (R-01).
- Показывать адрес, полученный не из `lan_candidates`/`resolve_lan`. Hardcoded `127.0.0.1` или `0.0.0.0` как «адрес для телефона» запрещены.
- Вызывать `Client` из `render`.
- Добавлять диалог подтверждения для `_` или Share без ADR (D-15).

---

## 10. Доменные операции, ошибки и конфликты

### 10.1 Таблица `set_lan` / `toggle_lan`

| Состояние до вызова | Вызов | Результат |
| --- | --- | --- |
| Соединение в `desired`, `applied.share == target`, `desired.share == target` | `Set(target)` | no-op, возвращается текущий снимок, generation не растёт |
| Соединение в `desired`, `desired.share != target` | `Set(target)` | `desired.share = target`, apply |
| `desired.share == true`, `applied.share == false` (после неудачи) | `Set(true)` | apply (C1 исправлен) |
| `desired.share == true` | `Flip` | `desired.share = false`, apply |
| Соединения нет в `desired` | любой | `RuntimeConflict` «server is not connected» |
| Удержан `layer_gate` (restore или capture) | любой | `RuntimeBusy` «a snapshot operation is already running» |
| `move_gate` занят другим move | любой | ожидание, не ошибка |

### 10.2 Отказы до запуска (TUI, `try_request_lan`)

| Условие | Текст пользователю | Остаётся в |
| --- | --- | --- |
| `connect_in_flight()` | «Wait for the current connection change to finish, then try again.» | Pick |
| `layer_restore_running()` | «A snapshot restore is in progress. Try again when it finishes.» | Pick |
| `plane_in_flight()` | «A plane switch is in progress. Try again when it finishes.» | Pick |
| нет capability `lan_share` | «LAN sharing needs an updated daemon.» (модалка не открывается) | основной экран |

Отказ не создаёт `PendingConnect` и не переводит стадию.

### 10.3 Ошибки от apply

Коды переиспользуются, новые не добавляются (R-14). Ошибка по коду определяет текст:

| Код | Пример | Где показано |
| --- | --- | --- |
| `port_busy` | порт занят при старте слота | `share.error` (origin Share) |
| `external_process_failed` | sing-box не стартовал | `share.error` |
| `runtime_busy` | snapshot-операция стартовала между проверкой и apply | `share.error` |
| `conflict` (stale generation) | нарушение гейта | `share.error` и журнал `error`, это баг |
| `runtime_conflict` (not connected) | соединение ушло, пока модалка открыта | `share.error`, модалка возвращается в Pick, список обновляется |

Ошибка для origin Share не закрывает модалку. Ошибка для origin Key — как сейчас, через `show_error`.

### 10.4 Откат при ошибке слота

`apply_slot` при неудачном старте поднимает `previous_plan` (F18). Applied не меняется, `share.error` содержит текст. Пользователь видит прежнее состояние и может повторить.

### 10.5 Порты

- Занятый порт проверяется координатором через `port_is_free` до остановки старого слота (откат слота, §10.4).
- Для проверки `0.0.0.0` при занятом `127.0.0.1` (и наоборот) проба использует биндинг целевого канала (`probe_address`, F46). Эксперимент на Linux подтвердил, что такие конфликты реальны (F53).

---

## 11. Платформенный слой

| ОС | Перечисление интерфейсов | Виртуальные имена | Буфер обмена | Firewall | Статус |
| --- | --- | --- | --- | --- | --- |
| Linux | `if_addrs`; физические обычно `eth*`, `en*`, `wlan*`, `wlp*` | `utun`, `tun`, `wg`, `docker`, `br-`, `veth`, `virbr`, `lo` и др. по `VIRTUAL_PREFIXES` | `wl-copy` (Wayland), `xclip` (X11). Иначе ошибка и URI в модалке | ufw/firewalld не управляются кодом. Записано в подсказке | Конфликт `0.0.0.0`/`127.0.0.1` проверен экспериментом (F53) |
| macOS | `if_addrs`; обычно `en0` | `utun`, `bridge`, `awdl`, `llw`, `anpi`, `ap` | `/usr/bin/pbcopy` | Запрос к `sing-box` при первом входящем соединении. Код не управляет | Поведение bind не проверено (S2) |
| Windows | `if_addrs`; `Ethernet`, `Wi-Fi` (имена без префикса из списка) | `vEthernet` (нижний регистр даёт `vethernet`), `wsl`, `tap`, `wg`, `nordlynx` | `clipboard_win` | Профиль «Public» блокирует входящие по умолчанию. Код не управляет | Поведение bind не проверено (S2) |

Правила платформенного слоя:

- **R-06.** Фолбэк на route lookup только при `Err` перечисления (ADR-0053). Комментарии и код должны совпадать.
- Список `VIRTUAL_PREFIXES` меняется только с тестом на каждое новое имя. Имя физического интерфейса в списке недопустимо (проверка `Ethernet`/`Wi-Fi` в тестах).
- Фильтр работает по имени, не по флагам. Причина: `IFF_UP` для отключённого `en0` на macOS сохраняется, и адрес при возврате кабеля не должен пропадать (ADR-0053, решение 2).
- Код не открывает и не меняет firewall. Все инструкции по firewall — текст подсказки.
- Буфер обмена не используется для передачи секретов. LAN-пароля в MVP нет (D-14).

---

## 12. Тесты и проверки

### 12.1 Юнит-тесты по crate

Список тестов с ожидаемым поведением — в §5 по каждому шагу B1–B6. Здесь — общие правила:

- Тесты платформенного резолвера работают на чистых данных. Тест на реальных интерфейсах машины допускается только как «не паникует».
- TUI-тесты используют существующий `test_state` и TestBackend. Новые фикстуры не вводятся без необходимости.
- Тесты control используют существующую обвязку `AppService` с тестовым рантаймом (как у текущих тестов `toggle_lan`, если они есть; если нет, создаются по образцу `layer.rs` тестов). Исполнитель не изобретает новую фикстуру без проверки существующих.

### 12.2 Регрессии, которые фиксируют тесты

| Баг | Тест |
| --- | --- |
| C1: после неудачи включение выключает | `set_true_after_failed_apply_applies` |
| C3: Enter при занятом connect зависает в Enabling | `enter_while_connect_in_flight_stays_in_pick` |
| C4: ошибка Share затирает модалку | `share_error_stays_in_modal` |
| C5: адрес в draw | guard `check_lan_share_invariants` (нет `lan_candidates` в `render`) |
| C6: `_` откатывает TUN | `two_moves_do_not_lose_updates` |
| C8: туннельный адрес | тесты `resolve_lan` из B2 |
| C12: инверсия | `qr_matrix` тест: модуль чёрный, фон белый, цвета RGB |
| C13: русская раскладка | `russian_keys_work_in_share`, `text_entry_keeps_raw_characters` |
| C9: round-trip SOCKS4 | отдельный баг, тест заводится отдельно (не блокирует эту фичу) |

### 12.3 Guard в `verify-static.py`

Функция `check_lan_share_invariants()` по образцу `check_chain_invariants()`. Проверяет текстово, допускает ложные срабатывания только с явным списком исключений:

1. `share_uri(` вызывается только из `neko-domain/src/lan.rs` и `neko-tui`; строковый литерал `"socks5://` вне `neko-domain/src/lan.rs` и `neko-import/src/export.rs` запрещён (R-07).
2. `"lan_share"` определено как константа ровно в одном месте: `neko-domain/src/lan.rs` (`CAP_LAN_SHARE`).
3. В `crates/neko-tui/src/**/*.rs` нет `block_on` внутри функций, связанных с Share (поиск по имени `share` в окрестности). Если такая привязка не работает, guard ограничивается `app.rs` целиком и исключениями для существующих путей.
4. `lan_candidates(` и `lan_interface(` не вызываются из файлов `render.rs` и `modal/**` (R-05). Исключение — `modal/mod.rs`, который читает `state.lan_interface`, а не вызывает функцию.
5. `route_hint` вызывается только внутри `neko-platform/src/net.rs` (R-06).
6. `ModalState::Share` и `Action::Share` существуют ровно по одному определению.
7. Строка `"n share"` присутствует в тексте футера окна `m` (регрессия D-01).

Guard — предохранитель, не доказательство. Доказательство — тесты §5.

### 12.4 Ручная матрица (релизный гейт, B8)

| № | Окружение | Что проверить | Блокирует релиз |
| --- | --- | --- | --- |
| M1 | Android, v2rayNG или NekoBox | импорт `socks5://IP:PORT` без логина, трафик идёт через прокси | да |
| M2 | iOS, Shadowrocket | то же, плюс сканирование QR на тёмной теме терминала | да |
| M3 | Desktop: Throne и Firefox (ручной SOCKS5) | цепочка клиент → NekoTUI → туннель | да |
| M4 | Linux Wayland (`wl-copy`) и X11 (`xclip`) | копирование; при ошибке URI видно | нет (при ошибке — текст) |
| M5 | SSH без буфера | URI виден, выделяется; нет зависания | нет |
| M6 | macOS | первый запуск шаринга, запрос firewall, соединение с телефона | нет, но документируется |
| M7 | Windows, профиль «Public» | поведение firewall, текст подсказки соответствует | нет, но документируется |
| M8 | Chain включён, AUX расшарен | LAN-клиент работает через Primary | да |
| M9 | TUN включён, включение `_` для Primary | фактическая длительность разрыва записана (S4) | да, для текста «for a moment» |
| M10 | Терминал 80×24 и 80×30 | 80×24: строка о размере, адрес виден; 80×30: QR виден | да |
| M11 | Смена Primary при включённом шаринге | порт сохраняется, устройство работает | да |
| M12 | Гостевая сеть / client isolation | сообщение подсказки соответствует, модалка не зависает | нет |

Если M1 или M2 не проходят, это не баг UI. Формат URI пересматривается отдельным ADR (§13, R-07), и релиз откладывается.

---

## 13. Архитектурные правила

Нарушение любого правила требует ADR. Исключения без ADR не принимаются.

| ID | Правило |
| --- | --- |
| R-01 | Состояние шаринга в UI — только из `applied`. `desired` показывается только как намерение, с пометкой. |
| R-02 | Все записи `share_lan` идут через `lan_move`. Прямая запись в `desired` вне `lan_move` запрещена. |
| R-03 | TUI мутирует состояние только через `Client`. Прямой доступ к `runtime`, `store`, sing-box из TUI запрещён. |
| R-04 | Share использует слот `PendingWork.connect`. Второй слот для runtime-move не вводится. |
| R-05 | В `render` и в путях, которые блокируют draw, нет `block_on`, перечисления интерфейсов и I/O. Сэмплирование — в обработчике клавиши. |
| R-06 | Фолбэк на route lookup только при `Err` перечисления (ADR-0053). |
| R-07 | URI шаринга строится только `neko_domain::lan::share_uri`. Смена схемы — ADR. |
| R-08 | `0.0.0.0` в listen допустим только для шаренных inbound (`share_lan == true`). Аутентификация SOCKS в LAN-шаринге добавляется только отдельным ADR (D-13, D-14). |
| R-09 | Новая операция API — аддитивный маршрут плюс capability плюс минорная версия. Старый маршрут не удаляется. |
| R-10 | Нормализация русской раскладки — только в командных клавишах. Текстовый ввод получает сырые символы. |
| R-11 | Клавиши `n` (Share), `c`, `h`, `r` в смысле этой фичи назначаются только по этому handbook. Смена клавиши — ADR. |
| R-12 | `Esc` не выключает шаринг. Модалка никогда не блокирует закрытие. |
| R-13 | Секреты (LAN-пароль, будущие credentials) не попадают в `tracing`, журнал, `diagnostics`. Guard `verify-static` это проверяет. |
| R-14 | Решения по ошибкам принимаются по `ErrorCode`, не по тексту сообщения. |
| R-15 | Граница перезапуска — слот. Отдельный перезапуск `tun-bridge-in` требует ADR (D-19). |
| R-16 | `scripts/verify-static.py` даёт `N passed, 0 failed` до слияния. |

---

## 14. Известный долг, не входящий в эту фичу

Эти пункты обнаружены при проверке. Они не блокируют шаринг, но их нельзя путать с ним.

| Долг | Где | Что сделать |
| --- | --- | --- |
| `nekotuid --addr` принимает любой адрес, включая `0.0.0.0`. API с bearer-токеном станет доступен из LAN, если его так запустить | `bins/nekotuid/src/main.rs:35` | Отдельная задача: гард или явный ADR. Не менять в этой фиче |
| `r` в модалках Connections и группах не нормализуется (кроме Connections в B5) | `crates/neko-tui/src/app.rs` (ветки `Char('r')`) | Общее исправление отдельно от шаринга, с проверкой текстовых полей |
| `CopyServerUri` и `zapret_lan_toggle` используют `block_on` | `app.rs:2071`, `app.rs:2505` | Отдельный рефакторинг, не трогать в этой фиче |
| Текст foundation §9.5 про «affected runtime plane» | `implementation-foundation-handbook-v1.md` | Исправляется в B7 |
| Handbook цепочки §7.1: `y`, `n` в модалке | `nekotui-implementation-chain-handbook-v1.md` | Исправляется в B7 |
| Комментарий `=` в `app.rs:1089` | `app.rs` | Исправляется в B3 |
| `app.rs` очень большой, новые ветки добавляются в существующий `handle_modal_key` | `neko-tui/src/app.rs` | Вынос модалок в отдельные файлы — отдельная задача, здесь не делается |

---

## Приложение A. Черновик ADR-0145

```text
# ADR-0145: LAN share is a modal over the existing LAN flag

Status: accepted (on approval of this handbook)

Context
- The runtime already shares a connection to the LAN through `share_lan` and the `_` key.
- Devices need the address, a URI and a QR code; the existing flow offers none of them as one step.
- ADR-0129 forbids a LAN-open listener for `chain-in`. A user SOCKS inbound is a different listener,
  but the reason is the same: any host on the LAN can use the user's connection.

Decision
- A modal `Share` on key `n` shows connections, the address, a canonical `socks5://` URI and a QR code.
- `_` keeps its meaning (toggle the intent). The modal sends absolute intents.
- LAN-open SOCKS without credentials is accepted as a product decision. The risk is stated in the UI.
- Credentials are out of scope until a separate ADR.

Consequences
- New control method `set_lan`, a move gate `move_gate`, a capability `lan_share`, API minor 3.
- Key `n` opens Share. Key `c` stays unbound (ADR-0136 is unchanged). The chain's `Shift+C` is unchanged.
- The foundation handbook §9.5 wording is corrected: a slot restarts, not a plane.

Alternatives rejected
- Share only while the modal is open: changes the runtime's semantics.
- A confirmation dialog for every enable: friction without a reversal benefit.
- mDNS name instead of an IP: not resolved by Android and some apps.
```

---

## Приложение B. Что решено в research v2 и здесь (сводка для maintainer)

Research оставлял выбор. Здесь выбор сделан так:

| Вопрос из research | Решение здесь |
| --- | --- |
| U1 — принимать открытый SOCKS | Принято, ADR-0145 (D-13) |
| U2 — ключ модалки | `n`, `Tab` для следующего адреса (D-01, D-24) |
| U3 — LAN-пароль | Не в MVP (D-14) |
| U4 — перезапуск | Текст без диалога (D-15) |
| U5 — закрытие | Esc по §9.4 (D-12) |
| U6 — текст handbook про `y`/`n` | Исправить текст (§5 B7) |
| Q2 — что перезапускает `_` | Слот (D-15, R-15) |
| Q3 — инверсия QR | Не делаем (D-10) |
| Q4 — zapret-exit в модалке | Не в этой фиче (§3.2) |
| Q5 — `_` переключатель или модалка | Переключатель (D-02) |
| V5 — bind на всех ОС | Linux проверен; macOS и Windows — S2, не блокирует bootstrap, документируется |

Открытым остаётся только то, что нельзя решить без запуска на железе: M1–M3 (клиенты), M9 (длительность). Если они не пройдут, релиз откладывается, а решение переоткрывается через ADR. Код до этого не меняется.

---

## Приложение C. Факты и замечания, на которые ссылается этот документ

Идентификаторы `Fnn` — проверенные факты о коде. Идентификаторы `Cnn` — замечания ревью v1, которые закрыты решениями в этом документе. Для исполнителя достаточно этой таблицы: research читать не нужно.

| ID | Факт или замечание | Где в коде или что закрыто |
| --- | --- | --- |
| F3 | `apply_failure` ставит `desired` равным попытке, `applied` не меняется. В комментарии это намеренно | `neko-runtime/src/coordinator.rs:1048–1077` |
| F4 | Актор заменяет текущий снимок снимком ошибки | `coordinator.rs:213–214` |
| F5 | `connect_primary` переносит порт и `share_lan` из `applied` на нового Primary, состав соединений берёт из `desired` | `neko-control/src/app.rs:1651–1695` |
| F9 | Планы отказывают при идущем connect (`refuse_while_switching`), но `request_connect` не проверяет `plane_in_flight` | `neko-tui/src/app.rs` (`refuse_while_switching` ~2223, `request_connect` ~1243) |
| F15 | `apply_slot` перезапускает слот при смене `semantic_hash` (SHA-256 от JSON конфига) | `coordinator.rs:1822–1835`, `singbox/compiler.rs:858–870` |
| F16 | Listen входит в конфиг. `socks-in` и `tun-bridge-in` лежат в одном `single_config` Primary | `compiler.rs` (~106, ~252, ~263) |
| F18 | Неудачный старт слота откатывается на `previous_plan` | `coordinator.rs:1822–1879` |
| F33 | Окно `m` (`ModalState::Connections`) поглощает все клавиши, ветка заканчивается `Ok(true)` | `neko-tui/src/app.rs`, ветка `Connections` (~4771) |
| F35 | `normalize_russian_layout`: `к→r`, `н→y`, `т→n`, `р→h`, `с→c`, `С→C` | `neko-tui/src/input.rs:154–215` |
| F46 | Снимок хранит `share_lan`. Восстановление сверяет `applied` с целевым. Проба порта использует биндинг канала | `neko-control/src/layer.rs:157, 171, 270–277, 710–734` |
| F53 | Эксперимент на Linux: `0.0.0.0:P` и `127.0.0.1:P` конфликтуют в обе стороны, в том числе с `SO_REUSEADDR` (`EADDRINUSE`) | эксперимент, см. приложение D |
| V-2 | Проверка в `layer.rs`: применённое соединение должно совпадать с целевым по роли и `share_lan` | `neko-control/src/layer.rs` (~270) |
| C1 | После неудачного применения включение выключало шаринг | закрыто D-03, D-05 |
| C3 | `request_connect` молча отказывал, модалка застревала в «Enabling» | закрыто D-07, §10.2 |
| C4 | Ошибка применения затирала модалку через `show_error` | закрыто D-07, §10.3 |
| C5 | Адрес вычислялся в `draw`, что давало фриз | закрыто D-08, R-05 |
| C6 | `_` и connect не отклонялись во время смены плана, возможна потеря обновления | закрыто D-05, D-23, тест B3 |
| C8 | `lan_interface` откатывался на `route_hint` при успешном перечислении, что нарушает ADR-0053 | закрыто D-08, R-06, тесты B2 |
| C9 | `socks://` внутренне неоднозначна: экспорт пишет SOCKS4, импорт читает SOCKS5 | закрыто D-09 |
| C12 | Инверсия QR описана неверно: цвета модулей зависят от темы терминала | закрыто D-10 |
| C13 | Русская раскладка не работает в модалках, потому что сравнивается сырой `key.code` | закрыто D-18, §9.3 |
| C17 | Текст про firewall должен называть `sing-box`, а не NekoTUI | закрыто §9.6 |

---

## Приложение D. Внешние проверки

Эти проверки нельзя выполнить в среде разработки без сети, доступа к клиентам или устройствам. Для каждой указано, блокирует ли она bootstrap, и что делать при неудаче.

| ID | Что проверить | Как | Блокирует | Если не проходит |
| --- | --- | --- | --- | --- |
| V1 | Версия, лицензия и дата релиза `qrcode` 0.14.1. При `default-features = false` в дереве нет `image` | crates.io, docs.rs, `cargo tree -i image`, `cargo deny check` | B6 (добавление зависимости) | Заменить на `qrcode-rs` 2.0 с тем же контрактом `qr_matrix`. Модуль `qr.rs` изолирован, остальной код не меняется |
| V4 | Что означает `socks://` в v2rayN, Throne, NekoBox: base64 в userinfo или голый адрес | документация клиентов, исходники | нет | D-09 не меняется, результат записывается в ADR-0145 как факт |
| V5 | Поведение `bind` на macOS и Windows, аналогично F53 | тот же скрипт, что для Linux | нет | Проба по биндингу канала остаётся, ничего не меняется |
| V12 | Гонка двух параллельных move | тест `two_moves_do_not_lose_updates` (B3) | B3 | Исправляется в `lan_move` до перехода к B5 |
| S1 | Читаемость QR с явными RGB-цветами в Terminal.app, iTerm2, Windows Terminal, GNOME Terminal, Alacritty, kitty | ручная проверка | нет (кроме M2) | Пометить терминал в подсказке. Инверсия не добавляется без ADR |
| S2 | Поведение `bind` на macOS и Windows | как F53 | нет | Документируется в §11 |
| S3 | Принимают ли клиенты `socks5://` без логина | ручная матрица M1–M3 (§12.4) | да | Формат URI пересматривается отдельным ADR, релиз откладывается |
| S4 | Длительность разрыва при перезапуске Primary и AUX; поведение TUN и цепочки | замер по журналу runtime во время M9 | да, для текста «for a moment» | Если разрыв больше нескольких секунд, текст заменяется конкретной оценкой |
| S5 | Поведение firewall при первом запуске (macOS, Windows, ufw, firewalld) | ручная проверка (M6, M7) | нет | Документируется в подсказке (§9.6) |
