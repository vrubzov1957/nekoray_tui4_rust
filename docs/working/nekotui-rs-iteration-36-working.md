# nekotui-rs — iteration 36 working notes

**Тема:** довести WARP до пользователя — выделенная виртуальная группа профилей в TUI (по аналогии с
группой `Zapret`), модалка добавления/получения профиля, подключение профиля как обычного сервера,
и смена смысла клавиши `w`.

**Статус:** **ЗАКРЫТ** (реализация завершена, гейты пройдены). Читать сверху вниз; чек-боксы в §7 —
прогресс. Всё, что помечено **[И]**, измерено/проверено в этой итерации. Отчёт:
`docs/iteration_reports/nekotui-rs-iteration-36-report.md`.

**Предшественник:** `docs/working/nekotui-rs-iteration-35-working.md` (закрыт),
`docs/iteration_reports/nekotui-rs-iteration-35-report.md` §6 п.1 — там перечислено ровно то, что
делает эта итерация (S11 из iter-35).

---

## 1. Задание

От пользователя (дословно по смыслу):

1. Выделенная **виртуальная группа** под warp-конфиги — «по аналогии с zapret группой».
2. **Разделение** «получение туннеля» и «подключение к туннелю»:
   * `a` → модалка создания/получения конфига туннеля, чтобы сохранить инстанс для последующего
     подключения; **вверху модалки — примечание**;
   * endpoint создания WARP **блокируется провайдером** ⇒ говорим пользователю, что нужно найти иной
     сервер и включить TUN, чтобы добавить ещё один профиль WARP; при добавлении появляется модалка,
     где выбирается протокол (и прочее), и создаётся профиль;
   * подключение к туннелю — **как обычные сервера**: обычные ноды, AUX по `shift+=`/`shift+<n>`,
     либо Primary.
3. Список от предыдущего исполнителя (iter-35 §6 п.1), который надо реализовать:
   * `state.rs` — `GroupRef::Warp`, поля присутствия/курсора, правки `group_count` / `group_ref_at` /
     `group_ref_position` / `current_group_ref` и их тесты;
   * `render.rs` — кнопка `warp` в верхней строке рядом с `zapret`, строка группы, отдельная таблица
     профилей;
   * `app.rs` — маршрутизация действий по активной виртуальной группе, логика `Enter` / `a` / `i` /
     `d` / `t`;
   * новый слой `AppService` + `neko-api::Client` для операций с профилями (сейчас их нет);
   * `action.rs` / `input.rs` (биндинги и тесты), `modal/mod.rs` (модалка добавления);
   * **смена смысла `w`** (сейчас `WarpToggle`, надо «показать/включить группу») — это ещё и правка
     ADR-0100 и его тестов.
4. Не сломать существующее: zapret-роутинг и подсистемы проверены на macOS (Colima) и Windows.

---

## 2. Карта кодовой базы (что где)

### 2.1 Виртуальная группа `Zapret` — эталон, который копируем

