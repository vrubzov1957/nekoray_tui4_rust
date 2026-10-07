# nekotui — zapret2 + WARP — Implementation Foundation Handbook v1

**Статус:** проект архитектурной конституции bootstrap и последующей разработки двух новых подсистем: движка `zapret2` (`nfqws2`) внутри существующего контейнерного exit и аварийного канала WARP. После утверждения заменяет `nekors-zapret2-research-v1` везде, где они расходятся.
**Дата:** 2026-10-05
**Имя файла:** `nekors-zapret2-implementation-foundation-handbook-v1.md` (как запрошено; в коде и ADR проект называется `nekotui`, crate-ы `neko-*`).

**Отношение к другим документам**

| Документ | Статус относительно этого |
|---|---|
| `docs/architecture/implementation-foundation-handbook-v1.md` (**Base Handbook**) | Действует целиком. ID-типы, `PublicError`, `DbActor`, `AppService`, event-модель, perf-инварианты §1.1 — не переопределяются. |
| `docs/architecture/zaprs-implementation-foundation-handbook-v1.md` (**Zapret Handbook**) | Действует для IR, `.bat`-конвертера, content-addressed assets, тестера, `zapret://`. Его разделы про host-движки (`winws`, `zapretd`, macOS launchd) **устарели** с ADR-0041/0044 и не развиваются. |
| `docs/adr/ADR-0001 … ADR-0075` | Действуют. Этот документ ссылается на них по номеру и **не переоткрывает** их. |
| `nekors-zapret2-research-v1` | Обоснование. Где этот документ и research расходятся — **побеждает этот документ** (раздел 1.2 перечисляет расхождения). |

---

## 0. Как пользоваться документом

Документ самодостаточен. Следующий исполнитель (человек или LLM) не проектирует систему заново: развилки research закрыты в §2, исполнимая последовательность — в §5, критические контракты — в §6–§9. Порядок чтения для bootstrap: **§1 → §2 → §3 → §5** строго по шагам, остальное — по мере надобности каждого шага. **§22 обязателен перед любым отклонением.**

Условные обозначения:
- **Z** — подсистема zapret2 (шаги `Z2-0 … Z2-5`).
- **W** — подсистема WARP (шаги `W-0 … W-5`).
- «Проверено» — я прочитал код/файл или запустил измерение в этом проходе. «**Не проверено в песочнице**» — утверждение взято из research или от третьей стороны, и в шаге bootstrap есть конкретная проверка, которая его подтверждает или опровергает до начала зависимого кода.

---

## 1. Что проверено в этом проходе и что исправлено относительно research

### 1.1 Проверено по репозиторию и по загруженным архивам

| Факт | Источник | Следствие |
|---|---|---|
| Контейнерный exit — штатный путь zapret: `exit.rs`, `carrier.rs`, `Dockerfile`, `entrypoint.sh`. Host-движки (`engines/`) demoted, ADR-0044. | код | zapret2 реализуется **только** в контейнерном exit. Host-пути для z2 нет и не появится. |
| Entry-point читает `argv.txt` через `$(cat argv.txt)`, один токен на строку; токен с пробелом — ошибка записи. | `entrypoint.sh`, `exit.rs` | Тот же контракт для `nfqws2`. Значения Lua-аргументов с пробелами/кавычками — `IncompatibleField`. |
| `argv_with_queue` — единственное место, добавляющее `--qnum`; `capture::ruleset` — единственный источник nft-правила. | `exit.rs` docs | Для z2 оба переиспользуются без форка. |
| `CompileTarget`: `WinwsArgv`, `NfqwsArgv`, `ZapretdToml`. `compile(spec, target)`. | `compiler.rs` | Добавляется `Nfqws2Argv`. |
| IR: `ZapretStrategySpec { window, profiles: Vec<ZapretProfile{filter, ops: Vec<Technique>, cutoff}>, hostlists, payloads, provenance, engine_compat, ir_schema_version }`; правило: аддитивные optional-поля не требуют bump `IR_SCHEMA_VERSION`. | `neko-domain/src/zapret.rs` | IR v2 вводится **аддитивно**, без bump и без миграции `ir_json`. |
| Миграции: `0001…0008`, `0010`; **`0009` лежит в `crates/neko-store/repairs/`**, не в `migrations/`. | `migrations.rs` | Следующие номера — **`0011`** и **`0012`**. Research ошибся только в предположении, что `0009` «потерян». |
| Порты: `ports.rs` в `neko-domain`: база 2080, AUX-пул `base+1 … base+15`, ADR-0063. Пул делят runtime-аллокатор и exit, владелец — `neko-control` (ADR-0059). | `ports.rs`, ADR-0047/0059/0063 | WARP получает **собственный** фиксированный порт `base+16`, вне пула. |
| ADR-0042: zapret exit — только AUX, Primary запрещён (иначе вся машина зависит от контейнера, а он — не туннель). | ADR-0042 | WARP — **не** zapret exit. Он настоящий туннель, поэтому Primary для него допустим (§2, W3). |
| Xray sidecar (ADR-0015): внешний процесс на loopback SOCKS, sing-box остаётся владельцем user-facing SOCKS/TUN/учёта, к sidecar обращается через `synthetic_socks_spec`. | `xray/mod.rs`, `coordinator.rs` | Шаблон sidecar-а. WARP его **не расширяет**, а переиспользует идею проще (§2, W2). |
| **Петля TUN→sidecar решена существующим механизмом:** в TUN-маршруте стоит правило `{"inbound":["tun-in"],"process_path":[…],"outbound":"direct"}`; список `runtime_process_paths` собирается в `coordinator.rs` из путей sing-box, xray и `current_exe`. | `singbox/compiler.rs` (`compile_tun…`), `coordinator.rs` ~1202 | `usque` добавляется в этот список одной строкой. Research просил «подтвердить» — подтверждено. |
| Ключи `w` и `W` в `input.rs` **свободны**; `z` = zapret, `Z` = DNS; русская раскладка нормализуется (`ц`→`w`). | `neko-tui/src/input.rs` | `w` = WARP toggle, `W` = WARP-окно. |
| `ServerSpec` — закрытый enum из 7 вариантов; `Socks` используется в 18 местах; `RequiredBackend { SingBox, Xray }`. | `neko-domain/src/server.rs` | Новый вариант `ServerSpec` для WARP **отвергнут** как слишком дорогой (§2, W2). |
| Образец «новая подсистема»: DNS — `neko-domain/dns.rs`, `neko-runtime/dns/*`, `neko-control/dns.rs`, миграция `0010`, события `DnsStateChanged`, CLI `bins/nekotui/src/dns.rs`, маршруты `/v1/dns/*`. | код | WARP строится по тому же образцу, файл в файл. |
| `reqwest` собран с `native-tls` и фичей `socks`; ADR-0050 запрещает rustls для проб через desync. | `Cargo.toml` | WARP-проба и регистрация используют тот же клиент. |
| Нет `.github/workflows` с release-конвейером для zapret2/usque; есть `ci.yml`, `native.yml`, `extended.yml`, `release.yml`. | `.github/` | CI-расширения — §19. |

### 1.2 Измерения на загруженных архивах (новые данные, которых нет в research)

Я прогнал скрипт по `zapretgui.zip` (каталог `src/presets/builtin/winws2/`, 129 готовых пресетов) и по `zapret2.zip` (индекс Lua: **235** функций `^function name(` в `lua/*.lua`).

| Измерение | Результат |
|---|---|
| Готовых пресетов winws2 в zapretgui | **129** |
| Пресетов, у которых **каждая** `--lua-desync` функция есть в upstream-Lua | **99** (77 %) |
| Из них пресетов «Flowseal-портов» (`general*`) | **83 из 83** проходят |
| Флагов командной строки, **отсутствующих** в `docs/manual.en.md` zapret2 | **0** |
| Приватные `--lua-init` модули (`custom_funcs.lua`, `custom_diag.lua`, `zapret-multishake.lua`, `fakemultisplit.lua`, `fakemultidisorder.lua`) | перечислены в **каждом** из 129 пресетов как boilerplate-шапка, но нужны только пресетам, чьи функции реально оттуда |
| Функции, которых нет в upstream и которые блокируют остальные 30 пресетов | `hostfakesplit_multi` (25), `tls_multisplit_sni` (8), `tls_aggressive`, `tls_fake_flood` (по 2), единицы прочих |
| Flowseal-порты **без** суффикса «game filter» и без версии в имени | **18** (`general ALT`, `ALT2…ALT8`, `ALT10`, `ALT2 + syndata`, три `FAKE TLS AUTO ALT*`, `FAKE TLS AUTO`, `FAKE TLS AUTO v2`, три `SIMPLE FAKE*`) |
| Окно захвата «game filter» вариантов | добавляет `1024-65535` в TCP и UDP-окно; базовые варианты — `80,443,2053,2083,2087,2096,8443` + UDP `443,19294-19344,50000-50100` |

**Выводы, меняющие research:**

1. Гейт совместимости — **по использованным функциям**, а не по `--lua-init`. Research считал «668 из 767 секций» (каталог фрагментов); корректная и более полезная метрика — **готовые пресеты**: 99 из 129. Нечего изобретать «сборщик пресетов из секций» в MVP.
2. Шапка из пяти приватных `--lua-init` **вырезается конвертером**; если после этого какая-либо функция не найдена в индексе pinned-Lua, пресет отвергается построчной ошибкой.
3. Все 83 Flowseal-порта проходят гейт, но в пак идут **18** базовых: «game filter» расширяет окно NFQUEUE до всего непривилегированного диапазона портов, что на Linux-контейнере означает CPU-цену на каждый UDP-пакет. Это отложено (§3.2).

### 1.3 Расхождения с `nekors-zapret2-research-v1`

| Research | Здесь | Почему |
|---|---|---|
| Вендорить «curated-пак из 668 секций каталога» | Вендорить **готовые пресеты** по allowlist; каталог секций — только библиотека на будущее | Измерение 1.2: готовых пресетов хватает, секции требуют сборщика |
| W3: таблицы `warp_accounts` и `warp_variants`, виртуальный вид `WARP` | Один файл секретов `warp/account.json` (0600) вне SQLite, одна строка состояния `warp_state`, варианты — compile-time данные, **без** виртуального вида | Минимум сложности (§2, W2–W4): секреты не попадают ни в БД, ни в backup, ни в экспорт **по построению**; вид не нужен — достаточно модального окна |
| W1: «sidecar на AUX-порту из пула, как zapret exit» | Sidecar на **фиксированном** порту `base+16` вне пула; WARP присутствует в списке серверов как **обычная SOCKS-строка** | AUX, Primary, TUN, тестер, системный прокси работают без изменений в coordinator и без нового `ServerSpec` |
| W2: «WARP может быть Primary» | Подтверждено, реализовано через обычную SOCKS-строку | Снимает необходимость обобщать Xray-слот |
| «Подтвердить: как sidecar обходит TUN» | Подтверждено: `process_path` → `direct` | §1.1 |
| «ADR-0076/0077» | Нумерация сохраняется, добавлены 0078–0079 | §22 |

### 1.4 Не проверено в песочнице (с процедурой проверки)

| Утверждение | Откуда | Где закрывается |
|---|---|---|
| Раскладка конфига `usque` (`config.json`: `private_key`, `endpoint_v4/v6`, `endpoint_pub_key`, `license`, `id`, `access_token`, `ipv4`, `ipv6`) | research, чтение исходника | Шаг **W-0**: реальный `usque register`, фикстура `fixtures/warp/usque-config.golden.json` |
| `api.devices.cloudflare.com` отвечает из РФ, `api.cloudflareclient.com` — нет; порядок адресов `.1/.2` и h2/h3 | сообщение третьей стороны (LxBox v2.23.0) | Шаг **W-0**, на машине maintainer-а в целевой сети |
| Нужен ли валидный X25519-ключ в первом `POST /reg` | LxBox | Тест регистрации в **W-0** |
| `nfqws2 --dry-run` не валидирует имена Lua-функций | research (наблюдение), подтверждается устройством `--dry-run` | Шаг **Z2-0** (проверка в CI, §19) |
| Сборка `nfqws2` — UPX-упакованный статический ELF, `lua_compat_ver 6` | research | Шаг **Z2-0** (`xtask` проверяет баннер) |
| Какие стратегии z2 реально работают в вашей сети | — | Тестер (§12); **выводов «z2 лучше z1» не делается** |
| **Списки (`lists/*.txt`) и блобы (`bin/*.bin`), на которые ссылаются пресеты zapretgui, отсутствуют во всех загруженных архивах.** 18 базовых Flowseal-портов ссылаются на 21 файл списков (`ipset-ru.txt`, `ipset-dns.txt`, `ipset-exclude.txt`, `youtube.txt`, `discord.txt`, `googlevideo.txt`, `netrogat.txt`, `git-zapret-moe.txt` и др.); `zapretgui.zip` — исходники приложения, а не его дистрибутив. | измерение 1.2 + поиск по `zapretgui.zip`, `netzapret.zip`, `nekotui.zip` | Шаг **Z2-3, предусловие P0**: получить дистрибутив ZapretGUI, положить `lists/` и `bin/` в каталог, чей tar-digest пинится в `upstream/zapretgui-source.toml`; гейт G6 (§10.3) исключает всё, что не разрешилось |

---

## 2. Зафиксированные решения

Каждая строка — одно решение. «Trade-off» — цена, которая принимается осознанно.

### 2.1 zapret2

