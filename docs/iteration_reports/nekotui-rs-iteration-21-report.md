# nekotui-rs — iteration 21 report (zapret2 foundation)

**Статус: PARTIAL.**

Вертикаль zapret2 закрыта на уровне **Z2-1 (домен + хранилище) и Z2-2 (компилятор + exit-стык)** —
это исполненный, проверенный и закоммиченный срез. **Z2-0 (пин + образ), Z2-3 (парсер пресетов и пак),
Z2-4 (UI/doctor), Z2-5 (приёмка) и вся вертикаль WARP (W-0…W-5) не сделаны** и явно перенесены на
следующие итерации. Причина не в блокере, а в объёме: одна итерация не может закрыть обе вертикали
handbook целиком; выбран первый вертикальный срез Appendix B, потому что он самодостаточен и
проверяем без контейнера.

**База:** `f2034f2`. **Новые ADR:** `ADR-0077` (принят). `ADR-0076` **зарезервирован** за Z2-0 и не
написан, потому что решение «два движка в одном образе» ещё не реализовано.

---

## 1. Что сделано

### 1.1 Z2-1 — домен и хранилище (handbook §6.1, §8.1)

* **IR v2 аддитивно, `IR_SCHEMA_VERSION` не тронут.** В `ZapretStrategySpec` добавлены
  `engine: EngineFamily` (serde-default `Nfqws1`) и `nfqws2: Option<Nfqws2Program>`; добавлены типы
  `EngineFamily`, `Nfqws2Program`, `Nfqws2Profile`, `Nfqws2Step`, `Nfqws2Call`, `Nfqws2Arg`,
  `Nfqws2Global(+Key)`, `Nfqws2Blob(+Source)`, `StrategyProvenance::Pack`, и `engine` в
  `ZapretStrategySummary`. Старый JSON без новых полей десериализуется в `Nfqws1` (тест).
* **`validate()`** (V1–V6) с типизированным `SpecInvalid { rule: StrategyRule, reason }`;
  `capability_tier()`/`derived_platforms()` учитывают `EngineFamily::Nfqws2`
  (`RawRequired`, `PlatformMask::LINUX`).
* **Миграция `0011`** — `ALTER TABLE zapret_strategies ADD COLUMN engine_family TEXT NOT NULL DEFAULT
  'nfqws1' CHECK(engine_family IN ('nfqws1','nfqws2'))` + индекс
  `(group_id, engine_family, sort_order, id)`. Схема 10 → 11. `ZAPRET_SUMMARY_COLUMNS` читает колонку;
  `row_zapret_summary` парсит её в `EngineFamily`; `zapret_insert` пишет `engine_family` в INSERT и UPDATE.

### 1.2 Z2-2 — компилятор и exit-стык (handbook §9)

* **`lua_index.rs`** — `LuaIndex` (func → module, `lua_compat`), вшитый из
  `packaging/zapret-pack/lua-index.txt`. Индекс сгенерирован из **запинованного** релиза zapret2
  v1.0.5.2: 235 функций по шести модулям, `lua_compat=6`.
* **`compile_nfqws2.rs`** — IR v2 → argv с контрактным порядком токенов:
  `--lua-init` (lib, antidpi всегда; auto/obfs при использовании) → globals → blobs → профили
  (`--name`, фильтры, шаги, `--new` между профилями). Каждое имя `--lua-desync` проверяется по индексу:
  отсутствует → `ErrorCode::ZapretLuaUnknownFunction`; из `tests`/`pcap` — отказ. `compile()` принимает
  индекс параметром (вшитый — для оркестратора); эмиттер фильтров вынесен в `pub(super) fn filter_flags`
  и переиспользован z1 без изменения поведения.
* **`CompileTarget::Nfqws2Argv`** + диспетчер `compile()`: стратегия z2 компилируется только под
  `Nfqws2Argv`, z1 — под остальные цели; иначе `IncompatibleField`. `is_nfqueue()`, `engine()`,
  `is_argv()` обновлены; `supervisor::target_tag` получил arm `b"2"`.
* **`exit.rs`** — `plan()` берёт цель из скомпилированной конфигурации; `write()` пишет файл `engine`
  (`nfqws`/`nfqws2`, без перевода строки) **для каждого** exit, включая z1; добавлен `LABEL_ENGINE`.
  `argv_with_queue` принимает обе nfqueue-цели.
* **`neko-control::zapret::exit_target_for(spec)`** — единственное место выбора цели по `spec.engine`;
  `export_exit_network` (и, через него, `exit_up`) использует его; сообщение об отказе теперь называет
  движок стратегии.

### 1.3 Данные, снятые первично

