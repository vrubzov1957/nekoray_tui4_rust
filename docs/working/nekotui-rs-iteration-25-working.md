# nekotui-rs — iteration 25 working notes (W-3: control, runtime stack, the `w`/Primary algorithm)

**Назначение файла.** Рабочая память итерации 25: задание, карта кодовой базы, снятые факты, гипотезы,
ворота, план «где что менять», трекер прогресса. Переживает компакцию контекста. Это **не** отчёт:
отчёт — `docs/iteration_reports/nekotui-rs-iteration-25-report.md`.

**База:** `34751db` (итерация 24). **Свободный ADR:** `0080` (handbook §5 резервировал под W-3 номера
`0078`/`0079`, но они заняты решениями итераций 23/24 — см. §2.2).
**Схема БД:** `11` → **`12`** (`0012_warp_state.sql`).

---

## 0. Задание и разбор

Задание (без изменений с итерации 21): zapret2-движок + пресеты и Cloudflare WARP, строго по
`docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md`.

Закрыто: `Z2-0`, `Z2-1`, `Z2-2` (итерации 21–22), `W-0` частично (итерация 22, 3 из 4), `W-1`
(итерация 23, PARTIAL), `W-2` (итерация 24).
Осталось по §5: **`W-3` → `Z2-4` → `Z2-5` → `W-4` → `W-5`** и `Z2-3`, заблокированный по P0.

### 0.1 Почему W-3, а не Z2-3 — и переоценка P0, снятая в этой итерации

Итерация 24 записала P0 как «0 из 129 пресетов, 89 недостающих списков + 49 недостающих блобов».
**Перемерено заново по всем пяти локальным чекаутам** (`zapretgui-main`, `zapret2`,
`zapret-discord-youtube`, `netzapret`, `zapret`) — и это число неверное:

| Метрика (129 пресетов `zapretgui-main/src/presets/builtin/winws2/*.txt`) | Итерация 24 | Итерация 25 |
|---|---|---|
| пресетов, у которых **все** файлы `--hostlist`/`--ipset` есть локально | 0 | **129** |
| пресетов, у которых **все** `--blob=…:@bin/…` есть локально | 0 | **23** |
| пресетов, собирающихся полностью (списки **и** блобы) | 0 | **23** |
| различных недостающих list-файлов | 89 | **0** |
| различных недостающих blob-файлов | 49 | **42** (`fake_quic*.bin`, `fake_tls_*.bin`, `quic_*.bin`, `quic_initial_4pda.to.bin`) |

Причина расхождения — **сопоставление по полному имени пути**, а не по basename: пресеты ссылаются на
`lists/amazon.txt`, а не на `amazon.txt`. Итерация 24 искала `ipset-ru.txt` там, где лежит
`config/lists/ipset-ru.txt`, и заключила «0 из 129».

Кто что закрывает: `netzapret/config/lists` — **45 из 89** имён списков (те же `amazon.txt`,
`discord.txt`, `cloudflare.txt`…), `zapret2/files/fake/` + `zapret/files/fake/` — **19 из 61** блобов.

**Чего нет по-прежнему и где оно лежит.** `zapretgui-main` — это **исходники**: `src/lists/*.py` (7
модулей) не содержат данных, они собирают `lists/` из `lists/base/` + `lists/user/`, а
`config/runtime_layout.py` прямо говорит «кладёт установщик» про каталоги. Каталога `bin/` в репозитории
нет вообще (`find *.bin` → 0). То есть `bin/*.bin` существуют **только** в опубликованном релизном
архиве `git.zapret.moe/zapretdiscordyoutube/zapretgui/releases/download/…` — это и есть P0 из §1.4, и
его tar-digest должен лежать в `upstream/zapretgui-source.toml`.

**Что это меняет для Z2-3.** §5 Z2-3 требует «18 Flowseal-портов + ≤12 curated». Flowseal-корпус
разрешается **целиком и локально**: `zapret-discord-youtube` содержит свои `lists/` (6 файлов) и `bin/`
(21 файл), 23/23 `.bat` собираются, а пользовательские `list-*-user.txt` — это пустые файлы, которые
создаёт GUI, и они уже закоммичены в `fixtures/zapret/assets` (16 файлов) ещё в Z1. То есть
**блокирует ZapretGUI-часть, а не Z2-3 целиком**, и §10.3 G6 (исключение стратегий с
неразрешёнными ассетами + печать таблицы исключений) как раз для этого случая и написан: пак из
23 ZapretGUI-пресетов + Flowseal — законный результат, а не «нулевая ценность».