| # | Вопрос | Решение | Trade-off |
|---|---|---|---|
| **Z1** | Один образ или два? | **Один образ `nekotui-zapret-ctr`, два движка.** В образ добавляются `/opt/zapret2/nfqws2` и `/opt/zapret2/lua/*.lua`. Движок выбирается **per-exit** файлом `engine` в bundle (`nfqws` по умолчанию, `nfqws2`). Entry-point запускает ровно один из них. | Образ растёт на сотни КБ; зато нет второго Dockerfile, второго `just`-рецепта и второго carrier-пути. |
| **Z2** | Как хранить z2-стратегию в IR? | **Аддитивно.** В `ZapretStrategySpec` появляются `engine: EngineFamily` (serde-default `Nfqws1`) и `nfqws2: Option<Nfqws2Program>`. Для `Nfqws2` поле `profiles` пусто, программа лежит в `nfqws2`. **Типизированный `Technique` не расширяется.** `IR_SCHEMA_VERSION` не меняется. | z2 — это упорядоченные Lua-инстансы с произвольными именами и аргументами; пытаться втиснуть их в `Technique` значит построить плохой второй язык. Цена — второй компилятор рядом с первым, но он тривиален (§9). |
| **Z3** | Единая группа или вторая? | **Одна виртуальная группа `Zapret`.** Движок виден бейджем `1`/`2` в колонке стратегии и фильтром. Никакой второй группы. | Смешанный список; зато сохраняются ADR-0036/0060/0062 и вся навигация. |
| **Z4** | Порядок в списке | Диапазоны `sort_order`: **Flowseal z1 → 0…999**, **Flowseal-порты на z2 → 1000…1999**, **curated z2 → 2000…2999**, **пользовательское и импортированное → 3000+**. Пользователь переключает сортировку клавишами `0…4` (ADR-0049: сортировка — вид, не данные). | Flowseal-z1 стоит выше всего по умолчанию, как вы просили; «работающие всплывают» — отдельной клавишей, а не принудительно. |
| **Z5** | Где вендорить стратегии? | **При сборке пака (maintainer-ом), не при установке.** `xtask zapret-pack` читает pinned-коммит `zapretgui`, применяет **механические гейты** (§10.3) и пишет `packaging/zapret-pack/pack-v1.jsonl.deflate`, который **вшивается в бинарь** (`include_bytes!`). Пользователь получает пак офлайн: `nekotui zapret pack install` (идемпотентно, §10.5). | Пак нужно пересобирать и коммитить при апдейте источника; зато установка не зависит от сети и от формата чужого репозитория. |
| **Z6** | Объём пака в MVP | **Allowlist `packaging/zapret-pack/curated.toml`.** MVP: **18** Flowseal-портов на z2 + до **12** curated (проходят гейты). Остальные 70+ готовых пресетов и весь каталог секций — вне пака. | Меньше выбора в тестере; зато каждая строка пака осознанно протестирована и объяснима. |
| **Z7** | Блобы и списки | **Те же content-addressed assets**, что у z1 (`AssetRef`, `assets::materialise`), включая блобы. В образе **нет** `files/fake`. | Пак крупнее на размер блобов; один механизм вместо двух. Cap: каждый asset ≤ 1 MiB, итоговый пак ≤ 8 MiB (§10.3). |
| **Z8** | Версионная связка | Бинарник `nfqws2` и каталог `lua/` пинятся **вместе** в `upstream/zapret2.toml`; `lua_compat_ver` из баннера бинарника проверяется в `xtask` и в `nekotui doctor`. | Нельзя обновить Lua отдельно от бинарника — это и есть смысл пина. |
| **Z9** | Валидация Lua-функций | **Индекс функций pinned-Lua** строится `xtask zapret-lua-index` (`^function name(`), коммитится как `packaging/zapret-pack/lua-index.txt`, используется компилятором и пак-билдером. Каждое имя из `--lua-desync` обязано быть в индексе. | `--dry-run` их не проверяет (research); без индекса опечатка превращается в «движок поднялся и ничего не делает». |
| **Z10** | UDP/QUIC/voice | В MVP **честно маркируются** как «не проверяется тестером»: проба — HTTPS (`MVP_TARGETS`). Стратегии с UDP-профилями **не отвергаются**, но строка получает пометку «TCP-проба». | Тестер не измеряет голос и QUIC; расширение проб — отложено (§3.2). |
| **Z11** | Оркестраторы (`circular`, `--in-range` кроме `x`) | **Исключены гейтом пак-билдера в MVP.** Компилятор в рантайме возвращает `IncompatibleField` для них. | Часть пресетов отпадает; причина — `WindowSpec` не знает направления, а `capture` ставит только исходящее правило. |

### 2.2 WARP

| # | Вопрос | Решение | Trade-off |
|---|---|---|---|
| **W1** | Движок | **`usque`** (Go, MIT, статический бинарник), pinned в `upstream/usque.toml`, **вшит в релизный архив** как `bin/usque` (как `xray`). Не форк sing-box, не `warp-cli`, не WireGuard-WARP. | Второй внешний бинарник в архиве. **Вшивается именно потому, что WARP — аварийный компонент:** его нельзя докачать, когда интернета нет. |
| **W2** | Как WARP встраивается в runtime | **WARP — подсистема, владеющая одним loopback-SOCKS sidecar-ом на фиксированном порту `ports::warp_port(base) = base + 16`**, плюс **одна обычная SOCKS-строка** `127.0.0.1:<warp_port>` в обычной группе `WARP`. Никакого нового `ServerSpec`, `RequiredBackend`, `GroupKind`, `RuntimeConnection`-варианта и никаких правок coordinator, кроме одной строки в `runtime_process_paths`. | Тестер `l` на этой строке не умеет сам поднимать sidecar (он измеряет то, что есть); поднимает и проверяет варианты собственная проба подсистемы (§12.4). Зато Primary, AUX (`+`, `Shift+N`), TUN, системный прокси, учёт трафика и экспорт групп работают без единой строки нового кода. |
| **W3** | Primary | **Допустим.** Кнопка **`w`**: поднять sidecar (лучший вариант) и сделать SOCKS-строку Primary, запомнив предыдущий Primary; повторное **`w`** возвращает предыдущий Primary (или оставляет план без Primary, ADR-0064) и **затем** останавливает sidecar. | WARP, включённый Primary, делает машину зависимой от sidecar-а — это и есть смысл аварийного канала; UI сообщает об этом notice-ом. |
| **W4** | Секреты | Аккаунт — файл **`<data_dir>/warp/account.json`**, режим **0600**, атомарная запись. **Не в SQLite, не в backup, не в экспорте `E`.** Состояние (`preferred_variant`, `previous_primary`, `tos_accepted_at`, …) — одна строка `warp_state` без секретов. | После восстановления backup на новой машине нужен `warp setup` заново; допустимо для аварийного канала. «Backup с секретами» — non-goal (§3.3). |
| **W5** | Регистрация | **В Rust** (`neko-runtime::warp::register`), по протоколу usque (`POST /v0a4471/reg`, затем `PATCH /reg/<id>` с ключом ECDSA P-256 для MASQUE). Порядок хостов: `api.devices.cloudflare.com`, затем `api.cloudflareclient.com`, по 5 с на хост. Опция `--via <socks5://…>` направляет запрос через указанный прокси, например через zapret exit. | Свой клиент регистрации — код для поддержки; зато встроенная регистрация usque упирается ровно в заблокированный хост ровно тогда, когда она нужна, а `--via` даёт связку с zapret. |
| **W6** | Варианты | Compile-time таблица `VARIANTS` в `neko-runtime::warp::variants` (транспорт `h3`/`h2` × endpoint). Пользователь не редактирует их в MVP; `preferred_variant` и результат пробы хранятся в `warp_state`. | Нельзя добавить вариант без релиза; зато нет UI редактора, схемы и валидации пользовательских endpoint-ов. |
| **W7** | Проверка работоспособности | Проба: `GET https://www.cloudflare.com/cdn-cgi/trace` через `socks5h://127.0.0.1:<warp_port>`; успех = в теле **`warp=on` или `warp=plus`**. | Проверяет, что трафик действительно идёт через WARP, а не просто «есть интернет». |
| **W8** | Совместная работа zapret + WARP | **Не делаем в MVP.** Идея «usque внутри netns zapret-контейнера» остаётся экспериментом (W-5, §3.2). `--via` при регистрации — единственная связка. | Нет гибрида; зато нет второго пути сети в контейнере и неотлаженной композиции. |
| **W9** | AUX-режим WARP | **Бесплатно по построению W2.** `+` и `Shift+N` на SOCKS-строке WARP создают обычный AUX-слушатель с исходящим SOCKS на sidecar. | Один sidecar обслуживает все точки входа; нет «одного WARP на слот». |

### 2.3 Сквозное

| # | Вопрос | Решение |
|---|---|---|
| **X1** | Нумерация ADR | `ADR-0076` (z2 в контейнерном exit), `ADR-0077` (IR v2 и пак), `ADR-0078` (WARP-подсистема), `ADR-0079` (WARP Primary и обход TUN). Пишутся **в шаге, который вводит решение**, до кода (§22). |
| **X2** | Переключение стратегии z1 ↔ z2 | **Нет «переключения»: движок — свойство стратегии.** Exit с z1-стратегией запускает `nfqws`, с z2 — `nfqws2`. Никакого глобального выбора движка. |
| **X3** | Новые `ErrorCode` | `ZapretLuaUnknownFunction`, `WarpNotRegistered`, `WarpEngineUnavailable`, `WarpUnreachable`, `WarpTosRequired` (таблица — §6.3). Остальное переиспользуется. |
| **X4** | Новые крейты | **Нет.** Всё — модули существующих крейтов (§4). Новые крейты = ADR. |
| **X5** | Новые зависимости | **Ровно две, обе в шаге W-1 и обе по причине регистрации WARP:** `p256` (ECDSA P-256 для MASQUE-ключа; `default-features = false`, `features = ["ecdsa", "pkcs8", "std"]`) и `x25519-dalek` (валидный X25519-ключ для первого `POST /reg`). Обе — RustCrypto/dalek, чистый Rust, лицензии разрешены `deny.toml`. Случайные байты берутся из уже имеющегося `rand` и превращаются в ключи через `from_bytes`/`from_slice` (с повтором, пока скаляр P-256 невалиден), чтобы **не тянуть второй `rand_core`** и не получить дубликаты версий. Любая третья зависимость в этих подсистемах = ADR. |

---

## 3. MVP, deferred scope, explicit non-goals

### 3.1 MVP (две вертикали, независимые друг от друга)

**Вертикаль Z (zapret2):**
1. `upstream/zapret2.toml`, `xtask zapret-engine --family 2`, образ с двумя движками.
2. IR v2, `Nfqws2Argv`, компилятор, индекс Lua, `EngineFamily` в списке и в БД (миграция `0011`).
3. Парсер z2-пресетов, `xtask zapret-pack`, пак с 18 + ≤12 стратегиями, `nekotui zapret pack install`.
4. Exit `up`/`down`/AUX-ключи/тестер для z2 — **те же**, что для z1.
5. Бейдж `1`/`2`, фильтр по движку, `nekotui doctor` проверяет `nfqws2` и `lua_compat_ver`.

**Вертикаль W (WARP):**
1. `upstream/usque.toml`, `xtask usque`, `bin/usque` в архиве.
2. `warp setup` (регистрация, файл секретов, согласие с TOS), `warp status`, `warp doctor`.
3. Sidecar-движок: `warp up` / `warp down`, проба `warp=on`, автоподбор варианта.
4. Строка SOCKS в группе `WARP`, клавиша `w` (Primary-аварийка), окно `W`.
5. Строка `usque` в `runtime_process_paths`, события, CLI, API.

### 3.2 Deferred (спроектировано так, чтобы не требовать переделки)

| Что | Триггер для возврата |
|---|---|
| Flowseal-порты и пресеты с «game filter» (окно до 65535) | Решение для эфемерной экспозиции (`zapret-open-work.md` §5.2). Окно захвата отдаёт движку **все** исходящие пакеты, а десинк применяет профиль, и `--filter-tcp` — фильтр по порту назначения; ответ на эфемерный порт клиента возвращается неизменённым, потому что такого порта не называет ни один профиль. Экспозиция — свойство **пары** (окно, фильтры профиля), и G4 поэтому сформулирован на окне: окно — та половина, которую читает гейт. CPU-цена у нашего корпуса не препятствие (не измерена); у netzapret-пресетов экспозиция настоящая, потому что их профили объявляют `80,443-65535` |
| Остальные готовые пресеты zapretgui, требующие приватных Lua-модулей | Появление этих модулей под лицензией в upstream zapret2 |
| «Сборщик пресета» из секций каталога zapretgui | Явный пользовательский сценарий; каталог секций уже можно хранить как библиотеку |
| Расширение тестера на UDP/QUIC/voice | Отдельный ADR на формат проб |
| `ct original packets 1-N` в правиле `capture` | Измеренная CPU-стоимость на большой загрузке в exit; менять правило можно только вместе с golden-тестом |
| `circular` и стратегии с входящим направлением | Направление в `WindowSpec` |
| Пользовательские WARP-варианты | Данные о том, что таблицы `VARIANTS` не хватает |
| Backup/экспорт WARP-секретов | Явный запрос и ADR о шифровании |
| Эксперимент «usque внутри netns zapret» | Результаты шага W-5 |
| Автоперезапуск WARP по таймеру/сети | Отчёты о нестабильности |

### 3.3 Explicit non-goals

- Host-движки для z2 (`winws2`, macOS-демон). Контейнер — единственный путь.
- Форки sing-box ради WARP (`sing-box-lx`, `sing-box-extended`).
- WireGuard-WARP, AmneziaWG, официальный `warp-cli`.
- Редактор Lua, редактор z2-стратегий в TUI, написание собственных Lua-модулей.
- Автозапуск WARP при старте системы и автоматическое включение при потере сети.
- Мультиаккаунтный WARP и WARP+ -ключи в UI (поле `license` хранится как есть, UI его не показывает).
- Оптимизация под большой каталог стратегий (как и в Zapret Handbook §2.3).
- Нагрузочный режим WARP: канал аварийный и честно так и называется.

---

## 4. Repo tree и границы подсистем

Показаны **только новые (NEW) и изменяемые (CHG)** файлы. Всё остальное дерево остаётся как есть. Новых крейтов нет (X4).

```
nekotui/
├─ upstream/
│  ├─ zapret2.toml                 NEW  nfqws2 + lua/ из одного релиза; двойной пин (архив + файл)
│  ├─ usque.toml                   NEW  usque, по одному бинарнику на target; двойной пин
│  └─ zapretgui-source.toml        NEW  commit + digest источника пресетов для xtask zapret-pack (CI не качает)
├─ packaging/
│  ├─ zapret-ctr/
│  │  ├─ Dockerfile                CHG  + COPY nfqws2, lua/ в /opt/zapret2
│  │  └─ entrypoint.sh             CHG  выбор движка по файлу `engine`
│  └─ zapret-pack/                 NEW
│     ├─ curated.toml              NEW  allowlist: имя пресета → sort_order, label (данные, не код)
│     ├─ lua-index.txt             NEW  индекс функций pinned-Lua (генерируется, коммитится)
│     ├─ pack-v1.jsonl.deflate     NEW  собранный пак (генерируется, коммитится, вшивается в бинарь)
│     └─ README.md                 NEW  как пересобрать и проверить воспроизводимость
├─ fixtures/
│  ├─ zapret2/                     NEW  preset/*.txt (≈10, MIT-копии) → ir/*.json → argv/*.txt (golden)
│  └─ warp/                        NEW  usque-config.golden.json, register-*.json, trace-*.txt
├─ crates/
│  ├─ neko-domain/src/
│  │  ├─ zapret.rs                 CHG  EngineFamily, Nfqws2Program, Nfqws2Profile, Nfqws2Step, Nfqws2Blob
│  │  ├─ warp.rs                   NEW  WarpSnapshot, WarpPhase, WarpVariantId, WarpProbeReport, константы
│  │  ├─ ports.rs                  CHG  warp_port(base) = base + AUX_SLOTS + 1
│  │  ├─ error.rs                  CHG  5 новых ErrorCode (X3)
│  │  └─ event.rs                  CHG  WarpStateChanged { snapshot }
│  ├─ neko-store/
│  │  ├─ migrations/0011_zapret_engine_family.sql   NEW
│  │  ├─ migrations/0012_warp_state.sql             NEW
│  │  └─ src/{migrations.rs,zapret.rs}              CHG; src/warp.rs NEW
│  ├─ neko-import/src/zapret/
│  │  ├─ z2preset.rs               NEW  парсер пресета nfqws2 → ZapretStrategySpec(engine=Nfqws2)
│  │  └─ pack.rs                   NEW  формат пака, чтение/запись, гейты (общие для xtask и install)
│  ├─ neko-runtime/src/
│  │  ├─ zapret/compiler.rs        CHG  диспетчер: Nfqws2Argv → compile_nfqws2 (минимальная правка)
│  │  ├─ zapret/compile_nfqws2.rs  NEW  IR v2 → argv; вся z2-логика здесь
│  │  ├─ zapret/lua_index.rs       NEW  загрузка индекса, func → модуль, compat_ver
│  │  ├─ zapret/exit.rs            CHG  engine как параметр; LABEL_ENGINE; файл `engine` в bundle
│  │  ├─ warp/                     NEW  mod, variants, account, register, spec, engine, probe, resolver
│  │  └─ coordinator.rs            CHG  runtime_process_paths += путь usque (одна строка + передача пути)
│  ├─ neko-control/src/
│  │  ├─ zapret.rs                 CHG  engine в Summary; pack install; engine-aware exit_up
│  │  └─ warp.rs                   NEW  WarpService
│  ├─ neko-api/src/                CHG  /v1/warp/* и поле engine в ZapretStrategySummary
│  └─ neko-tui/src/                CHG  Action::Warp(Toggle|Window), модалка, бейдж `1`/`2`, header
├─ bins/nekotui/src/warp.rs        NEW  `nekotui warp …` (по образцу dns.rs)
└─ tools/xtask/src/main.rs         CHG  zapret-engine --family, usque, zapret-lua-index, zapret-pack, zapret-lint
```

