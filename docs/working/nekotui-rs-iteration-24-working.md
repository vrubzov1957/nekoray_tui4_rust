# nekotui-rs — iteration 24 working notes (W-2: WARP launch spec, sidecar engine, probe, resolver)

**Назначение файла.** Рабочая память итерации 24: задание, карта кодовой базы, снятые факты, гипотезы и
ворота, план «где что меняем», трекер прогресса. Переживает компакцию контекста. Это **не** отчёт:
отчёт — `docs/iteration_reports/nekotui-rs-iteration-24-report.md`.

**База:** `b6e152f` (итерация 23). **Свободный ADR:** `0079`.
**Схема БД:** `11` без изменений — W-2 не трогает хранилище (`0012_warp_state.sql` — это W-3).

---

## 0. Задание и разбор

Задание (без изменений с итерации 21): zapret2-движок + пресеты и Cloudflare WARP, строго по
`docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md`.

Закрыто: `Z2-0`, `Z2-1`, `Z2-2` (итерации 21–22), `W-0` частично (итерация 22, 3 из 4), `W-1`
(итерация 23, PARTIAL — не закрыт лишь живой прогон регистрации).
Осталось по §5: `Z2-3 → W-2 → Z2-4 → W-3 → Z2-5 → W-4 → W-5`.

### 0.1 Почему Z2-3 не берётся — измерено, а не предположено

Итерация 23 записала предусловие **P0** (§1.4 handbook) как unmet. Эта итерация **перемерила** его
по локальным чекаутам, которые есть у maintainer-а, вместо того чтобы повторить утверждение из
отчёта.

Скрипт по всем 129 пресетам `zapretgui/src/presets/builtin/winws2/*.txt`:

| Метрика | Значение |
|---|---|
| пресетов всего | **129** |
| пресетов, у которых **все** `--hostlist`/`--ipset` разрешаются | **0** |
| пресетов, у которых **все** `--blob=…:@bin/…` разрешаются через `zapret2/files/fake/` | **0** |
| пресетов, разрешающихся полностью (списки **и** блобы) | **0** |
| различных недостающих list-файлов | **89** |
| различных недостающих blob-файлов | **49** |

Пять самых востребованных недостающих списков встречаются в **129 из 129** пресетов:
`ipset-ru.txt`, `ipset-dns.txt`, `ipset-exclude.txt`, `netrogat.txt`, `git-zapret-moe.txt`.
То есть дело не в «двух-трёх недостающих файлах», а в том, что **ни один** пресет не собирается.

Проверено, где именно их нет:
* `/Users/user/Dev/zapretgui-main` — это **исходники приложения**: `src/lists/` содержит 7 `.py`
  (Python-модули менеджера списков), а не `.txt`; каталога `bin/` нет вообще; `find` по `*.bin`
  даёт 0 совпадений.
* `/Users/user/Dev/zapret-discord-youtube` — `lists/` (6 файлов: `ipset-all.txt`,
  `ipset-exclude.txt`, `list-exclude.txt`, `list-general.txt`, `list-google.txt`) и `bin/`
  (21 файл) есть, но **имена не совпадают** с требуемыми (`ipset-ru.txt` там нет, есть
  `ipset-all.txt`; `list-general.txt` вместо `youtube.txt`/`discord.txt`). Это другой вендор
  Flowseal со своим набором имён, а не тот, на который ссылаются пресеты ZapretGUI.
* `/Users/user/Dev/zapret2` — `files/fake/` содержит 47 `.bin`, но состав другой
  (`tls_clienthello_google_com_tlsrec.bin` и т. п.); из 49 недостающих блобов пресетов там
  закрывается меньшинство.

**Вывод.** Строить `zapret-pack` сейчас — значит построить пак из **нуля** стратегий и напечатать
таблицу исключений G6 на 129 строк. Это артефакт нулевой ценности: у пользователя не появится ни
одной рабочей стратегии, а `curated.toml` пришлось бы заполнять именами, которых в паке нет (гейт
G8 тогда отвергнет билд). Z2-3 остаётся **заблокированным по P0**, и это теперь измерено, а не
процитировано.

