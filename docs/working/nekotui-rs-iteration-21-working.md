# nekotui-rs — iteration 21 working notes (zapret2 + WARP foundation)

**Назначение файла.** Рабочая память итерации 21: задание, карта кодовой базы, гипотезы и ворота,
план «где что меняем», трекер прогресса. Переживает компакцию контекста. Это **не** отчёт: отчёт —
`docs/iteration_reports/nekotui-rs-iteration-21-report.md`.

**База:** `f2034f2` (`HEAD`, рабочее дерево чистое, кроме двух новых spec-документов:
`docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md` и
`docs/research/nekors-zapret2-research-v1.md`).
**Итерация:** 21. **Project id:** `nekotui-rs`. **Следующий свободный ADR:** `0076`.
**Текущая версия схемы БД:** `10` → новая миграция `0011`, версия `11`.

**Окружение (важно, проверено в этой итерации).**
- `cargo 1.98.1` (`/opt/homebrew/bin/cargo`), `just`, `shellcheck` — есть.
- **`docker` — ЕСТЬ и работает** (`docker info` → ok). Это меняет план прошлой итерации.
  `colima` есть. Сеть — есть (`curl https://api.github.com` → 200).
- Docker Desktop **не делится `/tmp`/`/private/tmp`**. Монтировать надо каталог под
  `/Users/user/...` (проверено: mount `target/z2pin` работает, `/tmp/...` — нет).
- BSD `grep` не умеет `\|` — только `rg`/Grep-инструмент.

---

## 0. Задание (дословно по смыслу)

Расширить подсистему zapret так, чтобы она поддерживала **движок zapret2 (`nfqws2`) и его пресеты**,
и реализовать **режим Cloudflare WARP**. Реализовывать **строго** по
`docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md`.
Текущий роутинг/zapret работает на macOS (Colima) и Windows — проверено; **ничего не ломать**.
Доп-проекты (роли: reference): `zapretgui-main`, `netzapret`, `zapret2`, `zapret-discord-youtube`
(локально в `/Users/user/Dev/*`, плюс ссылки в задании).

**Юрисдикция итерации (handbook):** задание = желаемое изменение; репозиторий = baseline;
handbook + ADR-0001…0075 = архитектурная конституция; `zapretgui-main`/`zapret2`/research = reference.

**Порядок, рекомендованный handbook §5 (для одного человека):**
`Z2-0 → W-0 (spike) → Z2-1 → Z2-2 → W-1 → Z2-3 → W-2 → Z2-4 → W-3 → Z2-5 → W-4 → W-5`.
Каждый шаг заканчивается зелёным `just verify-fast` и коммитом. Вертикали Z и W независимы.

**Решение по объёму итерации 21 (принято осознанно).**
Одна итерация физически не может закрыть обе вертикали целиком. Выбран **первый вертикальный
срез вертикали Z** = `Z2-0 + Z2-1 + Z2-2` (Appendix B handbook называет именно это «самым коротким
путём к видимому результату»). WARP (W-0…W-5) и парсер/пак (Z2-3), UI (Z2-4) — следующие итерации.
Это **не** отказ от WARP: он записан в §9 «что важно следующей итерации» и в отчёте как PARTIAL-scope.

---

## 1. Что уже есть в коде (установленные факты, проверено чтением/запуском)

### 1.1 Домен zapret (`crates/neko-domain/src/zapret.rs`, 1556 стр.)
- `IR_SCHEMA_VERSION = 1`; правило: аддитивные optional-поля не требуют bump.
- `PlatformMask` (u8-newtype, без bitflags), `RawEngineKind {Winws,Nfqws,Zapretd}`,
  `EngineCompat`, `AssetRef`, `AssetKind`, `AssetSource`, `Proto`, `PortSpec`, `FilterSet`,
  `WindowSpec` (`tcp`/`udp`), `Technique` (закрытый enum), `FakePayload`/`FakePayloads`, `Fooling`,
  `IpIdMode`, `ZapretProfile`, `StrategyProvenance {BatConvert,Manual,Imported}`,
  `ZapretStrategySpec {id,name,description,window,profiles,hostlists,payloads,provenance,engine_compat,ir_schema_version}`,
  `ZapretStrategySummary {id,group_id,name,tier,platforms,active,last_test,…}`.