### 4.1 Границы подсистем

| Подсистема | Владеет | Не имеет права |
|---|---|---|
| **zapret (z1+z2)** | стратегии, компиляторы IR→argv, exit-контейнеры, тестер стратегий | знать про WARP; запускать host-процессы-движки |
| **warp** | аккаунт, sidecar `usque`, пробу, строку в группе `WARP`, `warp_state` | трогать AUX-пул; менять Primary кроме как командой `w`/`warp up --primary`; хранить секреты в SQLite |
| **import/pack** | форматы пресетов, гейты, пак | обращаться к сети и к рантайму |
| **coordinator** | единственный владелец sing-box/TUN/AUX слотов | знать про WARP что-либо, кроме **пути бинарника** для `process_path` |
| **xtask** | всё сетевое «скачать/проверить» на этапе сборки | запускаться из рантайма |

### 4.2 Направление зависимостей (без изменений от Base Handbook §3.2)

`neko-domain` ← `neko-store` / `neko-import` / `neko-platform` ← `neko-runtime` ← `neko-control` ← `neko-api` / `neko-tui` ← `bins/*`.
**Новые правила:** `neko-runtime::warp` не импортирует `neko-store` и `neko-control` (получает всё параметрами, как `dns`); `neko-import::zapret::pack` не импортирует `neko-runtime` (Lua-индекс передаётся параметром-трейтом `LuaIndex`); `neko-control::warp` — единственное место, где складываются store + runtime + `AppService` (Primary).

---

## 5. Bootstrap sequence

Вертикали **Z** и **W** независимы и могут идти параллельно. Внутри вертикали шаги **строго последовательны**. Каждый шаг заканчивается зелёным `just verify-fast` и коммитом; шаг, не прошедший свой **pass criterion**, не закрыт.

**Рекомендуемый порядок для одного человека:** `Z2-0 → W-0 (spike) → Z2-1 → Z2-2 → W-1 → Z2-3 → W-2 → Z2-4 → W-3 → Z2-5 → W-4 → W-5`. Спайк W-0 ставится рано специально: он снимает главный внешний риск (достижимость Cloudflare) до написания зависимого кода.

### Вертикаль Z

**Z2-0 — пин и образ (без Rust-логики)**
- Файлы: `upstream/zapret2.toml`, `xtask zapret-engine --family 2`, правка `scripts/zapret-ctr.sh` (`fetch_engines`, `cmd_build` копирует `nfqws2` и `lua/` в build context), `Dockerfile`, `entrypoint.sh`.
- Пин: бинарник `linux-x86_64/nfqws2`, `linux-arm64/nfqws2` и **весь** `lua/*.lua` — каждый файл по digest из опубликованного `sha256sum.txt` **и** digest архива (двойной пин, ADR-0028). Версия-кандидат: **v1.0.5.2** (research); перед пином сверить `releases/latest`.
- `entrypoint.sh`: читает `/etc/zapret/engine` (по умолчанию `nfqws`); `nfqws2`-ветка запускает `/opt/zapret2/nfqws2 $(cat argv.txt) &`. Остальной контракт (rule.nft, singbox.json, `kill -0` опрос двух детей) не меняется.
- ADR: **ADR-0076** (черновик, статус Proposed → Accepted при закрытии шага).
- **Pass criterion:** (1) `just zapret-ctr-build` собирает образ из pinned-файлов; (2) `docker run --rm <image> /opt/zapret2/nfqws2 --version` печатает баннер с `lua_compat_ver`, и это значение записано в `upstream/zapret2.toml` как `lua_compat_ver = N` (xtask сверяет); (3) `shellcheck entrypoint.sh` зелёный; (4) shell-тест с фейковыми бинарниками подтверждает выбор движка по файлу `engine`.

**Z2-1 — домен и хранилище**
- Файлы: `neko-domain/src/zapret.rs` (типы §6.1), `0011_zapret_engine_family.sql`, `neko-store/src/{migrations,zapret}.rs`.
- Миграция `0011`: `ALTER TABLE zapret_strategies ADD COLUMN engine_family TEXT NOT NULL DEFAULT 'nfqws1' CHECK(engine_family IN ('nfqws1','nfqws2'));` + индекс `(group_id, engine_family, sort_order, id)`. Миграция **аддитивна**, не пересоздаёт таблицу, FK-enforcement не отключается.
- `ZapretStrategySummary` получает `engine: EngineFamily` (`#[serde(default)]`); запросы списка читают колонку, **не** `ir_json` (тот же принцип, что `runtime_backend` в ADR-0015, решение 3).
- **Pass criterion:** (1) JSON старой стратегии (без `engine`/`nfqws2`) десериализуется в `Nfqws1`; (2) golden-тест миграции на БД из предыдущей версии; (3) инвариант `engine == Nfqws2 ⇔ nfqws2.is_some() ∧ profiles.is_empty()` проверяется `ZapretStrategySpec::validate()` и вызывается на пути записи в store; (4) `0010 → 0011` не трогает существующие строки.

**Z2-2 — компилятор и exit**
- Файлы: `neko-runtime/src/zapret/{compile_nfqws2,lua_index,compiler,exit}.rs`, `packaging/zapret-pack/lua-index.txt` (генерируется `xtask zapret-lua-index`).
- Содержание: §9. Exit получает параметр движка; bundle получает файл `engine`; контейнер получает метку `LABEL_ENGINE`.
- **Pass criterion:** (1) golden: рукописные IR-фикстуры (3 штуки, покрывают tcp/udp/blob/hostlist) → ожидаемые `argv.txt`; (2) тест: каждая функция в фикстурах есть в индексе; неизвестная → `ZapretLuaUnknownFunction`; (3) тест `plan()` для z2: `--qnum` в argv совпадает с очередью в `rule.nft`; (4) токен с пробелом → отказ записи (как у z1).

**Z2-3 — парсер пресетов и пак**
- Файлы: `neko-import/src/zapret/{z2preset,pack}.rs`, `xtask zapret-pack`, `curated.toml`, `fixtures/zapret2/*`.
- Содержание: §10.
- **Предусловие P0:** каталог `lists/`+`bin/` из дистрибутива ZapretGUI (см. §1.4) лежит у maintainer-а, а его tar-digest записан в `upstream/zapretgui-source.toml`. Без P0 `xtask zapret-pack` собирает пак, исключая стратегии с неразрешёнными assets (G6) и печатая таблицу исключений; **шаг не блокируется**, но пак будет меньше 18+12.
- **Pass criterion:** (1) golden: 10 фикстур-пресетов → IR JSON → argv; (2) `xtask zapret-pack` **воспроизводим** (повторный запуск даёт побайтово тот же файл); (3) пак: 18 Flowseal-портов + ≤12 curated, ни один не нарушает гейты; (4) `nekotui zapret pack install` идемпотентен (второй запуск = «0 добавлено, 0 заменено»).

**Z2-4 — управление и UI**
- Файлы: `neko-control/src/zapret.rs`, `neko-api`, `neko-tui` (бейдж, фильтр), `bins/nekotui/src/zapret.rs` (подкоманда `pack`), `doctor`.
- **Pass criterion:** (1) z2-стратегия включается теми же клавишами `+`/`Shift+N`, что и z1, без новых клавиш; (2) строка показывает бейдж `2`; (3) `nekotui doctor` сообщает версию `nfqws2` и `lua_compat_ver` образа и сверяет с пином; (4) TUI golden-снимки списка со смешанными `1`/`2`.

**Z2-5 — упрочнение**
- CI-джоб `zapret2-lint` (§19) по **каждой** стратегии пака; ручная приёмка на Linux+Docker, macOS+Colima, Windows+Docker Desktop (чек-лист §20.6); финализация ADR-0076/0077.
- **Pass criterion:** все три приёмки пройдены и записаны в `docs/zapret-dev-runbook.md`; пак прошёл `zapret2-lint` в CI.

### Вертикаль W

**W-0 — спайк (1–2 дня, без production-кода)**
- Цель: превратить недоказанное в фикстуры. Выполнить на машине maintainer-а в **целевой** сети: (1) `usque register` реальным pinned-бинарником; снять `config.json` → `fixtures/warp/usque-config.golden.json` (значения секретов заменить плейсхолдерами, **структуру** сохранить); (2) вручную повторить регистрацию `curl`-ом на оба хоста, записать, какой отвечает, и коды ответа; (3) `usque socks` с каждым из кандидатов `VARIANTS`, проверить `warp=on`; (4) выяснить, нужен ли валидный X25519-ключ в первом `POST`.
- Результат — файл `docs/architecture/warp-w0-findings.md` (факты, не мнения) и три golden-фикстуры.
- **Pass criterion:** файл findings существует и содержит ответ на каждый из четырёх пунктов, в том числе «не удалось проверить: причина». **Отрицательный результат не блокирует W-1…W-5**: достижимость — свойство сети, а не архитектуры; но таблица `VARIANTS` собирается **только** из вариантов, давших `warp=on` хотя бы раз.

**W-1 — домен, порт, аккаунт, регистрация**
- Файлы: `neko-domain/{warp,ports,error}.rs`, `neko-runtime/src/warp/{account,register}.rs`, зависимости из X5.
- Содержание: §6.2, §11.2.
- **Pass criterion:** (1) `ports::warp_port(2080) == 2096`; `MAX_BASE_PORT` становится `u16::MAX - AUX_SLOTS - 1`, тест `warp_port(MAX_BASE_PORT) == u16::MAX` и отказ `parse_base_port(MAX_BASE_PORT + 1)`; (2) моки API (локальный сервер на `axum`, фикстуры из W-0): успех, failover хоста по таймауту, отказ с кодом, неверный JSON; (3) `account.json` создаётся с режимом `0600` (unix) и **не** содержит ничего в `Debug`-выводе; (4) `Display`/`Debug` `WarpAccount` не печатают ключи (тест на строку).

**W-2 — спецификация запуска и sidecar-движок**
- Файлы: `neko-runtime/src/warp/{variants,spec,engine,probe,resolver}.rs`.
- Содержание: §7.2, §12.
- **Pass criterion:** (1) `spec::render(account, variant)` → `(config_json, argv)` — **чистая функция** с golden-тестом против `usque-config.golden.json`; (2) `WarpEngine::start` на фейковом `usque` (скрипт, слушающий порт) достигает `Ready`, на отсутствующем бинарнике даёт `WarpEngineUnavailable`; (3) гибель процесса переводит движок в `Failed` ≤ 2 с; (4) `probe::parse_trace` на фикстурах `warp=on|plus|off`; (5) осиротевший процесс из `run.pid` с чужой `ProcessIdentity` **не убивается**, со своей — убивается.

**W-3 — control и рантайм-стык**
- Файлы: `neko-control/src/warp.rs`, `0012_warp_state.sql`, `neko-store/src/warp.rs`, строка в `coordinator.rs`.
- Содержание: §7, §8, §11.
- ADR: **ADR-0078** (подсистема), **ADR-0079** (Primary и обход TUN).
- **Pass criterion:** (1) `WarpService::up` создаёт группу `WARP` и SOCKS-строку идемпотентно (удаление строки пользователем лечится следующим `up`); (2) `w`-семантика (§11.3) — тест на последовательность «Primary A → `w` → Primary WARP → `w` → Primary A»; (3) тест `compile_plan`: при наличии пути `usque` правило `process_path` содержит его; (4) `warp down` не останавливает sidecar, пока Primary указывает на него (сначала возврат Primary, §11.3).

**W-4 — UI, API, CLI**
- Файлы: `neko-tui` (Action, модалка, header), `neko-api` (`/v1/warp/*`), `bins/nekotui/src/warp.rs`.
- **Pass criterion:** (1) `w` и `W` отображаются в футере и в справке `?`; русская раскладка (`ц`/`Ц`) работает (расширить существующий тест); (2) TUI golden-снимки состояний `Absent/Ready/Starting/Up/Failed`; (3) `nekotui warp status --json` стабилен (snapshot-тест).

**W-5 — упрочнение и эксперимент**
- Таймбокс-эксперимент W8 (usque внутри netns zapret) — **1 день**; результат записывается в `warp-w0-findings.md` (дополнение); код **не** сливается без ADR. Приёмка на трёх ОС (§20.6).
- **Pass criterion:** приёмка пройдена; `nekotui doctor` отражает «аварийный канал недоступен: нет аккаунта / нет бинарника / нет проб-успеха».

---

## 6. Структуры и контракты

Код ниже — **контракт**, не черновик: имена и семантика фиксированы; детали derive/реализации — на исполнителе. Всё, что не показано, остаётся как в Zapret Handbook §6.

### 6.1 zapret2: IR v2 (`neko-domain/src/zapret.rs`)