| Место | Что |
|---|---|
| `crates/neko-tui/src/state.rs:42` | `enum GroupRef { Zapret, Real(usize) }` |
| `state.rs:610-683` | `UiState` поля: `zapret_view`, `zapret_cursor`, `zapret_viewport_start`, `zapret`, `zapret_catalog`, `zapret_exits`, `zapret_router_strikes`; `warp` (line 662, cfg) |
| `state.rs:925` | `zapret_entry_present()` = `zapret_enabled()` (= `zapret_active() \|\| status==Armed`) |
| `state.rs:937/948/962/980` | `group_count` / `current_group_ref` / `group_ref_at` / `group_ref_position` — **все пять** правятся |
| `state.rs:997` | `reconcile_zapret_view()` |
| `state.rs:1007-1060` | `zapret_strategies` / `zapret_cursor_pos` / `zapret_row_at` |
| `state.rs:1470` | `zapret_control() -> ZapretControl` (4 состояния) |
| `state.rs:1553/1562/1572` | `set_warp` / `warp_on` / `warp_marker` |
| `state.rs:414-567` | `enum ModalState` — сюда новый вариант |
| `render.rs:370-432` | `runtime_buttons()` — сюда кнопка `warp` |
| `render.rs:216-302` | `enum ControlKind` + `HeaderMode::control_style` — сюда `Warp(WarpControl)` |
| `render.rs:62-72,130-134` | `render_server_panel`: выбор текста строки группы и таблицы по `zapret_view` |
| `render.rs:164` | `zapret_group_text()` |
| `render.rs:434-454` | `header_line`: заголовок/счётчик по `zapret_view` |
| `render.rs:489-501` | WARP-индикатор в заголовке `\| w ● variant` (остаётся) |
| `table.rs:124-179` | `zapret_table()` + `zapret_widths()` |
| `reducer.rs:83-118` | локальные модалки (`AddServers`, `Delete`, …) |
| `reducer.rs:123-213` | `move_cursor`/`row_count`/`set_pos` — ветвление по `zapret_view` |
| `app.rs:528-570` | `is_backend_action()` |
| `app.rs:805-816` | `is_server_row_action()` |
| `app.rs:1614-1638` | `perform_action` преамбула: `zapret_view && action==Latency` → sweep; `zapret_view && is_server_row_action` → notice |
| `app.rs:1640-1689` | `SelectConnect` / `ToggleAux` (ветка zapret_view) |
| `app.rs:1907-1930` | `Action::Zapret` |
| `app.rs:1948-1989` | `Action::WarpToggle` / `Action::WarpWindow` |
| `app.rs:2280-2384` | `switch_group` / `switch_group_position` / `enter_zapret_view` / `switch_group_index` |
| `app.rs:2493-3377` | `handle_modal_key` |
| `action.rs:114-441` | `BINDINGS`; `450-468` `WARP_BINDINGS` |
| `input.rs:49-121` | `map_key`; `125-189` `normalize_russian_layout` (`ц`→`w`) |

### 2.2 Что уже есть по WARP (iter-35) и чего НЕТ

Есть (в `neko-control`, `neko-runtime`, `neko-domain`):
`WarpService::{profile_add_generated, profile_add_import, profile_list, profile_use, profile_remove,
profile_test, up, down, toggle, test, doctor, forget, status}`; `WarpProfileSummary` (+ `label()`,
`verdict_cell()`); `WarpSnapshot.profiles` / `active_profile_id`; `WarpProfileSource`,
`WarpTunnelKind`, `WarpEngineKind`; `ProfileStore`; миграция `0015`.

**НЕТ (это и есть работа):**
1. `AppService` не выставляет `profile_*` (только 8 lifecycle-методов, `app.rs:4157-4248`).
2. `neko-api`: нет ни `WARP_PROFILE*_PATH`, ни роутов, ни клиентских методов.
3. TUI: нет `GroupRef::Warp`, нет `warp_view`/курсора/viewport, нет таблицы, нет кнопки, нет модалки.
4. `w` = `Action::WarpToggle` (старт/стоп аварийного канала), а не «показать группу».

---

## 3. Решения (что именно делаем)