**Что можно сделать для Z2-3 без P0** (вне объёма этой итерации): сам парсер
`z2preset.rs` + гейты G1–G5 на **рукописных** фикстурах. Это не Z2-3, потому что §10.3 G6/G8 и
§5 Z2-3 требуют настоящего пака; отмечается как кандидат в §7.

### 0.2 Объём итерации 24 — W-2 целиком + `bin/usque` в релиз

**W-2** (handbook §5) — единственный следующий шаг, который ни на чём не упирается: он не требует
живой регистрации (таблица `VARIANTS` по закону W-0 пуста, и код обязан это пережить честно), не
требует P0 и не требует UI. Файлы по §5: `neko-runtime/src/warp/{variants,spec,engine,probe,resolver}.rs`.

**Плюс `bin/usque` в релизный архив.** Это первым пунктом стоит в §9 отчёта итерации 23 и §7
рабочей доки 23 («пока этого нет, установка из релиза не может зарегистрироваться, а changelog
обещает фичу, которую установщик не распаковывает»). Правка маленькая (три скрипта + `xtask
package`), но она делает правдивым уже написанное в CHANGELOG и проверяется существующим
`verify-release-bundle.py`. Сделать её отдельно от W-2 было бы растягиванием на итерацию ради
трёх строк.

---

## 1. Первичные данные, снятые в этой итерации (не из памяти)

### 1.1 `usque socks` — argv подтверждён ещё раз, на этот раз на живом бинарнике

`warp-w0-findings.md` §4 читал `cmd/socks.go`. Здесь то же проверено **запуском** пинованного
`darwin/arm64` бинарника (`target/nekotui-tools/bin/usque`, v4.2.1):

```
$ usque socks --help
```

Ключевое для `spec::render`: `-c/--config` — **persisted-флаг корня**, `-b/--bind`,
`-p/--port`, `--http2` переключает транспорт на TCP/HTTP-2 (иначе QUIC/HTTP-3). Никакого
`-s`/`--on-connect`-short-флага для SNI нет (research ошибался).

### 1.2 Транспорт и endpoint — как это на самом деле выбирается

`config.SelectEndpointFromConfig` в пинованном исходнике: при `--http2` берётся `endpoint_h2_v4`
(с откатом на константу `162.159.198.2`, если поле пустое), иначе `endpoint_v4`. SNI один и тот же
(`consumer-masque.cloudflareclient.com`) для обоих транспортов.

**Следствие для `VARIANTS`, важное для архитектуры:** вариант — это **пара «транспорт × какое
поле endpoint используется»**, а не список хостов. Handbook §6.2 описывает
`WarpVariant { endpoint: &'static str }`, но адрес не константа — он приходит из аккаунта
(`warp::account::WarpAccount::endpoint_v4` / `endpoint_h2_v4`). Это расхождение handbook и
измеренного факта фиксируется в ADR-0079, а не замалчивается.

### 1.3 `VARIANTS` пустая — и код обязан это пережить

Правило W-0: таблица содержит **только** варианты, давшие `warp=on` хотя бы раз. Ни один не
измерен (итерация 22 §5). Значит:

* `VARIANTS` — пустой статический массив, и это **не** заглушка, а требование;
* `warp up` при пустой таблице обязан вернуть `WarpUnreachable` с честным `detail`, а не
  «нет вариантов» молча или, хуже, выбрать первый и объявить туннель рабочим;
* тесты состояния автомата всё равно проверяемы, потому что перебор вариантов тестируется на
  **явно заданной** таблице, а не на `VARIANTS`.

### 1.4 `run.pid` и `ProcessIdentity` — уже есть, переиспользуем

`neko_platform::identity::ProcessIdentity::{current, inspect}` возвращает `(pid, start_id)`;
`neko-runtime::xray` и `zapret/supervisor` уже пользуются тем же приёмом для осиротевших
процессов. W-2 не изобретает третью проверку «жив ли это наш процесс».

---

## 2. Карта кодовой базы (что где менять)