```rust
/// Какой движок исполняет стратегию. Свойство СТРАТЕГИИ, не машины (решение X2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineFamily {
    #[default] // JSON старых стратегий не содержит поля — они nfqws1
    Nfqws1,
    Nfqws2,
}
impl EngineFamily {
    pub const fn display_name(self) -> &'static str;   // "nfqws" | "nfqws2"
    pub const fn badge(self) -> char;                   // '1' | '2'
    pub const fn column_value(self) -> &'static str;    // "nfqws1" | "nfqws2" — значение SQL-колонки
}

// В ZapretStrategySpec — ДВА новых поля, оба аддитивные:
//   #[serde(default)] pub engine: EngineFamily,
//   #[serde(default, skip_serializing_if = "Option::is_none")] pub nfqws2: Option<Nfqws2Program>,
// IR_SCHEMA_VERSION НЕ меняется.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Program {
    /// Только из allowlist (`Nfqws2GlobalKey`); любой другой глобальный флаг пак-билдер отвергает.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub globals: Vec<Nfqws2Global>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blobs: Vec<Nfqws2Blob>,
    pub profiles: Vec<Nfqws2Profile>,   // порядок = порядок `--new`-цепочки
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Nfqws2GlobalKey { CtrackDisable, IpcacheLifetime, IpcacheHostname }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Global { pub key: Nfqws2GlobalKey, pub value: String }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Blob { pub name: String, pub source: Nfqws2BlobSource }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Nfqws2BlobSource {
    Asset { asset: AssetRef },   // content-addressed, как payload у z1 (решение Z7)
    Hex { hex: String },         // `0x…`, до 64 байт
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Profile {
    pub name: String,            // `--name=`
    pub filter: FilterSet,       // ПЕРЕИСПОЛЬЗУЕТСЯ без изменений
    pub steps: Vec<Nfqws2Step>,  // строго по порядку источника
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Nfqws2Step {
    Payload { types: Vec<String> },   // `--payload=a,b` — строки, не закрытый enum
    OutRange { range: String },       // `--out-range=` — непрозрачный токен, проверяется regex-ом
    InRange { range: String },
    Desync { call: Nfqws2Call },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Call { pub func: String, pub args: Vec<Nfqws2Arg> }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Arg { pub key: String, pub value: Option<String> }  // `tcp_md5` → value None
```

**Инварианты (`ZapretStrategySpec::validate()`, вызывается на пути записи в store и в пак-билдере):**

| # | Правило |
|---|---|
| V1 | `engine == Nfqws2` ⇔ `nfqws2.is_some()` **и** `profiles.is_empty()` (и обратное для `Nfqws1`). |
| V2 | `func`, `Nfqws2Arg::key`, имена блобов — `[A-Za-z0-9_]+`. |
| V3 | `Nfqws2Arg::value` — без пробельных символов, без `:` и без `"`. Нарушение — `IncompatibleField` (то же ограничение, что `argv.txt` у z1: токен не должен ломаться на пробелах; `:` — разделитель аргументов Lua-вызова). |
| V4 | Имена блобов уникальны. |
| V5 | Ключи `blob`, `pattern`, `seqovl_pattern` (константа `BLOB_ARG_KEYS`) принимают либо имя объявленного блоба, либо `0x…`-hex; иначе `IncompatibleField`. Остальные значения непрозрачны. |
| V6 | `OutRange`/`InRange` соответствуют грамматике `--out-range` из `docs/manual.en.md` zapret2 (`[(n|a|d|s|p)<int>](-|<)[(n|a|d|s|p)<int>]`, а также литералы `a`, `x`). |
| V7 | `window` не пуст (как у z1: пустое окно — «стратегия без захвата», допустимо для z1, но **не** для пака; для рантайма — как у z1, деградация с пометкой). |
| V8 | `tier()` для `Nfqws2` — всегда `RawRequired`; `derived_platforms()` — `PlatformMask::LINUX` (колонка platforms не показывается с ADR-0044 и в гейтах не участвует). |

`StrategyProvenance` получает **один** новый вариант (аддитивно):

```rust
/// Приехала в пак, собранный `xtask zapret-pack`.
Pack { pack_id: String, slug: String, source: String /* "zapretgui@<commit>" */, license: String /* "MIT" */, superseded: bool },
```

`ZapretStrategySummary` получает `engine: EngineFamily` (`#[serde(default)]`).

### 6.2 WARP (`neko-domain/src/warp.rs`)

```rust
pub const WARP_GROUP_NAME: &str = "WARP";
pub const WARP_ROW_NAME: &str = "WARP (локальный sidecar)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpPhase {
    Absent,    // нет account.json (ВЫВОДИТСЯ ИЗ ФАЙЛА, не из БД — §8.3)
    Idle,      // зарегистрирован, sidecar не запущен
    Starting,  // идёт перебор вариантов/ожидание готовности
    Up,        // sidecar жив И последняя проба = on|plus
    Failed,    // sidecar умер или все варианты провалились; incident заполнен
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpVerdict { On, Plus, Off, Unreachable, Error }   // On|Plus = успех

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpProbeReport {
    pub variant: String,            // WarpVariant::id
    pub at_ms: i64,
    pub verdict: WarpVerdict,
    pub latency_ms: Option<u32>,
    pub detail: Option<String>,     // уже отредактировано: без ключей/токенов/IP аккаунта
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpIncident { pub code: ErrorCode, pub message: String, pub per_variant: Vec<WarpProbeReport> }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpSnapshot {
    pub generation: u64,
    pub phase: WarpPhase,
    pub registered: bool,
    pub tos_accepted: bool,
    pub engine_available: bool,        // usque найден и запускается
    pub port: u16,                      // ports::warp_port(base)
    pub variant: Option<String>,        // текущий вариант при Starting/Up
    pub server_id: Option<ServerId>,    // SOCKS-строка в группе WARP, если создана
    pub primary_held: bool,             // Primary сейчас = WARP-строка
    pub last_probe: Option<WarpProbeReport>,
    pub incident: Option<WarpIncident>,
}
```

Runtime-типы (`neko-runtime/src/warp/`, **не** в `neko-domain`, потому что содержат секреты):

```rust
pub struct WarpAccount {                 // account.json; Debug/Display РЕДАКТИРОВАНЫ (тест на строку)
    pub device_id: String,
    pub access_token: SecretString,
    pub license: SecretString,
    pub private_key: SecretString,       // ECDSA P-256 для MASQUE, формат — как ждёт pinned usque (фикстура W-0)
    pub endpoint_pub_key: String,        // публичный, из ответа API
    pub ipv4: String, pub ipv6: String,  // адреса устройства из ответа API
    pub created_at_ms: i64,
}

pub struct WarpVariant { pub id: &'static str, pub transport: WarpTransport, pub endpoint: &'static str, pub note: &'static str }
pub enum WarpTransport { H3, H2 }
pub static VARIANTS: &[WarpVariant];     // порядок = приоритет по умолчанию; наполнение — по итогам W-0

pub struct WarpLaunch { pub config_json: String, pub argv: Vec<String> }  // результат чистой spec::render
```

`spec::render(&WarpAccount, &WarpVariant, port: u16) -> WarpLaunch` — **чистая функция**: `argv = ["socks", "-b", "127.0.0.1", "-p", <port>, "-c", <config_path>] + (H2 ⇒ "--http2")`. Точные имена флагов закрепляются golden-тестом против pinned-бинарника в W-0/W-2 (в research они перечислены как `-b -p -u -w --http2 -s --on-connect`; флаг конфига — **не проверено**, фиксируется в W-0).

### 6.3 Новые `OperationKind` и `ErrorCode`

`OperationKind`: `WarpSetup`, `WarpApply` (up/down/`w`), `WarpTest`. `ZapretApply`/`ZapretTest` обслуживают z2 без изменений.

`ErrorCode` (X3), все `snake_case` в wire:

| Код | Когда | Подсказка пользователю |
|---|---|---|
| `ZapretLuaUnknownFunction` | имя в `--lua-desync` отсутствует в индексе pinned-Lua | «стратегия требует функцию `X`, которой нет в zapret2 vN» |
| `WarpNotRegistered` | нет `account.json` | «выполните `nekotui warp setup` (нужен интернет или `--via`)» |
| `WarpTosRequired` | `tos_accepted_at` пуст | модалка согласия с условиями Cloudflare |
| `WarpEngineUnavailable` | `usque` не найден/не запускается | как у Xray: `NEKOTUI_USQUE`, путь в конфиге, bundled `bin/usque` |
| `WarpUnreachable` | ни один вариант не дал `warp=on|plus` | таблица проб по вариантам; предложить `--via`, другую сеть |

---

## 7. State flow

### 7.1 Zapret (z1+z2) — что НЕ меняется

Жизненный цикл `exit_up` / `exit_down`, AUX-ключи, аллокация портов, тестер, правила Zapret Handbook §9 и ADR-0041…0062 **не меняются**. Различие z1/z2 сосредоточено в трёх точках: (1) выбор компилятора по `spec.engine`, (2) запись файла `engine` в bundle, (3) метка контейнера `LABEL_ENGINE`.

```
spec.engine ─► compile(spec, Nfqws2Argv) ─► CompiledArgv{argv, assets, dropped}
            ─► exit::write(bundle):  engine, argv.txt, rule.nft, singbox.json, assets/…
            ─► container start (label engine=nfqws2) ─► entrypoint: nft -f rule.nft; sing-box; /opt/zapret2/nfqws2 $(cat argv.txt)
```

### 7.2 WARP — конечный автомат

```
              setup (регистрация + TOS)                up(variant|auto)
   Absent ───────────────────────────────► Idle ────────────────────────► Starting
     ▲                                       ▲                                │ ready ≤3s, probe ≤8s
     │ forget                                │ down                           ▼
     └───────────────────────────────────────┴──────────────────────────────  Up
                                                                              │ процесс умер | проба упала дважды подряд
                                                          up ◄── Failed ◄─────┘
```

Правила:
- Переходы выполняет **только** `WarpEngine` (актор, §12.1); `WarpService` (control) отправляет команды и читает `watch<WarpSnapshot>`.
- `Up` требует **двух** условий одновременно: процесс жив **и** последняя проба `On|Plus`. «Порт слушает» — не `Up` (то же правило честности, что ADR-0037/0052: интерфейс не заявляет состояние, в котором не находится).
- Перебор вариантов (`Starting`): порядок `[preferred_variant, last_ok_variant, остальные в порядке VARIANTS]` без повторов; на каждый — запуск, ожидание порта ≤ 3 с, проба ≤ 8 с; суммарный бюджет **40 с**, отменяемый `CancellationToken`. Первый вариант с `On|Plus` — победитель: записывается `last_ok_variant`.
- Фоновая проба каждые **60 с** при `Up`; два подряд провала → `Failed` (одиночный провал не рвёт канал: WARP под нагрузкой «неровный», по замерам netzapret).
- `Failed` **никогда** не переключает Primary сам. Падение аварийного канала должно быть видно, а не маскироваться; `w` перезапустит (§7.3).

### 7.3 Клавиша `w` — алгоритм (единственное место, где WARP трогает Primary)

`w` читает **фазу**, не «последнее нажатие»: `phase == Up` → **OFF**; любая другая → **ON**.

**ON**
1. Предусловия по порядку: `registered` (иначе `WarpNotRegistered`), `tos_accepted` (иначе `WarpTosRequired`), `engine_available` (иначе `WarpEngineUnavailable`). Каждый отказ — **видимый notice**, не пустое действие.
2. `WarpEngine::up(auto)` → `Up` или `WarpUnreachable` (sidecar останавливается; Primary **не тронут**).
3. `ensure_row()`: группа `WARP` (Manual) и строка `SocksSpec{127.0.0.1:<port>, V5}`; идемпотентно; id строки — в `warp_state.warp_server_id`.
4. **Write-ahead:** если текущий Primary существует и **не** является WARP-строкой, записать его id в `warp_state.previous_primary` **до** переключения. WARP-строка никогда не записывается как `previous_primary`.
5. `AppService::connect_primary(row_id)` — обычный путь с обычной сверкой ревизий.
6. Notice: «WARP включён как аварийный канал — не для нагрузки».

**OFF**
1. Если Primary == WARP-строка: восстановить `previous_primary`, если строка ещё существует, иначе `disconnect_primary()` (план без Primary допустим, ADR-0064). Очистить `previous_primary`.
2. **Только после успеха п.1** остановить sidecar (порядок «вернуть, потом остановить» — тот же принцип, что ADR-0068 для системного резолвера).
3. Если п.1 не удался — sidecar **не останавливается**, пользователь остаётся на рабочем WARP, ошибка показывается. Правило: *аварийный канал не убирается из-под единственного пути в интернет*.

Если пользователь вручную сменил Primary на другой сервер, а затем нажал `w` при `Up`: п.1 пропускается (Primary уже не WARP), sidecar останавливается; AUX-слушатели, указывающие на строку WARP, перечисляются в notice (они сломаются) — но остановка не блокируется.

### 7.4 Владение процессом

Sidecar принадлежит процессу, **владеющему runtime** (embedded TUI или `nekotuid`) — так же, как DNS и zapret-контейнеры. Клиент без runtime (удалённый TUI, CLI к демону) шлёт команды через API; при `RuntimeOwnedElsewhere` поведение — как у существующих подсистем.

---

## 8. Persistent storage и миграции

### 8.1 Миграция `0011_zapret_engine_family.sql`

```sql
-- Движок — свойство стратегии. Колонка = проекция для списка/сортировки/фильтра без разбора ir_json
-- (тот же принцип, что servers.runtime_backend, ADR-0015 решение 3). Аддитивно: таблица не пересоздаётся.
ALTER TABLE zapret_strategies
    ADD COLUMN engine_family TEXT NOT NULL DEFAULT 'nfqws1'
    CHECK(engine_family IN ('nfqws1','nfqws2'));
CREATE INDEX IF NOT EXISTS idx_zapret_strategies_group_engine
    ON zapret_strategies(group_id, engine_family, sort_order, id);
```

Правила: (1) `neko-store` пишет колонку из `spec.engine` в той же транзакции, что `ir_json`; (2) читающий список код **не** разбирает `ir_json`; (3) подключение — константа `MIGRATION_11` в `migrations.rs`; `repairs/0009_…` не затрагивается.

### 8.2 Миграция `0012_warp_state.sql`

```sql
-- Состояние WARP-подсистемы. БЕЗ секретов: аккаунт лежит в файле warp/account.json (режим 0600),
-- который не попадает ни в SQLite, ни в backup, ни в экспорт (решение W4).
CREATE TABLE IF NOT EXISTS warp_state (
    id                  INTEGER PRIMARY KEY CHECK(id = 1),
    generation          INTEGER NOT NULL DEFAULT 0,
    tos_accepted_at     INTEGER,
    registered_at       INTEGER,      -- справочно; фазу Absent НЕ определяет (см. 8.3)
    device_id           TEXT,         -- несекретный идентификатор устройства, для doctor/forget
    preferred_variant   TEXT,
    last_ok_variant     TEXT,
    last_probe_json     TEXT,
    warp_server_id      TEXT,         -- SOCKS-строка в группе WARP; без FK: строку может удалить пользователь
    previous_primary    TEXT,         -- write-ahead запись для `w` (§7.3 п.4); без FK по той же причине
    updated_at          INTEGER NOT NULL
) STRICT;
INSERT OR IGNORE INTO warp_state(id, updated_at) VALUES (1, 0);
```

### 8.3 Файлы WARP (`neko_platform::paths`: две новые функции — `warp_data_dir()` и `warp_runtime_dir()`)