| # | Решение | Почему |
|---|---|---|
| **R1** | **`GroupRef::{Zapret, Warp, Real(usize)}`**; порядок `[Zapret?, Warp?] + groups` (производный). Присутствие WARP = **TUI-локальный флаг `warp_group_shown`**, а не «безусловно» | Пользователь: «`w` — показать/включить группу», «reveal a second virtual group, exactly like `Zapret`». У `Zapret` группа появляется по `z`; у WARP аналог — `w`. **Это правка ADR-0100 д.1** («present unconditionally» → «revealed by `w`»), фиксируется в ADR-0104 |
| **R2** | **`w` → `Action::WarpGroup`** (показать/скрыть группу + войти в неё). Аварийный канал (старт/стоп Primary) переезжает на **`Enter`** внутри группы | `Enter` уже семантически «подключить», а канал = Primary на строке WARP. Supplement D8 сам описывает `Enter` как «подключить/переключить/отключить». `W` остаётся окном |
| **R3** | **Маршрутизация по активной группе**: внутри `warp_view` `a`/`i`/`d`/`t`/`Enter`/`+`/`shift+<n>` означают действия профиля; прочие server-row действия (`e`/`l`/`s`/`u`/`x`) — вежливый отказ (как в `zapret_view`) | Ровно то, что просил пользователь; паттерн уже есть у zapret. Профильных `Action` **не заводим**: маршрутизация идёт по `state.warp_view` внутри существующих ветвей, как `l`→sweep в zapret-виде. `Enter` при этом не перенаправляется, а **сохраняет** смысл «подключить» — единственное, чем WARP-группа отличается от zapret-вида, и отличается по делу: профиль WARP может быть Primary, стратегия — нет (ADR-0042 д.1) |
| **R4** | **`AppService` + `neko-api`**: 5 профильных роутов (`GET/POST /v1/warp/profiles`, `DELETE /v1/warp/profiles/{id}`, `POST …/{id}/use`, `POST …/{id}/test`), `WarpProfileAddRequest` (internally-tagged, только struct-варианты) | Supplement §5 + §22.23. Без них TUI не может ни выбрать, ни подключить профиль |
| **R5** | **Модалка `a` — одна, два поля-режима**: Источник `[Сгенерировать здесь \| Импорт файла]` · Транспорт `[WireGuard \| MASQUE]` · Путь (для импорта). Вверху — **примечание** про незаблокированный egress | Задание пользователя; supplement D8 |
| **R6** | **`t` перебирает только активный профиль** (контракт `WarpService::profile_test`); на неактивном — notice «сначала `Enter`» | Не менять контракт iter-35; честный отказ вместо тихого переключения |
| **R7** | Никаких новых крейтов/зависимостей/миграций; секреты по-прежнему только в файлах 0600 | §22.11–22.13, §22.23 |

**Новые ADR:** **0104** — клавиша `w` показывает виртуальную группу WARP; `Enter` несёт аварийный
канал; модалка `a`. Амендмент к ADR-0100 д.1/д.7.

---

## 4. Роадмап с чек-пойнтами

- [x] **S1. Backend surface.** `AppService` +6 методов; `neko-api` wire/server/client. Тесты:
      round-trip `WarpProfileAddRequest`, дистинктность путей. **[И]** `cargo test -p neko-api
      --features warp --lib` → 11/11.
- [x] **S2. state.rs.** `GroupRef::Warp`; поля `warp_group_shown`/`warp_view`/`warp_cursor`/
      `warp_viewport_start`; `warp_entry_present`/`warp_profiles`/`warp_cursor_pos`/`warp_row_at`/
      `warp_selected`/`warp_profile_is_active`/`place_warp_cursor`/`reconcile_warp_cursor`; правки
      пяти функций порядка; `reconcile_warp_view`; `warp_control()`; `ModalState::{WarpAdd,
      WarpRemoveConfirm}`; `test_warp_snapshot`. Тесты: `state::warp_group_tests` — 8 шт.
- [x] **S3. render.rs + table.rs.** Кнопка `warp` (+ `ControlKind::Warp(WarpControl)`),
      `warp_group_text`, `warp_header_subject`, `warp_table` + `warp_widths` + `warp_profile_cell` +
      `warp_verdict_style`, ветвление в `render_server_panel`/`header_line`. Тесты:
      `render::warp_group_render_tests` — 4 шт., `table::warp_table_tests` — 4 шт.
- [x] **S4. action.rs + input.rs + modal/mod.rs.** `Action::WarpGroup` (смена смысла, без новой
      клавиши), биндинги, `map_key` (+ тест), два рендер-арма модалок. Маршрутизация профильных
      действий — через существующие `Action` по активной группе (см. §3 R3).
- [x] **S5. app.rs + reducer.rs.** `is_backend_action`; преамбула `warp_view` (cfg-gated match);
      ветка `Action::WarpGroup`; `set_warp_view`; `warp_profile_connect`/`warp_aux_toggle`/
      `warp_profile_test`/`warp_sweep_summary`; арм `GroupRef::Warp` в `switch_group_position`;
      `switch_group_index`; вызов `reconcile_warp_cursor`; `handle_modal_key` для обеих модалок;
      `reducer.rs` — `open_warp_add`, `cursor_pos`, `row_count`, `set_pos`, маршрутизация
      `AddServers`/`Delete`. Тесты: `reducer::warp_view_cursor_tests` — 5 шт.
