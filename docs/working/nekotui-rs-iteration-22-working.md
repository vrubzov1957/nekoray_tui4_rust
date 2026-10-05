# nekotui-rs — iteration 22 working notes (Z2-0 pin+image, W-0 spike)

**Назначение файла.** Рабочая память итерации 22: задание, карта кодовой базы, гипотезы и ворота,
план «где что меняем», трекер прогресса. Переживает компакцию контекста. Это **не** отчёт: отчёт —
`docs/iteration_reports/nekotui-rs-iteration-22-report.md`.

**База:** `5179258` (`HEAD`). **Итог:** Z2-0 закрыт, W-0 частичен (см. §10).
**Итерация:** 22. **Project id:** `nekotui-rs`. **Свободный ADR:** `0078` (`0076` — пишем здесь,
`0077` уже принят в итерации 21).
**Схема БД:** `11` (без изменений в этой итерации — Z2-0 и W-0 не трогают хранилище).

---

## 0. Задание и его разбор

Задание (из итерации 21, без изменений): расширить zapret до движка **zapret2 (`nfqws2`)** и его
пресетов + реализовать **Cloudflare WARP**, строго по
`docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md`.

**Что закрыла итерация 21:** Z2-1 (домен+миграция 0011), Z2-2 (компилятор+exit-стык, `lua-index.txt`).
**Что осталось по порядку §5:** `Z2-0 → W-0 → W-1 → Z2-3 → W-2 → Z2-4 → W-3 → Z2-5 → W-4 → W-5`.

### Решение по объёму итерации 22 (принято осознанно)

Итерация 21 закрыла два Z-шага кодом, но **оставила самый видимый пробел**: z2 не запускается —
образа с `nfqws2`/`lua/` нет, то есть пользователь не может проверить работу компилятора ни на одной
ОС. Это ровно то состояние, которое handbook называет «движок поднялся и ничего не делает», только на
один шаг раньше. Поэтому **главный срез итерации 22 — Z2-0** (пин + образ с двумя движками), плюс
**W-0** (спайк по WARP) — второй по важности и по риску: handbook §5 ставит его сразу после Z2-0
именно потому, что он снимает главный внешний риск (достижимость Cloudflare) до написания кода.

Z2-3/Z2-4/W-1… — следующие итерации; см. §9.

### Окружение (проверено в этой итерации)

- `cargo 1.98.1` (`/opt/homebrew/bin/cargo`), `just`, `shellcheck` — есть.
- **`docker` — ЕСТЬ и работает** (`docker info` → ok). Сеть — есть (`api.github.com` → 200).
- `api.cloudflareclient.com` отвечает 404 на `GET /v0a4471/reg` — то есть **хост достижим из этой
  сети** (404 ожидаем для GET; сам факт ответа — измеряемая величина для W-0).
- BSD `grep` не умеет `\p`/`-P` — только `rg`/Grep-инструмент либо POSIX-классы.
- Docker Desktop **не делится `/tmp`**: монтировать только каталоги под `/Users/...` (подтверждено).

---

## 1. Первичные данные, снятые в этой итерации (не из памяти)

### 1.1 zapret2 v1.0.5.2 — пин подтверждён независимо от итерации 21

| Факт | Значение | Как снято |
|---|---|---|
| `releases/latest` | `v1.0.5.2` | `api.github.com/repos/bol-van/zapret2/releases/latest` |
| digest архива | `fb3bcf69e7d86b9fa2d60bd53c956ac06d9dcc3adf9392afd84865f1d94b1158` | совпал с `digest` GitHub API **и** с `shasum` скачанного архива |
| `binaries/linux-x86_64/nfqws2` | `de1414b1e0f9a5659d438cddcb0c7e9099b4533bf5c8a3cf841c7bc7e5aa1473` | из архива; совпал с `sha256sum.txt` |
| `binaries/linux-arm64/nfqws2` | `8788877cd4b3140357dd10524832ca508d47055efae072bc426b887bfea253a7` | там же |
| `lua/zapret-lib.lua` | `b67a470f23b00a8d6e732c4e5135a39b224511e0b71809d5f4616adf62674980` | из архива |
| `lua/zapret-antidpi.lua` | `31c9dd75b0bd55e98e5306293f2be81e9d2ecadcbbf9157394ff37dcff7dc85a` | » |
| `lua/zapret-auto.lua` | `c2028f544134b0dec33f054ac54fe4f2315d969ba034601456f72017fd5f8528` | » |
| `lua/zapret-obfs.lua` | `e9581bfbca846630ada78193641d834e25abc11337ba85467d642c2d8c6fa47f` | » |
| `lua/zapret-tests.lua` | `82664cb50a751a531b63dce094ac03de5045b16b489e726ff32a9a1034811459` | » |
| `lua/zapret-pcap.lua` | `6866c37c92fbc62075accf94228da48af618c7f416edc682eba99b2196e05f45` | » |
| лицензия | `docs/LICENSE.txt` = MIT, Copyright (c) 2016-2026 bol-van | **из архива**, не из памяти |
| `files/fake/` | 46 файлов | из архива |

