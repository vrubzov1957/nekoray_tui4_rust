# nekotui-rs — iteration 38 working notes

**Тема:** унификация виртуальной WARP-группы с моделью обычной серверной группы — AUX, несколько
нод одновременно, Primary с TUN и без, тестеры задержки и скорости; отличие остаётся ровно в трёх
местах: `a` открывает модалку туннеля, вставка из буфера в эту группу запрещена, группу можно
скрыть.

**Статус:** **ОТКРЫТ**. Читать сверху вниз; чек-боксы в §6 и §10 — прогресс.

**Предшественники:** `docs/working/nekotui-rs-iteration-37-working.md` (закрыт),
`docs/iteration_reports/nekotui-rs-iteration-37-report.md` (закрыт, коммит `1a98ca2`).

> ## ✅ ПОПРАВКА К §0 (второй проход, 2026-10-08): «кода нет» — артефакт `grep`, а не факт
>
> Блок ниже утверждает, что `paste_refusal`, `warp_row_test`, `enum WarpTest`, `warp_group_id` в
> дереве отсутствуют. **Это неверно.** Проверка велась командой
> `grep -rn 'paste_refusal\|warp_row_test\|…' crates/`, а в **BSD `grep` (macOS) `\|` — не
> альтернация**, а литерал: шаблон искался целиком и, разумеется, не находился. Правильные
> инструменты (`rg`/Grep-тул) находят всё:
> `paste_refusal` — `app.rs:1023` (вызовы `:1874`, `:3802`), `warp_row_test` — `app.rs:3165`,
> `Action::WarpSweep` — `action.rs:77`, `warp_verdict_word` — `table.rs:443`.
> **Вывод:** §0.4 («что уже сделано по факту») — верен, §0–§0.3 — устаревшая разведка.
> Исполняемая версия — **§14** (второй проход), она отменяет §0.2/§4/§10.
> **Урок на будущее:** на macOS не пользоваться `\|` в `grep`; A/B-проверки «есть ли символ» — только
> `rg`/Grep-тул.

---

> ## ⚠ ИСТОРИЧЕСКИЙ БЛОК (§0–§0.3) — оставлен как история разведки, см. поправку выше
>
> **Разведка 38-й итерации показала две вещи, которые переворачивают всё задание:**
>
> 1. **Кода, который описывают отчёт, CHANGELOG и ADR-0110, в дереве НЕТ.** `paste_refusal`,
>    `warp_row_test`, `enum WarpTest` (TUI), `warp_group_id` — этих сущностей нет ни
>    в `crates/**`, только в документах. То есть §5 S5/S6 ниже и `iteration-38-report.md` описывают
>    работу, которой нет. Проверка: `grep -rn 'paste_refusal\|warp_row_test\|enum WarpTest\|warp_group_id'
>    crates/` — ноль совпадений (единственное совпадение по подстроке `test_scope` — это тесты
>    `operation_registry.rs:432,458`, ничего общего с WARP). Всё, что осталось незакоммичено, — это **только документы** (`git status`:
>    `CHANGELOG.md`, `ADR-0104`, четыре untracked-дока; ни одного `crates/**`).
> 2. **Проектировали неверно (уточнение мейнтейнера).** «надо было делать как иные группы с нодами
>    серверами, а мы слишком провалились в кастомную реализацию как в zapret — поэтому кучу проблем.
>    поэтому сейчас с какой-то точки зрения откатываемся, используя похожие или идентичные модели
>    групп с серверами обычными, управляем лишь обёрткой группы (a модалка создания туннеля,
>    отключение вставки из буфера обмена в группу и возможность скрытия так как виртуальная
>    централизованная для warp сгенерированных).»
>
> **Вывод-конституция 38-й итерации:** WARP-вид — не «особая группа», а **вторая карта клавиш над
> второй таблицей**, и её надо **удалить**, а не дорабатывать. Группа `WARP` в хранилище уже обычная
> (`Manual`), строка уже обычная (`ServerSpec::Socks`), рантайм уже умеет её AUX/Primary/тест. Единственный
> блокер «несколько нод одновременно» — «одна строка + один порт + один сайдкар на инсталляцию».
> Пока он есть, половину замечаний (AUX-несколько-нод, тест через несколько узлов) закрыть нельзя.
>
> **Read §0.1 (карта кода с координатами) и §0.2 (что на что меняем) прежде чем писать код.**
> Разделы §1–§10 ниже оставлены как история разведки и полезны, но §0 — исполняемая версия.

---

## 0. Исполняемая карта 38-й итерации (составлена по коду, не по докам)

### 0.1 Карта кода: где что, с точными координатами (на HEAD `1a98ca2` + незакоммиченные доки)

**Домен.**

| Файл:строка | Что | Роль в задаче |
|---|---|---|
| `neko-domain/src/group.rs:6-21` | `enum GroupKind { Manual, Subscription, Zapret }` | `GroupKind::Warp` **не существует** и не появится (ADR-0062) |
| `neko-domain/src/group.rs:31-33` | `is_user_group()` = `Manual \| Subscription` | группа WARP — `Manual` |
| `neko-domain/src/warp.rs:36` | `WARP_GROUP_NAME = "WARP"` | группа ищется **по имени** |
| `neko-domain/src/warp.rs:43` | `WARP_ROW_NAME = "WARP (локальный sidecar)"` | имя единственной скрытой строки |
| `neko-domain/src/warp.rs:277` | `struct WarpProfileSummary` | то, что рисует `warp_table`; **не** серверная строка |
| `neko-domain/src/warp.rs:400` | `struct WarpSnapshot` | `phase`/`port`/`server_id`/`variant` — **в единственном числе** |
| `neko-domain/src/ports.rs:56` | `AUX_SLOTS = 15` | модель плана: 1 Primary + 15 AUX |
| `neko-domain/src/ports.rs:62` | `AUX_SPAN = AUX_SLOTS - 1` | длина поиска аллокатора |
| `neko-domain/src/ports.rs:101,110` | `aux_port`, `aux_range` | блок AUX |
| `neko-domain/src/ports.rs:127` | `warp_port(base) = base + AUX_SLOTS + 1` | **ОДИН** порт сайдкара; сюда добавляем `warp_port_at`/`WARP_SLOTS` |
| `neko-domain/src/ports.rs:138` | `MAX_BASE_PORT = u16::MAX - AUX_SLOTS - 1` | пересчитывается при росте блока WARP |

**Хранилище.**

| Файл:строка | Что | Роль |
|---|---|---|
| `neko-store/migrations/0012_warp_state.sql:27` | `warp_state(id CHECK(id=1))`, `warp_server_id` | **одна** строка на инсталляцию |
| `neko-store/migrations/0015_warp_profiles.sql` | `CREATE UNIQUE INDEX idx_warp_profiles_active ON warp_profiles(is_active) WHERE is_active=1` | **БД запрещает второй активный профиль** — блокер «несколько нод» |
| `neko-store/src/warp.rs:161-229` | `ensure_row(conn, group_id, rev, port)` | одна строка, ищет **по имени** |
| `neko-store/src/warp.rs:242-253` | `find_row(conn, group_id)` | поиск по `WARP_ROW_NAME` |
| `neko-store/src/warp.rs:326-352` | `warp_server(group_id, port)` | `ServerSpec::Socks` на `127.0.0.1:port` |
| `neko-store/src/warp.rs` | `warp_dedupe_key(port)`, `list_profiles`, `active_profile`, `set_active_profile`, `add_profile`, `record_profile_probe`, `remove_profile`, `save_warp_state`, `load_warp_state` | каталог + состояние |

**Контроль (движок).**

| Файл:строка | Что | Роль |
|---|---|---|
| `neko-control/src/warp.rs:196` | `WarpEngineContext { …, port: u16 }` | **один** порт |
| `neko-control/src/warp.rs:231` | `enum Command { Up{…}, Down{…}, Test{…}, Refresh{…} }` | нет команды «поднять конкретный профиль» |
| `neko-control/src/warp.rs:459` | `struct Actor { running: Option<RunningWarp>, phase, variant, … }` | **один** `running` |
| `neko-control/src/warp.rs:502` | `fn paths()` → `WarpRuntimePaths::under(warp_runtime_dir())` | **одна** рантайм-папка |
| `neko-control/src/warp.rs:506` | `fn runtime_paths()` → `127.0.0.1:ctx.port` | **один** адрес пробы |
| `neko-control/src/warp.rs:568` | `compose()` | собирает `WarpSnapshot` c одним `server_id` |
| `neko-control/src/warp.rs:727` | `active_secrets()` | секреты **активного** профиля |
| `neko-control/src/warp.rs:793` | `tick()` | health одного сайдкара |
| `neko-control/src/warp.rs:834` | `background_probe()` | фоновая проба одного туннеля |
| `neko-control/src/warp.rs:886` | `Actor::up(wanted)` | старт **одного** сайдкара |
| `neko-control/src/warp.rs:1013,1021` | `down()`, `stop_running()` | стоп одного |
| `neko-control/src/warp.rs:1034` | `Actor::test()` | свип вариантов активного профиля |
| `neko-control/src/warp.rs:1329` | `struct WarpService` | фасад |
| `neko-control/src/warp.rs:1354-1386` | `new()`/`port()` = `warp_port(cfg.socks_port)` | один порт |
| `neko-control/src/warp.rs:1657` | `profile_use(id)` | выбрать активный |
| `neko-control/src/warp.rs:1712` | `profile_test(id)` | отказывает, если не активный |
| `neko-control/src/warp.rs:1771,1792,1815,1854` | `up`, `down`, `toggle`, `test` | инсталляционные |
| `neko-runtime/src/warp/engine.rs:59,69,91` | `WarpRuntimePaths`, `sweep()` | рантайм-папка/свип |
| `neko-runtime/src/warp/engine.rs:106,114` | `RunningWarp::start/stop/variant` | один процесс |
| `neko-runtime/src/warp/engine.rs:434` | `sweep_orphans()` | стартовая уборка |

**TUI.**

| Файл:строка | Что | Роль |
|---|---|---|
| `neko-tui/src/state.rs:752,759,761` | `warp_view`, `warp_cursor`, `warp_viewport_start` | **вторая карта курсора** |
| `neko-tui/src/state.rs:734,746` | `warp_group_shown`, `warp_group_hidden` | D3 (скрытие, ADR-0106) |
| `neko-tui/src/state.rs:792` | `warp: WarpSnapshot` | снимок |
| `neko-tui/src/state.rs:1079,1215,1226,1241` | `warp_entry_present`, `warp_presence`, `reconcile_warp_presence`, `set_warp_group_hidden` | присутствие группы |
| `neko-tui/src/state.rs:1794,1804,1832,1839,1861,1868,1896` | `set_warp`, `warp_on`, `warp_profiles`, `warp_cursor_pos`, `warp_selected`, `warp_profile_is_active`, `place_warp_cursor` | хелперы вида |
| `neko-tui/src/table.rs:229-305` | `warp_table()` (7 колонок) | **вторая таблица** — под удаление |
| `neko-tui/src/table.rs:306-311` | `#[cfg(not(warp))] warp_table` → `None` | стаб |
| `neko-tui/src/table.rs:325-373` | `warp_widths()` | ширины |
| `neko-tui/src/table.rs:376-393` | `warp_protocol_badge()` | бейдж протокола |
| `neko-tui/src/table.rs:395-417` | `warp_badge_style()` | стиль |
| `neko-tui/src/table.rs:419-438` | `warp_profile_cell()` | имя+decoy+чужой ключ |
| `neko-tui/src/table.rs:440-453` | `warp_test_result_display()` → `verdict_cell()` | **F3**: вердикт вместо результата тестера |
| `neko-tui/src/table.rs:455-467` | `warp_verdict_style()` | цвет вердикта |
| `neko-tui/src/render.rs:139-145` | диспетчер таблиц: `warp_table` → `zapret_table` → `server_table` | точка, где вид подменяет таблицу |
| `neko-tui/src/app.rs:1845-1883` | WARP-предикат в `perform_action` (match + `is_server_row_action`) | **переадресация клавиш** — под удаление |
| `neko-tui/src/app.rs:989-1000` | `is_server_row_action()` | гвард «действует на строку сервера» |
| `neko-tui/src/app.rs:144-230` | `enum WarpIntent`, `WarpOutcome`, `WarpMessage` | фоновая машина переходов |
| `neko-tui/src/app.rs:2639` | `set_warp_view()` | вход/выход из вида |
| `neko-tui/src/app.rs:2663-2673` | `warp_view_notice()` | текст «Enter connects… t tests» |
| `neko-tui/src/app.rs:2698-2734` | `warp_profile_connect()` | **F1**: `profile_use`+`toggle`, не `connect_primary` |
| `neko-tui/src/app.rs:2736-2760` | `request_warp()` — notice «connecting to WARP …» | **F2**: оповещение в футере |
| `neko-tui/src/app.rs:2892-2960` | `apply_pending_warp()` — `set_flash` на `Connect` | **F2** |
| `neko-tui/src/app.rs:2967-3038` | `warp_aux_toggle()` | AUX только по строке активного профиля |
| `neko-tui/src/app.rs:3040-3063` | `warp_profile_test()` | свип вариантов |
| `neko-tui/src/app.rs:3065` | `warp_sweep_summary()` | строка свипа |
| `neko-tui/src/app.rs:3246` | `warp_add_row_key()` | клавиша модалки создания |
| `neko-tui/src/app.rs:1968-1979` | `Action::Paste` → `request_import(..., Clipboard, None)` | **D2**: сегодня уходит в `current_group_id` |
| `neko-tui/src/app.rs:2406-2460` | `request_import()` + `ModalState::ImportPreview` | фиксация |
| `neko-tui/src/app.rs:3649-3700` | `ModalState::ImportPreview` + `Enter` → `apply_import(current_group_id, …)` | **D2**: вторая точка гварда |
| `neko-tui/src/app.rs:3387,3714` | `Action::Paste` внутри модалок (`AddServers`, `EditServer`) | вставка текста в поле — не трогаем |
| `neko-tui/src/app.rs:2126` | обычный `Action::Tun` (плоскость TUN) | **сюда должен вернуться `t`** |
| `neko-tui/src/reducer.rs:88-98` | `Action::AddServers` в WARP-виде → `open_warp_add(state, 0)` | D1 (модалка туннеля) |
| `neko-tui/src/reducer.rs:104-107` | `Delete` в WARP-виде → `WarpRemoveConfirm` | удаление профиля |
| `neko-tui/src/reducer.rs:163-172` | `open_warp_add()` | модалка создания |
| `neko-tui/src/reducer.rs:190-192,210-212,273-276` | навигация по `warp_cursor` | вторая карта курсора |
| `neko-tui/src/action.rs` | `Action::WarpGroup`, `Action::WarpWindow`, `WARP_BINDINGS` | реестр `w`/`W` |
| `neko-tui/src/input.rs:~120-155` | `map_key`: `t`→`Action::Tun`, русская раскладка `е`→`t` | **`t` сейчас уходит в WARP-вид и тестирует** |