| Путь | Что | Режим | Попадает в backup/экспорт |
|---|---|---|---|
| `<data_dir>/warp/account.json` | `WarpAccount` | **0600**, атомарная запись (temp + rename), каталог 0700 | **Нет** |
| `<runtime_dir>/warp/config.json` | конфиг `usque` для текущего варианта | 0600, пересоздаётся на каждый `up` | Нет (runtime) |
| `<runtime_dir>/warp/run.pid` | pid + `ProcessIdentity` | 0600 | Нет |
| `<runtime_dir>/warp/usque.log` | вывод sidecar-а, **с редакцией** секретов (§15) | 0600, ротация как `runtime_log` | Нет |

**Инвариант фазы:** `WarpPhase::Absent` определяется **существованием и валидностью `account.json`**, а **не** полем `registered_at`. Следствие: backup, восстановленный на новую машину, даёт `warp_state.registered_at != NULL` и при этом `Absent` — это нормальная и корректная ситуация (нужен `warp setup`). На Windows режим `0600` невыразим; используется каталог профиля пользователя и ACL по умолчанию (§13.3), и `doctor` честно сообщает об этом.

### 8.4 Что делает backup/экспорт

`backup.rs` (ADR-0019) сохраняет `warp_state` как обычную таблицу и **не** трогает `warp/`. Экспорт `E` группы `WARP` содержит SOCKS-строку `127.0.0.1:<port>` — несекретную и бессмысленную вне этой машины; импорт её на другой машине создаёт SOCKS-строку, которая начнёт работать после `warp setup` + `warp up` (допустимо, документировано).

---

## 9. Компилятор IR v2 → argv (`neko-runtime/src/zapret/compile_nfqws2.rs`)

### 9.1 Диспетчер

В `compiler.rs` — **минимальная правка**: `CompileTarget::Nfqws2Argv` и ветка `compile()`:

```rust
CompileTarget::Nfqws2Argv => compile_nfqws2::compile(spec, &lua_index, &mut report)
```

`compile()` принимает `&dyn LuaIndex` (или `&LuaIndex`) параметром, а не читает файл сам: индекс — данные, а компилятор — чистая функция. `CompileTarget::native()` **не меняется**: для хоста цель остаётся прежней, `Nfqws2Argv` запрашивается явно из `exit::plan` по `spec.engine`. Если для стратегии z2 запрошены другие цели (`WinwsArgv`, `NfqwsArgv`, `ZapretdToml`) — `IncompatibleField` («стратегия zapret2 не компилируется для этой цели»); если для z1 запрошена `Nfqws2Argv` — то же.

### 9.2 Порядок токенов (контракт, golden-тест фиксирует побайтово)

```
--qnum=<N>                                       # добавляет argv_with_queue, единственное место
--lua-init=@/opt/zapret2/lua/zapret-lib.lua      # всегда, первым
--lua-init=@/opt/zapret2/lua/zapret-antidpi.lua  # всегда
[--lua-init=@/opt/zapret2/lua/zapret-auto.lua]   # ТОЛЬКО если использована функция из него (по индексу)
[--lua-init=@/opt/zapret2/lua/zapret-obfs.lua]   # то же
<globals>:  --ctrack-disable=… / --ipcache-lifetime=… / --ipcache-hostname=…   # в порядке IR
<blobs>:    --blob=<name>:@<имя файла asset-а>  |  --blob=<name>:0xHEX          # в порядке IR
для каждого профиля:
  --name=<name>
  <фильтры: --filter-tcp/--filter-udp/--filter-l3/--filter-l7/--hostlist…/--ipset…>  # общий эмиттер FilterSet
  <steps по порядку>: --payload=… | --out-range=… | --in-range=… | --lua-desync=<func>[:k[=v]]…
  --new                                          # между профилями, не после последнего
```

Правила:
1. **Пути Lua абсолютные** (`/opt/zapret2/lua/…`), потому что `--dry-run` проверяет существование файлов, а cwd контейнера — `/zapret` (assets).
2. **Блобы и списки — относительные имена** в cwd `/zapret`, как у z1 (`assets::materialise`).
3. **Эмиттер `FilterSet`** — общий с z1. Если в `compiler.rs` он сейчас встроен в `compile_argv`, его выносят **без изменений поведения** в `pub(super) fn filter_flags(…)` **отдельным refactor-only коммитом**, который проходит существующие golden-тесты z1 до начала z2-работ.
4. Модуль Lua для функции определяет индекс (`func → module`). Функция из `zapret-tests.lua` / `zapret-pcap.lua` — отказ (`IncompatibleField`: «отладочный модуль»). Функция, которой нет в индексе, — `ZapretLuaUnknownFunction`.
5. `--lua-init` добавляются в **фиксированном порядке** `lib, antidpi, auto, obfs`, независимо от порядка использования: зависимость модулей — часть контракта upstream.
6. `window` стратегии (из `--wf-tcp-out`/`--wf-udp-out`) идёт **только в `rule.nft`** через неизменный `capture::ruleset`; в argv его нет (как у z1/`NfqwsArgv`). `--wf-raw-part`, `--wf-*-in` в IR **не попадают** (конвертер их отбрасывает с записью в `dropped` либо, для `*-in`, отвергает стратегию, §10.3).
7. Токен с пробельным символом → `exit::write` отказывает записью (существующий контракт).

### 9.3 `exit.rs`: что меняется

| Что | Как |
|---|---|
| Параметр движка | `exit::plan(spec, …)` выбирает цель компиляции по `spec.engine`; `argv_with_queue` остаётся единственным местом `--qnum`. |
| Bundle | Новый файл `engine` (текст `nfqws` или `nfqws2`, без перевода строки). Для z1 пишется тоже (`nfqws`) — единый формат. |
| Метка | `LABEL_ENGINE = "dev.nekotui.zapret.engine"` добавляется к существующим меткам; `carrier.list()` возвращает её; статус exit показывает движок. |
| Образ | Хэш пинов `zapret.toml` + `zapret2.toml` + `sing-box.toml` входит в тег образа; пересборка при смене любого. Метки образа: `dev.nekotui.zapret.lua_compat=<N>` и `dev.nekotui.zapret.zapret2=<version>`; `exit_up` для z2 сверяет их с пином бинаря. |

---

## 10. Парсер пресетов, пак, вендоринг

### 10.1 Что парсится

`neko-import/src/zapret/z2preset.rs` читает текстовый пресет формата zapretgui/nfqws2: по одному флагу на строку, `#`-комментарии, `--new` как разделитель профилей. Результат — `ZapretStrategySpec { engine: Nfqws2, nfqws2: Some(..), provenance: Pack{..} }`.

**Допустимые флаги (allowlist, всё остальное — построчная ошибка парсера):** `lua-init`, `lua-desync`, `payload`, `name`, `new`, `blob`, `filter-tcp`, `filter-udp`, `filter-l3`, `filter-l7`, `out-range`, `in-range`, `ipset`, `ipset-exclude`, `hostlist`, `hostlist-exclude`, `hostlist-domains`, `hostlist-exclude-domains`, `ctrack-disable`, `ipcache-lifetime`, `ipcache-hostname`, `wf-tcp-out`, `wf-udp-out`, `wf-tcp-in`, `wf-udp-in`, `wf-raw-part`. (Измерение 1.2: в 129 пресетах **нет ни одного** флага вне руководства zapret2.)

**Обработка Windows-специфики:** `wf-tcp-out`/`wf-udp-out` → `window` (исходящие порты); `wf-raw-part` → отбрасывается, в `dropped`; `wf-tcp-in`/`wf-udp-in` → стратегия **отвергается** (G3); все `--lua-init` из шапки → **отбрасываются** (компилятор сам добавляет нужные модули по индексу, §9.2); `--blob=name:@bin/file` → `Nfqws2BlobSource::Asset` после разрешения файла; `--blob=name:0x…` → `Hex`.

### 10.2 Источники ассетов

Списки и блобы для пака берутся **не** из `zapretgui.zip` (там их нет, §1.4), а из каталога, указанного `xtask zapret-pack --assets-dir`, чей tar-digest пинится в `upstream/zapretgui-source.toml`. Порядок разрешения имени блоба: `<assets-dir>/bin/<file>` → `zapret2/files/fake/<file>` (из pinned-архива zapret2) → ошибка G6. Списки: только `<assets-dir>/lists/<file>`.

### 10.3 Гейты пак-билдера (код, не данные)

| Гейт | Условие | Реакция |
|---|---|---|
| **G1** синтаксис | только allowlist-флаги; профили разобраны; V1–V6 | отказ с номером строки |
| **G2** функции | каждая `--lua-desync` функция есть в `lua-index.txt`; не из `tests`/`pcap` | отказ, `ZapretLuaUnknownFunction` |
| **G3** направление | нет `--in-range` кроме `x`, нет `wf-*-in`, нет `circular` | отказ |
| **G4** окно | непустое; число портов в TCP- и UDP-окне ≤ **10 000** каждое | отказ («окно слишком широкое для NFQUEUE-контейнера») |
| **G5** имена | `slug` уникален в пакe, `name` непуст | отказ |
| **G6** ассеты | каждый `--blob`/`--hostlist`/`--ipset` разрешён (§10.2); каждый asset ≤ **1 MiB** | отказ **стратегии** (не билда): попадает в таблицу исключений |
| **G7** размер | итоговый пак ≤ **8 MiB** после deflate | отказ билда; поднять cap = ADR |
| **G8** allowlist | каждая запись `curated.toml` существует в источнике и проходит G1–G6 | отказ билда (**allowlist не может молча терять записи**) |

Гейты G1–G5, G7, G8 — **ошибки билда**; G6 — **исключение стратегии с таблицей причин** (пак строится из того, что разрешилось, и билд сообщает, чего нет). В `curated.toml` каждая запись — `{ source = "general ALT", slug = "flowseal-z2-alt", sort = 1010, label = "…" }`; `sort` обязан лежать в диапазоне Z4 для своей полосы (проверяется билдером).

### 10.4 Формат пака (`pack-v1.jsonl.deflate`)

Deflate над JSON Lines (кодек `flate2`, уже в зависимостях; тот же подход, что `zapret://`):
```
{"pack":"zapret-pack","format":1,"id":"2026.10.1","source":{"repo":"…","commit":"…","license":"MIT"},"lua":{"version":"v1.0.5.2","compat":6}}
{"t":"asset","sha256":"…","kind":"hostlist|ipset|payload","name":"youtube.txt","b64":"…"}
{"t":"strategy","slug":"flowseal-z2-alt","name":"general ALT","sort":1010,"label":"stable","spec":{…IR…}}
```
Поля упорядочены детерминированно (сортировка по `slug`, затем по `sha256`), чтобы сборка была **воспроизводимой побайтово**. `format` меняется только вместе с несовместимым изменением; читатель отвергает неизвестный `format`.

### 10.5 `nekotui zapret pack install` — семантика (идемпотентна)

1. Проверка заголовка; `lua.version`/`compat` пака сверяются с пином образа — несовпадение = отказ с объяснением (пак собран под другой Lua).
2. `ensure_group` (существующий) → виртуальная группа `Zapret` хранилища.
3. Ассеты — через существующий content-addressed store (дубликаты по sha256 не пишутся).
4. Для каждой `strategy`:
   - строка с тем же `provenance.slug` **есть**: если IR-хэш совпал — **ничего не делать**; если изменился — **заменить IR**, сохранив `test_outcome`/`last_test*` только при совпавшем IR-хэше (иначе сбросить в `unknown`), сохранив `active`-флаг и привязку к работающему exit; `sort_order` берётся из пака;
   - строки нет — вставить с `sort_order` из пака.
5. Слаги, которых в новом паке **нет**: строка **не удаляется**; помечается `provenance.superseded = true` (отображается приглушённо). Удаляет такую строку только пользователь клавишей `D`.
6. Строки с `provenance` ≠ `Pack` (BatConvert/Manual/Imported) пак **не трогает никогда**.
7. Результат: «добавлено N, заменено M, без изменений K, помечено устаревшими S» — в CLI и в TUI-notice.

### 10.6 Лицензии и уведомления

`THIRD_PARTY_NOTICES` получает записи: zapret2 (bol-van, MIT; в архиве `docs/LICENSE.txt` есть), ZapretGUI (источник пресетов, MIT — **текст лицензии скопировать из pinned-коммита, а не из памяти**), Flowseal/zapret-discord-youtube (MIT, уже есть в `LICENSES/`), usque (MIT). В пак вшивается поле `source.license`; пак-билдер **отказывает**, если у источника нет файла лицензии в pinned-дистрибутиве.

---

## 11. Domain operations, ошибки, конфликты

### 11.1 Новые/изменённые операции `AppService`/`ZapretService`

| Операция | Изменение |
|---|---|
| `ZapretService::exit_up(selector, port)` | **Без изменений сигнатуры.** Движок берётся из стратегии. |
| `ZapretService::pack_install(pack_bytes)` | **Новая.** Семантика §10.5. Операция записи, идёт через `DbActor`, не блокирует UI; прогресс — `OperationProgress`. |
| `ZapretService::catalog()` | Строки несут `engine`. Фильтр по движку — **вид**, не запрос (как сортировка, ADR-0049). |
| `WarpService::{setup, status, up, down, toggle, test, doctor, forget}` | **Новые** (§11.2). |

### 11.2 `WarpService`

| Метод | Делает | Ошибки |
|---|---|---|
| `setup(opts{via, accept_tos})` | Регистрация (§11.5), запись `account.json`, `warp_state.registered_at/device_id/tos_accepted_at` | `WarpTosRequired`, `Timeout`, `ExternalProcessFailed` (все хосты отказали; `detail` — по хостам), `Conflict` (аккаунт уже есть — нужен `forget`) |
| `status()` | `WarpSnapshot` (читает файл и `watch`) | — |
| `up(variant: Option<&str>)` | Перебор/запуск (§7.2), `ensure_row` | `WarpNotRegistered`, `WarpEngineUnavailable`, `WarpUnreachable`, `PortBusy`, `RuntimeOwnedElsewhere` |
| `down()` | Остановка sidecar-а **с оговоркой §7.3 п.OFF** | `Conflict` (Primary не удалось вернуть) |
| `toggle()` | Клавиша `w` (§7.3) | объединение ошибок `up`/`down` |
| `test()` | Прогон проб по **всем** вариантам последовательно (бюджет 8 с на вариант), без смены Primary; записывает `last_probe_json`, `preferred_variant`=лучший по латентности из `On|Plus` | `WarpEngineUnavailable`, `TestBusy` |
| `doctor()` | Диагностика (§15.3) | — |
| `forget()` | Сначала тот же путь, что `w`-OFF (вернуть Primary, затем остановить sidecar), потом удалить `account.json` и очистить поля `warp_state`; SOCKS-строка в группе остаётся | `Conflict`, если вернуть Primary не удалось (тогда **ничего** не удаляется) |

### 11.3 Конфликты и крайние случаи (таблица — часть контракта)