| Файл | Что меняется | Зачем |
|---|---|---|
| `docs/adr/ADR-0079-warp-variant-is-a-transport-not-a-host.md` | **NEW** | §22.25, X1; решения W-2 |
| `crates/neko-runtime/src/warp/resolver.rs` | **NEW** `UsqueResolver`, `UsqueInfo` | §13.2, зеркало `XrayResolver` |
| `crates/neko-runtime/src/warp/variants.rs` | **NEW** `WarpVariant`, `WarpTransport`, `VARIANTS` | W6, §6.2 |
| `crates/neko-runtime/src/warp/spec.rs` | **NEW** `render()`, `WarpLaunch` | §6.2 |
| `crates/neko-runtime/src/warp/probe.rs` | **NEW** `parse_trace()`, `probe()` | §12.4 |
| `crates/neko-runtime/src/warp/engine.rs` | **NEW** `RunningWarp`, `run.pid`, осиротевший pid | §7.2, §12.3 |
| `crates/neko-runtime/src/warp/mod.rs` | 4 новых `pub mod` + реэкспорт | §4 |
| `crates/neko-runtime/src/warp/account.rs` | реэкспорт/правки по мере надобности | — |
| `crates/neko-platform/src/paths.rs` | `warp_run_pid_file()`, `warp_sidecar_log_file()` | §8.3 (в W-1 было 4 пути, лог и pid ещё нет) |
| `tools/xtask/src/main.rs` | `package()` кладёт `bin/usque[.exe]` | §20.1 |
| `scripts/archive-release.py` | `REQUIRED_MEMBERS += bin/usque` | §20.1 |
| `scripts/verify-release-bundle.py` | `required += bin/usque` | §20.1, §18.2 |
| `scripts/install.sh`, `install.ps1` | копирование + `chmod` + `NEKOTUI_USQUE` | §20.1, §17.1 |
| `scripts/package.sh`/`package.ps1` (если есть список) | `bin/usque` | §20.1 |
| `scripts/run-package.sh`/`run-package.ps1` | проверка наличия + `NEKOTUI_USQUE` | §17.1 |
| `scripts/verify-static.py` | утверждения W-2 + `bin/usque` | §18.2 |
| `docs/architecture/warp-w0-findings.md` | §8: что показала реализация W-2 | §26 |
| `docs/upstream-pinning.md`, `THIRD_PARTY_NOTICES` |usque: «в архиве» | §20.4 |
| `CHANGELOG.md`, `project.json`, `justfile` | записи | конец итерации |

**Не трогаем:** `neko-store` (миграция `0012` — W-3), `neko-control` (`WarpService` — W-3),
`neko-tui`, `neko-api`, оба бинаря, `coordinator.rs` (§22.15 — одна строка, W-3), `zapret/*`.

---

## 3. Гипотезы и ворота

| # | Гипотеза | Проверка |
|---|---|---|
| H1 | `spec::render` — чистая функция: один и тот же аккаунт+вариант даёт побайтово тот же `argv` и `config_json` | два вызова + golden |
| H2 | `config.json`, который пишет `render`, **читается** пинованным `usque` | запуск `usque socks -c <наш файл>` и наблюдение ошибки: если файл невалиден, бинарь ругается на поле; если валиден — уходит в сеть |
| H3 | `--http2` выбирает `endpoint_h2_v4`, без него — `endpoint_v4` (по §1.2) | golden на обоих транспортах |
| H4 | `parse_trace` на мусоре даёт `Error`, а не `Off` | тест на 4 фикстурах + мусор |
| H5 | фейковый `usque`, слушающий порт, доводит движок до `Ready`; упавший — до `Failed` ≤ 2 с | shell-скрипт в tempdir |
| H6 | осиротевший pid с **чужой** `ProcessIdentity` не убивается | тест с подменённым `start_id` |
| H7 | добавление `bin/usque` в релиз не ломает существующую проверку бандла | `verify-release-bundle.py` на собранном бандле |
| H8 | `warp up` при пустой `VARIANTS` → `WarpUnreachable` с внятным `detail` | тест |