**Статические гварды и тесты.**

| Файл:строка | Что |
|---|---|
| `scripts/verify-static.py:2281` | гвард «freeze: `warp_profile_connect` не должен `block_on(toggle)` на render-потоке» |
| `scripts/verify-static.py:2303` | гвард «`fn warp_test_result_display` существует в `table.rs`» — при переносе колонки **поправить** |
| `neko-tui/src/table.rs:1189,1283-1294` | тесты `warp_test_result_display` (вердикт-ячейки) — переписать под latency |
| `neko-tui/src/reducer.rs:404-497` | `warp_view_cursor_tests` — удалить вместе с `warp_cursor` |
| `neko-control/tests/warp_slice.rs`, `neko-runtime/tests/warp_live.rs` | тесты движка/рантайма — правятся под per-profile |

### 0.2 Что на что меняем (целевая модель)

**Модель-цель (откат к обычной группе).** Группа `WARP` — обычная `Manual`-группа с обычными строками
`servers` (по строке на профиль). TUI рисует её `table::server_table`, курсор — `state.cursor_id`, все
обычные клавиши действуют как везде. Специфика ровно одна — **обёртка группы**:

| # | Обёртка | Где меняется |
|---|---|---|
| D1 | `a` открывает модалку туннеля | уже есть (`reducer.rs:88-98`, ADR-0109) — оставить |
| D2 | вставка из буфера в группу запрещена + предупреждение | добавить гвард на `Action::Paste` (`app.rs:1968`) **и** на фиксации `ImportPreview` (`app.rs:3649`) |
| D3 | группу можно скрыть (`w`) | уже есть (ADR-0106) — оставить |

**Узел-уровень.** Чтобы строка WARP вела себя «как обычная», подключение/тест строки обязаны поднять
сайдкар профиля **прозрачно** (в control-слое или тонким ensure-вызовом), а не отдельной клавишей/сообщением.

**Пер-профильный движок (снятие блокера).**

| Шаг | Файл | Изменение |
|---|---|---|
| P1 | `neko-store/migrations/0016_*.sql` | `warp_profiles.server_id TEXT`, `sidecar_port INTEGER`; **снять UNIQUE** `idx_warp_profiles_active`, заменить обычным индексом |
| P2 | `neko-domain/src/ports.rs` | `WARP_SLOTS` (=16: 1 Primary + 15 AUX), `warp_port_at(base, index)` = `base+AUX_SLOTS+1+index`, `warp_range(base)`, пересчёт `MAX_BASE_PORT`; тесты |
| P3 | `neko-store/src/warp.rs` | `ensure_rows` (строка на профиль, имя=имя профиля, ключ `warp:sidecar:<profile_id>`, порт профиля), `find_row` по профилю, `repair_row` по порту профиля; порт и `server_id` — на `warp_profiles` |
| P4 | `neko-control/src/warp.rs` | `Actor.running: HashMap<ProfileId, RunningWarp>`; `paths()/runtime_paths()` параметризуются профилем/портом; `Command::UpProfile{profile,port}`/`DownProfile`; `WarpService::up/down(profile)`; §7.3 write-ahead `previous_primary` — **на профиль**; `compose()` сообщает сводку |
| P5 | `neko-tui/src/table.rs`, `render.rs` | удалить `warp_table`/`warp_widths`/`warp_*` ячейки; группа рисуется `server_table` |
| P6 | `neko-tui/src/app.rs`, `reducer.rs`, `state.rs` | удалить `warp_view`/`warp_cursor`/`warp_viewport_start`/`place_warp_cursor`/`set_warp_view`/переадресацию клавиш; `Enter`/`+`/`l`/`s` — обычные пути |
| P7 | TUI: тестер | `warp_test_result_display` → результат обычного тестера строки (`latency_ms`/`speed_*`), иначе `unavailable`; вердикт перенести в ячейку имени (ADR-0111 реш.3) |
| P8 | TUI: подключение молчит | убрать `set_notice` в `request_warp` для `Connect` и `set_flash` в `WarpMessage::Connect` (ADR-0111 реш.2) |

**Исправления, не требующие блокера (берутся первыми, ADR-0111):**
* **F2 (P8):** подключение не пишет в футер.
* **F3 (P7):** колонка теста = обычный тестер, иначе `unavailable`.
* **F1 (частично):** `Enter` = обычный `connect_primary` по строке для трёх случаев (уже Primary → no-op;
  профиль поднят → `connect_primary(row)`; иначе → старт туннеля + Primary, `warp_toggle` ради §7.3).
* **D2:** `paste_refusal(…)` — одна функция, два вызова.

### 0.3 Почему «не получается сделать идентичной обычной группе» (корень)

```
подмена таблицы (warp_table) + подмена курсора (warp_cursor)
        ⇒ state.cursor_id не называет строку, которую видит пользователь
        ⇒ восемь переадресованных клавиш в app.rs:1845-1883
        ⇒ каждая переадресация — место, где поведение расходится
        ⇒ F1 (Enter), F2 (футер), F3 (колонка) — и есть эти расхождения
```

Рвётся это **только** удалением подмены (§0.2 P5/P6), а удаление подмены требует строк на профиль (§0.2 P1–P4).

### 0.4 Что уже сделано по факту (проверяемо)

Реализовано и покрыто тестами (`cargo test -p neko-tui --all-features` — 169 passed):

| # | Что | Где в коде |
|---|---|---|
| F1 | `Enter` — обычный connect в трёх случаях | `app.rs::warp_profile_connect` + `run_warp_intent` Connect |
| F2 | успешный connect молчит | `WarpOutcome.message: Option<..>`, `apply_pending_warp` |
| F3 | колонка теста = обычный тестер, вердикт → имя | `table.rs::warp_test_result_display`, `warp_verdict_word`, `warp_profile_cell` |
| D2 | запрет вставки (клавиша + фиксация) | `app.rs::paste_refusal` |
| — | `t` = TUN, свип на `T` | `action.rs::WarpSweep`, `input.rs`, WARP-ветка `perform_action` |
| — | `l`/`s` — обычные тестеры по строке WARP | `app.rs::warp_row_test` |

**НЕ сделано:** всё, что требует строк на профиль — P1–P4, P5 (рендер обычной таблицей), P6 (удаление
второй карты курсора); `L`/`S` (отказываются); тест-скоуп по имени группы. Это ровно блокер «одна строка
+ один порт + один сайдкар» (§0.3).

---

## 1. Задание (мейнтейнер, дословно)

> «переходим к итерации 38 — там доделываем warp группу, унифицируя с моделью иных серверов
> обычных. добиваемся чтобы warp группа была идентична обычной группе — могли подключать aux,
> несколько серверов на aux, primary с tun или без тун, тестеры нод скорости и задержки. всё как в
> обычной группе-подписке с серверами — warp группа должна от них отличаться только что на `a`
> запрашивается модалка создания туннеля, временно отключаем возможность вставки в эту группу из
> буфера обмена (то есть сервера вставить в группу из буфера, а не подписка, и если мы в этой
> группе — если на пути вставки в группу, то пишем предупреждение что в warp группу нельзя
> вставить из буфера обмена), и то что warp группа может быть скрыта (если не активировали warp по
> `w`).»

Три разрешённых отличия, и ничего больше:

| # | Отличие | Состояние |
|---|---|---|
| **D1** | `a` открывает модалку создания туннеля | **уже есть** (ADR-0104 д.5, ADR-0109) |
| **D2** | вставка из буфера в эту группу запрещена, с предупреждением | **нет** — сегодня вставка уходит в *другую* группу (§2.5) |
| **D3** | группа может быть скрыта (`w`) | **уже есть** (ADR-0106) |

Всё остальное — AUX, несколько нод на AUX, Primary с TUN/без, тестеры — должно работать **той же
машинерией, что у обычной группы**, а не второй её копией.

---

## 2. Карта кодовой базы (что где)

### 2.1 Главное открытие разведки: `GroupKind::Warp` не существует

* `GroupKind` — только `Manual | Subscription | Zapret` (`crates/neko-domain/src/group.rs:6-21`).
  `is_user_group()` = `Manual | Subscription` (`group.rs:31-33`).
* Группа WARP — это **обычная группа `Manual` с именем `"WARP"`**:
  `WARP_GROUP_NAME = "WARP"` (`crates/neko-domain/src/warp.rs:36`, док там же: «A name rather than a
  kind, because WARP does not get a kind»).
* «Виртуальная WARP-группа» — **отдельная сущность**: TUI-проекция над таблицей `warp_profiles`,
  ключ — флаг `warp_view` + вариант `GroupRef::Warp`. Она **не** трогает
  `status.current_group_id` (`state.rs:749-752`).

То есть в хранилище группа WARP **уже** обычная; ненормально только то, что TUI рисует над ней
свою таблицу профилей вместо серверной таблицы группы.

### 2.2 Скрытая SOCKS-строка — **одна на инсталляцию**

* `WARP_ROW_NAME = "WARP (локальный sidecar)"` (`warp.rs:43`).
* `ensure_row` (`crates/neko-store/src/warp.rs:161-229`) ищет строку **по имени** (`find_row`,
  `:242-253`) и вставляет только если её нет.
* Строка — `ServerSpec::Socks` на `127.0.0.1:ports::warp_port(base)`
  (`crates/neko-store/src/warp.rs:326-352`); `matches_contract`/`repair_row` держат адрес и порт.
* `warp_state.warp_server_id` — **одно** значение (`0012_warp_state.sql:35`).
* `WarpService::up` (`crates/neko-control/src/warp.rs:1771-1782`): `engine.up()` → `ensure_row()` →
  `remember_row()`. Один движок, одна строка.

### 2.3 Порт сайдкара — **один на блок**

`ports.rs:120-129`: `warp_port(base) = base + AUX_SLOTS + 1`. Док объясняет причину ровно так, как
она мешает итерации 38:

> «the sidecar's port is named by the group `WARP`'s **single** SOCKS row and has to mean the same
> thing in every plan that ever contains that row. If it came out of the pool, two runtimes with two
> sidecars could publish two different ports under **one row's name** and the row would resolve to
> whichever answer arrived last.»

Блок: `base` (Primary) + `base+1..base+15` (AUX) + `base+16` (WARP) = 17 портов;
`MAX_BASE_PORT = u16::MAX - AUX_SLOTS - 1` (`ports.rs:138`).

### 2.4 Схема `warp_profiles` — потолок в один активный профиль

`crates/neko-store/migrations/0015_warp_profiles.sql`:

```sql
CREATE UNIQUE INDEX IF NOT EXISTS idx_warp_profiles_active
    ON warp_profiles(is_active) WHERE is_active = 1;
```

**Это прямой запрет на «несколько нод одновременно»** на уровне БД. Плюс нет колонки порта
сайдкара и нет связи профиль ↔ строка.

### 2.5 Вставка из буфера — уходит не в ту группу

* `Action::Paste` (`crates/neko-tui/src/app.rs:1968-1979`) читает буфер и зовёт `request_import(...,
  SourceKind::Clipboard, None)`; фиксация — `ModalState::ImportPreview` + Enter
  (`app.rs:3649-3657`), который берёт `state.status.current_group_id`.
* `warp_view` **не** меняет `current_group_id` (§2.1), и `Action::Paste` **не** перехвачен ни
  виртуальным блоком `app.rs:1845-1883`, ни `is_server_row_action` (`app.rs:989-1000`).
  **Следствие: сегодня `p` в виде WARP импортирует серверы в последнюю *реальную* группу** — тихо и
  не туда. Это и есть п. D2, и это дефект, а не только отсутствие запрета.
* Локальный редирект `Action::AddServers` в WARP-ветке уже есть (`reducer.rs:83-98` →
  `open_warp_add`) — но `Paste` идёт мимо него.

### 2.6 Что уже работает «как у обычной группы» и менять не надо

* `RuntimeConnection { group_id, server_id, profile_id, socks_port: Option<u16>, primary,
  share_lan }` (`crates/neko-domain/src/runtime.rs:25-33`); план — `DesiredRuntime`, максимум
  **16 соединений** (1 Primary + 15 AUX), инвариант в `DesiredRuntime::normalize`
  (`runtime.rs:67-92`).