- **`validate()` в домене отсутствует** — его надо добавить (handbook §6.1 V1–V8).
- `capability_tier()`/`derived_platforms()` считают по `profiles`; для z2 (profiles пуст) это
  даст неверный результат → нужен спец-случай `engine == Nfqws2`.

### 1.2 Компилятор (`crates/neko-runtime/src/zapret/compiler.rs`, 4007 стр.)
- `enum CompileTarget { WinwsArgv, NfqwsArgv, ZapretdToml }`; методы `host()`, `engine()`, `is_argv()`.
- `pub fn compile(spec, target) -> Result<CompiledZapretConfig, CompileError>`; внутри `compile_argv`/
  `compile_toml`, `Report { fatal, dropped }` (**private**), `ProfileAt` (**private**),
  `emit_filter(argv, filter, at, report, flags: &mut ProfileArgv)` (**private**), `emit_assets`.
- `CaptureWindow`-маппинг (стр. ~1282): `WinwsArgv => Windivert`, `NfqwsArgv|ZapretdToml => Nfqueue`.
- `fn target_tag` в `supervisor.rs` (стр. ~391): `WinwsArgv=>b"w"`, `NfqwsArgv=>b"n"`, `ZapretdToml=>b"t"`
  — **исчерпывающий match, добавит arm при новом варианте**.
- `CompileTarget` используется в: compiler.rs, exit.rs, supervisor.rs, proxy.rs, host.rs,
  neko-control/zapret.rs (`exit_target()`).

### 1.3 Exit (`crates/neko-runtime/src/zapret/exit.rs`, 1160 стр.)
- Константы: `QUEUE`, `CONTAINER_SOCKS_PORT=1080`, `NAME_PREFIX`, `LABEL_{STRATEGY,PORT,LAN,ROLE,QUEUE,MARK}`,
  `MARK_VALUE`, `ExitNetwork`, `ZapretExitRole`, `ExitPlan`, `ExitBundle`, `ARGV_FILE`/`RULE_FILE`/
  `SINGBOX_FILE`/`ASSETS_DIR` (в доке модуля).
- `pub fn argv_with_queue(config, queue)` — **единственное** место `--qnum`; матчит
  `compiled.target == CompileTarget::NfqwsArgv`.
- `pub fn plan(config, queue) -> ExitPlan` — жёстко ставит `target: CompileTarget::NfqwsArgv`,
  `rule = capture::ruleset(queue, window)`.
- `pub fn write(plan, network, assets_dir, dir) -> ExitBundle` — пишет `argv.txt`, `singbox.json`,
  `rule.nft` (или удаляет), материализует assets. `ExitBundle { dir, argv, rule, singbox, assets_dir, assets }`.
- `check_tokens` — отказ на пробел/пустой токен.

### 1.4 Store (`crates/neko-store`)
- `migrations.rs`: `CURRENT_SCHEMA_VERSION = 10`; `MIGRATION_1..8,10` + `REPAIR_9` (в `repairs/`).
  Шаги идут блоками `if current < N`. **Следующий номер — `0011`.**
- `0004_zapret.sql` создаёт `zapret_strategies` (см. actor.rs INSERT) — таблица уже есть.
- `zapret.rs`: `ZAPRET_SUMMARY_COLUMNS = "id,group_id,name,tier,platform_mask,active,test_outcome,last_test_at,update_rev,test_answered,test_total,test_clear_groups"`,
  `row_zapret_summary` (индексы 0..11), конвертеры `*_to_db`/`*_from_db`.
- `actor.rs`: `zapret_list_summaries` (стр. 3518), `zapret_get_spec` (3529),
  `zapret_insert` (3574) — UPDATE (стр. 3627) и INSERT (3656) со списком колонок;
  `zapret_set_active`, `zapret_save_test_result` (3817).

### 1.5 Control (`crates/neko-control/src/zapret.rs`, 3424 стр.)
- `export_exit_network` (1539): `compile(&spec, target)`, `target = exit_target()` = `NfqwsArgv`;
  `exit::plan`, `exit::plan.dropped()`, `exit::write`.
- `exit_target()` (2610) — `const fn -> CompileTarget`, всегда `NfqwsArgv`; тесты на стр. 2674+.
- `enable_host_engine` (1109) использует `CompileTarget::host()` (DEPRECATED, ADR-0044).