`sha256sum.txt` upstream публикует **только `binaries/`** — `grep -i lua` пуст. Значит двойной пин
для `lua/` обязателен (архив + член), как и записано в итерации 21 §1.7/О3.

### 1.2 Баннер движока — запущен, не прочитан в changelog

```
$ docker run --rm -v …/zapret2-v1.0.5.2:/z:ro debian:bookworm-slim /z/binaries/linux-x86_64/nfqws2 --version
github version v1.0.5.2 (6b6c63e3385fa73f8af3be4a69171e947f5a319d) lua_compat_ver 6
```

`lua_compat_ver = 6` — совпадает с `lua-index.txt` (заголовок `lua_compat=6`), занесённым в итерации 21.

### 1.3 G-спайк: `--dry-run` действительно НЕ валидирует имена Lua-функций

Handbook §1.4/§19.2 утверждает это как «не проверено в песочнице». **Проверено в этой итерации:**

```
argv-bad.txt: … --lua-desync=totally_nonexistent_function
$ docker run --rm -v $PWD:/z -w /z debian:bookworm-slim /z/nfqws2 --dry-run $(cat argv-bad.txt)
github version v1.0.5.2 (…) lua_compat_ver 6
we have 2 user defined desync profile(s) and default low priority profile 0
we have 0 user defined desync template(s)
setpcap: Operation not permitted
exit=0
```

То есть **несуществующая функция проходит `--dry-run` с кодом 0**. Это подтверждает: гейт G2
(индекс Lua) — обязательная проверка, а не перестраховка; решение Z9 обосновано.

### 1.4 Индекс Lua воспроизводим

Регенерация `^function NAME(` по всем шести модулям даёт ровно **235** функций
(lib 145, antidpi 29, auto 22, tests 31, pcap 4, obfs 4) — совпадает с закоммиченным
`packaging/zapret-pack/lua-index.txt` (240 строк = 5 заголовочных + 235). Проверено `diff`.
Значит формат индекса, принятый в итерации 21, устойчив, и `xtask zapret-lua-index` может быть
написан так, чтобы воспроизводить этот файл побайтово.

### 1.5 usque (WARP-движок) — releases/latest

`Diniboy1123/usque` latest = **v4.2.1**. Ассеты по платформам (zip), плюс `checksums.txt`.
Источник Go, лицензия — в `/Users/user/Dev/warp/LICENSE-MIT` (справочно; сам пин — W-1).
Handbook §6.2 фиксирует раскладку `config.json`, но это **не проверено** (W-0).

---

## 2. Что уже есть в коде (установлено чтением, нужно для Z2-0)

### 2.1 `packaging/zapret-ctr/Dockerfile` (35 стр.)
`FROM debian:bookworm-slim`; `apt-get ca-certificates nftables`; `COPY bin/nfqws /usr/local/bin/nfqws`,
`COPY bin/sing-box`, `COPY entrypoint.sh`; `chmod 0755`; `WORKDIR /zapret`.
Комментарий-обоснование: **Debian, а не Alpine** (пин sing-box — glibc-сборка), **бинарники копируются,
не тянутся** (ADR-0028), `ca-certificates` обязателен (DoT-резолвер).