| Ситуация | Поведение |
|---|---|
| `w` при TUN, требующем авторизации | Не затрагивается: Primary-переключение идёт обычным `connect_primary`; TUN использует Primary как мост (существующее поведение). |
| `w`, но Primary — z1/z2-exit | Невозможно: exit **не бывает** Primary (ADR-0042). |
| Порт `base+16` занят чужим процессом | `PortBusy` с указанием порта; **без** автоподбора другого (строка группы `WARP` ссылается на фиксированный порт). |
| Пользователь удалил SOCKS-строку WARP | Следующий `up` пересоздаёт (`ensure_row` идемпотентен); `warp_server_id` обновляется. |
| Пользователь изменил порт в строке WARP вручную | `ensure_row` **приводит строку к контракту** при каждом `up` (ревизионная проверка; конфликт ревизии — повтор, как везде). |
| `w` нажато дважды быстро | Вторая команда получает `RuntimeBusy` (существующий код): операция `WarpApply` одна на подсистему. |
| `usque` умер при Primary=WARP | `Failed`, событие, notice; Primary **остаётся**; интернета нет, и это видно. |
| Sidecar жив, но проба провалилась дважды | `Failed`; процесс **останавливается** (иначе «слушает и не туннелирует»). |
| Две копии nekotui | Владелец определяется существующим `owner_lock`; вторая → `RuntimeOwnedElsewhere`. |
| `account.json` повреждён | `Absent` + `detail` в doctor; файл **не** перезаписывается молча. |
| Backup восстановлен на новой машине | `Absent` (§8.3); notice при первом открытии `W`. |
| Стратегия z2 в БД, а образ собран под другой Lua | `exit_up` отказывает `ZapretEngineUnavailable` с подсказкой пересобрать образ (`just zapret-ctr-build`); сверка — по метке образа `lua_compat`. |

### 11.4 Регистрация (контракт `warp::register`)

1. Нужен ключ X25519 (валидный: пара из `x25519-dalek`) и ключ ECDSA P-256 (`p256`).
2. **Шаг 1:** `POST https://<host>/v0a4471/reg` — тело содержит публичный WG-ключ маскировки (`key_type: curve25519`, `tunnel_type: wireguard`), заголовки `User-Agent: WARP for Android`, `CF-Client-Version: a-6.35-4471` — **значения заголовков и пути брать из исходника pinned-`usque`, не из памяти** (проверяется W-0).
3. **Шаг 2:** `PATCH https://<host>/v0a4471/reg/<id>` с `Authorization: Bearer <token>` и публичным ключом ECDSA (`key_type: secp256r1`, `tunnel_type: masque`).
4. Хосты по порядку `api.devices.cloudflare.com`, затем `api.cloudflareclient.com`, **по 5 с** на хост; успех на первом ответившем; результаты по хостам — в `detail` ошибки.
5. `--via <socks5://…|http://…>` — запросы идут через указанный прокси (штатно: адрес локального zapret exit, например `socks5://127.0.0.1:2081`). Без `--via` — поведение `reqwest` по умолчанию (переменные окружения `HTTPS_PROXY` учитываются).
6. Согласие с TOS Cloudflare — **обязательное явное действие** (флаг `--accept-tos` в CLI, модалка в TUI); без него шаг 1 не выполняется.
7. Любой ответ с кодом ≠ 2xx или неразбираемый JSON → ошибка с урезанным (≤ 200 байт) и **отредактированным** телом в `detail`.

---

## 12. Concurrency и event model

Расширяет Base Handbook §10; правила владения не меняются.

### 12.1 Владение

| Ресурс | Владелец | Как к нему обращаются |
|---|---|---|
| Процесс `usque` | **`WarpEngine`** — один `tokio`-актор на подсистему (по образцу `DnsEngine`) | команды по `mpsc` (`Up{variant}`, `Down`, `ProbeNow`), состояние наружу — `watch<WarpSnapshot>` |
| `account.json`, `config.json`, `run.pid` | `WarpEngine` (запись), `WarpService::setup`/`forget` (создание/удаление аккаунта) | только через `neko-runtime::warp::account` |
| `warp_state` | `DbActor` | через `neko-store::warp`, как все таблицы |
| Primary-переключение | `AppService` | `WarpService::toggle` вызывает **публичный** `connect_primary`/`disconnect_primary`; прямых обращений к coordinator нет |
| Контейнеры zapret (z1/z2) | `Carrier` | без изменений |

`WarpEngine` не знает про store, `AppService` и Primary (§4.2): он принимает команды и публикует снимок. Всё «что делать с Primary» — в `neko-control::warp`.

### 12.2 Каналы и бюджеты

- **Команды:** `mpsc::channel(8)`; переполнение = `RuntimeBusy` (вторая быстрая `w` не копится в очереди).
- **Снимок:** `watch`; поколение `generation` растёт на каждое изменение; потребитель читает последнее значение, пропуск промежуточных допустим (как у `DnsSnapshot`).
- **События наружу:** `EventHub` получает `WarpStateChanged { snapshot }` (по образцу `DnsStateChanged`); доставка best-effort, потеря компенсируется `GET /v1/warp` (§13.5 API).
- **Операции:** `WarpSetup`/`WarpApply`/`WarpTest` регистрируются в `OperationRegistry` с `OperationProgress`; одновременно — не более **одной** операции `Warp*` (повторная → `RuntimeBusy`).
- **UI не ждёт.** `w` отправляет команду и возвращает управление event loop; результат приходит событием. Бюджет: тот же, что `RuntimeApply` (Zapret Handbook §1.1), потому что перебор вариантов (до 40 с) идёт в актёре, а не в UI-потоке.

### 12.3 Отмена и завершение

- Перебор вариантов, проба и регистрация принимают `CancellationToken` (как `RunningXray::start`). `Esc` в модалке `W` отменяет текущую операцию.
- Завершение процесса (`Drop` актёра или явный `Down`): сначала `SIGTERM`/эквивалент, ожидание ≤ 2 с, затем kill; удаление `run.pid` и `config.json` (содержит секрет) — **всегда**, в том числе на пути ошибки.
- Дочерний процесс **никогда не наследует терминал** (ADR-0057): запуск через существующий `neko_platform::process::spawn_exact` + `no_console_window`.
- Осиротевший sidecar: на старте актёр читает `run.pid`; процесс убивается **только если** `ProcessIdentity` (pid + время создания, `neko_platform::identity`) совпадает с записанной. Чужой процесс с тем же pid не трогается (тест в W-2).

### 12.4 Проба WARP (`warp::probe`)

`GET https://www.cloudflare.com/cdn-cgi/trace` клиентом `reqwest` с `Proxy::all("socks5h://127.0.0.1:<port>")` (фича `socks` уже включена; `native-tls` — ADR-0050). Таймаут запроса 8 с, без редиректов (ADR-0051), одна попытка (повтор — на уровне актёра). `parse_trace(body) -> WarpVerdict` — **чистая функция**: ищет строку `warp=` и значение `on`/`plus`/`off`; всё остальное — `Error`. `Unreachable` — сетевая ошибка/таймаут. Задержка измеряется от отправки до получения тела.

### 12.5 Zapret

Без изменений: exit-операции остаются под `ZapretApply`, тест — `ZapretTest` с тем же rate-limit/jitter (Zapret Handbook §9.4; **удаление rate-limit требует ADR**).

---

## 13. Platform-specific layer

### 13.1 Матрица

| | Linux | macOS | Windows |
|---|---|---|---|
| **z1/z2 exit** | Docker/Podman | Colima (проверено) | Docker Desktop (проверено) |
| `nfqws2` | в образе | в образе (Linux-VM) | в образе (Linux-VM) |
| **host-движок z2** | **нет** | **нет** (zapret2 не поддерживает macOS) | **нет** (`winws2` — non-goal) |
| **usque (WARP)** | `bin/usque` | `bin/usque` (darwin amd64/arm64) | `bin\usque.exe` (windows amd64/arm64) |
| Права для WARP | не нужны | не нужны | не нужны |
| Обход TUN для sidecar-а | `process_path` → direct | то же | то же |
| Режим файла секретов | 0600 | 0600 | профиль пользователя + ACL по умолчанию |

Единственный платформенный код новых подсистем — (1) имя бинарника и поиск `usque`, (2) права файла секретов, (3) пути из `paths.rs`. Всё остальное одинаково на трёх ОС, потому что sidecar — обычный loopback-процесс, а z2 — обычный контейнер.

### 13.2 Резолвер `usque` (`warp::resolver`, зеркало `XrayResolver`)

Порядок: `AppConfig::usque_path` → `<install_root>/bin/usque[.exe]` → в **dev-режиме** `NEKOTUI_USQUE`. В релизном режиме поиск по `PATH` **не выполняется** (ADR-0015 решение 7). Результат — `WarpInfo { path, version }`; версия снимается запуском `usque --version` (или эквивалентом из W-0) один раз. Отсутствие — `engine_available = false` и `WarpEngineUnavailable` на `up`, **не** паника и не скрытая деградация.

### 13.3 Обход TUN — единственное изменение в coordinator

В `coordinator.rs` (~строка 1202) список `runtime_process_paths` дополняется путём `usque`, **если он резолвится**:

```rust
if let Some(warp) = warp_info { runtime_process_paths.push(warp.path.to_string_lossy().into_owned()); }
```

Это попадает в существующее правило TUN-маршрута `{"inbound":["tun-in"],"process_path":[…],"outbound":"direct"}` (`singbox/compiler.rs`), которое уже защищает sing-box, xray и сам `nekotui` от рекурсии в TUN. Правило работает на всех трёх ОС (`find_process: true`). Тест: `compile_plan` с путём `usque` → путь присутствует в `process_path`; без пути — список не изменился (регресс-защита golden-тестов sing-box).

Цепочка при Primary=WARP и включённом TUN: `приложение → TUN → sing-box → socks:127.0.0.1:<warp_port> → usque → (direct, по process_path) → Cloudflare`. **Что здесь не проверено в песочнице:** поведение на Windows с elevated TUN-helper; проверяется на приёмке W-5 (§20.6) явным шагом «TUN включён, Primary=WARP, `curl --proxy socks5h://… https://www.cloudflare.com/cdn-cgi/trace` даёт `warp=on`».

Звено **zapret-контейнера** (ADR-0054/0055) от WARP **не зависит**: контейнер обходит TUN своим механизмом и к sidecar-у не обращается.

### 13.4 Права и секреты

- unix: `account.json`, `config.json`, `run.pid`, `usque.log` — `0600`, каталоги — `0700` (хелпер уже есть в `paths.rs`, используется для `0700`); запись атомарная (temp в том же каталоге + `rename`).
- Windows: `std::fs::Permissions` режима не выражает; файлы лежат в профиле пользователя. `doctor` печатает строку «режим файла секретов: ACL по умолчанию (Windows)» — **не** «0600».
- `config.json` существует только пока sidecar жив; удаляется при остановке и при старте актёра (осиротевший конфиг).

### 13.5 API (`neko-api`)

| Метод и путь | Тело/ответ |
|---|---|
| `GET /v1/warp` | `WarpSnapshot` |
| `POST /v1/warp/setup` | `{ via?: string, accept_tos: bool }` → `OperationSnapshot` |
| `POST /v1/warp/up` | `{ variant?: string }` → `WarpSnapshot` |
| `POST /v1/warp/down` | → `WarpSnapshot` |
| `POST /v1/warp/toggle` | → `WarpSnapshot` (то, что делает `w`) |
| `POST /v1/warp/test` | → `OperationSnapshot` |
| `GET /v1/warp/doctor` | → `WarpDoctor` |
| `POST /v1/warp/forget` | → `WarpSnapshot` |

Секретов в ответах нет **по построению**: `WarpSnapshot` их не содержит. Остальное — по Base Handbook §13 (loopback, токен, SSE). `ZapretStrategySummary.engine` — новое аддитивное поле (`#[serde(default)]`) без bump версии API.

---

## 14. UI foundation и interaction model

Расширяет Base Handbook §15 и Zapret Handbook §15. **Новых экранов нет**; есть одна клавиша, одна модалка, один индикатор в заголовке и один бейдж в строке.

### 14.1 Клавиши

| Клавиша | Действие | Примечание |
|---|---|---|
| `w` | `Action::WarpToggle` — алгоритм §7.3 | рядом с `z` (zapret) и `Z` (DNS) по смыслу: `z`/`Z`/`w`/`W` — четыре независимые подсистемы |
| `W` | `Action::WarpWindow` — модалка WARP | |
| `+`, `Shift+1…9` на строке WARP | обычный AUX-слушатель (W9) | без специального кода |
| `Enter` на строке WARP | обычное переключение Primary | без специального кода; если sidecar не `Up` — notice «WARP не запущен: нажмите `w`» **вместо тихого соединения в никуда** |

Русская раскладка: `ц`→`w`, `Ц`→`W` уже есть в `normalize_russian_layout`; **тест расширяется** (W-4). Конфликтов в `map_key` нет (проверено: `w`/`W` не используются).

### 14.2 Индикатор в заголовке

Рядом с индикаторами `z`/`Z`: `w` + состояние:

| Фаза | Вид |
|---|---|
| `Absent` | приглушённый `w ·` (нет аккаунта) |
| `Idle` | `w ○` |
| `Starting` | `w …` + вариант |
| `Up` | `w ●` + вариант (`h2`/`h3`); если `primary_held` — `w ● PRIMARY` |
| `Failed` | `w ✗` + код инцидента |

Индикатор **не заявляет `Up`, пока проба не `On|Plus`** (ADR-0037/0052).

### 14.3 Список стратегий

- Колонка стратегии получает бейдж **`1`** или **`2`** перед именем (одна ячейка, без новой колонки: колонок уже шесть, ADR-0044).
- Фильтр по движку: клавиша **`f`**? — **не вводится** (клавиша занята семантикой вида); вместо этого фильтрация идёт существующим поиском: ввод `engine:2` / `engine:1` в строке поиска (поиск уже индексирует `search_key`; добавить токен `engine:<n>` в разбор запроса — единственное изменение логики поиска). Если существующий поиск не поддерживает префиксные токены, фильтр **не вводится в MVP** (бейджа достаточно), решение принимается при Z2-4 по факту кода поиска и записывается строкой в ADR-0077.
- Строки `superseded` (§10.5) рисуются приглушённо; `D` по ним работает как обычно.
- Строка z2-стратегии с UDP-профилем получает пометку `tcp-проба` в колонке теста (Z10), чтобы не создавать иллюзию, что голос/QUIC проверены.

### 14.4 Модалка `W`

Единственная новая модалка. Содержимое (сверху вниз):

1. **Статус:** фаза, вариант, порт, «Primary: занят WARP / не занят».
2. **Аккаунт:** «зарегистрирован `<device_id укороченный>` / не зарегистрирован».
3. **Варианты:** таблица `VARIANTS` с последним результатом пробы (вердикт, мс, давность). Строка выбирается `Enter` = `preferred_variant`.
4. **Действия (клавиши внутри модалки):** `s` — setup (первый показ запрашивает согласие с TOS Cloudflare **явным подтверждением**, не кнопкой по умолчанию), `t` — проверить все варианты, `u` — `up`, `d` — `down`, `x` — `forget` (с подтверждением), `Esc` — закрыть.
5. Подсказка внизу: «аварийный канал, не для нагрузки».