### 1.6 Образ/скрипты (для Z2-0)
- `packaging/zapret-ctr/Dockerfile` (35 стр.): `FROM debian:bookworm-slim`; `COPY bin/nfqws`,
  `COPY bin/sing-box`, `COPY entrypoint.sh`; `WORKDIR /zapret`.
- `packaging/zapret-ctr/entrypoint.sh` (69 стр.): проверяет `argv.txt`; `nft -f rule.nft` (если есть);
  `cd /zapret`; `sing-box run -c singbox.json &`; `nfqws $(cat argv.txt) &`; опрос `kill -0` двух детей.
- `scripts/zapret-ctr.sh` (~1200 стр.): `fetch_engines()` (949) → `cargo run -p xtask -- zapret-engine --target`
  и `sing-box --target`, затем копирует `$tools/bin/nfqws`, `sing-box`;
  `cmd_build()` (967): `fetch_engines`, digest'ы, кэш образа по `stamp`, staging build context
  `cp $tools/bin/nfqws $tools/bin/sing-box $context/bin/`, `docker build --label nekotui.zapret.nfqws=…`.
- `tools/xtask/src/main.rs` (~1000 стр.): `enum Command`; `ZapretEngine { target }` →
  `fetch_zapret_engine(target)` (261). `upstream/zapret.toml` — образец манифеста с двойным пином
  (`sha256` архива + `member_sha256` каждого файла); парсинг — общий `Manifest`.
  `zapret_manifest()` тесты на стр. 852+; `every_zapret_engine_file_is_pinned_by_content`.
- `justfile`: блок `zapret-ctr-*` (стр. 40+): `zapret-ctr-carrier/doctor/repair/build/import/…`.

### 1.7 Upstream/данные, снятые В ЭТОЙ итерации (первичные источники, проверено)
- **zapret2 latest release = `v1.0.5.2`** (`api.github.com/repos/bol-van/zapret2/releases/latest`).
- Архив `zapret2-v1.0.5.2.tar.gz` sha256 =
  `fb3bcf69e7d86b9fa2d60bd53c956ac06d9dcc3adf9392afd84865f1d94b1158`.
- Член-дигесты (вычислены из архива; `sha256sum.txt` публикует **только `binaries/`**, не `lua/`, поэтому
  lua пинится двойным пином архив+член):
  - `binaries/linux-x86_64/nfqws2` = `de1414b1e0f9a5659d438cddcb0c7e9099b4533bf5c8a3cf841c7bc7e5aa1473`
  - `binaries/linux-arm64/nfqws2`   = `8788877cd4b3140357dd10524832ca508d47055efae072bc426b887bfea253a7`
  - `lua/zapret-lib.lua`      = `b67a470f23b00a8d6e732c4e5135a39b224511e0b71809d5f4616adf62674980`
  - `lua/zapret-antidpi.lua`  = `31c9dd75b0bd55e98e5306293f2be81e9d2ecadcbbf9157394ff37dcff7dc85a`
  - `lua/zapret-auto.lua`     = `c2028f544134b0dec33f054ac54fe4f2315d969ba034601456f72017fd5f8528`
  - `lua/zapret-obfs.lua`     = `e9581bfbca846630ada78193641d834e25abc11337ba85467d642c2d8c6fa47f`
  - `lua/zapret-tests.lua`    = `82664cb50a751a531b63dce094ac03de5045b16b489e726ff32a9a1034811459`
  - `lua/zapret-pcap.lua`     = `6866c37c92fbc62075accf94228da48af618c7f416edc682eba99b2196e05f45`
- **Баннер `nfqws2 --version` (запущен через docker)**:
  `github version v1.0.5.2 (6b6c63e3385fa73f8af3be4a69171e947f5a319d) lua_compat_ver 6`
  → **`lua_compat_ver = 6`** (подтверждает handbook §1.4).
- Бинарник — `ELF 64-bit LSB executable, x86-64, statically linked`, **UPX-упакован**
  (нет section headers; `strings` не находит `lua_compat`).