**Открытый вопрос к maintainer-у (D12, не решается молча).** 45 списков придут из `netzapret` — это
**другой вендор** с тем же именем файла. Подставлять содержимое одного вендора под имя пресета другого
означает, что пак заявляет ZapretGUI-пресет, а несёт netzapret-список: §21.1 требует явного режима
вендоринга на каждый апстрим, а правило §22.3/G6 запрещает молчаливую подмену ассета. Варианты:
(a) взять релизный архив ZapretGUI и запинить его digest (чисто, требует скачивания);
(b) вендорить списки из `netzapret` **отдельным источником** с явной пометкой в `curated.toml` и
исключить ZapretGUI-пресеты, которым нужен несовпадающий список;
(c) оставить ZapretGUI-часть на G6-исключениях и закрыть Z2-3 Flowseal-корпусом.

**Доступность апстрима проверена в этой итерации (не из памяти).** `git.zapret.moe` **отвечает** с этой
машины:

```
$ curl -sS --max-time 25 -o /dev/null -w "%{http_code} %{time_total}s\n" \
    "https://git.zapret.moe/api/v1/repos/zapretdiscordyoutube/zapretgui/releases?limit=1"
200 0.66s          # последний релиз: 21.1.7.4 ("Zapret Dev 21.1.7.4")
$ git ls-remote --heads https://git.zapret.moe/zapretdiscordyoutube/zapretgui.git
776925240c099f7db1d3ca97a71ec2c2f296c951  refs/heads/main
```

То есть вариант (a) технически выполним **сейчас**. Но maintainer-предупреждение принято как
требование: хост может быть недоступен из чужой сети (CI, другая страна), а §17.2 и так запрещает
`xtask zapret-pack` в CI. Поэтому любой код, который будет качать этот архив, обязан (1) сначала
проверять доступность и отвечать внятной ошибкой, а не висеть, и (2) работать по **двойному пину**
(тег + sha256 архива) так же, как `usque`/`nfqws2`, — тогда заблокированный хост не блокирует
сборку: зафиксированного архива достаточно. Это условие пойдёт в ADR того шага, который его введёт.

**W-3 берём в любом случае**: он не зависит ни от P0, ни от живой регистрации Cloudflare (создаёт
устройство на чужом сервисе — не авторизовано), и это **первый шаг, где WARP становится видим в
продукте**: `w`/Primary, строка SOCKS, обход TUN, `warp_state`.

### 0.2 Объём итерации 25 — W-3 целиком

По §5: `neko-control/src/warp.rs`, `0012_warp_state.sql`, `neko-store/src/warp.rs`, строка в
`coordinator.rs`. Плюс обязательные части контракта, без которых W-3 не работает: актор `WarpEngine`
(§12.1, отложенный D6 итерации 24), событие `WarpStateChanged` (§12.2), тонкие обёртки `AppService`
(§11.1: граница команд — `AppService`).

W-4 (TUI/CLI/API) и W-5 (приёмка) — следующие шаги и **не** входят сюда.

---

## 1. Первичные данные, снятые в этой итерации (не из памяти)

### 1.1 Всё, что нужно от W-1/W-2, уже есть и не переписывается

`crates/neko-runtime/src/warp/`: `account::{WarpAccount, AccountStore}`, `register()`,
`resolver::{UsqueResolver, UsqueInfo}`, `variants::{VARIANTS, variants_for, empty_table_incident}`,
`spec::render`, `engine::{RunningWarp, WarpRuntimePaths, sweep_orphans}`, `probe::{probe, parse_trace}`,
`redact`. `crates/neko-domain/src/warp.rs`: `WarpPhase`, `WarpVerdict`, `WarpProbeReport`,
`WarpIncident`, `WarpSnapshot`, `WARP_GROUP_NAME = "WARP"`, `WARP_ROW_NAME`,
`emergency_channel_summary()`. `ErrorCode`: `WarpNotRegistered`, `WarpTosRequired`,
`WarpEngineUnavailable`, `WarpUnreachable` — все четыре уже есть.
`neko_platform::AppPaths`: `warp_data_dir`, `warp_account_file`, `warp_runtime_dir`,
`warp_sidecar_config_file`, `warp_run_pid_file`, `warp_sidecar_log_file` — все шесть есть.

**Вывод.** Итерация 25 не расширяет словарь ни в домене, ни в runtime: это контрольный слой плюс
хранилище. Единственное расширение домена — событие `WarpStateChanged` (§12.2).