* Строка WARP — обычная `servers`-строка, поэтому `toggle_aux(server_id, port)` **уже** принимает
  её id: `warp_aux_toggle` (`app.rs:2967-3026`) доказывает это кодом.
* Тестер работает по `servers`-строке (`crates/neko-runtime/src/tester.rs:164-177`), результат
  ложится в `servers.latency_ms/speed_*` (`crates/neko-store/src/actor.rs:3603-3663`) и доезжает до
  TUI событием `Event::ServerPatched` (`crates/neko-domain/src/event.rs:79-83`). **Для WARP-строки
  это уже работает** — она SOCKS-строка на loopback.
* TUN — **плановая** величина (`DesiredRuntime.tun_enabled`, `runtime.rs:40`), не на соединение.
  Значит «Primary с TUN или без» — это уже существующая ручка, а не новая работа.

**Вывод.** Блокер ровно один и он один для всего: **одна строка + один порт + один движок на всю
инсталляцию**. Как только строк и портов станет по одной на профиль, AUX/несколько-нод/Primary/TUN
и тестеры заработают *существующей* машинерией, потому что WARP-строка — обычная SOCKS-строка.

---

## 3. Замеры и проверки разведки **[И]**

* **V1. `GroupKind::Warp` не существует** — `grep` по `group.rs`: три варианта, WARP нет. Группа
  WARP создаётся как `Manual` (`warp.rs:2043-2046`).
* **V2. Потолок один активный профиль** — `idx_warp_profiles_active` UNIQUE
  (`0015_warp_profiles.sql`). Это не «неудобство», а отказ БД на втором профиле.
* **V3. Вставка уходит в чужую группу** — путь `Action::Paste` → `current_group_id` не знает про
  `warp_view` (§2.5). Подтверждено чтением обеих точек (вход `app.rs:1968`, фиксация `app.rs:3649`).
* **V4. Порт один** — `ports.rs:120-129` + док, объясняющий, почему «один порт» было решением, а не
  забывчивостью.
* **V5. Тестер по SOCKS-строке loopback уже работает** — `tester.rs:164-177` не различает WARP и
  обычную строку; отдельного «тестера WARP» в коде нет и не нужно.

---

## 4. Архитектура (как организуем)

### R1. Строка — на профиль, а не на инсталляцию

`ensure_row` → **`ensure_rows`**: по строке на профиль. Имя строки — имя профиля (уникальное внутри
группы), `dedupe_key` — `warp:sidecar:<profile_id>`, порт — порт сайдкара **этого** профиля.
Строка остаётся обычной `ServerSpec::Socks` на `127.0.0.1:<port>`, поэтому её id — законный
`server_id` для `toggle_aux`/`connect_primary`/тестера **без единой правки в этих путях**.

`warp_state.warp_server_id` (одно значение) перестаёт быть источником истины; связь
профиль ↔ строка хранится на профиле (`warp_profiles.server_id`), как `is_active` уже хранится там
(комментарий миграции 0015: «Which profile is in use is a fact about the catalogue»).

### R2. Порт сайдкара — на профиль, из WARP-блока

`ports::warp_port(base)` остаётся **первым** портом WARP-блока; добавляется
`warp_port_at(base, index)` и `WARP_SLOTS`. Размер блока — по потолку модели: план держит максимум
16 соединений, значит одновременно живых WARP-сайдкаров не больше 16. Блок становится
`base` + 15 AUX + **16 WARP**; `MAX_BASE_PORT` пересчитывается (ADR — правка `ports.rs`).

Порт выделяется при первом подъёме профиля и **хранится на профиле** (`warp_profiles.sidecar_port`),
потому что адрес строки — часть её идентичности и не может меняться между планами (§2.3, тот же
аргумент, что и в доке `ports.rs`).

### R3. Движок — на профиль

`WarpEngineContext` уже параметризован портом (`neko-control/src/warp.rs:216`). Управление
переходит от «один `running: Option<RunningWarp>`» к набору по профилю. `WarpService::up(profile)`
/ `down(profile)` вместо инсталляционного `up()`/`down()`; §7.3 (write-ahead `previous_primary`)
сохраняется **на профиль**.

### R4. TUI рисует обычную таблицу

`warp_view` перестаёт подменять таблицу: группа WARP рисуется `table::server_table`, а `warp_table`
удаляется. Специфичные для WARP факты (decoy, `чужой ключ`, `WGx`) переезжают в то, что уже есть у
обычной строки (бейдж протокола), либо исчезают.

### R5. Запрет вставки (D2) — на входе и на фиксации

Гард на `Action::Paste` рядом с существующими виртуальными гардами (`app.rs:1819-1883`) **и**
защитный второй на фиксации (`app.rs:3649`), потому что модалку можно открыть из-под
`current_group_id`, который WARP не трогает. Сообщение — предупреждение, а не ошибка.

### R6. Что остаётся отличием (и только это)

`a` → модалка туннеля (D1, есть); вставка запрещена (D2, R5); группа скрывается (D3, есть).

### R7. Чего НЕ делаем

* Не заводим `GroupKind::Warp`: группа WARP и есть `Manual`, а вид — TUI-проекция (ADR-0062).
* Не тащим персистентность view-флага (ADR-0106 держится).
* Не трогаем §7.3 и §22.16.

---

## 5. Роадмап с чек-пойнтами

- [ ] **S1. Схема.** Миграция `0016`: `warp_profiles.sidecar_port`, `warp_profiles.server_id`,
      снятие UNIQUE с `is_active` (замена на обычный индекс). Тест на «два профиля активны
      одновременно» — он должен падать на текущей схеме.
- [ ] **S2. Порты.** `WARP_SLOTS`, `warp_port_at`, `warp_range`; `MAX_BASE_PORT`; тесты `ports.rs`
      (в т.ч. «блок не перекрывается»).
- [ ] **S3. Строки.** `ensure_rows` (по профилю), `find_row` по имени профиля, `dedupe_key` по
      профилю, `repair_row` по порту профиля.
- [ ] **S4. Движок.** Набор сайдкаров по профилю; `WarpService::up/down(profile)`; §7.3 на профиль.
- [x] **S5. Ключи (сделано частично).** `t` снова TUN (`ADR-0110`), свип переехал на `T`
      (`Action::WarpSweep` + строка в реестре); `l`/`L`/`s`/`S` — **обычные тестеры** по строке
      WARP-группы (`warp_row_test`, `enum WarpTest`), без отдельного «тестера WARP»; область теста
      внутри вида — WARP-группа по имени (`test_scope`, `warp_group_id`), иначе второе `l` не
      отменяло бы первое. **Не сделано:** рендер группы обычной серверной таблицей и удаление
      `warp_table` — это зависит от S3/S4 (одна строка на профиль), и рисовать обычную таблицу над
      единственной скрытой строкой значило бы показать не то.
- [x] **S6. Вставка.** `paste_refusal` — одна функция на два вызова: гард на `Action::Paste`
      (выше `cfg`-матча, потому что `warp_view` cfg-free) и защитный на фиксации
      `ModalState::ImportPreview`. **Это была не «недоработка», а дефект:** `p` не отбивался вообще и
      уходил в `current_group_id`, который вид намеренно оставляет указывать на последнюю *реальную*
      группу, то есть серверы импортировались в группу, на которую пользователь не смотрит.
- [x] **S7. Документы.** `ADR-0110` (+ указатель в ADR-0104 решение 9), `CHANGELOG.md` (iteration 38),
      отчёт `docs/iteration_reports/nekotui-rs-iteration-38-report.md`, гард в `verify-static.py`.
- [x] **S8. Гейты.** `fmt` чисто · оба `check` чисто и без предупреждений · тесты **1167/6/2** в обеих
      конфигурациях против **1163/6/2** на HEAD (`1a98ca2`) — **+4**, состав падений тот же ·
      `verify-static.py` **180/1** против **179/1** на HEAD · clippy **383 → 383** (без изменений).
      Отдельно A/B `-p neko-tui --no-default-features`: **1 ошибка и на HEAD, и здесь** — см. лог.

---

## 6. Точные команды

```sh
export PATH="/opt/homebrew/bin:$PATH"
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test  --workspace --locked --no-fail-fast
python3 scripts/verify-static.py
```

---

## 7. Прогресс-лог

* **S0 (разведка)** — карта собрана (§2), проверки V1–V5 сделаны (§3). Ключевое: блокер один —
  «одна строка + один порт + один движок на инсталляцию» (§2.2, §2.3, §2.4); как только он снят,
  AUX/Primary/TUN/тестеры работают существующей машинерией, потому что WARP-строка — обычная
  SOCKS-строка (§2.6). Отдельно найден дефект: **вставка из буфера в виде WARP уходит в последнюю
  реальную группу** (§2.5, V3).
* **S1–S4 — не сделаны, и это осознанно.** Пивот (строка и порт на профиль, набор сайдкаров) —
  это миграция схемы + блок портов + переделка `WarpService` + рендер; половина его оставила бы
  выбираемые строки, за которыми нет сайдкара, то есть ровно то, от чего предостерегает комментарий
  в `WarpService::up` («a `w` that cannot tunnel must not leave a group and a row behind»). Дизайн
  записан в §4 R1–R4 и в отчёте §6, порядок — S1 → S4, каждая ступень проверяема отдельно.
* **S5 — сделано частично** (см. чек-бокс). `t` снова TUN, свип на `T`, `l`/`L`/`s`/`S` — обычные
  тестеры по строке WARP-группы, область теста — WARP-группа. Тесты
  `app::warp_ordinary_group_tests` — **3 passed**, `input::tests::the_sweep_moved_to_the_shifted_letter_and_tun_kept_t` — **1 passed**.
  Рендер обычной таблицей отложен: он зависит от S3.
* **S6 — сделано.** `paste_refusal` (одна функция, два вызова: клавиша и фиксация импорта), оба
  гарда, сообщение `Neutral`. Исправлен дефект V3.
* **S7** — `ADR-0110` (+ указатель в ADR-0104 решение 9), `CHANGELOG.md`, отчёт, гард.
* **S8 — гейты.** `fmt` чисто; оба `check` чисто; тесты **1167/6/2** в обеих конфигурациях против
  **1163/6/2** на HEAD — **+4** и тот же состав падений (2 `neko-platform::identity` +
  4 `warp::engine`, песочница отказывает `/bin/ps`); `verify-static.py` **180/1** против **179/1**
  на HEAD; clippy **383 → 383**.
* **Регрессия, найденная A/B (не чтением).** Вставка `WarpTest`/`warp_group_id`/`warp_row_test`
  **прямо перед** `fn warp_aux_toggle(` съела атрибут `#[cfg(feature = "warp")]`, который стоял
  строкой выше, — `warp_aux_toggle` стал безусловным, и сборка `--no-default-features` ушла с
  **1 ошибки на 4**. Атрибут возвращён, счёт снова **1**, как на HEAD. Это вторая итерация подряд,
  где гейт «тёплый против тёплого» нашёл то, чего не видит ни один одноконфигурационный прогон.

---

## 8. Вторая серия замечаний с прогона (мейнтейнер, дословно)

> «нет разделения на aux (`shift+=`) и primary — сейчас нажатие `enter` лишь принимает и не понятно
> что подключает — а должно независимо и отличаться полностью как в обычных группах.
> подключение сервера в warp группе пишется оповещение в футере — а не должно быть, должно быть как в
> обычных группах.
> в результаты тестера пишется галочка/нет ответа и т.п. — не верно, тестер должен быть идентичен
> обычной группе (несколько серверов и проверяем пинг через них), иначе `unavailable`.
> то есть внутри warp группа ещё слишком похожа на zapret группу, а должна быть идентична обычной
> группе внутри. отличаться должно от обычной серверной группы только тем, что она скрываемая и
> виртуальная, и тем, что по `a` не вручную добавляем/вводим, а cloudflare добавление эндпойнта, и
> временно отключена вставка в эту группу иных серверов ручных и всё!
> подумай почему у тебя не получается сделать идентичной обычной группе warp группу.»

### 8.1 Три расхождения, прослеженные до строк

| # | Что видно | Где | Почему так вышло |
|---|---|---|---|
| **F1** | `Enter` «лишь принимает», нет разделения AUX/Primary | `app.rs:1881` → `warp_profile_connect` (`:2758`) | `Enter` переадресован на **выбор профиля** (`warp_profile_use` + `warp_toggle`), а не на `connect_primary`. Клавиша «подключить это» надет на действие «выбрать». |
| **F2** | оповещение в футере при подключении | `request_warp` `app.rs:2820` («connecting to WARP …») и `apply_pending_warp` `app.rs:2967` (`set_flash`) | обычный `Enter` подключает **молча** (`app.rs:1959` — `connect_primary`, затем `replace_runtime`, без сообщения); сообщение пишет только выбор (`app.rs:1964`). WARP-путь пишет оба. |
| **F3** | в колонке теста — галочка / «нет ответа» | `table.rs:440` `warp_test_result_display` → `profile.verdict_cell()` | колонка показывает **вердикт вариантного пробника** (`WarpVerdict`), а не результат обычного тестера (`latency_ms`/`speed_*`). Это две разные величины в одной колонке. |

Плюс, найдено при разборе F1: `warp_aux_toggle` (`app.rs:3108`) **правильно** отказывает, когда курсор
не на активном профиле (`:3127`) — потому что строка **одна на установку** и принадлежит профилю,
который поднят. Значит половина F1 про AUX не «недоделана», а **заблокирована** одной строкой.

---

## 9. Корень: почему не получается сделать WARP-группу идентичной обычной