- **Lua-индекс** (`^function name(` по модулям; полные списки — в истории команд / можно
  перегенерировать):
  - `zapret-lib.lua` — ~150 функций (базовый модуль, всегда `--lua-init`).
  - `zapret-antidpi.lua` — `dht_dn, drop, fake, fakeddisorder, fakedsplit, hostfakesplit, http_domcase,
    http_hostcase, http_methodeol, http_unixeol, multidisorder, multidisorder_legacy,
    multidisorder_send, multisplit, oob, pktmod, pos_array_normalize, pos_normalize, rst, send,
    send_timer_delayed, synack, synack_split, syndata, tcpseg, tls_client_hello_clone, udplen,
    wsize, wssize` (всегда `--lua-init`).
  - `zapret-auto.lua` — `automate_conn_record, automate_failure_check, automate_failure_counter,
    automate_failure_counter_reset, automate_host_record, circular, cond_false, cond_lua,
    cond_payload_str, cond_random, cond_tcp_has_ts, cond_true, condition, is_dpi_redirect,
    per_instance_condition, repeater, require_iff, standard_detector_defaults,
    standard_failure_detector, standard_hostkey, standard_success_detector, stopif` (модуль
    подключается только если использована его функция).
  - `zapret-obfs.lua` — `ippxor, synhide, udp2icmp, wgobfs`.
  - `zapret-tests.lua` / `zapret-pcap.lua` — **отладочные**, функции оттуда компилятор отвергает.

---

## 2. Зафиксированные контракты handbook (что именно реализуем)

### 2.1 IR v2 (§6.1) — аддитивно, `IR_SCHEMA_VERSION` НЕ меняется
- `EngineFamily { Nfqws1(default), Nfqws2 }` + `display_name()`, `badge()`,'1'/'2', `column_value()`.
- `Nfqws2Program { globals, blobs, profiles }`, `Nfqws2GlobalKey {CtrackDisable,IpcacheLifetime,
  IpcacheHostname}`, `Nfqws2Global`, `Nfqws2Blob`, `Nfqws2BlobSource {Asset|Hex}`, `Nfqws2Profile
  {name,filter:FilterSet,steps}`, `Nfqws2Step {Payload|OutRange|InRange|Desync}`, `Nfqws2Call
  {func,args}`, `Nfqws2Arg {key,value:Option}`.
- В `ZapretStrategySpec` — `#[serde(default)] engine: EngineFamily`,
  `#[serde(default, skip_serializing_if="Option::is_none")] nfqws2: Option<Nfqws2Program>`.
- `StrategyProvenance::Pack { pack_id, slug, source, license, superseded }` (аддитивно).
- `ZapretStrategySummary` — `#[serde(default)] engine: EngineFamily`.
- Инварианты `validate()`: V1 engine↔shape; V2 идентификаторы `[A-Za-z0-9_]+`; V3 value без пробел/`:`/`"`;
  V4 имена блобов уникальны; V5 `BLOB_ARG_KEYS={blob,pattern,seqovl_pattern}` → имя блоба или `0x…`;
  V6 грамматика `--out-range` (`[(n|a|d|s|p)<int>](-|<)[(n|a|d|s|p)<int>]` + литералы `a`,`x`);
  V7 окно непустое (энфорсит **пак**, не рантайм); V8 для Nfqws2 tier=RawRequired, platforms=LINUX.

### 2.2 Компилятор (§9)
- Новый `CompileTarget::Nfqws2Argv`; `compile()` ветка → `compile_nfqws2::compile(spec, &index, &mut report)`.
- **Порядок токенов** (golden, побайтово):
  ```
  --qnum=<N>                                        # argv_with_queue, единственное место
  --lua-init=@/opt/zapret2/lua/zapret-lib.lua       # всегда
  --lua-init=@/opt/zapret2/lua/zapret-antidpi.lua   # всегда
  [--lua-init=@/opt/zapret2/lua/zapret-auto.lua]    # только если использована функция оттуда
  [--lua-init=@/opt/zapret2/lua/zapret-obfs.lua]    # то же
  <globals> <blobs>
  для каждого профиля: --name=… ; фильтры ; steps ; --new (между, не после последнего)
  ```
  - Lua-пути **абсолютные**; блобы/списки — относительные имена в cwd `/zapret`.
  - `--lua-desync=func[:k[=v]]…`.
  - Эмиттер `FilterSet` — общий с z1 (`emit_filter` вынести без изменения поведения в
    `pub(super) fn filter_flags(…)` **refactor-only**).
  - Функция из tests/pcap → `IncompatibleField`; нет в индексе → `ZapretLuaUnknownFunction`.
  - `window` идёт только в `rule.nft`, в argv нет.