| Ворота | Вопрос | Статус |
|---|---|---|
| G-1 | `render` даёт `socks -b 127.0.0.1 -p <port> -c <path>` + `--http2` только для H2 | тест |
| G-2 | `config.json` = 10 полей `usque`, без `license` | golden + приём бинарником |
| G-3 | `parse_trace`: `on`/`plus`/`off`/мусор | 4+ теста |
| G-4 | фейковый `usque` → Ready; kill → Failed ≤ 2 с | тест |
| G-5 | чужой `ProcessIdentity` не убит; своя — убита | 2 теста |
| G-6 | `config.json` и `run.pid` удаляются на **любом** пути, включая ошибку | тест |
| G-7 | `run.pid`/`config.json` 0600 на unix | тест на tempdir |
| G-8 | пустая `VARIANTS` → `WarpUnreachable` | тест |
| G-9 | `bin/usque` в бандле, `verify-release-bundle.py` зелёный | прогон |
| G-10 | fmt / check / test / clippy / verify-static | §5 |

---

## 4. Решения этой итерации

**D1. `bin/usque` едет в этой же итерации, а не отдельной.** Правка в трёх скриптах плюс `xtask`
занимает меньше, чем один прогон тестов, а её отсутствие делает текст CHANGELOG неправдой. Отдельная
итерация на это — это итерация ради итерации.

**D2. `WarpVariant` несёт транспорт, а не адрес (ADR-0079).** Handbook §6.2 показывает
`endpoint: &'static str`; измеренный факт (§1.2) — адрес приходит из аккаунта, а различаются
транспорт и **какое поле** используется. Тип меняется на
`WarpVariant { id, transport }`, где `transport` сам выбирает поле. Это убирает `&'static str`,
который иначе пришлось бы заполнять константой `162.159.198.2` **и** допускал бы рассинхрон с
реальным `endpoint_v4` аккаунта — то есть тихий туннель не туда.

**D3. `VARIANTS` пустая, и это проверяемое требование, а не заглушка.** См. §1.3. Тест G-8
фиксирует поведение при пустой таблице, чтобы пустая таблица не была тихо «починена» в будущей
итерации без ADR.

**D4. `spec::render` принимает `port` и пишет путь, но не создаёт файлов.** Рендер — чистая функция
(§6.2); запись атомарная с режимом 0600 — отдельный шаг в движке, чтобы тест рендера не зависел от
прав доступа. Секрет остаётся на диске ровно на время жизни sidecar-а (§13.4).

**D5. `probe::parse_trace` различает `Error` и `Off`.** `warp=off` — это честный ответ Cloudflare
«вы не через WARP» и он actionable; `Error` — мусор в теле. Схлопывать их в одно значение значит
показать пользователю «не работает» там, где на самом деле «не считывается».

**D6. Актёра `WarpEngine` (mpsc/watch) в W-2 не делаем.** §12.1 описывает его как tokio-актор с
командами и `watch<WarpSnapshot>`, но его потребитель — `WarpService` в W-3. В W-2 есть ровно
одна внутренняя модель: `RunningWarp` (владение процессом, как `RunningXray`) + чистые функции.
Актор добавляется вместе с единственным, кто в него отправляет команды; вариант без отправителя —
мёртвый код (та же причина, по которой в итерации 23 не добавлялся `WarpStateChanged`).

**D7. Семейство адресов, у которого нет адреса, отключается флагом, а не изобретается.** Измерено
(§8.2 `warp-w0-findings.md`): движок парсит `ipv4` **и** `ipv6` до того, как слушать, и пустое значение
— это выход при старте (`Failed to parse IPv6 address: ParseAddr("")`), а не туннель, молча идущий по
IPv4. `-F`/`-S` есть у движка и делают ровно то, что нужно; у аккаунта с **ни одним** адресом запуск
`-F -S` даёт слушателя над соединением, которого не может быть, — это `Ready` поверх невозможного,
поэтому `render` отказывает. Порядок токенов фиксирован (`-F`, `-S`, затем `--http2`), поэтому argv
остаётся золотым, а не функцией порядка проверок. Поправка — в ADR-0079; для аккаунта с обоими
адресами формула §6.2 не изменилась.

**D8. `verify-release-bundle.py` чинится, а не обходится.** Первый прогон smoke упал не на `bin/usque`:
`METADATA_FILES` не знает про `install-zapret{,.sh,.ps1}`, которые `prepare-release-metadata.sh` пишет
в `checksums.txt` с итерации 21. Значит сборочный job релизного workflow (`verify-release-bundle.py
dist`) падал бы **на каждом релизе** — проверка, которая запускается только на собранном бандле, то
есть нигде в CI. Исправлено перечислением семи активов; это была единственная причина, по которой
smoke не проходил.