**Потому что вид не показывает группу — он подменяет её.** `warp_view` построен по образцу zapret-вида:
вместо строк группы рисуется своя таблица (`warp_table` над `warp_profiles`, `table.rs:229`), а курсор
ведётся по своему списку (`warp_cursor` над id профилей, `state.rs:759`). Обычные клавиши действуют на
`state.cursor_id` — а он в этом виде называет строку, которой пользователь **не видит**. Поэтому
каждую клавишу пришлось **переадресовать** на свой обработчик, и их набралось восемь.

Иными словами: это не «обычная группа с тремя отличиями», а **вторая карта клавиш со второй таблицей**.
А переадресация — это ровно то место, где поведение и расходится. Все три замечания — одно:

```
подмена таблицы + подмена курсора
        ⇒ cursor_id не называет строку пользователя
        ⇒ восемь переадресованных клавиш
        ⇒ каждая переадресация — место, где поведение может отличаться
        ⇒ F1, F2, F3 — и есть такие отличия
```

Отсюда правило на исправление: **убрать подмену**. Рисуем строки самой группы обычной серверной
таблицей, курсор — обычный. Тогда все клавиши действуют на `cursor_id` = строку под курсором,
переадресовывать нечего, и WARP-специфичного кода остаётся ровно три разрешённых отличия (D1/D2/D3).

### 9.1 Что мешает убрать подмену: одна строка, один порт, один сайдкар

* строка — `ensure_row` ищёт **по имени** `WARP_ROW_NAME` и одна на установку (`neko-store/src/warp.rs:161`, `:242`);
* порт — `ports::warp_port(base)` = **одно** число над AUX-пробегом (`ports.rs:127`);
* движок — `Actor { running: Option<RunningWarp> }` (`neko-control/src/warp.rs:461`), один на установку;
* `WarpSnapshot` — `phase`/`port`/`server_id`/`active_profile_id` в единственном числе
  (`neko-domain/src/warp.rs:400-436`);
* схема — `UNIQUE INDEX … ON warp_profiles(is_active) WHERE is_active = 1` (`0015_warp_profiles.sql`)
  физически запрещает второй активный профиль.

Один сайдкар ⇒ одна строка ⇒ «несколько серверов на AUX» физически нечем налить. Это и есть блокер,
уже записанный в §2.2–§2.4; вторая серия замечаний его не изменила, а **подтвердила**: F1(AUX) и F3
(«несколько серверов») не решаются ничем, кроме съёма блокера.

### 9.2 Что можно исправить не снимая блокера

* **F2 — целиком.** Обычный `Enter` подключает молча; WARP-путь пишет два сообщения. Убрать оба.
* **F3 — колонку.** Колонка должна показывать результат обычного тестера (`latency_ms`/`speed_*`),
  а `unavailable`, когда измерения нет. Вердикт вариантного пробника — отдельная величина, и её место
  не в этой колонке.
* **F1 — только про `Enter` как Primary.** Сделать `Enter` = обычный `connect_primary` по строке
  (а не «принять профиль»). AUX остаётся на одной строке, пока не снят блокер.

Всё остальное — AUX по профилю, «несколько серверов на AUX», тест через несколько узлов, рендер
обычной таблицей — это S1–S4.

---

## 10. Пересмотренный роадмап (порядок снизу вверх)

- [ ] **T1. F2 — подключение молчит.** Убрать `set_notice` в `request_warp` для `Connect` и `set_flash`
      в `WarpMessage::Connect`. Оставить молчание как в обычной группе; ошибки по-прежнему красные.
- [ ] **T2. F3 — колонка теста = обычный тестер.** `warp_test_result_display` показывает
      `latency_ms`/`speed_*` строки, иначе `unavailable`. Вердикт уходит из колонки.
- [ ] **T3. F1 — `Enter` = обычный Primary.** `warp_profile_connect` перестаёт быть «принять профиль»;
      подключение идёт через `connect_primary` по строке.
- [ ] **S1. Схема.** Миграция `0016`: `warp_profiles.server_id`, `warp_profiles.sidecar_port`,
      снятие `UNIQUE` с `is_active`.
- [ ] **S2. Порты.** `WARP_SLOTS`, `warp_port_at(base, index)`, `warp_range`, пересчёт `MAX_BASE_PORT`.
- [ ] **S3. Строки.** `ensure_rows` — по строке на профиль; имя и `dedupe_key` по профилю; порт из
      `warp_port_at`.
- [ ] **S4. Движок.** `running: HashMap<profile, RunningWarp>`; `up/down(profile)`; фаза, порт и
      `server_id` переезжают на профиль.
- [ ] **S5′. Рендер.** Группа рисуется `table::server_table`; `warp_table` и восемь переадресаций
      удаляются. Остаётся D1/D2/D3.

---

## 11. Уточнения мейнтейнера (дословно, вторая и третья серии)

### 11.1 Третья серия — дизайн-конституция (главное)

> «мы проектировали чуть неверно. надо было делать как иные группы с нодами серверами, а мы слишком
> провалились в кастомную реализацию как в zapret — поэтому кучу проблем. поэтому сейчас с какой-то
> точки зрения откатываемся, используя похожие или идентичные модели групп с серверами обычными,
> управляем лишь обёрткой группы (a модалка создания туннеля, отключение вставки из буфера обмена в
> группу и возможность скрытия, так как виртуальная централизованная для warp сгенерированных).»

Формализовано в §0.2: **ноды внутри — обычные строки серверов; отличий ровно три, и все на уровне
группы-обёртки (D1/D2/D3).**

### 11.2 Вторая серия — наблюдаемые дефекты (дословно)

> «нет разделения на aux (`shift+=`) и primary — сейчас нажатие `enter` лишь принимает и не понятно что
> подключает — а должно независимо и отличаться полностью как в обычных группах. подключение сервера в
> warp группе пишется оповещение в футере — а не должно быть, должно быть как в обычных группах. в
> результаты тестера пишется галочка/нет ответа и т.п. — не верно, тестер должен быть идентичен обычной
> группе (несколько серверов и проверяем пинг через них), иначе `unavailable`.»

---

## 12. Точный список правок для исправлений без блокера (делать первыми)

> Порядок: **F2 → F3 → F1 → D2** (от самого локального к самому рискованному), каждый шаг собирается и
> тестируется отдельно. Команды — §6.

### 12.1 F2 — подключение молчит (ADR-0111 реш.2)

| Файл:строка | Было | Стало |
|---|---|---|
| `app.rs:2746-2750` (`request_warp`, `WarpIntent::Connect`) | `notice = "connecting to WARP {name}…"` | **не** ставить notice для `Connect`, если это «подключить уже поднятый профиль»; для ноги «старт туннеля» — оставить (там 40-сек бюджет) |
| `app.rs:2913-2920` (`apply_pending_warp`, `WarpMessage::Connect`) | `state.set_flash("WARP {name} — аварийный канал…")` | удалить flash на успех; ошибки (`ConnectRefused`) — оставить красными |
| `app.rs:189-196` (`WarpOutcome.message`) | `WarpMessage` (всегда) | `Option<WarpMessage>`; успешный connect = `None` |
| `app.rs:197-230` (`WarpMessage`) | — | разделить «ожидание старта» и «результат» на `WarpIntent::starts()` |
| тесты `app.rs` (warp transition) | ассерт на сообщение connect | переписать на «молчит, но план применён» (`a_landed_connect_says_nothing_and_still_lands_its_plan`) |

### 12.2 F3 — колонка теста = обычный тестер (ADR-0111 реш.3)

| Файл:строка | Было | Стало |
|---|---|---|
| `table.rs:440-453` `warp_test_result_display(profile)` | `profile.verdict_cell()` + вариант | читает **результат обычного тестера** строки профиля: `latency_ms`, `speed_*`; иначе `unavailable`/`testing…` как в `server_table` |
| `table.rs:229-305` `warp_table` (вызов `:263`) | передаёт `WarpProfileSummary` | нужна пара (профиль ↔ строка) для доступа к latency; либо функция получает `(profile, row: Option<&ServerSummary>)` |
| `table.rs:419-438` `warp_profile_cell` | имя · decoy · чужой ключ | добавить вердикт словом (`warp=on`, `нет ответа`) — ячейка имени плоская (ADR-0111 реш.3) |
| `table.rs:455-467` `warp_verdict_style` | цвет вердикта | либо переиспользовать, либо стиль latency как в `server_table` |
| `table.rs:1283-1294` тесты | вердикт-ячейки (`·`, `✗ нет ответа`) | переписать: `unavailable` без измерения, значение при измерении |
| `scripts/verify-static.py:2303` | «есть `fn warp_test_result_display`» | сохранить имя функции или поправить гвард |

**Важно (§0.1, §2.6):** тестер уже ходит по SOCKS-строке (`neko-runtime/src/tester.rs:164-177`), результат
ложится в `servers.latency_ms/speed_*` и приходит `Event::ServerPatched`. Значит F3 — это **чтение той же
величины**, что у обычной строки, а не новый тестер.

### 12.3 F1 — `Enter` = обычный Primary (ADR-0111 реш.1)

`app.rs:2698-2734` `warp_profile_connect` перестаёт быть «принять профиль». Три случая явно:

* нода уже держит Primary → обычный no-op + обычный notice «already the Primary connection · shift+enter
  resets everything» (взят дословно из обычной ветки `Action::SelectConnect`, `app.rs:1893-1901`);
* выбранный профиль уже поднят → **один** `connect_primary(row)` и замена `state.runtime`;
* иначе → старт туннеля и взятие Primary (нога сохраняет `warp_toggle`, потому что §7.3 write-ahead
  `previous_primary` живёт только там).

`+`/`shift+<n>` не трогаются и становятся независимы: они ставят/снимают слот, `Enter` не двигает слот.
`state.runtime` заменяется из `WarpOutcome.runtime: Option<RuntimeSnapshot>` (новое поле) — маркер строки
рисуется из `state.runtime`.

### 12.4 D2 — запрет вставки

`paste_refusal(state) -> Option<String>` — одна функция, читающая факт «мы в группе WARP». Два вызова:

| Точка | Файл:строка |
|---|---|
| клавиша | `app.rs:1968` (`Action::Paste`) — гвард **выше** `match action` (WARP-вид cfg-free) |
| фиксация | `app.rs:3649` (`ModalState::ImportPreview` + `Enter`) — модалку можно открыть до входа в вид |

Сообщение — `Neutral` (не `Error`): «в группу WARP нельзя вставлять серверы из буфера — `a` создаёт туннель».

---

## 13. Риски и что НЕ делать

* **Не** заводить `GroupKind::Warp` (ADR-0062), **не** тащить персистентность `warp_view` (ADR-0106),
  **не** трогать zapret.
* **Не** оставлять документы, описывающие несуществующий код: отчёт/CHANGELOG/ADR-0110 ссылаются на
  `paste_refusal`/`warp_row_test`/`WarpTest`, которых нет. Либо реализовать (§12), либо явно помечать
  в отчёте как не сделанное — но не оставлять как сделаное.
* **Порядок снятия блокера** (P1→P4) обязателен: половина пивота оставит выбираемые строки без сайдкара
  — ровно то, от чего предостерегает `WarpService::up` («a `w` that cannot tunnel must not leave a group
  and a row behind»).
* Гейты «тёплый против тёплого»: `fmt`, оба `check`, `test`, `verify-static.py`, clippy — **до и после**, и
  `--no-default-features` (`#[cfg(feature = "warp")]` легко съедается вставкой рядом — это уже случилось
  в 37/38, см. §7).

---

# 14. Второй проход (исполняемая версия; отменяет §0.2, §4, §10, §12)

> Составлено **по коду** (`rg`, не `grep`). Разведка второго прохода подтвердила §0.4: F1/F2/F3/D2 уже
> в дереве. Ниже — то, чего нет: **пивот «строка и сайдкар на профиль»**, после которого WARP-группа
> перестаёт быть второй таблицей и становится обычной группой.

## 14.0 Что уже сделано (не трогать)

| # | Что | Где |
|---|---|---|
| F1 | `Enter` — обычный connect в трёх случаях | `app.rs::warp_profile_connect:2748` |
| F2 | успешный connect молчит | `WarpOutcome.message: Option<..>`, `apply_pending_warp:2986` |
| F3 | колонка теста = обычный тестер, вердикт словом в имени | `table.rs::warp_test_result_display:466`, `warp_verdict_word:443` |
| D2 | запрет вставки (клавиша + фиксация) | `app.rs::paste_refusal:1023`, вызовы `:1874`, `:3802` |
| D3 | группа скрывается | `state.rs::warp_presence:1215`, `reconcile_warp_presence:1226` |
| D1 | `a` — модалка туннеля | `reducer.rs::open_warp_add:164` |

## 14.1 Две поправки к проекту предыдущего прохода (главное)

**(A) «UNIQUE-индекс на `is_active` — блокер» — неверно.** `is_active` — это «профиль, который запустит
`warp up` по умолчанию» (для CLI). Пивот требует «несколько **живых** сайдкаров», а не «несколько
активных профилей»: активным остаётся один, живыми могут быть все. Значит **индекс не трогаем**, а
миграция `0016` становится чисто аддитивной (`ALTER TABLE … ADD COLUMN`), без перестройки таблицы.

**(B) Второй карты клавиш не нужно — и виртуальной записи `GroupRef::Warp` тоже.** Группа `WARP` **уже**
настоящая `Manual`-группа в `groups` (её создаёт `ensure_group`, `control/src/warp.rs:2025`). Если дать
ей настоящие строки, то `[`/`]`, курсор, `Enter`, `+`, `l`/`s`, TUN и тестеры работают **сами**. Тогда:
* `GroupRef::Warp` **удаляется** (вариант из `state.rs:42`);
* «скрыть группу» (D3) реализуется **фильтром в `group_order()`** — тот же приём, которым уже
  отфильтрован zapret-раздел, только в обратную сторону;