### 1.2 `VARIANTS` пуста, и это делает тест `w` невозможным «как есть»

`variants_for()` при пустой таблице возвращает `WarpUnreachable`. То есть **продакшн-`up` сейчас всегда
отказывает**, и проверить «Primary A → `w` → WARP → Primary A» на реальном движке нельзя: до WARP-строки
и до Primary дело не дойдёт.

Это не дефект итерации 25, это следствие правила W-0 (таблица заполняется только измеренными вариантами)
и прямого требования §5 W-3 п.2. **Решение — два шва вместо ослабления правила:**

1. `WarpService` разговаривает с движком через трейт-объект (`up`/`down`/`snapshot`), а не напрямую;
   в тесте подставляется движок, который отвечает успехом. Продакшн-реализация — актор поверх
   `RunningWarp`.
2. Переключение Primary — тоже трейт (`connect`/`disconnect`/`current`), продакшн-реализация которого
   делегирует **публичным** методам `AppService` (правило §22.14).

Тот же приём, что и в итерации 24: порядок вариантов тестируется на явно заданной таблице, а не на
`VARIANTS`.

### 1.3 Место `warp_state` в существующем коде

`dns_journal` (схема 10) — прямая форма: одна строка `id=1`, `load_*`/`save_*` целиком, две ручки
`DbHandle`, `persist` + `UPDATE … WHERE id=1`. `warp_state` устроен так же, и это не совпадение: у
`WarpService` есть **атомарная пара** (`warp_server_id` + `previous_primary`), которую нельзя писать
двумя независимыми `UPDATE`.

### 1.4 Место строки `usque` в TUN-правиле

`coordinator.rs:1202`: `let mut runtime_process_paths = vec![sing.path…]` + опционально xray + текущий
exe. Всё это уходит в `CompileInput.runtime_process_paths`, а `singbox/compiler.rs:259` превращает список
в `process_path` маршрута TUN. `XrayResolver` резолвится **в бинаре**, один раз при старте, и
`RuntimeManager::spawn` принимает `xray: Option<XrayInfo>`.

**Вывод:** ровно зеркалим Xray — `RuntimeManager::spawn(.., warp: Option<UsqueInfo>, ..)` и одна строка
в `coordinator.rs`. Правило §22.15 («единственный код WARP в coordinator — путь `usque` в
`runtime_process_paths`») соблюдается буквально.

### 1.5 Кто создаёт и чинит SOCKS-строку WARP

`ZapretService::ensure_group` — образец идемпотентного создания группы (поиск по имени → проверка kind →
создание). Строки серверов в общем пути вставляются только через `apply_import(group, expected_revision,
servers)`, который **не возвращает id** строки, а `warp_state.warp_server_id` без id не заполнить.

**Вывод:** `ensure_row` — собственная операция стора (`neko_store::warp::ensure_row`), которая ищет
существующую строку по (группа, имя), приводит её к контракту (адрес/порт/версия) и возвращает
`{server_id, created, repaired}` с ревизионной проверкой — ровно то, что требует §11.3.

---

## 2. Карта кодовой базы (что где менять)

| Файл | Что меняется | Зачем |
|---|---|---|
| `docs/adr/ADR-0080-…md` | **NEW** | §5 W-3 (ADR-0078/0079 заняты), решения D1…D10 |
| `crates/neko-store/migrations/0012_warp_state.sql` | **NEW** | §8.2 дословно |
| `crates/neko-store/src/migrations.rs` | `MIGRATION_12`, `CURRENT_SCHEMA_VERSION = 12`, тест миграции | §8.2 |
| `crates/neko-store/src/warp.rs` | **NEW** `WarpPersistedState`, `load/save`, `ensure_row` | §8.2, §11.3 |
| `crates/neko-store/src/actor.rs` | 3 варианта `DbMsg` + 3 ручки + dispatch + `mod warp` | как `dns_journal` |
| `crates/neko-domain/src/event.rs` | `Event::WarpStateChanged { snapshot }` | §12.2 |
| `crates/neko-control/src/warp.rs` | **NEW** `WarpEngineHandle`, `WarpService`, трейты-швы | §7.2/§7.3, §11.2, §12 |
| `crates/neko-control/src/lib.rs` | `pub mod warp` + реэкспорт | граница крейта |
| `crates/neko-control/src/app.rs` | `Inner.warp`, спавн актора + мост событий, 8 обёрток `warp_*` | §11.1, §12.2 |
| `crates/neko-runtime/src/coordinator.rs` | одна строка: `runtime_process_paths.push(warp)` | §13.3, §22.15 |
| `crates/neko-runtime/src/singbox/compiler.rs` | тест `compile_plan` с путём `usque` | §13.3, критерий W-3 п.3 |
| `bins/nekotui/src/main.rs`, `bins/nekotuid/src/main.rs`, `bins/nekotui/src/zapret.rs` | передать `warp: Option<UsqueInfo>` | разрешение ровно один раз при старте |
| `crates/neko-control/tests/warp_slice.rs` | **NEW** вертикальный срез `w`-семантики | §18.1 |
| `scripts/verify-static.py` | утверждения W-3 | §18.2 |
| `docs/working/…25-working.md`, `docs/iteration_reports/…25-report.md`, `CHANGELOG.md`, `project.json` | записи | конец итерации |