- `exit.rs`: `plan()` выбирает цель по `spec.engine`; bundle получает файл `engine` (`nfqws`/`nfqws2`,
  без перевода строки — для z1 тоже); `LABEL_ENGINE = "dev.nekotui.zapret.engine"`.
- Логику оценки **добавляю как отдельную функцию**, не ломая сигнатуру `compile(spec,target)`
  (call-site’ов и тестов слишком много): `compile()` для `Nfqws2Argv` использует вшитый
  (`include_str!`) индекс `LuaIndex::embedded()`; есть `pub fn compile_with_lua_index(spec,target,&idx)`
  для терстеров/пак-билдера → компилятор остаётся чистой функцией (вшитые данные — не I/O).

### 2.3 Store (§8.1)
```sql
ALTER TABLE zapret_strategies ADD COLUMN engine_family TEXT NOT NULL DEFAULT 'nfqws1'
    CHECK(engine_family IN ('nfqws1','nfqws2'));
CREATE INDEX IF NOT EXISTS idx_zapret_strategies_group_engine
    ON zapret_strategies(group_id, engine_family, sort_order, id);
```
- `0011` — аддитивно, таблица не пересоздаётся, FK-enforcement не отключается.
- `CURRENT_SCHEMA_VERSION = 11`; `MIGRATION_11`; список читает колонку, не `ir_json`.

### 2.4 Данные/образ (§8.2+, §10)
- `packaging/zapret-pack/lua-index.txt` — генерируется из pinned-Lua, коммитится, вшивается.
  Формат (мой): первая строка `# lua_compat=6`, далее `func<TAB>module` (module ∈ lib/antidpi/
  auto/obfs/tests/pcap), сортировка.
- `upstream/zapret2.toml` — двойной пин (архив + член), см. §1.7.
- Dockerfile: `COPY zapret2/nfqws2 /opt/zapret2/nfqws2`, `COPY zapret2/lua /opt/zapret2/lua`.
- entrypoint: `engine=$(cat /etc/zapret/engine 2>/dev/null || echo nfqws)`; ветка запуска.

---

## 3. Карта кодовых файлов итерации (легенда: [NEW] / [MOD])

### neko-domain
- `crates/neko-domain/src/zapret.rs` **[MOD]** — `EngineFamily`, `Nfqws2*` типы, поля spec/summary,
  `Pack`, `validate()` + `StrategyRule`/`SpecInvalid`. **СТАТУС: типы уже вставлены (см. §5).**

### neko-store
- `crates/neko-store/migrations/0011_zapret_engine_family.sql` **[NEW]**
- `crates/neko-store/src/migrations.rs` **[MOD]** — `MIGRATION_11`, шаг, `CURRENT_SCHEMA_VERSION=11`
- `crates/neko-store/src/zapret.rs` **[MOD]** — колонка в summary + конвертеры
- `crates/neko-store/src/actor.rs` **[MOD]** — `engine_family` в INSERT/UPDATE

### neko-runtime
- `crates/neko-runtime/src/zapret/lua_index.rs` **[NEW]** — `LuaIndex`, `embedded()`, `lookup`
- `crates/neko-runtime/src/zapret/compile_nfqws2.rs` **[NEW]** — IR v2 → argv
- `crates/neko-runtime/src/zapret/compiler.rs` **[MOD]** — `CompileTarget::Nfqws2Argv`, диспетчер,
  `engine()/is_argv()`, `CaptureWindow`, `filter_flags` refactor
- `crates/neko-runtime/src/zapret/supervisor.rs` **[MOD]** — `target_tag` arm
- `crates/neko-runtime/src/zapret/exit.rs` **[MOD]** — `plan` цель по config, `ENGINE_FILE`, `LABEL_ENGINE`
- `crates/neko-runtime/src/zapret/mod.rs` **[MOD]** — `pub mod lua_index; pub mod compile_nfqws2;`
- `packaging/zapret-pack/lua-index.txt` **[NEW]**

### neko-control
- `crates/neko-control/src/zapret.rs` **[MOD]** — `exit_target_for(spec)`, `exit_target()` остаётся для z1