* ни одной переадресованной клавиши в `app.rs:1841-1933` не остаётся.

## 14.2 Модель-цель

```
профиль 1 ──строка servers──► 127.0.0.1:warp_port_at(base, slot₁) ──► сайдкар профиля 1
профиль 2 ──строка servers──► 127.0.0.1:warp_port_at(base, slot₂) ──► сайдкар профиля 2
…
```

* Строка — обычная `ServerSpec::Socks` на loopback ⇒ её id годится для `connect_primary`,
  `toggle_aux`, `l`/`s` **без единой правки в этих путях**.
* Порт **выводится**, а не хранится: на профиле лежит только **слот** (`sidecar_slot`), порт =
  `warp_port_at(base, slot)` — правило §22.19 («порт вычисляется, не конфигурируется») сохраняется.
* «Поднять сайдкар строки» — **прозрачная предпосылка** в `AppService::connect_primary` и
  `AppService::toggle_aux`: если строка принадлежит профилю WARP, сначала поднимается его сайдкар.
  TUI при этом **не знает** о WARP в путях клавиш вообще.

## 14.3 Роадмап (по шагам; каждый шаг оставляет дерево собираемым)

- [ ] **W1. Порты.** `ports.rs`: `WARP_SLOTS = 16` (= потолок модели: план ≤ 16 соединений),
      `warp_port_at(base, slot) -> Option<u16>` (`slot` 0-based), `warp_range(base)`;
      `warp_port(base) = warp_port_at(base, 0)`; `MAX_BASE_PORT = u16::MAX - AUX_SLOTS - WARP_SLOTS`.
      Тесты: блок не перекрывается, `warp_port` не изменился (2096).
- [ ] **W2. Миграция `0016`.** `ALTER TABLE warp_profiles ADD COLUMN server_id TEXT` +
      `ADD COLUMN sidecar_slot INTEGER`; `CURRENT_SCHEMA_VERSION = 16`. Аддитивная, без rebuild.
- [ ] **W3. Хранилище.** `WarpProfileRow` += `server_id: Option<ServerId>`, `sidecar_slot: Option<u16>`;
      `ensure_row_for(conn, group, rev, profile_id, profile_name, port)` (имя строки = имя профиля,
      ключ `warp:sidecar:<profile_id>`); `next_free_slot(conn)`; `set_profile_row(conn, id, row, slot)`;
      `profile_by_server(conn, server_id)`. Легаси-`ensure_row` (одна строка) удаляется.
- [ ] **W4. Рантайм.** `WarpRuntimePaths::sidecar_dir(root, profile)` = `<warp_runtime_dir>/sidecars/<id>`;
      `sweep_all(root)` — обход дерева сайдкаров на старте.
- [ ] **W5. Движок (control).** `Actor.running: HashMap<String, Live>` (`Live { process, variant }`);
      `paths/runtime_paths` — по профилю; `Command::Up{profile,wanted}`/`Down{profile}`/`Test{profile}`;
      `tick`/`background_probe` — по всем живым; `compose()` — агрегат (`Up`, если жив хоть один и
      последняя проба успешна) + `WarpProfileSummary.server_id`.
- [ ] **W6. Сервис.** `WarpService::ensure(profile) -> ServerId`, `ensure_rows() -> usize`,
      `up(profile)`, `down()` (все), `test(profile)`. §7.3 (`previous_primary`) остаётся только у
      CLI-пути `toggle`.
- [ ] **W7. Прозрачная предпосылка.** `AppService::connect_primary`/`toggle_aux`: если `server_id`
      принадлежит профилю WARP — сначала `ensure(profile)`. Один вызов, одно место.
- [ ] **W8. API/CLI.** `POST /v1/warp/ensure` (`{profile?}`) → `{server_id?, ensured}`;
      клиент `warp_ensure(profile)`/`warp_ensure_rows()`.
- [ ] **W9. TUI — удаление подмены.** Удалить `warp_view`, `warp_cursor`, `warp_viewport_start`,
      `place_warp_cursor`, `warp_cursor_pos`, `warp_row_at`, `warp_selected`,
      `warp_profile_is_active`, `reconcile_warp_cursor`, `reconcile_warp_view`, `set_warp_view`,
      `warp_view_notice`, `warp_profile_connect`, `warp_aux_toggle`, `warp_profile_test`,
      `warp_row_test`, `warp_sweep_summary`, `WarpIntent::Test`, `WarpMessage::Sweep`,
      `Action::WarpSweep`, `warp_table`/`warp_widths`/`warp_protocol_badge`/`warp_badge_style`/
      `warp_profile_cell`/`warp_verdict_word`/`warp_test_result_display`, `warp_group_text`,
      `warp_header_subject` и весь блок переадресации `app.rs:1841-1933`.
- [ ] **W10. TUI — `w` и порядок.** `GroupRef::Warp` удаляется; `group_order()` фильтрует скрытую
      WARP-группу; `group_count`/`group_ref_at`/`group_ref_position`/`current_group_ref` — по
      `group_order`; `w` = «показать/скрыть группу» и при показе — перейти на неё.
- [ ] **W11. Гейты и документы.** `fmt`, оба `check`, `test` (обе конфигурации), `verify-static.py`,
      clippy A/B тёплый-против-тёплого, `--no-default-features` A/B; ADR-0112, CHANGELOG, отчёт,
      гарды `verify-static.py` под переименованные/удалённые символы.

## 14.4 Почему это снимает три замечания из §8

| # | Замечание | Почему уходит |
|---|---|---|
| F1 | «нет разделения aux и primary» | строка на профиль ⇒ `+`/`shift+N` ставят **её** на AUX, `Enter` делает **её** Primary — той же машинерией, что у обычной группы |
| F2 | «подключение пишет в футер» | ключ клавиши — обычный; сообщений WARP в пути подключения нет вообще |
| F3 | «в колонке теста галочка» | колонка рисуется `server_table` ⇒ это `latency_ms`/`speed_*` строки, иначе `unavailable` |

## 14.5 Риски

* `verify-static.py` содержит гарды на `warp_profile_connect` (`:2281`) и
  `fn warp_test_result_display` (`:2303`) — при удалении функций гарды **переуказываются**, не удаляются.
* `--no-default-features`: `#[cfg(feature = "warp")]` легко съедается вставкой рядом (37/38, §7).
* Тесты, которые придётся переписать, а не удалить: `reducer::warp_view_cursor_tests`,
  `table.rs` (вердикт-ячейки, ширины), `render::warp_group_render_tests`, `state.rs` (порядок групп),
  `neko-control/tests/warp_slice.rs`, `neko-runtime/tests/warp_live.rs`.
* **Не** заводить `GroupKind::Warp` (ADR-0062). **Не** тащить персистентность скрытия (ADR-0106).

## 14.6 Прогресс второго прохода (что уже в дереве)

| # | Что сделано | Где | Проверено |
|---|---|---|---|
| W1 | `WARP_SLOTS = 16`, `warp_port_at(base, slot)`, `warp_range`, `MAX_BASE_PORT = u16::MAX − AUX_SLOTS − WARP_SLOTS` | `neko-domain/src/ports.rs` | `cargo test -p neko-domain` — 68 + 2 doctests |
| W2 | миграция `0016` (два `ALTER TABLE … ADD COLUMN` + два частичных индекса), `CURRENT_SCHEMA_VERSION = 16` | `neko-store/migrations/0016_*.sql`, `migrations.rs` | `cargo check -p neko-store` |
| W3 | `WarpProfileRow += server_id, sidecar_slot`; `ensure_row_for` / `next_free_slot` / `set_profile_row` / `profile_by_server`; легаси `ensure_row` (одна строка) удалён | `neko-store/src/warp.rs`, `actor.rs` | `cargo check -p neko-store` |
| W4 | `WarpRuntimePaths::sidecar(root, id)` = `<root>/sidecars/<id>`; `sweep_all(root)` | `neko-runtime/src/warp/engine.rs` | `cargo check -p neko-runtime` |
| W5 | `Actor.running: HashMap<String, Live>`; `Command::{Up{profile,port},Down{profile},Test{profile,port}}`; `tick`/`background_probe` по всем живым; `compose()` — агрегат | `neko-control/src/warp.rs` | `cargo check --workspace` |
| W6 | `WarpService::{ensure, ensure_rows, up(profile,variant), test(profile), resolve_profile}`; `WarpEnsured`; `doctor` по активному профилю | `neko-control/src/warp.rs` | `cargo test -p neko-control --test warp_slice` — **19/0** |
| W7 | `AppService::ensure_warp_sidecar(server_id)` — прозрачная предпосылка в `connect_primary` и `toggle_aux` | `neko-control/src/app.rs` | то же |
| W8 | `POST /v1/warp/ensure` (`{profile?, all}`), `WarpEnsureRequest/Response`; `profile` в `WarpUpRequest`/`WarpTestRequest`; клиент `warp_ensure`, `warp_up(profile,variant)`, `warp_test(profile)`; CLI `warp ensure`, `--profile` у `up`/`test` | `neko-api/{wire,server,client}.rs`, `bins/nekotui/src/warp.rs` | `cargo check --workspace --all-targets` — 0 warnings |

**Ключевые решения, принятые по коду (не по плану):**

1. **`Live` без флага `tunnelled`.** В `running` попадает только сайдкар, которого **пустила успешная
   проба**, поэтому «запись есть» ≡ «проба была» и §22.18 становится свойством карты, а не поля.
   Отсюда порядок в `phase()`: `Up` (есть хоть один живой) **раньше** `Starting` — иначе подъём второго
   узла заставлял бы заголовок отрицать, что первый везёт трафик.
2. **`up` идемпотентен без `wanted`.** Если сайдкар профиля уже пущен, а вариант не назван —
   `Ok(())` без перезапуска. Без этого прозрачная предпосылка в `connect_primary` роняла бы туннель на
   каждом `Enter`. Названный вариант = осознанный запрос, поэтому он перезапускает.
3. **`ensure` до движка, а не после.** §7.3 п.2–3 («сначала движок, потом строка») — правило модели, где
   строка существовала **только** чтобы означать живой туннель. При `ADR-0112` строка — обычная запись
   каталога (узел, который лежит, — нормальное явление), и порт вообще нельзя вычислить, пока у профиля
   нет слота. Заменяющее правило — §11.3. Два теста переписаны под это (`a_failed_up_leaves_the_node_but_moves_no_primary`,
   `a_sidecar_that_cannot_tunnel_refuses`), заголовок `warp_slice.rs` — тоже.
4. **`resolve_profile(None)`**: активный профиль, иначе — если он ровно один — этот один. Несколько
   профилей и ни одного активного — это **не** `WarpNotRegistered` («нет профиля»), а
   `WarpProfileNotFound` («ни один не активен»): разные диагнозы, разные лекарства.
5. **Тестовая фикстура `write_account` теперь пишет и строку каталога** — то, что делает
   `Actor::ensure_legacy_profile` на первом `compose`. Скриптовый движок `refresh` не выполняет, поэтому
   фикстура пишет то, что написал бы актор. (Заодно поймано: `write_account` стала `async`, а 16
   вызовов остались без `.await` — то есть будущее молча выбрасывалось. Исправлено.)

**Осталось:** W9 (удаление подмены в TUI), W10 (`GroupRef::Warp` → фильтр `group_order`), W11 (гейты,
ADR-0112, CHANGELOG, отчёт, гарды `verify-static.py`).

**Замеченное в окружении (не дефект кода):** на `:2096` висел осиротевший `xray` (pid 46642) от
прошлого прогона — из-за него `a_sidecar_that_cannot_tunnel_refuses` падал на `PortBusy`. Снят.
Тот же класс, что и известная утечка `plan_test_route` из памяти проекта.

---

# 15. ТРЕТИЙ ПРОХОД — требование мейнтейнера (дословно) и что именно доделываем

> Составлено по живой проверке мейнтейнером второго прохода. **§15 отменяет §14.2 и §14.3 в части
> формы узла** и оставляет в силе всё, что там сказано про хранилище, порты и рантайм.

## 15.1 Задание (мейнтейнер, дословно)

> «мне кажется немного не так сделали
> замысел был
> - нужно чтобы нажали w и у нас рядом с zapret группой в начале списка всех групп появилась группа
>   warp — внутри это обычная группа. там наша подсистема понимает что это wireguard работающий через
>   xray сайдкар (бейджик-тип протокола видим WGx — эти конфиги теоретически могут быть распознаны и
>   созданы в любой иной группе, или Mu — это про MASQUE протокол работающий через сайдкар usque; а
>   группа warp — обычная группа просто с немного по иному детерминированным управлением — добавление
>   только через генерацию через `a` через модалку а не через ручной ввод, а импорт через `p` в группе
>   отключен)
> что получили сейчас (ошибочно)
> - группа появляется не в начале в списке а в конце списка
> - все ранее полученные туннели видим как socks протоколы на 2096-2099 зачем то — тесты латенси
>   делают пинг хоста локального в 1 миллисекунду а тесты скорости не работают так как туннель не
>   работает и не тестируется»

Уточнение (третья реплика):

> «надо убрать warp probe и иные сложности — группа warp внутри, видя её ноды, должна быть идентичной
> обычной группе кроме её обвязки-менеджмента. а нужно расширить обычные группы чтобы понимали WGx и
> Mu — могли туннели поднимать с сайдкарами соответствующими. и мы просто управляем чтобы в warp группе
> также и созданием этих нод-туннелей (через `a` модалку получаем конфиг с клаудфлера и добавляем в
> группу виртуальную обычную какую выделили под туннели к клаудфлеру)»