**Не трогаем:** `neko-domain/src/warp.rs` (словарь готов), все модули `runtime/src/warp/*` (W-2 готов),
`neko-tui`/`neko-api`/`bins/nekotui/src/warp.rs` (это W-4), `neko-import` и весь `z2` трек,
`zapret2` компиляцию.

---

## 3. Гипотезы и ворота

| # | Гипотеза | Проверка |
|---|---|---|
| H1 | `0012` создаёт `warp_state` с ровно одной строкой и без секретов | тест миграции + отсутствие колонок-секретов |
| H2 | `ensure_row` идемпотентен: 2 вызова → один `ServerId`, `created=false` | тест |
| H3 | удалённая пользователем строка лечится следующим `up` | тест: удалить → `ensure_row` → снова есть |
| H4 | `w`: Primary A → WARP → A, и `previous_primary` не получает WARP-строку | вертикальный срез |
| H5 | `w` при Primary уже не WARP **не** восстанавливает `previous_primary` | §7.3 абзац последний |
| H6 | `down` при неудачном возврате Primary **не** останавливает sidecar | §7.3 OFF п.3 |
| H7 | `Failed` не меняет Primary | §7.2 последнее правило |
| H8 | `compile_plan` с путём `usque` кладёт его в `process_path`; без пути — список не изменился | тест в `singbox` |
| H9 | пустая `VARIANTS` даёт `WarpUnreachable` + incident, и **ничего не создаётся** | тест |
| H10 | `forget` при неудачном возврате Primary не удаляет `account.json` | §11.2 |
| H11 | actor: фейковый `usque`, слушающий порт, даёт `Ready`; смерть — `Failed`; probe `off` дважды → `Failed` + остановка | тесты актора |

| Ворота | Вопрос | Статус |
|---|---|---|
| G-1 | `warp_state` = одна строка, без секретов; БД прошлой версии мигрирует | тест |
| G-2 | `ensure_row` идемпотентен, чинит удалённую строку и ручной порт | 3 теста |
| G-3 | `w`-семантика A→WARP→A; `previous_primary` не WARP; H5/H6 | 4 теста |
| G-4 | `usque` в `process_path` TUN-правила | тест |
| G-5 | пустая `VARIANTS` → `WarpUnreachable`, ноль побочных эффектов | тест |
| G-6 | актёр: старт/готовность/смерть/две неудачные пробы/отмена/осиротевший pid | тесты |
| G-7 | `account.json`/секреты не попадают в `warp_state` (маркеры) | тест |
| G-8 | fmt / check / test / clippy / verify-static | §5 |

---

## 4. Решения этой итерации

**D1. `warp_state` — одна строка, читается и пишется целиком.** Как `dns_journal`. Причина не в
удобстве, а в паре `warp_server_id` + `previous_primary`: две независимые записи оставили бы окно, в
котором Primary уже переключён, а `previous_primary` ещё не записан — и `w` после падения не смог бы
вернуть канал обратно. Write-ahead (§7.3 п.4) пишет `previous_primary` **в той же** записи, что читает
сервис.

**D2. `ensure_row` живёт в сторе.** Контракт строки (имя, `127.0.0.1`, `warp_port(base)`, SOCKS v5) —
это её контракт, и проверять его должен тот, кто её пишет. Через общий `apply_import` нельзя: он не
возвращает id, а `warp_server_id` без id не заполнить.

**D3. Два трейта-шва вместо ослабления правил.** `TunnelEngine` (`up`/`down`/`snapshot`) и
`PrimarySwitch` (`current`/`connect`/`disconnect`). `impl PrimarySwitch for AppService` делегирует
**публичным** `connect_primary`/`disconnect_primary`, поэтому §22.14 соблюдается буквально, а тест
`w`-семантики не поднимает runtime. Это ровно то, что сделала итерация 24 с таблицей вариантов.