### 2.2 `packaging/zapret-ctr/entrypoint.sh` (69 стр.)
`set -eu`; `mount_dir=/etc/zapret`; требует непустой `argv.txt` (иначе exit 2 с объяснением);
`nft -f rule.nft` если файл есть; `cd /zapret`; `sing-box run -c … &`; `nfqws $(cat argv.txt) &`;
опрос `kill -0` обоих детей в цикле (не `wait -n`, т.к. Debian — `dash`); при смерти одного —
`kill` второго, `exit 1`.
**Контракт:** один токен на строку, пробелы ломают разбиение; `--restart` сознательно не используется.

### 2.3 `scripts/zapret-ctr.sh` (1273 стр.)
- `$tools=${NEKOTUI_CTR_TOOLS:-target/nekotui-ctr}` (стр. 156) — **отдельный** корень от
  `target/nekotui-tools`, потому что оба тира fetch'ят файл с тем же именем.
- `fetch_engines()` (949): `NEKOTUI_TOOLS_DIR=$tools cargo run -p xtask -- zapret-engine --target` +
  `sing-box --target`; проверяет наличие `$tools/bin/{nfqws,sing-box}`.
- `digest_of()` — `sha256sum`/`shasum`.
- `cmd_build()` (967): `fetch_engines` → два digest → `stamp="$target $nfqws $singbox"` →
  кэш по `state/image.stamp` → `carrier_registry_ok` (с починкой сети) →
  `mkdir $context/bin; cp Dockerfile entrypoint.sh; cp $tools/bin/{nfqws,sing-box} $context/bin/` →
  `docker build --platform linux/$arch --label nekotui.zapret.{nfqws,sing-box,target} -t $image $context`.
- `cmd_status`/doctor печатают метки образа (стр. 1127).

### 2.4 `scripts/zapret-ctr.ps1` (1356 стр.)
`Invoke-Build` (1091) — зеркало: те же два `cargo run`, те же digest'ы, тот же `stamp`, та же
staging-строка, те же три `--label`. Windows требует `Convert-ToCarrierPath $Context`.

### 2.5 `tools/xtask/src/main.rs` (1123 стр.)
- `enum Command { SingBox{target}, Xray{target}, ZapretEngine{target}, GeneratePerf, Package, UpstreamCheck }`.
- `Manifest { version, source_repository, github_repository, license, target: HashMap<String, Target> }`.
- `Target { url, sha256: Option, archive, member: Option, member_sha256: Option, members: Vec<Member> }`.
- `Member { from, to, sha256: Option }` — `members` уже умеет несколько файлов (Windows/macOS-движок).
- `fetch_upstream_members()` (стр. ~344): кэш по `<root>/<tool>.stamp` (`version\ntarget\nasset_target`),
  скачивание, сверка digest'а (или `release_digest` через GitHub API), `extract_members` со сверкой
  `member.sha256`, `chmod 0755`, `strip_quarantine`.
  **`verify_reported_version` вызывается только когда нет per-file digest И target == host.**
- `version_flag()`: `"zapret" => "--version"`, иначе `version`.
- `upstream_check()` (707) — список из 4 имён + отдельно образ adguardhome.
- Тесты: `PLATFORM_TARGETS`, `zapret_manifest()`, `every_zapret_engine_file_is_pinned_by_content`.

**Ключевой вывод для Z2-0:** `Member.to` уже умеет «положить файл под своим именем в `bin/`», но
`fetch_upstream_members` пишет **все** члены в `<root>/bin/`. Для z2 нужно `nfqws2` → `bin/nfqws2`, а
`lua/*.lua` → отдельный каталог. Отсюда решение: **не** переиспользовать `fetch_upstream_members`
для lua, а добавить отдельную ветку с собственным layout (§4, решение D1).

### 2.6 Вшитый индекс (итерация 21)
`crates/neko-runtime/src/zapret/lua_index.rs`: `CONTAINER_LUA_DIR = "/opt/zapret2/lua"`,
`LuaModule {Lib,Antidpi,Auto,Obfs,Tests,Pcap}` c `file()`, `container_path()`, `is_debug()`, `as_str()`.
Комментарий модуля прямо называет причину: `--dry-run` не валидирует имена.
**Следствие для Z2-0: путь `/opt/zapret2/lua` обязан существовать в образе** — это уже зафиксированный
контракт кода, образ обязан его исполнить, а не наоборот.