Модалка подчиняется существующему контракту модалок (Base Handbook §15.13): `F2`/`Esc`, не блокирует event loop, результат приходит событием.

### 14.5 Notices (обязательны, молчаливых отказов нет)

`WarpNotRegistered`, `WarpTosRequired`, `WarpEngineUnavailable`, `WarpUnreachable`, «WARP включён как аварийный канал», «WARP остановлен, Primary возвращён», «WARP упал — Primary остался на нём, `w` перезапустит». Каждый — через существующий механизм notice, с текстом на русском по образцу соседних.

### 14.6 UI golden contract

Новые снимки: заголовок во всех пяти фазах WARP; модалка `W` в `Absent`/`Idle`/`Up`/`Failed`; список со смешанными `1`/`2` и строкой `superseded`. Правила Base Handbook §15.14 — без отклонений.

---

## 15. Diagnostics и логирование

### 15.1 `tracing`-политика

Без отклонений от Base Handbook §16.1. Новые `target`: `nekoray_diag::warp`, `nekoray_diag::zapret2` (в существующем стиле `nekoray_diag`). Уровни: переходы автомата и результат пробы — `info`; каждый вариант при переборе — `debug`; сырой вывод `usque` — в `usque.log`, **не** в основной журнал.

### 15.2 Редакция секретов (обязательное правило, тестируемое)

- `WarpAccount`, `SecretString`-поля: `Debug`/`Display` печатают `«<redacted>»`; **юнит-тест** форматирует аккаунт и проверяет, что в строке нет ни одного поля.
- Вывод `usque` и тело ответа API проходят через `redact()`: удаляются значения полей `private_key`, `access_token`, `license`, `Authorization: Bearer …`, а также любые base64-строки длиной ≥ 40 внутри JSON-значений; **тест на фикстуре** с каждым из этих мест.
- `PublicError::detail` и `WarpIncident` содержат только отредактированный текст.
- `nekotui doctor` и `GET /v1/warp/doctor` **не** возвращают ни одного секрета.

### 15.3 `nekotui doctor` — новые проверки

| Проверка | Вывод |
|---|---|
| `nfqws2` в образе | версия баннера, `lua_compat_ver` образа vs пин `upstream/zapret2.toml`; расхождение — **ошибка**, не предупреждение |
| Пак z2 | установлен/не установлен, `pack_id`, число строк, число `superseded` |
| Индекс Lua | число функций, версия |
| `usque` | путь, версия, `engine_available` |
| WARP-аккаунт | `Absent`/зарегистрирован; режим файла (или строка про ACL на Windows); `tos_accepted_at` |
| WARP-варианты | последняя проба по каждому: вердикт, мс, давность |
| Строка SOCKS | существует ли, совпадает ли порт с `warp_port(base)` |
| Итог | «аварийный канал **доступен** / **недоступен: нет аккаунта | нет бинарника | нет ни одной успешной пробы**» — одна строка, первая причина по порядку |

### 15.4 Счётчики

По образцу Base Handbook §16.4 (атомарные счётчики, без метрик-инфраструктуры): `warp_variant_attempts`, `warp_variant_failures`, `warp_probe_ok`, `warp_probe_fail`, `zapret2_exits_started`, `zapret_pack_installs`. Видны в `nekotui doctor --counters` (существующий путь).

---

## 16. Конфигурация

`AppConfig` (`neko-platform/src/config.rs`) получает **одно** новое поле: `usque_path: Option<String>` (аналог `xray_path`, serde-default `None`). Больше конфигурационных ключей нет:

| Что | Где задаётся |
|---|---|
| Порт WARP | **вычисляется** `ports::warp_port(socks_port)`; не настраивается отдельно (ADR-0063: у блока одна база) |
| Предпочитаемый вариант | `warp_state.preferred_variant` (БД) |
| Движок стратегии | свойство стратегии, не конфиг |
| Пул AUX | без изменений |

Переменные окружения (только dev): `NEKOTUI_USQUE` (путь к `usque`). `NEKOTUI_BASE_PORT` двигает и блок WARP.

---

## 17. Build/dev tooling и `just`-рецепты

### 17.1 Новые и изменённые рецепты

| Рецепт | Что делает |
|---|---|
| `zapret2-engine` | `cargo run -p xtask -- zapret-engine --family 2` — скачивает и проверяет `nfqws2` + `lua/` в `target/nekotui-ctr` |
| `usque` | `cargo run -p xtask -- usque` — скачивает и проверяет `usque` в `target/nekotui-tools/bin` |
| `upstreams` | **расширяется:** `upstreams: sing-box xray usque` |
| `zapret-ctr-build` | **расширяется:** собирает образ с обоими движками (внутри вызывает `zapret2-engine`) |
| `zapret-lua-index` | `xtask zapret-lua-index` — пересобирает `packaging/zapret-pack/lua-index.txt` из pinned-Lua |
| `zapret-pack-build assets="…"` | `xtask zapret-pack --assets-dir {{assets}}` — собирает пак из pinned-источника; **не** запускается в CI |
| `zapret-pack-check` | проверяет, что закоммиченный пак соответствует пину и гейтам, **без** скачивания (читает пак, прогоняет G1–G5, G7 на его содержимом) |
| `zapret2-lint` | прогон `nfqws2` по каждой стратегии пака (§19.2); требует собранный образ |
| `warp-check` | `cargo test --workspace --locked warp` |
| `test-zapret` | существующий (фильтр по имени `zapret`); z2-тесты содержат `zapret` в имени и подхватываются **без правки рецепта** |
| `upstream-check` | **расширяется:** сверка `zapret2.toml`, `usque.toml` с `releases/latest` (читает, не обновляет) |
| `run`, `run-embedded`, `run-daemon`, `run-package` | `scripts/run-dev.sh`/`run-package.sh` экспортируют `NEKOTUI_USQUE` рядом с `NEKOTUI_XRAY`; `run-package` проверяет наличие `bin/usque` |
| `verify-fast` | без изменений состава; включает новые тесты и `verify-static.py` |

Все новые рецепты называют окружение явно (`ADR-0038`) и работают через `scripts/lib/just-shell.sh` (Windows — `.ps1`-зеркала там, где они уже есть для zapret: `scripts/zapret-ctr.ps1` получает ту же правку, что `.sh`).

### 17.2 `xtask`: новые подкоманды

| Подкоманда | Вход → выход |
|---|---|
| `zapret-engine --family {1,2}` | `--family 1` — как сейчас (по умолчанию); `--family 2` читает `upstream/zapret2.toml`, проверяет двойной пин, кладёт `nfqws2`, `lua/*.lua`; проверяет `lua_compat_ver` из баннера бинарника против `lua_compat_ver` в манифесте |
| `usque [--target T]` | `upstream/usque.toml` → `bin/usque`, двойной пин; на macOS снимает quarantine существующим кодом `xattr` |
| `zapret-lua-index` | `lua/*.lua` → `lua-index.txt`: `module<TAB>function`, только `^function name(`, сортировка; заголовок с версией и `compat` |
| `zapret-pack --assets-dir DIR` | pinned-источник пресетов + ассеты → `pack-v1.jsonl.deflate`; печатает таблицу исключений G6; **воспроизводим**; повторный запуск = побайтово тот же файл |
| `zapret-lint` | для каждой стратегии пака: компиляция → `nfqws2 --dry-run` → реальный старт на 3 с (§19.2) |

`upstream_check()` в xtask расширяется на два новых манифеста; формат манифестов — как существующие (`upstream/xray.toml` — образец для `usque.toml`, `upstream/zapret.toml` — для `zapret2.toml`).

---

## 18. Test architecture

Расширяет Base Handbook §19. Принцип прежний: **`cargo test` не ходит в сеть**; всё, что требует сети/Docker/root, — opt-in и маркировано.

### 18.1 Юнит и golden (всегда, на каждом коммите)

| Что | Где | Суть |
|---|---|---|
| IR v2 serde | `neko-domain` | старый JSON → `Nfqws1`; round-trip `Nfqws2`; V1–V8 (каждое правило — позитивный и негативный кейс) |
| Миграции `0011`/`0012` | `neko-store` | БД из прошлой версии мигрирует; `engine_family` пишется и читается; `warp_state` создаётся с одной строкой |
| Парсер z2-пресета | `neko-import` | golden: `fixtures/zapret2/preset/*.txt` → `ir/*.json`; отброшенные флаги в `dropped`; `wf-*-in` и `circular` → отказ |
| Гейты пака | `neko-import` | по тесту на каждый G1–G8 |
| Компилятор z2 | `neko-runtime` | golden `ir/*.json` → `argv/*.txt` **побайтово**; неизвестная функция → `ZapretLuaUnknownFunction`; токен с пробелом → отказ записи |
| Индекс Lua | `neko-runtime` | парсинг `lua-index.txt`; функция → модуль; порядок `--lua-init` фиксирован |
| `plan()` z2 | `neko-runtime` | `--qnum` в argv == очередь в `rule.nft`; `engine` в bundle; `LABEL_ENGINE` |
| Пак install | `neko-control` | идемпотентность, сохранение теста при том же IR-хэше, `superseded`, неприкосновенность не-pack строк |
| `ports::warp_port` | `neko-domain` | граница `MAX_BASE_PORT`, отсутствие пересечения с пулом |
| Регистрация | `neko-runtime::warp::register` | локальный мок-сервер: успех, failover по таймауту, не-2xx, битый JSON, редакция тела, `--via` |
| `spec::render` | `neko-runtime::warp` | golden против `usque-config.golden.json` |
| `parse_trace` | `neko-runtime::warp` | `on`/`plus`/`off`/мусор |
| Автомат WARP | `neko-runtime::warp` | фейковый `usque` (скрипт): `Idle→Starting→Up`, смерть → `Failed`, перебор вариантов, отмена, осиротевший pid |
| Секреты | `neko-runtime::warp` | `Debug`/`Display` не печатают поля; режим `0600` (unix); `config.json` удаляется на любом пути |
| `w` | `neko-control` | последовательность Primary A→WARP→A; WARP не пишется в `previous_primary`; сбой возврата ⇒ sidecar жив; `Failed` не меняет Primary |
| Обход TUN | `neko-runtime::singbox` | путь `usque` в `process_path` |
| TUI | `neko-tui` | golden заголовка/модалки/списка; `ц`/`Ц` → `w`/`W` |
| Экспорт/backup | `neko-control` | `account.json` и поля секретов **отсутствуют** в экспорте/backup (тест на строку по маркерам) |

### 18.2 Статический верификатор (`scripts/verify-static.py`)

Расширяется утверждениями (как для Xray): существует `upstream/zapret2.toml` и `upstream/usque.toml` с двойными пинами; `REQUIRED_MEMBERS` в `archive-release.py` и `required` в `verify-release-bundle.py` содержат `bin/usque`; `install.sh`/`install.ps1` копируют `bin/usque`; в `neko-runtime/src/warp/` **нет** обращений к `neko_store`/`neko_control`; в `neko-store` нет упоминаний `private_key`/`access_token`; ADR-0076…0079 существуют и имеют статус. Нарушение = красный CI.

### 18.3 Opt-in (Docker/сеть/root; не на каждом коммите)

| Что | Как запускается |
|---|---|
| Интеграция z2-exit | `just test-zapret-exit` (новый, по образцу существующих opt-in): поднять exit со стратегией из пака, проверить, что процессы в контейнере — только `sing-box` и `nfqws2`, `--qnum` совпадает с очередью в `rule.nft` |
| `zapret2-lint` | §19.2 |
| WARP живая проверка | `just warp-live` (**ручной**): `setup`→`up`→`trace=warp:on`; требует интернета; в CI не запускается |
| Рефенс-сеть | существующий `just zapret-ref-check` — для z2 **тот же**: он отделяет «наша стратегия сломана» от «сеть недостижима» |

### 18.4 Что тесты **не** доказывают (нужно говорить вслух)

- Что стратегия z2 работает в вашей сети: это измеряет тестер на живой сети, а не CI.
- Что UDP/QUIC/voice-профили работают: проба — HTTPS (Z10).
- Что Cloudflare принимает регистрацию из заблокированной сети: это W-0 и ручной `warp-live`.

---

## 19. CI/CD

### 19.1 Существующие джобы (`ci.yml`, `native.yml`, `extended.yml`, `release.yml`) — без отмены

`ci.yml` уже запускает `verify-static`, `fmt`, `check`, `test`, `clippy`, `deny`, `doc`, installer и release-packaging smoke. Новые тесты (§18.1) подхватываются `cargo test --workspace`. Расширения:

| Джоб/шаг | Изменение |
|---|---|
| `ci.yml` → `cargo deny check` | должен остаться зелёным после добавления `p256` и `x25519-dalek` (лицензии разрешены; `multiple-versions = "warn"` допускает дубликаты, но **PR, добавивший дубликат `rand_core`, нарушает X5** и отклоняется ревью) |
| `ci.yml` → `scripts/test-release-packaging.sh` | проверяет `bin/usque` в архиве |
| Новый `zapret2-lint` | §19.2, отдельный джоб `ubuntu-24.04`, запускается на изменениях `upstream/zapret2.toml`, `packaging/zapret-pack/**`, `neko-runtime/src/zapret/**`, `neko-import/src/zapret/**` и по расписанию раз в неделю |
| `native.yml` (матрица ОС) | `cargo build/test` — без изменений; **убедиться**, что `usque` резолвится в тестах как «отсутствует» (а не падает) на всех ОС |
| `release.yml` | `xtask package` дополнительно получает `usque` (§20.1) |

### 19.2 `zapret2-lint` — единственная проверка, заменяющая отсутствующую валидацию `--dry-run`

`--dry-run` у `nfqws2` работает без root, **но не инициализирует Lua**, поэтому принимает несуществующую `--lua-desync=nonexistent` (наблюдение research; **перепроверить на pinned-бинарнике — первый тест джоба**). Поэтому для **каждой** стратегии пака:

1. Скомпилировать IR → `argv.txt` (тот же код, что в продукте).
2. `nfqws2 --dry-run $(cat argv.txt)` — проверяет синтаксис флагов и существование файлов (`--lua-init`, `--blob=@…`, списков в cwd).
3. **Реальный старт на 3 секунды** (`timeout 3 nfqws2 --qnum=200 $(cat argv.txt)`): без прав на очередь процесс упадёт, но **после** инициализации Lua. Разбор stderr:
   - **провал**, если встречается `does not exist`, `lua error`, `unknown function` или любая строка с `desync function`;
   - **успех**, если вывод доходит до `opening nfq library handle` (ожидаемая ошибка прав после этого — норма).
4. Тест-проверка самого линта: негативный кейс с заведомо несуществующей функцией **обязан** упасть (иначе линт мёртв).

Вывод джоба — таблица «стратегия → результат»; красная строка блокирует мерж.

### 19.3 Release

`release.yml` остаётся ручным (как сейчас). Релизный архив обязан содержать `bin/usque[.exe]`; `verify-release-bundle.py` проверяет наличие, исполняемость и совпадение digest с `upstream/usque.toml`. Образ zapret **не** распространяется (ADR-0028/0031): собирается у пользователя из скачанных pinned-бинарников.