### Z2-0 (образ) — по возможности, не ломая z1
- `upstream/zapret2.toml` **[NEW]**, `packaging/zapret-ctr/{Dockerfile,entrypoint.sh}` **[MOD]**,
  `scripts/zapret-ctr.sh`/`.ps1` **[MOD]**, `tools/xtask/src/main.rs` **[MOD]**

### прочее
- `docs/adr/ADR-0076-*.md`, `ADR-0077-*.md` **[NEW]**
- `CHANGELOG.md` **[MOD]**, `docs/iteration_reports/nekotui-rs-iteration-21-report.md` **[NEW]**
- `scripts/verify-static.py` **[MOD]** — инварианты (миграция 11, lua-index, engine-файл)

---

## 4. Гипотезы и ворота

**Гипотезы дизайна (H):**
- **H1.** Введя `CompileTarget::Nfqws2Argv` и `pub(super) filter_flags`, я получаю общий эмиттер
  фильтров без изменения golden-поведения z1. Проверка: существующие golden-тесты z1 зелёные.
- **H2.** Inшитый `lua-index.txt` (`include_str!`) не мешает «чистой функции»: индекс — данные
  времени компиляции, не I/O; пак-билдер/тестеры могут передать `&LuaIndex` явно.
- **H3.** `ALTER TABLE … ADD COLUMN … CHECK` в SQLite работает и не требует пересоздания таблицы;
  `PRAGMA table_info` покажет новую колонку; `foreign_key_check` чист. Проверка: тест миграции v10→v11.
- **H4.** Запись файла `engine` в bundle — аддитивна: текущий entrypoint его игнорирует, `reset`
  чистит каталог. Проверка: тест `write` + проверка, что старый golden z1 не меняется по argv/rule.

**Ворота (status в этом окружении):**
| # | Вопрос | Как проверяется | Статус |
|---|---|---|---|
| G-Z2-0a | `nfqws2 --version` печатает `lua_compat_ver` | docker run | **pass** (6) |
| G-Z2-0b | `just zapret-ctr-build` собирает образ с двумя движками | docker build | **todo** |
| G-Z2-2a | golden: 3 рукописные IR-фикстуры (tcp/udp/blob/hostlist) → argv | unit | **todo** |
| G-Z2-2b | каждая функция фикстур есть в индексе; неизвестная → `ZapretLuaUnknownFunction` | unit | **todo** |
| G-Z2-2c | `--qnum` в argv совпадает с очередью в `rule.nft` | unit | **todo** |
| G-Z2-2d | токен с пробелом → отказ записи | unit | **todo** |
| G-Z2-1a | JSON старой стратегии → `Nfqws1` | unit | **todo** |
| G-Z2-1b | v10→v11 не трогает строки, форма совпадает | store test | **todo** |
| G-Z2-1c | `validate()` V1–V6 | unit | **todo** |

Правило: не пройденный воротами пункт помечается `not-run` с точной командой, никогда `passed`.

---

## 5. Трекер прогресса

### Recon
- [x] Handbook §0–§13, §22, Приложения A/B прочитаны
- [x] Код-карта (domain/compiler/exit/store/control/xtask/scripts/justfile)
- [x] Релиз zapret2 v1.0.5.2 + дигесты + `lua_compat_ver=6` сняты первично
- [x] Lua-индекс (модули/функции) снят
- [x] Рабочая дока (этот файл)

### Z2-1 — домен и хранилище — DONE
- [x] `neko-domain/zapret.rs`: типы `EngineFamily`, `Nfqws2*`, `BLOB_ARG_KEYS`, `StrategyRule`,
      `SpecInvalid`
- [x] `neko-domain/zapret.rs`: поля `engine`/`nfqws2`; `engine` в summary;
      `StrategyProvenance::Pack`; `validate()`; спец-случай z2 в `capability_tier`/`derived_platforms`
- [x] `migrations/0011_zapret_engine_family.sql`
- [x] `migrations.rs`: `MIGRATION_11` + шаг + `CURRENT_SCHEMA_VERSION=11`
- [x] `neko-store/src/zapret.rs`: `engine_family` в summary/конвертерах
- [x] `neko-store/src/actor.rs`: `engine_family` в INSERT/UPDATE
- [x] тесты Z2-1 (G-Z2-1a/b/c) — domain 52 / store 29 зелёные