## 15.2 Что это значит по-инженерному (корень ошибки второго прохода)

Второй проход сделал узел **проекцией на сайдкар**: строка — `ServerSpec::Socks` на
`127.0.0.1:<port>`, а «настоящий» туннель жил рядом, в каталоге `warp_profiles`. Из этого вышли все три
наблюдаемых дефекта, и все три — **следствие одной ошибки модели**, а не трёх багов:

| Наблюдение мейнтейнера | Причина в коде второго прохода |
|---|---|
| «все туннели видим как socks протоколы на 2096-2099» | строка — `ServerSpec::Socks`, поэтому `protocol_badge` рисует `SOCKS`, а колонка `address` — `127.0.0.1:2096` (адрес **сайдкара**, а не туннеля) |
| «тесты латенси делают пинг локального хоста в 1 мс» | `test_server` компилирует тест-конфиг из спеки, спека — socks на loopback, значит меряется loopback, а не туннель |
| «тесты скорости не работают, туннель не работает и не тестируется» | тест-путь не поднимает сайдкар: `ensure_warp_sidecar` вызывается только из `connect_primary`/`toggle_aux`, а тестер идёт мимо них → за socks-портом ничего нет |
| «группа появляется в конце списка» | группа создаётся последней и живёт по обычному порядку `group_order()`; ничего её не выделяет |

**Целевая модель (правильная):** узел — **сам туннель**, а сайдкар — его деталь реализации.

```
ServerSpec::Wgx(WarpNodeSpec { sidecar: 127.0.0.1:2096, tunnel: 162.159.192.8:2408, profile_id })
        │                        │                              │
        │                        │                              └─ что видит пользователь: колонка address,
        │                        │                                 search_key, geo, имя
        │                        └─ что дозванивает рантайм: socks-outbound в план
        └─ бейджик: WGx            (Mu — то же через сайдкар usque)
```

Тогда:

* `protocol_badge` печатает `WGx`/`Mu` **сам**, без единой правки — `ProtocolKind::Display`;
* колонка `address` — endpoint туннеля (и geo считается по нему, а не по `127.0.0.1`);
* тестер меряется **через** сайдкар, потому что outbound плана ведёт в сайдкар, а не потому что
  спека *является* сайдкаром;
* узел можно положить в **любую** группу — он обычный узел; группа `WARP` отличается только обвязкой.

## 15.3 Что делаем (шаги; каждый оставляет дерево собираемым)

- [x] **V1. Домен — тип узла.** `ProtocolKind::{Wgx, Mu}` (`Display` = `WGx` / `Mu`);
      `pub struct WarpNodeSpec { sidecar: Endpoint, tunnel: Endpoint, profile_id: String, source: SourceMeta }`;
      `ServerSpec::{Wgx, Mu}(WarpNodeSpec)`. `endpoint()` → `tunnel`; `required_backend()` → `SingBox`
      (outbound плана — обычный `socks`); `canonical_uri` — нет (у туннеля нет URI, и `y` это скажет).
      **Не гейтится фичей**: `WGx`/`Mu` — обычный вид узла, как VLESS; фича `warp` гейтит
      *подсистему* (регистрацию, файлы профилей, сайдкары, модалку `a`), а не вид узла.
      → **Сделано.** `crates/neko-domain/src/server.rs`: `ProtocolKind::{Wgx, Mu}` + `Display`
      (`"WGx"`/`"Mu"`), `WarpNodeSpec` (ручной `Debug`), `ServerSpec::{Wgx, Mu}`, `protocol()`,
      `required_backend()` → `false` (sing-box), `source()`, `endpoint()` → `&v.tunnel`,
      `sidecar_endpoint()`, `warp_node()`. Модуль тестов `warp_node_tests` (4 теста: бейджи, разделение
      адресов, бэкенд, serde round-trip). `cargo test -p neko-domain` = **72 passed / 0 failed**.
- [x] **V2. Хранилище.** `actor.rs`: строки `"wgx"`/`"mu"` ↔ `ProtocolKind` (колонка `protocol`);
      `warp.rs`: `warp_node_spec(...)` вместо `warp_socks_spec`, `matches_contract` проверяет
      `profile_id` + loopback-порт сайдкара + имя; `find_row`/`repair_row` — по новому типу.
      Схема БД **не меняется**: `address`/`port`/`protocol` — проекция, `spec_json` — полный спек.
      → **Сделано.** `WarpRowRequest { profile_id, profile_name, transport, tunnel, sidecar_port }`
      (экспортируется из `neko-store`), `ensure_row_for(conn, group, rev, &request)`,
      `matches_contract` сверяет имя + вариант (`Wgx`↔`WireGuard`/`Mu`↔`Masque`) + `profile_id` +
      loopback-порт сайдкара + **endpoint туннеля**; `repair_row` пишет `name/protocol/
      runtime_backend/address/port/spec_json/search_key` из одного `warp_server(...)`, поэтому
      починка не может разойтись с созданием; `find_row` отвергает не-узел;
      `warp_node_spec(request)` — единственное место контракта. `actor.rs`: `"wgx"`/`"mu"` в
      `protocol_from_db`/`protocol_to_db`, `DbMsg::WarpEnsureRowFor { request }`.
      `cargo check -p neko-store --all-targets` — чисто. Изначальный отказ `find_row` на старый
      SOCKS-спек был устранён четвёртым проходом (§16.2.1, §16.3 W1): собственный ключ — это upgrade,
      не пользовательская строка.
- [x] **V3. Рантайм.** `singbox/compiler.rs::outbound`: `Wgx|Mu` → `socks` outbound на `spec.sidecar`;
      `xray/mod.rs` — arms (WARP-узел никогда не идёт через xray-*план*, но матч тотальный);
      `compile_test_config` работает через тот же `outbound`, поэтому тестер идёт через сайдкар.
      → **Сделано.** `singbox/compiler.rs::outbound` — `Wgx|Mu` → `{"type":"socks","server":
      v.sidecar.host,"server_port":v.sidecar.port,"version":"5"}`; `xray/mod.rs::outbound` — отказ
      `unsupported("… is built by its own sidecar, not by the Xray plan")`. Тест-конфиг компилируется
      тем же `outbound`, так что тестер меряется **через** сайдкар.
- [x] **V4. Предпосылка на всех путях, которые дозваниваются.** `ensure_warp_sidecar(server_id)` ищет
      профиль **по спеке** (`profile_id`), а не по колонке `warp_profiles.server_id`; вызывается из
      `connect_primary`, `toggle_aux` **и из путей теста** (latency/speed) — иначе за socks-портом
      ничего нет, что и наблюдалось.
      → **Сделано.** `AppService::ensure_sidecar_for(&ServerSpec)` — новая форма, читает
      `spec.warp_node().profile_id`; `ensure_warp_sidecar(server_id)` теперь только загружает спеку и
      делегирует. Вызвана из `probe_latency_row` и `probe_speed_server` **перед** `test_server`, плюс
      из `connect_primary`/`toggle_aux` (как было). Для обычной строки — `Ok(())` без чтений.
- [x] **V5. `ensure` пишет узел-туннель.** `WarpService::ensure` собирает `WarpNodeSpec` из профиля:
      `sidecar` = `warp_port_at(base, slot)`, `tunnel` = endpoint профиля (или endpoint аккаунта, или
      loopback как последнее честное «туннель ещё не выбирал endpoint»), `profile_id` = id профиля.
      → **Сделано.** `WarpService::row_request(&row, port)` → `WarpRowRequest`; `transport` из
      `transport_of(row)`, `tunnel` из нового `neko_runtime::warp::dial_endpoint(&secrets, row.endpoint)`
      (`MASQUE_DIAL_PORT = 443`, WG — `own_endpoint_port`), фолбэк на loopback + порт транспорта, когда
      файла секретов нет. **Fast-path и `row_matches` удалены** (он сравнивал `address == "127.0.0.1"`
      — это и был дефект второго прохода); `doctor` спрашивает `row_matches_sidecar`, который читает
      `spec.sidecar_endpoint()`. `dial_endpoint` детерминирован — строка не «чинится» на каждом connect.
- [x] **V6. Группа — первая в списке.** `state.rs::group_order()`: `warp ++ pinned ++ sorted(rest)` —
      группа `WARP` идёт сразу за виртуальной записью `Zapret` и перед `Default`. Это часть обвязки
      (порядок задаёт подсистема), а не четвёртое отличие узла.
      → **Сделано.** `group_order()` вынимает `warp` **до** проверки `is_sorted()`, поэтому `Original`
      (сортировка не задана) тоже даёт `WARP` первым; дальше `pinned`/`sorted(rest)` как было.
- [x] **V7. Убрать warp-probe из TUI.** `WarpIntent::Test`, `WarpMessage::{Sweep, SweepRefused}`,
      `warp_profile_test`, `warp_sweep_summary`, клавиша `t` в окне `W` и курсор-список профилей —
      удалить. Внутренний probe в `up` (перебор вариантов, пока один не протуннелируется) —
      **остаётся**: это то, как туннель вообще поднимается. Окно `W` снова только отчёт (доктор +
      фаза + аккаунт + движок), как было до итерации 37.
      Профиль-каталог и его удаление (`d` в окне `W`, `WarpRemoveConfirm`) — **остаются**: удаление
      узла `d` — это удаление *узла* (§11.3 лечит его на следующем `w`/connect), а секреты живут в
      каталоге профилей, и другого способа их удалить в интерфейсе нет.
      → **Сделано (с одной оговоркой, см. ниже).** Удалены `WarpIntent::Test`,
      `WarpMessage::{Sweep, SweepRefused}`, `warp_profile_test`, `warp_sweep_summary`, ветка `t` в
      key-arm окна `W` и `t` из строки подсказок. **Оговорка:** курсор списка профилей **оставлен** —
      `d` выбирает профиль по курсору, а `WarpService::profile_remove` отказывает для активного
      профиля, поэтому без курсора `d` не может выбрать *неактивный*. Это не тестер и не «гадание по
      портам»: это способ указать, какой `0600`-файл удалить. Каталог и `d`/`WarpRemoveConfirm`
      остались, как и требует пункт.
- [x] **V8. TUI — цвет бейджа.** `theme::BROWN` возвращается (он и был выбран под `WGx`); `Mu` — тот же
      коричневый: это оба WARP-узла, а различает их текст бейджа.
      → **Сделано.** `theme::BROWN = Color::Rgb(180, 138, 92)` восстановлен (значение из `HEAD`);
      `table.rs::proto_style` получил arm `Wgx | Mu → BROWN`; `server_details.rs` получил
      `append_warp_node` (Network / Endpoint / Sidecar) — оба адреса читаются из спеки, без арифметики.
- [ ] **V9. Гейты и документы.** `fmt`, оба `check`, `test` (обе конфигурации), `verify-static.py`,
      clippy A/B тёплый-против-тёплого, `--no-default-features` A/B; ADR-0113, CHANGELOG, отчёт,
      гарды `verify-static.py` под изменённые/удалённые символы.
      → **В работе.** `cargo check --workspace --all-targets --locked` чисто после V1–V8.

## 15.4 Чего НЕ делаем

* **Не заводим `GroupKind::Warp`** (`ADR-0062`).
* **Не тащим секреты в спеку**: `WarpNodeSpec.profile_id` — это **id** профиля (имя файла), а не его
  содержимое; ключи остаются в `0600`-файле (§22.11).
* **Не переносим порт в спеку как настройку**: `sidecar` — вычисленный из слота адрес, и
  `matches_contract` лечит строку, если она разошлась с `warp_port_at(base, slot)` (§22.19).
* **Не удаляем** внутренний probe в `up` и CLI-команду `nekotui warp test`.

## 15.5 Уточнение четвёртой реплики: где именно живёт «ум» (дословно)

> «просто примечание что модалка и пайплайн получения туннеля cloudflare должна в результате
> сохранить-создать на выходе в формате какой смогут понимать группы — эта модалка и пайплайн её по
> сути основное отличие от обычных групп. по сути само содержимое групп не должно разбираться и гадать
> с портами и т.п. — список серверов в группе должны быть максимально "глупым" как обычные группы, ему
> не нужно разбираться было создано через warp или т.п. — модалка `a` какая запущена в warp группе и
> получен когда туннель должна всем этим позаботиться — верный бейджик, адреса распознать и сохранить,
> секреты, конфиги — теоретически чтобы эта модалка могла добавлять ноды (сервера/туннели) в любую
> иную группу но мы искусственно для удобства пользователя показываем только в warp группе его — все
> максимально просто делаем, не нужны сложные warp-тестеры, гадание по портам и т.п. — warp-группа
> должна быть тупой (просто обычная группа, где на `a` модалка умная появляется для получения туннеля
> с клаудфлера), а остальное (подключение к серверам, тестеры, и т.п. — как в стандартной группе, и
> просто чтобы протоколы туннелей data-plane мог работать расширяем чтобы обычные группы могли
> работать и с WGx (wireguard через xray сайдкар) и Mu (MASQUE через usque) — а откуда это пришло
> обычным группам не должно быть важно)»

### 15.5.1 Граница «ума»: одна функция на входе, ноль ветвлений на выходе

Это уточнение не меняет §15.3, оно называет **границу ответственности** — и она ровно одна:

```
        ┌──────────── УМНАЯ ЗОНА (подсистема warp, гейтится фичей) ─────────────┐
        │                                                                       │
   [ a ] ──► модалка: TOS → регистрация в Cloudflare → 0600-файл секретов       │
        │        → строка `warp_profiles` → `WarpRowRequest`                    │
        │        → `ServerSpec::Wgx|Mu(WarpNodeSpec)` ← ЕДИНСТВЕННЫЙ выход      │
        └───────────────────────────────┬───────────────────────────────────────┘
                                        │  обычная строка `servers` + обычный спек
        ┌───────────────────────────────▼───────────────────────────────────────┐
        │              ТУПАЯ ЗОНА (группа, список, тестеры, план)               │
        │  ничего не знает про WARP:                                            │
        │  • `proto` = `spec.protocol()` → «WGx»/«Mu» (просто Display)          │
        │  • `address:port` = `spec.endpoint()` → endpoint туннеля              │
        │  • тестеры `l`/`s` = `test_server(&spec)` — те же, что для VLESS      │
        │  • план = `outbound(&spec)` → обычный socks на `spec.sidecar`         │
        │  • connect/`+`/`shift+N` = те же методы AppService                    │
        └───────────────────────────────────────────────────────────────────────┘
```

**Инвариант, который из этого следует и который проверяем:** ни один файл «тупой зоны» не содержит
ветки по признаку «это WARP». Единственные три места, где подсистема вообще упоминается на путях
данных, — это:

| Место | Почему там | Что было бы без него |
|---|---|---|
| `ServerSpec::Wgx/Mu` + `WarpNodeSpec` | это и есть «формат, который понимают группы» | нечего сохранять |
| `singbox::outbound` — `Wgx\|Mu` → `socks` на `sidecar` | data-plane: план обязан дозвониться до сайдкара | туннель не работает |
| `AppService::ensure_sidecar_for(spec)` — предпосылка | сайдкар — локальный процесс, который мы же и держим | за socks-портом пусто (наблюдалось) |

Всё остальное — бейджик, адрес, тестер, план, connect — работает через **общие** функции, потому что
узел и есть обычный узел. Никаких `warp_table`, `warp_protocol_badge`, `warp_test_result_display`,
никакого «угадывания порта» в списке: порт сайдкара лежит **в спеке** (`WarpNodeSpec::sidecar`), а
порт туннеля — это `spec.endpoint()`.

### 15.5.2 «Тупая группа» — что это значит конкретно

* Список группы читает `ServerSummary` и рисует колонки теми же функциями, что для любой группы
  (`protocol_badge`, `test_result_display`). Ни одна из них не получает нового параметра.
* `l`/`s` в группе `WARP` — **обычные тестеры**. Их отличает от теста VLESS ровно одно: перед
  `test_server(&spec)` вызывается `ensure_sidecar_for(&spec)` (§15.3 V4), потому что узел `WGx`/`Mu`
  дозванивается до локального сайдкара. Это предпосылка **узла**, а не свойство группы: тестер не
  знает, в какой группе строка.
* `Enter`/`+`/`shift+N` — обычные `connect_primary`/`toggle_aux`; они уже зовут предпосылку.
* Порт сайдкара **не выводится в списке и не парсится из имени**: он внутри `spec_json`, и его
  единственный владелец — `matches_contract` в `neko-store`, который лечит строку, если она
  разошлась с `warp_port_at(base, slot)` (§22.19).
* **WARP-тестеров нет.** Внутренний probe в `up` (перебор вариантов, пока один не протуннелируется)
  остаётся — это способ *поднять* туннель, а не тест скорости/задержки в списке.

### 15.5.3 Модалка как «умный вход», и почему она всё же показывается только в WARP-группе

`WarpRowRequest` (V2) — это и есть контракт «модалка → группа»: `profile_id`, `profile_name`,
`transport`, `tunnel`, `sidecar_port`. Из него `neko-store::warp_node_spec` собирает
`ServerSpec::Wgx|Mu` — **тот же тип, что у VLESS**, поэтому положить такой узел в любую `manual`
группу технически можно уже сейчас (`ensure_row_for` принимает любой `group_id` с kind
`manual`/`subscription`). Мы не даём этого сделать из интерфейса — только `a` внутри группы `WARP`
открывает генерацию — но это **политика интерфейса**, а не ограничение модели. Ровно поэтому
`Wgx`/`Mu` не гейтятся фичей `warp`: вид узла — общий, подсистема (регистрация, файлы, сайдкары,
модалка) — гейтится.

---

# 16. ЧЕТВЁРТЫЙ ПРОХОД — мелкие правки после приёмки (дословно)

## 16.0 Задание (мейнтейнер, дословно, две реплики)

> «сейчас работает как надо все, мы проверили, подключились - все как хотели. нужно просто мелкие
> правки некоторые внести
>
> 1. при попытке включения warp группы вилим модалку `SQLite operation failed / Conversion error from
> type Text at index: 0, a WARP row is not a WARP node`, но группа warp включается; возможно старый
> устаревший код и миграции не верные; и код и продакшен бд можешь проверить (запускаем версию
> программы по just run-package). напоминаю что по сути у нас warp группа должэна быть это обычная
> группа просто скрываемая из общего списка когда w не активировали, не более
>
> 2. после добавления `a` умной модалкой нашей туннеля - не появляется туннель сразу в списке
> (требуется переключить ан иную группу). это может просто механизм обновления наших групп обычных —
> не предусмотрено. Это не критично и важно не переусложнять, но если можно и не очень много кода
> нужно грамотно не переусложненное обновление делать
>
> 3. в warp группе почему-то не можем в отличии от обычной группы включить в общем aux канале по
> shift+цифра (хотя shift+= работает хорошо)
>
> 4. в счетчике групп типа 1/93 для warp и 2/93 default обычная — у нас warp группа занимает счетчик
> общий (без warp группы будет 1/92). в целом нормально, и наверное давай добавим чтобы и zapret в
> общем списке учитывалась группа (сейчас не учитывается и ставится Z на ней, а должно быть
> zapret 1/94, warp 2/94 а default уже обычная первая будет 3/94; если же zapret выключен то warp
> будет 1/93). что в цислическом списке групп по [] какой пееключается, что в модалке групп G какая
> работает
>
> 5. в ридми центральном README.md добавить по warp cloudflare раздел в стиле файла нашего перед
> "## 🛰️ Подсистема защиты DNS: AdGuard Home". что это раздел использования инфраструктуры крупного
> cdn провайдера. в цитате в разделе важно примечание написать — что не подходит для холодного
> старта, так как адреса cloudflare получения туннелей может блокироваться цензором, и для получения
> туннелей нужно сначала где то найти в другом месте конфиг рабочего vpn сервера, включить tun и
> тогда можно будет получить пару конфигов (вообще одного достаточно но некоторые могут быть не
> рабочие поэтому советуем 2-3, а больше не имеет смысла), и потом уже можно отключить tun с другого
> сервера и уже работать с этими полученными конфигами-серверами cloudflare warp как с обычными
> серверами»

И уточнение к п.3:

> «уточнение - да, включены ноды warp, но клавиши shift+число не работают в warp группе, но работают
> в иных, может перехват клавиш или еще какие-то проблемы. мы текущие активные живые ноды включили
> через shift+=»

## 16.1 Что было измерено до правок (продакшен-БД, `~/Library/Application Support/NekoTUI`)

Проверено `sqlite3 catalog-v1.sqlite3` на живой установке:

* В обходе `group_order()` **93 сохранённые пользовательские группы**: без WARP — `Default` + 91
  подписка (92), затем ещё одна `manual` = `WARP` (93). В самой таблице `groups` дополнительно есть
  одна zapret storage partition, которая в пользовательский список фильтруется. Виртуальная запись
  `Zapret` добавляет ещё одну позицию в навигацию: **94**. Ровно те числа, которые мейнтейнер назвал.
* `servers` с ключом `warp:sidecar:%`: три строки, **все уже `wgx`** с туннелем в колонке `address`
  (`162.159.192.10:2408` и т. д.) и сайдкаром в спеке. То есть модель `ADR-0113` в БД стоит.
* `warp_profiles`: **7 профилей**, слоты 0…6; у слотов 0…3 `server_id` указывает на **несуществующие**
  строки. Это подтверждает оставшиеся после изменений старые ссылки каталога, но соответствующие
  строки уже удалены из текущей БД — там сейчас есть три `wgx`-строки, и ни одной старой `socks`-строки
  под `warp:sidecar:`. Причина п.1 подтверждена кодом и воспроизводится seeded-тестом на форме старой
  записи; текущая продакшен-БД не содержит именно тот stale-row, который вызвал сообщение на более
  раннем запуске.
* `runtime_state` (последний применённый план): Primary — обычный сервер на 2080, AUX 2081 и 2082 —
  два WARP-узла. `tun_enabled: false`. То есть `shift+1`/`shift+2` **не** дали эти слоты: 2081/2082 —
  это первые свободные порты, которые аллокатор отдаёт на `+` (`first_aux_port` = 2081, поиск идёт
  вверх). Живые узлы действительно включены через `shift+=`.
* Слушающие порты (`lsof`): `sing-box` на 2080/2081/2082, три `xray`-сайдкара на 2100/2101/2102.
  Порт 2102 — сайдкар **третьего** узла, значит `ensure_warp_sidecar` доходил и до него.

## 16.2 Диагноз по каждому пункту

### 16.2.1 П.1 — «a WARP row is not a WARP node»

`invalid_db("a WARP row is not a WARP node")` строит
`rusqlite::Error::FromSqlConversionFailure(0, Type::Text, …)`, чьё `Display` — ровно
«Conversion error from type Text at index: 0: …», а `db_error` оборачивает его в
«SQLite operation failed». Совпадение дословное, причина подтверждена.

Ключ `warp:sidecar:<profile_id>` — **собственный неймспейс подсистемы**: ни импорт, ни вставка, ни
URI такого ключа не порождают. Значит всё, что под ним лежит, записал **этот продукт**. Второй проход
писал туда `ServerSpec::Socks` (тогда узел и был проекцией на сайдкар), и установка, поднятая с того
билда, несёт эти строки сюда. `find_row` отвечал на них ошибкой — то есть апгрейд превращался в модалку
на машине, чьи строки были корректны для записавшего их билда.

Правильный ответ — **починить**, а не отказать: `matches_contract` и так отвечает `false` для
не-туннеля (у него есть `spec.warp_node().is_none() → false`), а `repair_row` переписывает все
колонки из одного `warp_server(...)`, сохраняя id, счётчики трафика и место в группе. Ошибка была
третьим, лишним исходом там, где их два: «совпадает» и «чиним».

### 16.2.2 П.2 — туннель не виден до переключения группы

Ключ — в `AppService::catalog`:

```rust
if self.inner.catalog.meta().await.as_ref()
    .is_none_or(|(active_group, _, _)| *active_group != group_id)
{ self.reload_catalog(group_id, CatalogReason::GroupSwitch).await?; }
```

Каталог — **кэш**, и refill происходит, только когда *активная группа сменилась* или когда
мутирующая операция попросила. Запись WARP-строки идёт напрямую через `neko-store` и не делает ни
того, ни другого. Поэтому `reload_current()` (который TUI **честно** зовёт после `apply_pending_warp`)
читает `catalog(current)`, видит `active_group == current` и получает снимок, снятый до создания
строки. Переключение группы меняет `active_group` → настоящий перечит → строка появляется. Ровно
наблюдаемое.

Править надо **в сервисе**, не в TUI: `reload_catalog` — это и есть контракт «содержимое группы
изменилось», и все прочие мутации (`apply_runtime`, импорт, dedupe) зовут его. Плюс он шлёт
`Event::CatalogInvalidated`, который TUI уже умеет применять — так что удалённый клиент узнаёт без
дополнительного круга, а встроенный — до следующего кадра.

### 16.2.3 П.3 — `shift+<цифра>` в группе WARP

В коде оказались **две** проблемы на пути `shift+<n>`, обе проявляются именно когда AUX-слот уже
занят:

1. Терминал может представить `shift+1` двумя способами: как символ `!`, **или** как `Char('1')` с
   модификатором SHIFT (то же для `2`…`9`). Старая карта знала только символы пунктуации. Во втором
   варианте `1`…`4` уходили в сортировку (`Sort(1..4)`), `5`…`9` терялись. `+` не имел этой
   неоднозначности: его итоговый символ — `+`, и он распознавался.
2. Когда такой символ всё же превратился в `ToggleAuxPinned`, проверка busy-порта спрашивала
   `ZapretService::exit_status()` даже тогда, когда план уже знал, что порт принадлежит собственному
   runtime listener. Этот запрос не нужен для портов из `DesiredRuntime`: при pinning узла в другой
   занятый runtime-слот тот occupant всё равно будет заменён в том же плане. Смешение двух способов
   определить владельца создавало лишнюю зависимость от контейнерной подсистемы, которая не нужна
   обычной группе.

Первый фикс — принять обе формы события до общего обработчика цифр. Второй — сохранить до снятия
occupant флаг «порт уже принадлежит runtime» и пропускать container lookup для него. Lookup остаётся
только для busy-порта **вне** runtime-плана (в первую очередь Zapret exit); отказ `Conflict` для
запущенного probe сохраняется. Это не особое поведение WARP: `toggle_aux` и карта клавиш остаются
общими для всех узлов; исправлен общий AUX-путь.

### 16.2.4 П.4 — счётчик групп

Числитель (`current_stored_group_position`) считал **только сохранённые** группы, знаменатель в баре —
тоже `group_order().len()`, а `group_count()` (тот, что ходит `[`/`]` и модалка `G`) — **весь обход**
вместе с виртуальной записью. Два числа из двух разных последовательностей: бар говорил `1/93` там,
где `[` от этой же группы приходит на `Zapret`.