---

## 20. Packaging, release, update

### 20.1 Layout релизного архива (изменение: одна строка)

```
nekotui  nekotuid  [nekotui-helper | nekotui-win-helper.exe]
bin/sing-box   bin/xray   bin/usque[.exe]        # ← новое
```

Затрагиваемые файлы: `scripts/archive-release.py` (`REQUIRED_MEMBERS`), `scripts/verify-release-bundle.py` (`required`), `scripts/package.sh`/`package.ps1`, `scripts/install.sh` (цикл проверки, `chmod`, `NEKOTUI_USQUE` рядом с `NEKOTUI_XRAY`), `scripts/install.ps1`, `scripts/run-package.sh`/`.ps1`, `tools/xtask` (`package`). **Пак стратегий вшит в бинарь** (`include_bytes!`), отдельного файла в архиве нет.

### 20.2 Что НЕ вшивается в архив

`nfqws`, `nfqws2`, `lua/` — скачиваются при сборке образа (`just zapret-ctr-build`), как и `nfqws` сейчас (ADR-0028: лицензионная позиция upstream остаётся между пользователем и upstream). Исключение `usque` — единственное и обосновано: WARP нельзя докачать, когда он нужен.

### 20.3 Обновление

Механизм `nekotui update` (ADR-0010) не меняется: `bin/usque` входит в набор файлов архива и проверяется тем же digest-списком. Обновление образа z2 — пересборка (`just zapret-ctr-build`), её требует `doctor` при расхождении `lua_compat` образа с пином. **Обновление пака** происходит вместе с обновлением бинарника (пак вшит); после обновления `nekotui zapret pack install` выполняется автоматически **один раз при первом запуске новой версии** и сообщает результат notice-ом; повторная ручная установка безвредна (идемпотентна).

### 20.4 `THIRD_PARTY_NOTICES` и лицензии

Добавить: zapret2 (MIT), ZapretGUI (MIT, текст из pinned-коммита), usque (MIT), `p256`, `x25519-dalek` (через `cargo deny`/SBOM как остальные). `docs/upstream-pinning.md` получает три строки в таблицу «Inventory»: `zapret2` (fetched at image build, не в архиве), `usque` (**в архиве**), ZapretGUI-источник (**не в архиве**, только вшитый вывод пака).

### 20.5 Установочные скрипты

`scripts/install-zapret.sh`/`.ps1` — это **legacy host-путь z1**; z2 они **не касаются** и не расширяются. Скрипты `zapret-ctr.sh`/`.ps1` — единственное место, где ставится z2-часть (`fetch_engines`, `cmd_build`).

### 20.6 Чек-лист приёмки (выполняется вручную на Z2-5 и W-5, результат — в `docs/zapret-dev-runbook.md`)

Для **каждой** из трёх сред (Linux+Docker; macOS+Colima; Windows+Docker Desktop):

| # | Шаг | Ожидание |
|---|---|---|
| 1 | `just zapret-ctr-setup` | образ собран, `doctor` зелёный |
| 2 | `nekotui zapret pack install` | «добавлено N» (N = размер пака), повтор — «0/0» |
| 3 | `+` на Flowseal-z1 стратегии, затем на z2-стратегии | оба exit-а живы, порты из пула, бейджи `1`/`2` |
| 4 | Тестер на обеих | результат записан, z2 показывает `tcp-проба` при UDP-профиле |
| 5 | `nekotui warp setup --accept-tos` (при необходимости `--via`) | `account.json` существует (на unix — режим 0600) |
| 6 | `w` | `Up`, `warp=on|plus`, Primary = строка WARP, notice показан |
| 7 | Включить TUN при Primary=WARP | `curl --proxy socks5h://127.0.0.1:2080 https://www.cloudflare.com/cdn-cgi/trace` → `warp=on` (**петли нет**) |
| 8 | `w` повторно | Primary возвращён, sidecar остановлен, `run.pid` и `config.json` удалены |
| 9 | Убить `usque` при Primary=WARP | `Failed`, Primary остался, notice, `w` перезапускает |
| 10 | Экспорт `E` и backup | секретов нет (grep по `private_key`, `access_token`) |

---

## 21. Upstream strategy

### 21.1 Три независимых апстрима — три режима вендоринга

| Апстрим | Что берём | Режим | Где пин | В архиве? |
|---|---|---|---|---|
| **zapret2** (bol-van, MIT) | `nfqws2` + `lua/` | **fetch при сборке образа**, двойной пин, **бинарник и Lua — вместе** (Z8) | `upstream/zapret2.toml` | нет |
| **usque** (Diniboy1123, MIT) | бинарник | **fetch при сборке релиза**, двойной пин, **вшит в архив** (W1) | `upstream/usque.toml` | **да** |
| **ZapretGUI** (MIT) + Flowseal | текстовые пресеты, списки, блобы | **конвертация при сборке пака** maintainer-ом; результат (пак) коммитится и вшивается в бинарь; сырые файлы upstream **не** хранятся (кроме тестовых фикстур `fixtures/zapret2/`) | `upstream/zapretgui-source.toml` (commit + tar-digest assets-dir) | только вывод пака |

Правило «двойного пина» (ADR-0028) без изменений: версия **и** digest файла отдельно от digest архива.

### 21.2 Политика обновления пинов

| Событие | Что делать |
|---|---|
| Новый релиз zapret2 | `just upstream-check` показывает; maintainer обновляет `zapret2.toml` (версия, digests из `sha256sum.txt`, `lua_compat_ver`), запускает `just zapret-lua-index`, `just zapret-pack-build`, `just zapret2-lint`; при изменении `lua_compat_ver` — **ADR** (несовместимость ожидаема) |
| Новый релиз usque | обновить `usque.toml`; перегнать golden-тест `spec::render` и `parse`-фикстуры; если формат `config.json` изменился — **ADR-0078 amendment** |
| Обновление ZapretGUI/Flowseal пресетов | пересобрать пак; `curated.toml` — данные: изменение списка = обычный PR; пак-ревью = `git diff` декодированного JSONL (в `xtask` флаг `--dump` пишет читаемый diff-friendly вид) |
| Cloudflare меняет API регистрации | поломка видна на `warp-live` и в `doctor`; правка — только в `warp::register` + фикстуры; **не** переход на форк/другой клиент без ADR |

### 21.3 Правило о форках

Форк чужого кода — только через ADR с ответом на три вопроса: что именно не может upstream, кто будет сопровождать форк через 12 месяцев, и что произойдёт, когда upstream догонит. Отдельно закреплено: **sing-box-форки ради WARP не принимаются**, пока SagerNet/sing-box#4603 открыт; возврат к вопросу — по закрытию (non-goal §3.3).

---

## 22. Архитектурные правила, которые нельзя нарушать без ADR

Нарушение = PR отклоняется или в нём приложен ADR со статусом Accepted и ссылкой на нарушаемое правило.

**Zapret / z2**
1. **Движок — свойство стратегии.** Никакого глобального выбора движка, никакой второй группы, никакого второго контейнера/образа под z2.
2. **`Technique` не расширяется под Lua.** z2 живёт в `Nfqws2Program`. Попытка выразить Lua-функцию как вариант `Technique` — ADR.
3. **Имя Lua-функции без записи в индексе pinned-Lua не компилируется и не попадает в пак.** Обход (ослабление G2, пропуск индекса) — ADR.
4. **Бинарник `nfqws2` и каталог `lua/` обновляются только вместе** одним `upstream/zapret2.toml`.
5. **`argv_with_queue` — единственное место `--qnum`; `capture::ruleset` — единственный источник nft-правила.** Второй эмиттер — ADR.
6. **z2 — только в контейнерном exit.** Host-движок для z2 — ADR (и объяснение, почему не Linux-контейнер).
7. **Пак — воспроизводимый артефакт.** Правка закоммиченного `pack-v1.jsonl.deflate` вручную запрещена; он собирается `xtask zapret-pack`. Не-воспроизводимая сборка — баг.
8. **`pack install` не трогает строки, источник которых не `Pack`.** И никогда не удаляет строку автоматически (только `superseded`).
9. **Rate-limit/jitter тестера стратегий** (Zapret Handbook §9.4) не удаляется и не ослабляется.
10. **Не расширять окно захвата без данных.** «game filter»-варианты (окно до 65535) — только после того, как выбрано решение для эфемерной экспозиции (§3.2, `zapret-open-work.md` §5.2): широкое окно отдаёт движку ответы на эфемерные порты клиента, и это свойство пары (окно, фильтры профиля), а не цена в CPU. Поднятие cap G4 — ADR.

**WARP**
11. **Секреты WARP не попадают в SQLite, backup, экспорт, журнал, `PublicError`, события, API.** Единственное место хранения — `account.json` (0600). Любой новый путь, который сериализует `WarpAccount`, — ADR.
12. **`WarpAccount` не имеет `Debug`/`Display` с содержимым.** Тест на строку обязателен и не удаляется.
13. **WARP не расширяет модель серверов:** никакого `ServerSpec::Warp`, `RequiredBackend::Warp`, `GroupKind::Warp`, нового слота в `SlotStates`, нового варианта `RuntimeConnection`. Интеграция — SOCKS-строка + sidecar. Изменение — ADR (ADR-0078 это правило обосновывает).
14. **`WarpEngine` не импортирует `neko-store`/`neko-control`.** Primary трогает только `WarpService::toggle`/`forget` через публичный `AppService`.
15. **Единственный код WARP в `coordinator.rs` — путь `usque` в `runtime_process_paths`.** Всё остальное в coordinator — ADR.
16. **Аварийный канал не убирается из-под единственного пути в интернет:** `OFF` останавливает sidecar только после успешного возврата Primary (§7.3).
17. **`Failed` не меняет Primary автоматически.** Падение видно, а не маскируется.
18. **`Up` = процесс жив И проба `On|Plus`.** Заявлять `Up` по слушающему порту — ADR.
19. **Порт WARP вычисляется (`base + AUX_SLOTS + 1`), не настраивается и не берётся из пула AUX.**
20. **`usque` вшит в архив; `nfqws`/`nfqws2` — нет.** Менять это распределение — ADR (оно следует из «аварийный компонент нельзя докачать» и лицензионной позиции ADR-0028).
21. **Регистрация — только в Rust (`warp::register`)**; встроенная регистрация `usque` не вызывается из продукта (упрётся в заблокированный хост).
22. **Форки sing-box/WireGuard-WARP/`warp-cli` не принимаются** без ADR (§21.3).

**Сквозные**
23. **Новый крейт, новая зависимость вне X5, новая клавиша вне §14.1, новый `ErrorCode` вне §6.3, новая миграция вне 0011/0012 — ADR.**
24. **Каждый шаг §5 заканчивается своим pass criterion.** «Почти зелёный» шаг не закрыт.
25. **ADR пишется в шаге, вводящем решение, до кода.** Нумерация продолжает `ADR-0075` → `0076…`.
26. **Неподтверждённое помечается явно.** Всё, что в этом документе названо «не проверено в песочнице», остаётся таким, пока шаг-проверка (W-0, Z2-0, P0) не записал факт; код не должен молча опираться на непроверенное.

---

## 23. Definition of Done для v1

**zapret2 готов, когда:**
- [ ] `just zapret-ctr-build` собирает образ с `nfqws` и `nfqws2` из pinned-файлов; `doctor` сверяет `lua_compat_ver`.
- [ ] Пак (18 Flowseal-портов + ≤12 curated, либо меньше с таблицей исключений G6) собран воспроизводимо и вшит.
- [ ] `nekotui zapret pack install` идемпотентен; повторный запуск после обновления даёт корректные `заменено/устарело`.
- [ ] z2-стратегия включается теми же клавишами, что z1; бейдж `1`/`2` в списке; порядок по умолчанию — Flowseal-z1 выше всего.
- [ ] `zapret2-lint` зелёный по каждой стратегии пака; негативный контроль линта падает.
- [ ] Приёмка §20.6 п.1–4 пройдена на трёх ОС.

**WARP готов, когда:**
- [ ] `nekotui warp setup --accept-tos [--via …]` создаёт `account.json` (0600 на unix); секреты не в БД, backup, экспорте, журнале, API.
- [ ] `w` включает WARP как Primary с проверенным `warp=on|plus` и возвращает прежний Primary обратным нажатием; сбой возврата не останавливает sidecar.
- [ ] Строка WARP работает как AUX (`+`/`Shift+N`) без специального кода.
- [ ] TUN при Primary=WARP не зацикливается (приёмка §20.6 п.7 на трёх ОС).
- [ ] `nekotui doctor` в одной строке говорит, доступен ли аварийный канал и если нет — почему.
- [ ] `bin/usque` в релизном архиве, проверен `verify-release-bundle.py`.
- [ ] Файл `warp-w0-findings.md` закрывает §1.4 по WARP.

**Общее:**
- [ ] `just verify` зелёный; `verify-static.py` содержит утверждения §18.2.
- [ ] ADR-0076…0079 приняты; `THIRD_PARTY_NOTICES` и `docs/upstream-pinning.md` обновлены.
- [ ] Ни одно правило §22 не нарушено без ADR.

---

## Приложение A. Минимальная карта «что где менять» (для исполнителя)

| Задача | Файлы |
|---|---|
| Добавить поле движка | `neko-domain/zapret.rs`, `0011_*.sql`, `neko-store/{migrations,zapret}.rs`, `neko-api` (summary) |
| Скомпилировать z2 | `neko-runtime/zapret/{compile_nfqws2,lua_index,compiler,exit}.rs` |
| Запустить z2 в контейнере | `packaging/zapret-ctr/{Dockerfile,entrypoint.sh}`, `scripts/zapret-ctr.{sh,ps1}`, `upstream/zapret2.toml`, `xtask` |
| Конвертировать пресет | `neko-import/zapret/{z2preset,pack}.rs`, `xtask zapret-pack`, `packaging/zapret-pack/*` |
| Показать в UI | `neko-tui/{input,action,reducer,render,table,modal}` |
| Зарегистрировать WARP | `neko-runtime/warp/{account,register}.rs`, `neko-domain/warp.rs`, `Cargo.toml` (X5) |
| Запустить sidecar | `neko-runtime/warp/{variants,spec,engine,probe,resolver}.rs`, `neko-platform/paths.rs` |
| Включить Primary | `neko-control/warp.rs`, `0012_*.sql`, `neko-store/warp.rs`, `coordinator.rs` (1 строка) |
| Упаковать | `scripts/{archive-release.py,verify-release-bundle.py,install.sh,install.ps1,package.*,run-*}`, `xtask package`, `verify-static.py` |

## Приложение B. Что считать «первым вертикальным срезом» для демонстрации

Если нужен самый короткий путь к видимому результату: **Z2-0 → Z2-1 → Z2-2** (с одной рукописной IR-фикстурой, без парсера и пака) даёт z2-exit, запущенный из тестового IR; параллельно **W-0 → W-1 → W-2** с фейковой регистрацией даёт sidecar с пробой. Парсер, пак и UI — надстройки над уже работающими контрактами.