### Z2-2 — компилятор и exit — DONE
- [x] `packaging/zapret-pack/lua-index.txt` (235 функций, lua_compat=6)
- [x] `neko-runtime/src/zapret/lua_index.rs`
- [x] `neko-runtime/src/zapret/compile_nfqws2.rs`
- [x] `compiler.rs`: `CompileTarget::Nfqws2Argv` + диспетчер + `engine()/is_argv()/is_nfqueue()` + CaptureWindow
- [x] `compiler.rs`: `filter_flags` refactor-only
- [x] `supervisor.rs`: `target_tag` arm
- [x] `mod.rs`: регистрация модулей
- [x] `exit.rs`: `plan` цель по config, файл `engine`, `LABEL_ENGINE`, тесты
- [x] `neko-control/zapret.rs`: `exit_target_for(spec)`
- [x] golden/refusal-тесты G-Z2-2a/b/c/d (compile_nfqws2 5 тестов + exit z2-план)

### Z2-0 — пин и образ — NOT DONE (перенесено)
- [ ] `upstream/zapret2.toml` (данные сняты, см. §1.7)
- [ ] Dockerfile + entrypoint (dual-engine)
- [ ] `scripts/zapret-ctr.*` + xtask `zapret-engine --family 2`
- [ ] тест shell-выбора движка
- [ ] `docker build` + `nfqws2 --version` в образе

### Документация и проверки — DONE
- [x] ADR-0077 (Accepted); ADR-0076 зарезервирован за Z2-0
- [x] `verify-static.py` инварианты (137 pass / 1 предсуществующий fail)
- [x] `CHANGELOG.md` — `Unreleased — iteration 21`
- [x] `cargo fmt` / `check` / `test` по затронутым; clippy — 0 на новых строках
- [x] отчёт `docs/iteration_reports/nekotui-rs-iteration-21-report.md`
- [x] рабочая дока + `project.json` (верхний уровень)

---

## 6. Checks (команды)

| Команда | Что | Статус |
|---|---|---|
| `cargo fmt --all -- --check` | формат | todo |
| `cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked` | сборка | todo |
| `cargo test --workspace --exclude nekotui-win-helper --locked --no-fail-fast` | тесты | todo |
| `python3 scripts/verify-static.py` | статические инварианты | todo |
| `docker run … nfqws2 --version` | баннер/lua_compat | **pass (6)** |

**Известный pre-existing шум (из итерации 20, не наш):** `nekotui-win-helper` не собирается на хосте
(7×E0425, под `#[cfg(windows)]`) → `--exclude` обязателен; 2 rustc-warning в нетронутом
`supervisor.rs`; 3 падающих теста в нетронутых `clipboard.rs`/`identity.rs`.

---

## 7. Что сознательно НЕ делаем в этой итерации

- WARP (W-0…W-5) — следующая итерация (см. §9).
- Z2-3 парсер пресетов и пак (`z2preset.rs`, `pack.rs`, `xtask zapret-pack`, `curated.toml`) — следующий.
- Z2-4 UI (бейдж `1`/`2`, фильтр, doctor) и Z2-5 приёмка.
- Не трогаем: `exit.rs`/`carrier.rs`-поведение z1, AUX-пул (ADR-0059), `capture::ruleset`,
  границу групп (ADR-0062), TUN-контракт (ADR-0055), `compile_dns`. Изменения в общих файлах —
  **только аддитивные**.

## 8. Находки/отклонения (заполняется по ходу)
- **О1.** Образ прошлой итерации не мог быть собран (нет docker CLI); теперь docker есть → ворота
  Z2-0b снова исполнимы.
- **О2.** `/tmp` не шарится с Docker Desktop — монтировать только `/Users/...`.
- **О3.** `sha256sum.txt` zapret2 не содержит `lua/` → двойной пин архив+член для lua обязателен.

## 9. Что важно следующей итерации
1. Закрыть WARP-вертикаль: W-0 spike → W-1 (домен/порт/аккаунт/регистрация) → W-2 (sidecar/probe).
2. Завершить вертикаль Z: Z2-3 (парсер+пак), Z2-4 (UI/doctor), Z2-5 (приёмка на 3 ОС).
3. Если Z2-0 не закрыт здесь — собрать образ и прогнать `nfqws2 --version` внутри.