**D4. Актёр `WarpEngine` — в `neko-control::warp`, спавнится один раз в `AppService::new`.**
Актор, который строится на каждый вызов, — это два актора на один порт. §12.1: команды по `mpsc(8)`,
состояние наружу — `watch<WarpSnapshot>`. Полный канал = `RuntimeBusy` (§12.2) — это правило §12.2,
которое выживает без реестра операций.

**D5. `OperationRegistry` в W-3 не трогаем.** Его потребитель — список прогресса в UI (W-4). Та же
причина, по которой W-2 не построил актёра без отправителя. В отчёте это будет записано как
ограничение, а не как «сделано».

**D6. `previous_primary` — write-ahead, и OFF восстанавливает только когда Primary — WARP-строка.**
Иначе после ручной смены Primary `w` вернул бы сервер, который пользователь уже выбрал сам (§7.3
абзац последний). Ветка «Primary не WARP» чистит поле и **не** переключает ничего.

**D7. Проба фоном раз в 60 с; два провала подряд → `Failed` + остановка процесса.** §7.2. Один провал
канал не рвёт: WARP «неровный».

**D8. `w` ON проверяет пререквизиты по порядку до всего остального** (зарегистрирован → TOS → движок) —
§7.3 п.1, каждый отказ видимой notice. Ничего не создаётся при отказе.

**D9. `registered_at` пишет только `setup`.** §8.2 называет его справочным: фаза `Absent`
определяется файлом. Проба/старт эту колонку не трогают.

**D10. `forget` при неудачном возврате Primary не удаляет ничего.** §11.2. Порядок: вернуть Primary →
остановить sidecar → удалить файл → очистить поля.

**D11. `RuntimeManager::spawn` получает `warp: Option<UsqueInfo>` рядом с `xray`.** Резолвится в бинаре
один раз, как Xray. Побочный эффект: `release_mode` остаётся литералом `false` в трёх местах — это
вопрос W-3/W-4, а не сюрприз этой итерации.

**D13. Апстрим ZapretGUI — это `git.zapret.moe`, и это не GitHub.** Источник:
`https://git.zapret.moe/zapretdiscordyoutube/zapretgui.git`. С этой машины отвечает (`main` =
`776925240c099f7db1d3ca97a71ec2c2f296c951`, релизный API 200 за 0.66 с), но хост **может быть
недоступен из чужой сети** (CI, другая страна) — это требование maintainer-а, а не оговорка.
Поэтому любой фетчер, который появится в шаге Z2-3, обязан: (1) **сначала проверять доступность** и
отвечать внятной ошибкой, а не висеть; (2) работать по **двойному пину** (тег релиза + sha256
архива), как `usque`/`nfqws2`, — тогда заблокированный хост блокирует обновление, а не сборку;
(3) не считать `zapretgui-main` источником `bin/*.bin`: в репозитории каталога `bin/` нет вообще,
блобы существуют только в опубликованном релизном архиве.

**D12. P0 не « unmet », а «переоценён и сузился» — и Z2-3 больше не заблокирован полностью.** См. §0.1:
списки закрыты на 129/129 локально, блобов 19/61, полных пресетов 23/129. Это меняет статус Z2-3 с
«заблокирован» на «делаемо с таблицей исключений G6», **но выбор источника списков (netzapret vs
релизный архив ZapretGUI) — вопрос maintainer-у**, и до его ответа Z2-3 не начинается: молча
подставлять чужой вендор под имя чужого пресета запрещает §21.1 и G6. В итерацию 25 это входит только
как измерение и запись, не как реализация.

---

## 5. Команды проверок

```
cargo fmt --all -- --check
cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked
cargo test  --workspace --exclude nekotui-win-helper --locked --no-fail-fast
cargo clippy -p neko-store -p neko-control -p neko-runtime --all-targets --all-features --no-deps --locked -- -D warnings
python3 scripts/verify-static.py
cargo test -p neko-control --locked warp
cargo test -p neko-runtime --locked warp
```

**Предсуществующий шум (не наш):** `nekotui-win-helper` не собирается на macOS; у `verify-static.py`
один предсуществующий fail про generated caches (`target/`, `dist/`); `tun_bypass` требует
container-router интерфейс (colima не поднят); workspace-wide `clippy -D warnings` красный ~на 60
предсуществующих находок.