### 2.7 `crates/neko-runtime/src/zapret/exit.rs` (уже готово к Z2-0)
`ENGINE_FILE = "engine"` (стр. 117), `LABEL_ENGINE = "dev.nekotui.zapret.engine"` (249),
`ExitPlan::engine_name()` → `"nfqws2"` для `Nfqws2Argv` иначе `"nfqws"` (496-503),
`write()` пишет файл `engine` **без перевода строки** (632, 657). Тесты: 902 (z1 → `nfqws`),
965 (z2 → `nfqws2`).
**То есть хостовая сторона контракта уже закрыта; образ — нет.**

---

## 3. Контракты, которые реализуем в этой итерации (Z2-0, handbook §5 Z2-0)

Файлы по handbook: `upstream/zapret2.toml`, `xtask zapret-engine --family 2`,
`scripts/zapret-ctr.sh` (`fetch_engines`, `cmd_build`), `Dockerfile`, `entrypoint.sh`.

1. **Пин.** `upstream/zapret2.toml` — тот же формат, что `upstream/zapret.toml` (двойной пин
   ADR-0028) + **`lua_compat_ver = 6`** как отдельное поле (нужно для сверки xtask и doctor, §17.2).
   Члены: `nfqws2` для x86_64/arm64 **и все шесть** `lua/*.lua`.
2. **`xtask zapret-engine --family {1,2}`.** `--family 1` — поведение не меняется (регрессия не
   допускается). `--family 2` кладёт `bin/nfqws2` **и** `lua/*.lua` в корень инструментов и сверяет
   `lua_compat_ver` баннера с манифестом.
   - **Ограничение среды:** баннер читается только запуском Linux-бинаря → на macOS-хост�� проверка
     баннера идёт **внутри образа** (`docker run … nfqws2 --version`), а xtask сверяет то, что может
     на хосте: digest'ы и `lua_compat` в заголовке `lua-index.txt`. Это расщепление зафиксировано
     явно, чтобы «doctor зелёный» не значил «баннер проверен» на платформе, где он не проверен.
3. **Dockerfile:** `COPY zapret2/nfqws2 /opt/zapret2/nfqws2`, `COPY zapret2/lua /opt/zapret2/lua`,
   `chmod 0755`. Метки образа `dev.nekotui.zapret.zapret2=<version>` и
   `dev.nekotui.zapret.lua_compat=<N>` (handbook §9.3).
4. **entrypoint.sh:** `engine=$(cat /etc/zapret/engine 2>/dev/null || echo nfqws)`; ветка `nfqws2`
   запускает `/opt/zapret2/nfqws2 $(cat argv.txt)`. **Остальной контракт не меняется** (rule.nft,
   sing-box, опрос двух детей). Неизвестное имя движка → отказ с внятным сообщением, а не молчаливый
   `nfqws` (это тот же принцип «молчаливой деградации нет», что в остальном entrypoint).
5. **`cmd_build`:** дополнительный fetch семейства 2, digest'ы `nfqws2` и каталога `lua`, их вклад в
   `stamp` (иначе смена Lua не пересоберёт образ) и в метки.
6. **`.ps1`-зеркало** получает ту же правку (handbook §17.1: Windows — зеркало).
7. **Shell-тест** выбора движка фейковыми бинарниками (pass criterion 4).

### W-0 (спайк, без production-кода)
Цель — превратить «не проверено в песочнице» в факты §1.4 для WARP: раскладка `config.json`,
достижимость хостов, нужен ли X25519 в первом POST, даёт ли `warp=on`.
Результат — `docs/architecture/warp-w0-findings.md` + по возможности фикстуры `fixtures/warp/`.
**Правило §22.26:** если проверить нельзя — пишем «не удалось проверить: причина», а не выдумываем.

---

## 4. Архитектурные решения этой итерации

**D1. `lua/` не едет через общий `fetch_upstream_members`.** Причина: функция кладёт **все** члены в
`<root>/bin/` с плоскими именами, а `lua/` — каталог с именами `zapret-*.lua`, которые должны
пережить и путь в образе, и путь в `--lua-init` (`/opt/zapret2/lua/zapret-lib.lua`, уже зашитый в
`lua_index.rs`). Ввод «Member с относительным путём» в общий кодекс затронул бы четыре существующих
манифеста ради одного нового. Поэтому: **отдельная, узкая ветка** с собственным layout и собственными
тестами; общий `Manifest`/`Target`/`Member` переиспользуются (т.е. это **не** второй формат манифеста,
а второй *placement*).