* Релиз zapret2 `v1.0.5.2`; архив `sha256=fb3bcf69…b1158`; член-дигесты `nfqws2` (x86_64/arm64) и всех
  шести `lua/*.lua`. Баннер `nfqws2 --version` — `github version v1.0.5.2 (…) lua_compat_ver 6`
  (запущен через docker). Всё занесено в рабочую доку; pin-файл `upstream/zapret2.toml` (Z2-0) ещё не
  создан.

### 1.4 Что НЕ сделано (PARTIAL — честно)

* **Z2-0**: `upstream/zapret2.toml`, Dockerfile/entrypoint (два движка), `scripts/zapret-ctr.*`,
  `xtask zapret-engine --family 2`, сборка образа. В контейнере z2 пока не запускается.
* **Z2-3**: `z2preset.rs`, `pack.rs`, `xtask zapret-pack`, `curated.toml`. Пак не собран; `Pack`
  provenance определён, но никем не производится.
* **Z2-4**: бейдж `1`/`2`, фильтр по движку, `nekotui doctor`.
* **Z2-5**: приёмка на трёх ОС.
* **WARP (W-0…W-5)**: не начато. Это следующий крупный кусок.

---

## 2. Изменённые/новые файлы

| Путь | Что и зачем |
|---|---|
| `crates/neko-domain/src/zapret.rs` | NEW-типы `EngineFamily`, `Nfqws2*`, `StrategyRule`, `SpecInvalid`, `BLOB_ARG_KEYS`, хелперы `is_identifier`/`is_hex_bytes`/`is_range_token`; поля `engine`/`nfqws2` в spec, `engine` в summary, `Pack` provenance, `validate()`, спец-случай z2 в capability/platforms |
| `crates/neko-domain/src/error.rs` | NEW `ErrorCode::ZapretLuaUnknownFunction` |
| `crates/neko-store/migrations/0011_zapret_engine_family.sql` | NEW миграция: колонка + индекс |
| `crates/neko-store/src/migrations.rs` | `MIGRATION_11`, шаг `current < 11`, `CURRENT_SCHEMA_VERSION=11`; тест v10→v11 |
| `crates/neko-store/src/zapret.rs` | `engine_family` в summary-колонках/парсере, конвертеры; тест round-trip |
| `crates/neko-store/src/actor.rs` | `engine_family` в INSERT/UPDATE; тест z2-проекции |
| `crates/neko-runtime/src/zapret/lua_index.rs` | NEW: вшитый индекс Lua, `LuaModule`, `LuaIndex` |
| `crates/neko-runtime/src/zapret/compile_nfqws2.rs` | NEW: компилятор IR v2 → argv + тесты |
| `crates/neko-runtime/src/zapret/compiler.rs` | `CompileTarget::Nfqws2Argv`, диспетчер, `engine()`/`is_argv()`/`is_nfqueue()`, `Report.code`, `filter_flags` refactor, `Pack` в `source_of`, CaptureWindow arm |
| `crates/neko-runtime/src/zapret/exit.rs` | `ENGINE_FILE`, `LABEL_ENGINE`, `plan` цель из config, `engine_name()`, запись `engine`; тесты (z1-файл + z2-план) |
| `crates/neko-runtime/src/zapret/supervisor.rs` | `target_tag` arm для `Nfqws2Argv` |
| `crates/neko-runtime/src/zapret/mod.rs` | регистрация `compile_nfqws2`, `lua_index` |
| `crates/neko-runtime/src/zapret/{compiler,assets}.rs` | добавлены поля `engine`/`nfqws2` в тест-фикстуры |
| `crates/neko-import/src/zapret/{batconv,codec,test_support}.rs` | те же поля в фикстурах шаблонов |
| `crates/neko-control/src/zapret.rs` | `exit_target_for(spec)`, использование в `export_exit_network`; тест |
| `crates/neko-control/src/app.rs`, `crates/neko-api/src/wire.rs`, `crates/neko-tui/src/{state,table}.rs` | поле `engine` в тест-литералах summary |
| `packaging/zapret-pack/lua-index.txt` | NEW: индекс функций pinned-Lua (коммитится, вшивается) |
| `scripts/verify-static.py` | инварианты: миграция 0011, типы IR v2, неизвестная функция→код, `lua_compat`; 0010-инвариант ослаблен до «номер+файл»; ADR-0077 в списке |
| `docs/adr/ADR-0077-*.md` | NEW: решение (IR v2 + индекс Lua) |
| `docs/working/nekotui-rs-iteration-21-working.md` | NEW: рабочая дока итерации |
| `CHANGELOG.md` | секция `Unreleased — iteration 21` |
| `project.json` | `iteration` 20→21, `previousIteration` 19→20, `headCommit`→`f2034f2` |

---

## 3. Важные архитектурные решения

1. **Движок — свойство стратегии, а не машины.** `exit_target_for(spec)` — единственный выбор цели;
   `compile()` отказывает при несовпадении семейства и цели. Записано в ADR-0077.