---

## 6. Трекер прогресса

### Recon
- [x] handbook §5, §7.2/§7.3, §8.2/§8.3, §11.2/§11.3, §12.1–§12.4, §13.3, §15.3, §18, §22, §23
- [x] отчёты и рабочие доки итераций 21–24
- [x] `runtime/src/warp/*` (публичное API снято построчно), `domain/src/warp.rs`
- [x] `neko-control`: `dns.rs` (образец сервиса), `zapret.rs::ensure_group`, `app.rs` (AppService/Inner)
- [x] `neko-store`: `migrations.rs`, `actor.rs` (DbMsg/handles/dispatch), `catalog.rs`
- [x] `coordinator.rs` (1202), `singbox/compiler.rs` (259)
- [x] рабочая дока (этот файл)

### Реализация
- [x] ADR-0080 (номер 0080: 0078/0079 из хендбука заняты W-1/W-2)
- [x] `0012_warp_state.sql` + `migrations.rs` (`CURRENT_SCHEMA_VERSION` 11 → 12, `open_v11()`, 8 тестов)
- [x] `neko-store/src/warp.rs` + `actor.rs` (5 `DbMsg`, 5 методов хендла, диспатч)
- [x] `Event::WarpStateChanged`
- [x] `neko-control/src/warp.rs` (актор + сервис + два трейта-шва)
- [x] `AppService`: `Inner.warp`, мост событий, обёртки `warp_*`, `disconnect_primary`/`current_primary`
- [x] `coordinator.rs` (одна строка) + `UsqueResolver` в трёх точках вызова + тест TUN-обхода
- [x] тесты G-1…G-7 (`warp_slice.rs` — 14 тестов; `singbox/compiler.rs` — TUN-обход)
- [x] `verify-static.py` (группы W-3 + **две починки самого скрипта**), `CHANGELOG.md`, `project.json`, docs

### Отчёт
- [x] `docs/iteration_reports/nekotui-rs-iteration-25-report.md`

### Что нашли гейты (в отчёте §6, здесь — чтобы не забыть причину)
- **Сканер делимитеров в `verify-static.py` не умел разбирать lifetime.** Эвристика «есть вторая
  кавычка в строке» съедала `(` в `fn up<'a>(&'a self, …)`, и валидный код объявлялся
  несбалансированным. Теперь распознаёт только настоящие формы литерала (один символ, один escape,
  `\u{…}`); проверено на заведомо сломанном файле — по-прежнему ловится.
- **§22.14-скан стора ругался на собственный guard-тест** правила, который называет `private_key`,
  чтобы доказать его отсутствие. `#[cfg(test)]`-модули вырезаются перед сканом, с явной оговоркой
  о конвенции в месте разреза.
- **§7.3 п.4 был реализован как «стереть»**, а не как «не писать»: после `Failed` → `w` → `w`
  пользователя отключало вместо возврата на его сервер. Исправлено и закреплено тестом (тот же
  тест доказывает §22.17).

---

## 7. Что важно следующей итерации

1. **W-4** — TUI (клавиша `w`, модалка `W`, индикатор в заголовке, русская раскладка `ц`/`Ц`),
   `neko-api` (`/v1/warp/*`), `bins/nekotui/src/warp.rs`. Первый шаг, где пользователь видит WARP.
   Именно там `OperationRegistry` начинает получать `WarpSetup`/`WarpApply`/`WarpTest`.
2. **Z2-4** (бейдж `2`, `engine:<n>`, `doctor` по `lua_compat_ver`) и **Z2-5** (lint + приёмка).
3. **Z2-3 — первый шаг после W-3, и он больше не заблокирован полностью** (§0.1). Нужен **ответ
   maintainer-у** по D12: (a) скачать и запинить релизный архив ZapretGUI, (b) вендорить списки из
   `netzapret` отдельным источником с пометкой, (c) закрыть Z2-3 Flowseal-корпусом и оставить
   ZapretGUI-часть на G6-исключениях. Вариант (a) — единственный, который не меняет смысл имени
   пресета.
4. **Живая регистрация** (`usque register`) — единственное, что наполнит `VARIANTS`, создаст
   `fixtures/warp/usque-config.golden.json` и ответит про `cf_timestamp`. Вопрос к maintainer-у
   без ответа с итерации 23.
5. **W-5** — приёмка на трёх ОС, включая пункт «TUN + Primary=WARP + `curl --proxy socks5h://…`
   даёт `warp=on`» (§20.6 п.7).