- [x] **S6. Документы.** `ADR-0104` + два амендмент-указателя в `ADR-0100`; `CHANGELOG.md`
      (iteration 36); отчёт `docs/iteration_reports/nekotui-rs-iteration-36-report.md`; этот файл.
      Гард в `verify-static.py` на пару ADR добавлен (то, что просил пользователь под «правка
      ADR-0100 и его тестов»).
- [x] **S7. Гейты.** `cargo fmt --all -- --check` (после последней правки) — чисто;
      `cargo check --workspace --all-targets --locked` и `--all-features --locked` — чисто, без
      предупреждений; `cargo test --workspace --locked` → **943/2/1**;
      `cargo test --workspace --features warp --locked` → **1140/6/2** (те же 6 — env: sandbox
      запрещает `/bin/ps`); clippy A/B → **352 против 353 на HEAD**; `verify-static.py` →
      **174/1 против 171/3 на HEAD**.

**Плюс незапланированный пункт (S8, §9 отчёта):** гард `§22.14` был красным уже на `HEAD` —
`crates/neko-runtime/src/warp/profile_store.rs` называл крейт стора в doc-ссылке. Исправлена проза, а
не гард. Гард «WARP is reachable from the shell and the keys» тоже был красным на `HEAD` (пинил
`Action::WarpToggle`) — перенаправлен на `Action::WarpGroup` и расширен профильными роутами.

- [x] **S9. Поставка.** `nekoray_tui4_rust-iteration-36.tar.gz` (≈5.4 МБ, 1482 члена) — дерево целиком
      без того, что запрещает **собственный** гард проекта `check_archive_hygiene` (`verify-static.py`):
      `target/`, `dist/`, `.git/`, `__pycache__/`, `.pytest_cache/`, `.mypy_cache/`; плюс `tmp/`,
      `node_modules/`, `.DS_Store` и `nekotui-export-*.json` (дамп подписок с живыми кредами).
      **[И] `verify-static.py` на распакованном архиве → 175/0** (в рабочем дереве 174/1 — падал ровно
      на `dist/` и `.git/`). То есть «известный env-провал» последних итераций был не дефектом, а
      следствием того, как дерево упаковано. §10 отчёта; хеш архива не может лежать внутри самого
      архива (правка файла меняет хеш) — поэтому он выдаётся рядом.

- [x] **S10. Фича `warp` включена по умолчанию** (§11 отчёта, `ADR-0105`). **Нашёл мейнтейнер, а не
      я:** ни одна сборочная дорожка не передавала `--features warp`, поэтому `just dev`,
      `just run-package`, `just package` и `cargo run -p nekotui` собирали бинарник **без** `w`, без
      кнопки в шапке и без группы. Флаг не прятал интерфейс от продукта — он не пускал интерфейс ни в
      один артефакт, из которого продукт состоит. Это ровно **критерий снятия №1 самого `ADR-0084`**,
      выполненный ещё в iter-35 (WG через Xray 8/8, 6/6, 3/3 против 0/8 без маскировки).
      Решение мейнтейнера: `default = []` → `default = ["warp"]` в восьми манифестах, **сборочные
      скрипты не трогать**, и в каждом манифесте — комментарий-инструкция, как выключить обратно.
      **[И]** голый `cargo test -p neko-tui --lib -- --list` → **147** тестов (было 125), 22 из них —
      подсистемы; `cargo check --workspace --all-targets --locked` и `--all-features --locked` — чисто,
      без предупреждений; гард в `verify-static.py` перенаправлен на `default = ["warp"]` и расширен
      проверкой самого текста инструкции.

---

## 5. Гипотезы, которые надо подтвердить кодом