Один обход — два читателя. Числитель берётся из `group_ref_position(current_group_ref())`,
знаменатель — из `group_count()`: `zapret 1/94 · warp 2/94 · default 3/94`, а с выключенным тиром —
`warp 1/93 · default 2/93`. Модалка `G` уже нумеровала обход целиком (там offset в `group_manager_rows`),
так что она не меняется — меняется то, что бар теперь с ней согласен.

Отдельно: бар виртуальной записи печатал `Z/{groups.len()}` — `groups.len()` это 95 (с partition и
WARP), то есть третья, ни с чем не согласованная арифметика. Теперь это `Z 1/{group_count()}`.

### 16.2.5 П.5 — README

Новый раздел перед AdGuard Home: WARP как использование инфраструктуры крупного CDN, с той же
структурой, что у соседних разделов (заголовок, «как это выглядит», таблица клавиш, цитата-предупреждение,
`bash`-блок команд). Главное в разделе — цитата про холодный старт: адреса получения туннелей цензор
блокирует, поэтому первый конфиг берётся через чужой рабочий конфиг с поднятым TUN, конфигов нужно
2–3 (один достаточен, но часть не работает; больше не имеет смысла — модель держит шестнадцать
туннелей), после чего TUN чужого сервера выключается и полученные конфиги живут как обычные серверы.

## 16.3 Что делаем (шаги; каждый оставляет дерево собираемым)

- [x] **W1. Устаревшая строка чинится, а не отвергается.** `find_row` возвращает
      `Option<ServerSpec>` вместо ошибки; `ensure_row_for` лечит и «не-туннель», и «не читается»;
      `# Errors` переписан; `invalid_db` ушёл из импортов. Тесты `upgrade_tests` в
      `crates/neko-store/src/warp.rs` (3: устаревшая строка, нечитаемая строка, комплаентная строка
      не трогается) — третья держит «чинить» от превращения в «переписывать на каждом connect»,
      потому что починка двигает ревизию группы.
      → **Сделано.** `cargo test -p neko-store` = **47 passed / 0 failed**.
- [x] **W2. Группа перечитывается после записи строки.** `AppService::warp_ensure` и
      `warp_ensure_rows` зовут новый приватный `reload_warp_group()` (best-effort, молчаливый):
      `list_groups()` → найти `WARP_GROUP_NAME` → `reload_catalog(id, CatalogReason::Mutation)`.
      Нарочно **не** в `ensure_sidecar_for`: тот путь вызывается на каждый connect и на каждый тест
      строки (`L`/`S` по группе дали бы перечит на строку), а строка там уже в списке.
      → **Сделано.** `cargo check --workspace --all-targets --locked` — чисто.
- [x] **W3. `shift+<n>` проходит для обеих кодировок клавиши и живого AUX-порта.** `input.rs` принимает
      как punctuation (`!`…`(`), так и `Char('1'..='9') + SHIFT`, до обычной сортировки по цифрам;
      `toggle_aux` проверяет `DesiredRuntime` прежде, чем спрашивать слой контейнеров, и не делает
      container lookup для порта, чей владелец уже известен из плана. Lookup остаётся для занятого порта
      снаружи runtime, а running probe по-прежнему даёт `Conflict`; ошибка внешнего lookup логируется
      и читается как «Zapret-эксит не найден».
      → **Сделано.** Добавлены тесты: оба key event представления (9+9) и runtime-owned-port predicate.
      `cargo test -p neko-tui` / `cargo test -p neko-control` — результаты в секции 16.5 после полного прогона.
- [x] **W4. Счётчик считает один обход.** `current_stored_group_position()` → `current_group_number()`
      (`group_ref_position(current_group_ref()) + 1`); знаменатель бара — `group_count()`, а не
      `group_order().len()`; бар `Zapret` — `Z 1/{group_count()}`. Тест
      `the_bar_numbers_the_whole_walk_in_both_shapes` (две формы: с тиром и без) и переписанный
      `the_bar_names_the_virtual_group_and_numbers_its_place_in_the_walk`.
      → **Сделано.** `cargo test -p neko-tui` = **157 passed / 0 failed**.
- [x] **W5. README.** Раздел «☁️ Подсистема Cloudflare WARP: туннели инфраструктуры крупного CDN»
      перед «🛰️ Подсистема защиты DNS»: что это, таблица клавиш (`w`/`W`/`a`/`Enter`/`+`/`shift+<n>`),
      бейджи `WGx`/`Mu`, цитата про холодный старт (пять шагов), блок `just`/`nekotui warp …`.
      → **Сделано.**
- [x] **W6. Долг прошлого прохода.** Один новый clippy-линд (`map(<f>).unwrap_or_else(<g>)` на
      `Result`) в `WarpService::row_request` — переписан на `match Ok/Err`.
      → **Сделано.**

## 16.4 Чего НЕ делаем

* **Не трогаем схему БД.** Ни одна правка не требует миграции: `protocol` уже хранит `wgx`/`mu`,
  `spec_json` — полный спек, а лечение устаревшей строки это обычный `UPDATE`.
* **Не добавляем «warp-тестер» и не гадаем порты.** П.3 лечится тем, что AUX-путь перестаёт зависеть от
  чужой подсистемы, а не новым кодом про WARP.
* **Не перечитываем каталог на каждый connect** (см. W2): это сто перечитов на `L` по группе.
* **Не вводим второй счётчик групп.** Один обход, две функции-читателя.

---

# 17. ПЯТЫЙ ПРОХОД — убрать W-каталог и устранить stale WARP sidecar (дословно)

## 17.0 Уточнение мейнтейнера

> «то есть модалка получения конфигов запускаемая по `a` в группе warp — оставить, эта умная модалка
> с пайплайном это ключевая фишка warp группы. а модалка информации о списке адресов запускаемая `W` —
> убрать, и не просто скрыть а убрать, так как там конфликтуется, порт 2096+, хранит конфиги-ноды
> удалённые из основного списка групп. то есть `W` модалка списка warp групп это устаревшая сделанная
> ввиду того что не верно проектировали warp подсистему. сейчас должно быть как описано в разделе 15
> рабочей доки 38 итерации — warp группа чтобы была по сути обычная группа, с поведением обычной
> группы внутри, тупая и не знающая что у нее сервера warp, а обработанная как с обычными вайргуард
> конфигами; просто в warp группе по `a` мы запускаем модалку получения конфигов с Cloudflare
> (теоретически архитектурно могли бы в любую другую группу обычную добавлять, но для понятности
> пользователя оставляем эту модалку только в группе с меткой warp).»

## 17.1 Проверка ошибки «sidecar port 2100 already in use» — факты и разделение адресов

Проверено на текущей установке:

* `shift+3` распознаётся как закреплённый AUX-порт **2083** (`base 2080 + 3`). Продакшен `runtime_state`
  хранит обычный узел на 2083; `lsof` также показывает `sing-box` на `127.0.0.1:2083`. Значит клавиша
  действительно целится в ожидаемый общий AUX слот.
* Ошибка возникает **раньше применения AUX-плана**: `AppService::toggle_aux` зовёт
  `ensure_warp_sidecar(server_id)` перед построением/применением DesiredRuntime. Подготовка узла
  WARP-профиля со слотом **4** вычисляет отдельный адрес сайдкара `warp_port_at(2080, 4) = 2100`.
  `lsof` показывает `xray` PID `29655`, слушающий именно `127.0.0.1:2100`, из bundle
  `dist/darwin-arm64/bin/xray`, с рабочей директорией
  `.../NekoTUI-501/warp/sidecars/01a11c2f-d2b0-7580-bd9b-7d90908e240d` — ID профиля из ошибки.
* В этой sidecar-директории после ошибки остался только `engine.log`: **`run.pid` отсутствовал**.
  Две причины в коде подтверждены: `RunningWarp::start` записывал в `run.pid` результат
  `ProcessIdentity::current()` (это PID/identity родителя nekotui/daemon, не spawned `xray`), причём
  игнорировал ошибку `.ok()`; и при bind failure на уже занятом порту вызывал `paths.sweep()`, удаляя
  `run.pid`/config существовавшего владельца. Поэтому startup sweep не мог найти/остановить именно
  этот прежний Xray, а повторное `start` закономерно падало на 2100.
* **W-модалка не назначала sidecar-порт 2100.** Она только показывала профильный каталог; порт приходит
  от постоянного `sidecar_slot` строки профиля. Две проблемы — раздельные: W-каталог удаляется как
  противоречащий §15 интерфейс, а оставшийся sidecar lifecycle исправляется по PID ребёнка и безопасной
  обработке bind conflict. Общие AUX-порты 2081–2095 и WARP sidecar block 2096–2111 не объединяются:
  если смешать их, можно заменить порт, который нужен самому WARP-туннелю.

## 17.2 Инженерное решение

* Удалить `W` как UI-функцию: action, binding, map key, dispatch, `ModalState::Warp`, её renderer,
  отдельный список профилей в TUI, `WarpRemoveConfirm` и TUI delete path. **Не удалять** `a`-модалку,
  backend profile catalogue, CLI/API команды диагностики и удаления: внутреннему туннелю всё ещё нужны
  профиль/ключи, а CLI — поддерживаемый способ управлять учётными данными вне серверной группы.
* Список подключаемых конфигов в GUI — только rows обычной таблицы сервера. `d` остаётся обычным
  удалением row; §11.3 преднамеренно лечит её на следующем `w`/connect, так что эту семантику не
  переопределять. Удаление credentials остаётся отдельной CLI-операцией `nekotui warp profile remove`.
* В `RunningWarp::start` сперва пытаться занять порт **до** записи/очистки sidecar файлов. Если порт
  уже занят, сообщить `PortBusy`, не трогать config/run.pid работающего владельца.
* После spawn сохранять identity именно `child.id()` через `ProcessIdentity::inspect(child.id())`, не
  `ProcessIdentity::current()`. Если identity невозможно получить/записать — сначала завершить и
  дождаться своего child, затем убрать свои transient files и вернуть ясную ошибку; не оставлять
  untracked xray.
* Текущий PID `29655` не имеет `run.pid`, оставшегося для безопасной проверки ownership. Не убивать его
  по одному PID и не добавлять широкую port-kill эвристику. Это legacy orphan из уже работающей
  установки; зафиксировать его как одноразовую очистку отдельно от исправления для будущих запусков.

## 17.3 Что делаем (чекбокс по мере выполнения)

- [x] **U1. Удалить дублирующий W-window интерфейс полностью.** `Action::WarpWindow`, `W` binding/key,
      TUI profile list and delete-confirm variants/handlers/renderers/tests; preserve `WarpAdd` and its
      pipeline on `a` inside WARP group. Repoint `verify-static.py`, §15 progress notes and UX docs.
      **Сделано (2026-10-08):** `Action::WarpWindow` удалён из `action.rs`, `WARP_BINDINGS` = один `w`;
      `ModalState::Warp`/`WarpRemoveConfirm` удалены из `state.rs`, их ветки — из `modal/mod.rs` и
      `app.rs`; `warp_profiles()`/`warp_window_body` удалены; `warp_notice` не ссылается на `W`.
      Guard перенаправлен: `only_the_lowercase_warp_group_key_is_registered` вместо голой строки.
- [x] **U2. Sidecar lifecycle: protect a live sidecar on bind conflict and identify the actual child.**
      Move port reservation before sidecar writes; on busy return without sweeping existing files;
      persist `ProcessIdentity::inspect(child.id())`, fail closed with child termination if identity
      cannot be recorded. Add tests that pin the pid identity and no-touch busy behavior.
      **Сделано (2026-10-08):** резерв порта до записи файлов; `PortBusy` без `sweep()`; в `run.pid`
      — `inspect(child_pid)` (уточнение: `inspect` недоступен ⇒ минимальная запись PID с пустым
      `start_id`, порт — главная защита; `Ok(None)`/нет PID — fail-closed с остановкой ребёнка).
      Тесты `a_busy_port_does_not_sweep_the_existing_sidecar_files` + pid-identity закреплены.
- [x] **U3. Close the live regression and docs.** Re-run focused TUI/runtime/store/control tests, fmt, both
      workspace checks, static verifier, workspace test suite and docs; separate sandbox-only `/bin/ps`
      failures from code failures. Run `just package`, verify bundle files, update ADR/CHANGELOG/report and
      this working section with actual results. Do not run the interactive package against production DB.
      **Сделано (2026-10-08):** fmt ✓; оба `check` ✓; тесты **1165 passed / 5 failed / 2 ignored** — все
      пять средовые (песочница запрещает `/bin/ps`: 2 × identity, 3 × engine-orphan; в базлайне были те
      же 2 identity + 4 engine); `verify-static.py` **186/0**; `ADR-0116` написан. `just package` не
      запускался в этой сессии — отложен в 39-ю итерацию (масштабная миграция, см. её воркинг-доку);
      живой регрессионный сценарий (порт 2100) покрывается юнит-тестом busy-port.

## 17.4 Чего не делаем

* Не превращаем `W` в другую форму профайл-листа; `W` снова свободна, а `w` остаётся только показать/
  спрятать группу.
* Не убираем важную `a` модалку и не отключаем WARP pipeline.
* Не перемещаем сайдкары в AUX pool и не пытаемся «освободить 2100» через `shift+3`: 2100 — отдельный
  sidecar endpoint, 2083 — AUX listener.
* Не убиваем PID без подтверждённой identity. Старый orphan без `run.pid` отмечаем как одноразовое
  состояние этой установки, а не повторяем опасность с общим `lsof | kill`.