2. **Индекс Lua — данные, вшитые из пина; компилятор — чистая функция.** `nfqws2 --dry-run` не
   валидирует имена функций (handbook §1.4), поэтому гейт по индексу — обязательная проверка, а не
   удобство. `compile()` использует `LuaIndex::embedded()`; точки, которым нужен другой индекс,
   получат `compile_with_lua_index` в пак-билдере (Z2-3).
3. **Файл `engine` пишется всегда**, включая z1 (`nfqws`): единый формат для entrypoint, аддитивно и
   безопасно (текущий образ его игнорирует; `reset` чистит каталог).
4. **Общий эмиттер фильтров** вынесен из `emit_filter` в `filter_flags` без изменения поведения, чтобы
   z1 и z2 не имели двух копий поверхности фильтров.

---

## 4. Checks

| Команда | Результат | Примечание |
|---|---|---|
| `cargo fmt --all -- --check` | **pass** | прогнано после последней правки |
| `cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked` | **pass** | 0 ошибок; формально 0 новых warning (см. `--message-format=short` по нашим строкам) |
| `cargo test -p neko-domain -p neko-store -p neko-import -p neko-runtime -p neko-control -p neko-api -p neko-tui --locked --no-fail-fast` | **pass** | domain 52, store 29, runtime 188 (`zapret::`), import/api/tui/control — зелёные; 0 failed |
| `cargo clippy -p neko-domain -p neko-store -p neko-runtime -p neko-control --all-targets --all-features --no-deps` | **pass по нашим строкам** | 0 warning в новых/изменённых файлах; предсуществующий шум (29×`needless_pass_by_value`, 13×`doc_markdown` и др.) — вне нашего среза |
| `python3 scripts/verify-static.py` | **137 pass / 1 fail** | 1 провал — **предсуществующий** environment-check «no generated build caches», называющий `dist/` и `target/`; он не наш |
| `docker run … nfqws2 --version` | **pass (вручную)** | `lua_compat_ver 6` — подтверждает пин индекса |
| `just zapret-ctr-build` / сборка образа с двумя движками | **not-run** | Z2-0 не реализован; точная команда после Z2-0: `just zapret-ctr-build`, затем `docker run --rm <image> /opt/zapret2/nfqws2 --version` |
| `cargo check --workspace --all-targets` (без `--exclude`) | **not-run (известный pre-existing)** | `nekotui-win-helper` не собирается на хосте macOS (7×E0425 под `#[cfg(windows)]`); файл не наш |
| приёмка на Linux+Docker, macOS+Colima, Windows | **not-run** | Z2-5 |

---

## 5. Точные команды build/run/manual verify

```sh
export PATH="/opt/homebrew/bin:$PATH"

# сборка/проверка
cargo fmt --all -- --check
cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked
cargo test  -p neko-domain -p neko-store -p neko-runtime -p neko-control --locked
python3 scripts/verify-static.py

# ворота баннера движка (docker есть и работает)
docker run --rm -v "$PWD/target/z2pin":/z debian:bookworm-slim /z/binaries/linux-x86_64/nfqws2 --version

# ручная проверка компилятора z2 (юнит-тест, печатающий контракт)
cargo test -p neko-runtime --locked --lib -- zapret::compile_nfqws2 --nocapture
```

---

## 6. Известные ограничения

* **z2 не запускается в контейнере**: образа с `nfqws2`/`lua/` нет (Z2-0). Файл `engine` пишется, но
  текущий entrypoint его ещё не читает.
* **Пака и парсера пресетов нет** (Z2-3), поэтому реальные пресеты zapretgui ещё не вендорятся.
* **UI не показывает движок** (Z2-4): колонка `engine_family` в БД уже есть, бейдж/фильтр — следующий шаг.
* **WARP не начат.** Ни `upstream/usque.toml`, ни sidecar, ни пул-изменений.
* `project.json` обновлён только по верхнему уровню (`iteration`/`previousIteration`/`headCommit`);
  блоки `workingTree`/`activeSlice` остались от итерации 20 и требуют переписывания.
* `--message-format=short` clippy не эмитит предупреждения на кэшированном проходе; проверка делалась
  после `touch` изменённых файлов.

## 7. Что важно следующей итерации

1. **Z2-0**: завести `upstream/zapret2.toml` (данные уже сняты, §1.3), Dockerfile/entrypoint на два
   движка, `xtask zapret-engine --family 2`, `scripts/zapret-ctr.*`, собрать образ и прогнать
   `nfqws2 --version` внутри; написать `ADR-0076`.
2. **WARP**: W-0 (спайк, реальная сеть) → W-1 (домен/порт/аккаунт/регистрация) → W-2 (sidecar/probe) —
   вторая вертикаль задания, полностью независимая от Z.
3. **Z2-3/Z2-4**: парсер пресетов + пак `18+≤12`, затем бейдж `1`/`2`, фильтр и `doctor`.