**D2. `lua_compat_ver` живёт в манифесте, а не в коде.** §17.2 требует, чтобы xtask сверял его, а
§15.3 — чтобы `doctor` сравнивал его с пином. Если значение закодировать в Rust, то смена пина
потребует правки кода — то есть ADR на каждое обновление. Манифест — единственное место, где версия
живёт.

**D3. Метки образа расширяются, а не заменяются.** Добавляем `zapret2`/`lua_compat` **рядом** с
существующими `nfqws`/`sing-box`/`target`: старые метки читает `cmd_status`/doctor, и их отсутствие
на новом образе сделало бы «образ собран старым скриптом» неотличимым от «образ не тот».

**D4. Вклад Lua в `stamp`.** Кэш образа сравнивает `stamp`. Если в `stamp` входит только digest
`nfqws2`, то замена `lua/` при том же бинарнике даст «используем кэш» — и образ поедет со старым Lua
при новом компиляторе, то есть ровно та ошибка, которую §22.4 запрещает. Поэтому в `stamp` входит
агрегатный digest каталога `lua/`.

**D5. W-0 — это документ, а не код.** Handbook прямо требует результатом файл findings. Любая попытка
«заодно добавить» регистрацию в Rust без прочитанного исходника pinned-usque нарушила бы §22.26
(неподтверждённое помечается явно) и §11.4 п.2 (значения заголовков брать из исходника, не из памяти).

---

## 5. Гипотезы и ворота

**Гипотезы (H):**
- **H1.** Ветка `--family 2` не меняет поведение `--family 1`. Проверка: существующие тесты xtask +
  реальный `zapret-ctr-build` дают тот же образ по z1-digest'ам (stamp не изменился для z1).
- **H2.** `ADD COLUMN`-подобной миграции не нужно: Z2-0 не трогает БД. Проверка: `CURRENT_SCHEMA_VERSION`
  остаётся 11, тесты `neko-store` зелёные.
- **H3.** entrypoint с веткой движка не ломает z1: при отсутствии файла `engine` поведение
  идентично сегодняшнему. Проверка: shell-тест с фейками на три случая (нет файла / `nfqws` / `nfqws2` /
  мусор).
- **H4.** Агрегатный digest `lua/` в `stamp` действительно меняет stamp при замене Lua и не меняет
  при замене порядка обхода. Проверка: shell/юнит-тест на агрегате.
- **H5.** `upstream/zapret2.toml` в формате `Manifest`/`Target` десериализуется существующим
  парсером без правок самого парсера. Проверка: тест xtask `zapret2_manifest()`.

**Ворота:**

| # | Вопрос | Как проверяется | Статус |
|---|---|---|---|
| G-0a | `upstream/zapret2.toml` валиден и содержит двойной пин всех 8 файлов | `cargo test -p xtask` | todo |
| G-0b | `xtask zapret-engine --family 2` кладёт `nfqws2` + 6 lua и печатает пути | запуск xtask | todo |
| G-0c | `lua-index.txt` воспроизводится побайтово из pinned-Lua | `xtask zapret-lua-index` + `diff` | todo |
| G-0d | образ собран и содержит `nfqws2` + `lua/` | `just zapret-ctr-build` + `docker run … ls` | todo |
| G-0e | баннер `nfqws2 --version` в образе печатает `lua_compat_ver 6` | `docker run` | todo |
| G-0f | `shellcheck` зелёный на Dockerfile/entrypoint | `shellcheck` | todo |
| G-0g | shell-тест выбора движка (нет файла/nfqws/nfqws2/мусор) | новый `scripts/test-zapret-entrypoint.sh` | todo |
| G-0h | z1 не сломан: stamp/метки/поведение для z1 прежние | сравнение + тесты | todo |
| G-0i | `upstream-check` печатает zapret2 | `cargo run -p xtask -- upstream-check` | todo |
| G-W0a | findings-файл отвечает на все 4 пункта §5 W-0 либо говорит «не удалось: причина» | ревью | todo |
| G-reg | `cargo fmt/check/test/clippy` + `verify-static.py` | §6 | todo |