---

## 5. Команды проверок

```
cargo fmt --all -- --check
cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked
cargo test  --workspace --exclude nekotui-win-helper --locked --no-fail-fast
cargo clippy -p neko-domain -p neko-runtime -p neko-platform --all-targets --all-features --no-deps --locked
python3 scripts/verify-static.py
cargo run -p xtask --locked -- upstream-check
cargo run -p xtask --locked -- package          # stages bin/usque
python3 scripts/verify-release-bundle.py dist/<platform>   # G-9
cargo test -p neko-runtime --locked warp
```

**Предсуществующий шум (не наш):** `nekotui-win-helper` не собирается на macOS; у
`verify-static.py` один предсуществующий fail про generated caches (`target/`, `dist/`).

---

## 6. Трекер прогресса

### Recon
- [x] handbook §0–§23 + приложения прочитаны
- [x] отчёты и рабочие доки итераций 21, 22, 23 прочитаны
- [x] ADR-0076/0077/0078 прочитаны, `warp-w0-findings.md` перечитан
- [x] P0 перемерен по трём локальным чекаутам (см. §0.1) — ** unmet, 0/129**
- [x] `usque socks --help` на живом бинарнике
- [x] карта кодовой базы (runtime/xray как образец, platform identity/paths, xtask package)
- [x] рабочая дока (этот файл)

### Реализация
- [x] ADR-0079
- [x] `resolver.rs`
- [x] `variants.rs`
- [x] `spec.rs`
- [x] `probe.rs`
- [x] `engine.rs`
- [x] paths: `warp_run_pid_file`, `warp_sidecar_log_file`
- [x] `bin/usque` в xtask package + 4 скрипта
- [x] тесты G-1…G-9
- [x] verify-static, justfile, docs, THIRD_PARTY_NOTICES, CHANGELOG, project.json

### Отчёт
- [x] `docs/iteration_reports/nekotui-rs-iteration-24-report.md`

### Что вышло за план (и почему)
- **D7/D8** — см. §4: измеренный запуск движка на нашем `config.json` и упавший smoke дали два
  решения, которых в плане не было.
- **G-9 собран на реальном бандле иначе, чем планировалось:** локально собирается только хостовая
  платформа, поэтому `verify-release-bundle.py` (ему нужны все пять архивов) прогнан через
  network-free smoke на пяти фабричных бандлах, а реальный бандл проверен штатным для CI путём —
  `archive-release.py` (он и есть `verify_staging` с `REQUIRED_MEMBERS`) плюс `tar -tvzf`, где
  `bin/usque` лежит с `0755`.
- **clippy `-D warnings` на workspace красный и до нас:** ~60 находок в `neko-store`, `neko-import`,
  `neko-platform` (`paths.rs:100`, `paths.rs:435` — не наши строки). Четыре `doc_markdown`
  (`PowerShell` ×2, `IPv6` ×2) починены, потому что они блокировали команду гейта на
  `neko-domain`/`xtask`; ноль находок в коде этой итерации.
- **Один тест падает по окружению:** `tun_bypass::the_rule_set_answers_the_platform_and_the_machine_separately`
  требует, чтобы на машине существовал container-router интерфейс (`container_router_networks()`), а
  colima/docker сейчас не поднимены. Файл не трогали.

---

## 7. Что важно следующей итерации

1. **W-3** — `neko-control/src/warp.rs`, миграция `0012_warp_state.sql`, `neko-store/src/warp.rs`,
   одна строка в `coordinator.rs` (§22.15). Это первый шаг, где WARP становится видим в UI.
2. **Z2-3 остаётся заблокированным по P0.** Нужен **дистрибутив** ZapretGUI (`lists/` + `bin/`),
   а не исходники. Пока его нет, разумный Z2-3 — только парсер `z2preset.rs` на рукописных
   фикстурах, и это надо честно назвать «половиной шага».
3. **Открытый вопрос к maintainer-у** (из итерации 23, без ответа): авторизовать ли живой
   `usque register`. Это единственное, что наполнит `VARIANTS`, закроет `warp-w0-findings.md` §5 и
   решит вопрос про `cf_timestamp` в UTC.
4. **W-4** — TUI/API/CLI после W-3.