| # | Гипотеза | Как проверяется | Статус |
|---|---|---|---|
| H1 | Второй виртуальный вход в порядке не ломает инверсию `group_ref_at`/`group_ref_position` | юнит-тесты state.rs | **подтверждена** — `the_two_virtual_entries_precede_every_real_group` и `the_warp_entry_survives_the_plane_going_down` проверяют инверсию во всех четырёх комбинациях двух флагов |
| H2 | `Enter` в группе WARP может нести аварийный канал, не ломая §7.3 (write-ahead Primary) | `WarpService::toggle` уже реализует алгоритм — переиспользуем как есть | **подтверждена** — алгоритм не тронут; `warp_profile_connect` вызывает `profile_use` + `toggle`, и пару down/up берёт только там, где `toggle` прочитал бы фазу назад |
| H3 | `w` как локально-видимый флаг + backend-рефреш снапшота не расходится с `WarpStateChanged` | тест + прогон | **подтверждена** — `w` помечен backend-действием (`is_backend_action`), поэтому рефреш идёт после локального переворота флага; `reconcile_warp_cursor` ловит профиль, удалённый извне |
| H4 | Профильные роуты не нужны демону для работы каталога (каталог — общее состояние) | как в iter-35 (CLI локален) | **подтверждена** — роуты тонкие, поверх того же `WarpService`; CLI остался локальным и это по-прежнему обосновано (ADR-0100 д.7) |
| H5 | Ни одна существующая группа/сортировка не «уезжает» от добавления второго виртуального входа | тесты `group_sort_tests` | **подтверждена** — 125→147 в `neko-tui` без единого падения в `group_sort_tests`/`group_view_tests`; при выключенном `warp_group_shown` порядок побитово прежний |

---

## 6. Прогресс-лог

* **S0 (recon)** — карта собрана (§2). Ключевой факт: виртуальная группа — целиком TUI-локальная
  (`zapret_view` + `GroupRef::Zapret`), `status.current_group_id` не трогается. Backend-поверхности
  профилей нет ни в `AppService`, ни в `neko-api` — это первый шаг.
* **S1 (backend)** — 6 методов `AppService`, 4 константы путей, `WarpProfileAddRequest`, роутер + 5
  хендлеров, 6 методов `Client`. **[И]** `neko-api` 11/11.
* **S2–S3 (TUI состояние + рендер)** — `GroupRef::Warp`, 4 поля, четыре функции порядка, два
  `reconcile`, `warp_control`, `ModalState::{WarpAdd, WarpRemoveConfirm}`, кнопка `warp`, строка группы,
  счётчик заголовка, таблица профилей. **[И]** `neko-tui` 125 → 147 (фича `warp`).
* **S4–S5 (клавиши + маршрутизация)** — `Action::WarpGroup`, `map_key`, преамбула `warp_view`,
  `set_warp_view`, три профильных помощника, модальные обработчики, ветвление курсора в `reducer.rs`.
* **Пойманная своим же тестом ошибка:** первая версия `place_warp_cursor` предпочитала
  `active_profile_id` без проверки, что тот ещё в каталоге, — после удаления профиля курсор
  «переставлялся» на тот же исчезнувший id. Исправлено фильтром; тест
  `a_stale_cursor_is_re_placed_and_a_live_one_is_left_alone` это пинит.
* **Пойманная на гейтах регрессия:** clippy A/B дал +3 находки (голые `WireGuard`/`AmneziaWG` в новых
  doc-комментариях, `clippy::doc_markdown`). Исправлено бэктиками; итог **352 против 353 на HEAD** —
  на одну меньше, чем было.
* **§9 отчёта:** два гарда `verify-static.py` были красными уже на `HEAD` (не моя регрессия —
  подтверждено `git stash` A/B). Один — настоящая находка: `profile_store.rs` называл крейт стора в
  doc-ссылке, что нарушало `§22.14`. Исправлена проза, гард не ослаблен.

---

## 7. Точные команды

```sh
export PATH="/opt/homebrew/bin:$PATH"
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test  --workspace --locked --no-fail-fast
cargo test  --workspace --features warp --locked --no-fail-fast
python3 scripts/verify-static.py
```

Ручная проверка TUI: `just run-package` (или `cargo run -p nekotui --features warp`), затем `w`
(группа WARP появляется), `a` (модалка), `Enter` (подключить), `t` (перебор), `d` (удалить).