Правило: не пройденный воротами пункт помечается `not-run` с точной командой, **никогда** `passed`.

---

## 6. Команды проверок

| Команда | Что | Статус |
|---|---|---|
| `cargo fmt --all -- --check` | формат | todo |
| `cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked` | сборка | todo |
| `cargo test -p xtask -p neko-runtime -p neko-domain -p neko-store -p neko-import -p neko-control -p neko-api -p neko-tui --locked --no-fail-fast` | тесты | todo |
| `python3 scripts/verify-static.py` | статические инварианты | todo |
| `shellcheck packaging/zapret-ctr/entrypoint.sh scripts/test-zapret-entrypoint.sh` | shell | todo |
| `sh scripts/test-zapret-entrypoint.sh` | выбор движка | todo |
| `just zapret-ctr-build` | образ | todo |
| `docker run --rm <image> /opt/zapret2/nfqws2 --version` | баннер | todo |

**Известный pre-existing шум (не наш):** `nekotui-win-helper` не собирается на macOS-хосте
(`--exclude` обязателен); `verify-static.py` имеет один предсуществующий fail про generated caches.

---

## 7. Трекер прогресса

### Recon
- [x] handbook §0–§23 + Приложения A/B прочитаны полностью
- [x] отчёт и рабочая дока итерации 21 прочитаны
- [x] код-карта: domain/compiler/exit/store/control/xtask/scripts/justfile/entrypoint/Dockerfile
- [x] первичные данные сняты: пин zapret2 (8 digest'ов + лицензия из архива), баннер, поведение
      `--dry-run`, воспроизводимость lua-index, releases usque
- [x] рабочая дока (этот файл)

### Z2-0 — пин и образ — DONE
- [x] ADR-0076 (dual-engine image) — **до кода**, Accepted
- [x] `upstream/zapret2.toml` — двойной пин 8 файлов + `[lua] compat = 6`
- [x] `xtask`: `--family 2`, `zapret-lua-index [--check|--compat-only]`, digest каталога `lua/`,
      сверка compat с индексом, `upstream_check` += zapret2; 5 новых теста
- [x] `Dockerfile`: `nfqws2` + `lua/` → `/opt/zapret2`
- [x] `entrypoint.sh`: выбор движка по файлу `engine`, отказ на мусоре, 4 пути только для теста
- [x] `scripts/zapret-ctr.sh`: fetch, digest'ы, stamp, метки, staging, баннер-гейт в образе
- [x] `scripts/zapret-ctr.ps1`: зеркало (НЕ исполнялось — нет Windows-хоста)
- [x] `justfile`: `zapret2-engine`, `zapret-lua-index`, `zapret-lua-index-check`
- [x] `scripts/test-zapret-entrypoint.sh` — 14 проверок, **доказанно падающая** при подстановке catch-all
- [x] `scripts/verify-static.py`: 5 инвариантов Z2-0, один из них сделан падающим намеренно
- [x] образ собран, баннер `lua_compat_ver 6` подтверждён
- [x] e2e: argv компилятора → реальный движок в образе → реальный старт, очередь 200 привязана

### Найденный дефект (не в плане)
- [x] `is_range_token` принимал `d1`/`d`/`d-d`/`d1-d` (движок отвергает) и отвергал `b1-d2`
      (движок принимает). Прочитан `nfq2/filter.c`, затем 14 токенов измерены на пине.
      Фикстура компилятора исправлена на `d1-d3`.

### W-0 — спайк — PARTIAL (3 из 4)
- [x] `docs/architecture/warp-w0-findings.md` — по исходнику **пинованного** usque v4.2.1
- [x] 3 вопроса закрыты (протокол регистрации, раскладка `config.json`, argv `socks`)
- [x] 2 поправки к handbook: у usque **один** хост API (не два); в `config.json` **нет** `license`
      и есть четыре `endpoint_*`, которых нет в `WarpAccount` handbook
- [ ] `usque register` + `warp=on` — **NOT RUN**: создаёт устройство Cloudflare, это не авторизовано
- [ ] `fixtures/warp/` — нет, и без регистрации golden-фикстуры не будет

### Документация — DONE
- [x] `THIRD_PARTY_NOTICES` += zapret2 (лицензия прочитана из архива)
- [x] `docs/upstream-pinning.md`: строка инвентаря + процедура обновления zapret2
- [x] `CHANGELOG.md`, `project.json`, рабочая дока, отчёт итерации 22

---

## 8. Находки/отклонения
- **О1.** Docker и сеть есть → ворота Z2-0b/G-0d исполнимы (в отличие от итерации 20).
- **О2.** `--dry-run` **принимает** несуществующую Lua-функцию (exit 0). G2 обязателен.
- **О3.** `sha256sum.txt` zapret2 не содержит `lua/` → двойной пин lua обязателен.
- **О4.** BSD `grep` не умеет `-P`; воспроизводимость индекса проверялась через POSIX-пайпы.
- **О5.** Docker Desktop не делит `/tmp` — все монтирования только под `/Users/...`.

## 9. Что важно следующей итерации
1. **W-1**: `upstream/usque.toml` (пин v4.2.1), `neko-domain/src/warp.rs`, `ports::warp_port`,
   5 `ErrorCode`, `neko-runtime::warp::{account,register}` + зависимости `p256`/`x25519-dalek` (X5).
2. **Z2-3**: `z2preset.rs`, `pack.rs`, `xtask zapret-pack`, `curated.toml` (18 Flowseal + ≤12 curated).
   Предусловие **P0**: каталог `lists/`+`bin/` из дистрибутива ZapretGUI и его tar-digest
   в `upstream/zapretgui-source.toml` — иначе пак соберётся меньше 18+12 с таблицей исключений G6.
3. **Z2-4**: бейдж `1`/`2`, `nekotui doctor` (сверка `lua_compat`), поиск `engine:<n>`.
4. **W-2**: `variants/spec/engine/probe/resolver` — наполнение `VARIANTS` только вариантами,
   давшими `warp=on` (закон W-0/§7.2).
## 10. Итог итерации 22

**Z2-0 закрыт** по всем четырём pass criteria. zapret2-exit впервые реально стартует в контейнере:
argv компилятора, смонтированный с `lua/` самого образа, под `--cap-add NET_ADMIN` доходит до
`opening nfq library handle` и `binding this socket to queue '200'`.

**Главная находка — дефект, а не код.** e2e-прогон упал немедленно, и упал на валидаторе, который
итерация 21 закоммитила вместе с тестом, утверждающим неверный токен. Это третий раз, когда проект
спотыкается об одно и то же свойство zapret2 (молчаливая деградация): движок принимает
несуществующую Lua-функцию и принимает bundle, чтобы умереть на старте.

**Gates — фактические статусы:**

| # | Вопрос | Статус |
|---|---|---|
| G-0a | `upstream/zapret2.toml` валиден, двойной пин всех 8 файлов | **pass** (5 тестов xtask) |
| G-0b | `zapret-engine --family 2` кладёт `nfqws2` + 6 lua | **pass** |
| G-0c | `lua-index.txt` воспроизводится побайтово | **pass** (`diff` чист, 235 функций) |
| G-0d | образ содержит `nfqws2` + `lua/` | **pass** |
| G-0e | баннер печатает `lua_compat_ver 6` | **pass** (и на бинарнике, и в образе) |
| G-0f | `shellcheck` зелёный | **pass** |
| G-0g | shell-тест выбора движка | **pass** 14/14 **и доказанно падающий** |
| G-0h | z1 не сломан | **pass** (v72.13, argv парсится, кэш стабилен) |
| G-0i | `upstream-check` печатает zapret2 | **pass** |
| G-W0a | findings отвечает на 4 пункта §5 W-0 | **partial** — 3 из 4, четвёртый «не удалось: причина» |
| G-reg | fmt / check / test / clippy / verify-static | **pass** (846 тестов, 0 падений; 142/1 — 1 предсуществующий) |

**Не сделано сознательно:** Z2-3, Z2-4, Z2-5, вся вертикаль W кроме W-0. Причина — объём: Z2-0
закрывал единственный пробел, из-за которого zapret2 нельзя было проверить ни на одной ОС.
