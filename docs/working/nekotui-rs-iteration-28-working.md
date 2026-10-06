# nekotui-rs — iteration 28 working notes (the pack pipeline ships both engines; WARP behind a flag)

**Назначение файла.** Рабочая память итерации 28. Переживает компакцию контекста. Это **не** отчёт:
отчёт — `docs/iteration_reports/nekotui-rs-iteration-28-report.md`.

**База:** `eb8109c` (итерация 27). **Схема БД:** `12`, без изменений. **Новые зависимости:** нет.

---

## 0. Задание (из сообщения maintainer-а)

1. Доработать **zapret2-движок и пресеты** — закрыто в 21–27 (Z2-0…Z2-5 частично).
2. Реализовать **Cloudflare WARP** — закрыто W-0…W-4. По замерам (`warp-w0-findings.md` §10–11)
   **WARP не помогает обойти блокировку** на DPI-сети: туннель требует незаблокированного egress.
   Решение maintainer-а: **подсистему доделать/проверить, но спрятать за фича-флагом**.
3. **Главная задача итерации:** пайплайн-рецепт получения zapret-стратегий
   (`zapret-ctr-*`) упаковывает **только** z1-стратегии (`.bat`-корпус Flowseal 1). В БД в
   виртуальной группе видны только они; стратегий z2 нет. Надо, чтобы пайплайн упаковывал
   **всё**, включая z2-пак, чтобы z2-стратегии работали с тестером, AUX-ключами и т.д.

**Область этой итерации:** (A) пайплайн пака — установка z2-пака в потоке `zapret-ctr-setup`;
(B) фича-флаг `warp` (default off), прячущий подсистему целиком.

---

## 1. Снятые факты (не из памяти)

### 1.1 Что уже сделано (21–27)

| Шаг | Статус |
|---|---|
| Z2-0…Z2-3 (пин, IR v2, компилятор, парсер, пак 19 стратегий) | сделано |
| Z2-4 частично (бейдж `1`/`2`; `engine:`-фильтр сознательно не введён) | сделано |
| Z2-5 частично (`EMBEDDED_PACK` вшит, `pack install` работает, идемпотентен) | сделано |
| W-0 (живые замеры), W-1…W-3, W-4 (CLI/API/TUI) | сделано |
| W-5 (приёмка на трёх ОС) | **не сделано** — нужен Docker и сеть |

### 1.2 Где именно разрыв в пайплайне (измерено чтением кода)

* `just zapret-ctr-setup` = `carrier` + `doctor` + `ctr build` + `NEKOTUI_CTR_HOME=<home> ctr import`
  + `ctr status`.
* `scripts/zapret-ctr.sh` `cmd_import` → `nekotui zapret import fixtures/zapret/bat --assets
  fixtures/zapret/assets --tag <tag>` — **только z1** (`.bat`-корпус), группа `zapret`.
* z2-пак ставится **отдельной командой** `nekotui zapret pack install` (вшитый `EMBEDDED_PACK`).
  `zapret-ctr-setup` её **не вызывает** — это и есть «в БД только Flowseal 1».
* README пака это фиксирует словами: «`zapret-ctr-setup` **does not** install the pack».
* Handbook §20.3: «`pack install` выполняется автоматически один раз при первом запуске новой
  версии» — **не реализовано** (known limitation 27.5).

### 1.3 Что НЕ является разрывом (проверено)

* z2-стратегии — обычные строки группы `zapret` с `engine_family='nfqws2'`; тестер, AUX (`+`,
  `Shift+N`), Primary, экспорт — **тот же код** (handbook X2/§7.1, `exit::plan` выбирает цель по
  `spec.engine`; iter 27 подтверждает).
* `referenced_assets` для z2 починен в iter 27 → 19/19 bundle самодостаточны.
* `pack_install` идемпотентен, сохраняет `test_outcome` при том же IR-хэше, помечает `superseded`.

### 1.4 Окружение

| Что | Значение |
|---|---|
| Docker | **недоступен**; colima не запущен → `zapret-ctr-build`, `zapret2-lint` = `not-run` |
| `/bin/ps` | **запрещён песочницей** (`operation not permitted`) → 6 тестов падают по окружению |
| Rust | 1.98.1 (Homebrew), edition 2024 |
| `cargo test --workspace --features X` | в виртуальном workspace валидно, **если** хоть один член объявляет `X` |

---

## 2. Решения итерации

### 2.1 Пайплайн (A)

**A1.** Новый скриптовый шаг `pack-install` в `scripts/zapret-ctr.sh` (+ `.ps1`-зеркало):
`in_home zapret pack install` — ставит **вшитый** пак (без сети, без `--file`).

**A2.** `just zapret-ctr-setup` вызывает и `import` (z1), и `pack-install` (z2). Один рецепт →
оба движка в группе `zapret`.

**A3.** Новый рецепт `zapret-ctr-pack-install home="package"` — ручная/повторная установка.

**A4.** Автоустановка пака на первом запуске новой версии (§20.3). Маркер **не требует миграции**:
«вшитый пак уже установлен» = «есть строка с `provenance.pack_id == EMBEDDED_PACK.id`».

### 2.2 Фича-флаг WARP (B)

**B1.** Cargo-feature `warp`, **default off**, в каждом крейте, несущем подсистему.
Форвардинг: `neko-control/warp` → `{domain,store,runtime}/warp`; `neko-api/warp`,
`neko-tui/warp` → `neko-control/warp`; `bins/*` → всё.

**B2.** Гейтится **подсистема**: `domain::warp` (+ `Event::WarpStateChanged`, 4 `ErrorCode`,
3 `OperationKind`), `store::warp` (+ команды актора), `runtime::warp` (+ строка coordinator),
`control::warp` (+ поля/методы/спавн актора в `app.rs`), API-маршруты и wire, TUI (`w`/`W`,
заголовок, модалка, состояние), CLI `nekotui warp`, `nekotuid`-резолвер.

**B3.** **НЕ гейтится** инертная плумбинг-часть, от которой зависит безусловный код:
`neko_platform::paths` (warp-пути), `ports::warp_port` + `MAX_BASE_PORT` (зарезервированный
слот — иначе блок портов зависел бы от фичи), миграция `0012` (стабильность схемы).

**B4.** Покрытие тестами: CI уже гоняет `cargo test --workspace --all-features`, поэтому
warp-тесты под флагом там исполняются. Локальный `just verify-fast` дополняется прогоном
`cargo test --workspace --locked --features warp`.

**B5.** ADR-**0084**: фича-флаг `warp`, причина, критерии снятия флага.

---

## 3. Карта кодовой базы (что где менять)

### Пайплайн

| Файл | Что | Статус |
|---|---|---|
| `scripts/zapret-ctr.sh` | `cmd_pack_install` + диспетчер + справка | сделано |
| `scripts/zapret-ctr.ps1` | зеркало (`Invoke-PackInstall`) | сделано |
| `justfile` | `zapret-ctr-setup` += pack-install; новый `zapret-ctr-pack-install` | сделано |
| `packaging/zapret-pack/README.md` | снято ложное «`zapret-ctr-setup` **does not** install the pack» | сделано |
| `crates/neko-control/src/zapret.rs` | (A4) `embedded_pack_installed()` / маркер | **не делалось** |
| `bins/nekotui/src/zapret.rs` | (A4) команда/отчёт | **не делалось** |

### Фича-флаг

| Файл | Что | Статус |
|---|---|---|
| `crates/neko-domain/{Cargo.toml,src/lib.rs,src/event.rs,src/error.rs,src/operation.rs}` | feature + cfg | сделано |
| `crates/neko-store/{Cargo.toml,src/lib.rs,src/actor.rs}` | feature + cfg | сделано |
| `crates/neko-runtime/{Cargo.toml,src/lib.rs,src/coordinator.rs,tests/warp_live.rs}` | feature + cfg | сделано |
| `crates/neko-control/{Cargo.toml,src/lib.rs,src/app.rs,tests/warp_slice.rs}` | feature + cfg | сделано |
| `crates/neko-api/{Cargo.toml,src/server.rs,src/wire.rs,src/client.rs}` | feature + cfg | сделано |
| `crates/neko-tui/{Cargo.toml,src/{action,input,state,app,render,modal/mod}.rs}` | feature + cfg | сделано |
| `bins/nekotui/{Cargo.toml,src/main.rs,src/zapret.rs}` | feature + cfg | сделано |
| `bins/nekotuid/{Cargo.toml,src/main.rs}` | feature + cfg | сделано |
| `docs/adr/ADR-0084-*.md` | решение | сделано |
| `scripts/verify-static.py` | утверждения о флаге + о пайплайне | сделано |

**Не трогаем:** миграции, `packaging/zapret-pack/**` (кроме README при необходимости),
`packaging/zapret-ctr/**`, z1-путь импорта, `neko-platform`.

---

## 4. Гипотезы и ворота

| # | Гипотеза | Проверка |
|---|---|---|
| H1 | `pack-install` ставит 19 строк `nfqws2` в группу `zapret` рядом с z1 | прогон на чистом home |
| H2 | повторный `pack-install` идемпотентен (`0/0/19`) | прогон |
| H3 | `just zapret-ctr-setup` доводит БД до z1+z2 (без Docker — только шаги import/pack) | ручной прогон шагов |
| H4 | дефолтная сборка не содержит WARP-поверхности | `nekotui --help` без `warp`; `cargo check` |
| H5 | сборка с `--features warp` содержит всё как раньше | `cargo check/test --features warp` |
| H6 | `cargo test --workspace` (default) зелёный; warp-тесты — под флагом | прогон |

| Ворота | Статус |
|---|---|
| G-A пайплайн ставит z2 | прогон на чистом home |
| G-B фича-флаг компилируется в обоих режимах | `cargo check` default + `--features warp` |
| G-C fmt/check/test/clippy/verify-static | §5 |

---

## 5. Команды проверок

```
export PATH="/opt/homebrew/bin:$PATH"
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test  --workspace --locked --no-fail-fast
cargo test  --workspace --locked --features warp --no-fail-fast
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
python3 scripts/verify-static.py

# пайплайн без Docker
export NEKOTUI_HOME=/tmp/neko-i28
cargo run -p nekotui --locked -- zapret import fixtures/zapret/bat --assets fixtures/zapret/assets --tag 1.10.3
cargo run -p nekotui --locked -- zapret pack install
cargo run -p nekotui --locked -- zapret list
```

**Не может быть запущено в этой среде:** всё, что требует Docker/colima (`just zapret-ctr-setup`,
`zapret-ctr-build`, `zapret2-lint`) — Docker недоступен.

---

## 6. Трекер прогресса

### Recon
- [x] хендбук (zapret2 + WARP) целиком
- [x] отчёты/рабочие доки 21–27, `warp-w0-findings.md` §1–11
- [x] карта пайплайна (justfile, `zapret-ctr.sh`, CLI `zapret import|pack`)
- [x] карта фичи-флага (footprint WARP по крейтам)
- [x] окружение (docker/colima/rust)

### Пайплайн (A)
- [x] A1 `cmd_pack_install` в `.sh` + `.ps1`
- [x] A2 `zapret-ctr-setup` вызывает pack-install
- [x] A3 рецепт `zapret-ctr-pack-install`
- [ ] A4 автоустановка на первом запуске (§20.3) — **сознательно не делалась**, см. §7
- [x] прогон на чистом home (H1/H2/H3)

### Фича-флаг (B)
- [x] B1 features в Cargo.toml (8 манифестов)
- [x] B2 cfg по подсистеме
- [x] B4 verify-fast + CI
- [x] B5 ADR-0084
- [x] сборка/тесты в обоих режимах (H4/H5/H6)

### Документы
- [x] `CHANGELOG.md`, `project.json`
- [x] `docs/iteration_reports/nekotui-rs-iteration-28-report.md` (Status: COMPLETE)

---

## 7. Итоговые замеры (итерация закрыта)

### 7.1 Пайплайн — измерено на чистом home (`NEKOTUI_HOME=/tmp/neko-i28`)

| Шаг | Результат |
|---|---|
| `zapret import fixtures/zapret/bat --assets … --tag 1.10.3` | 22 стратегии |
| `zapret pack install` (первый раз) | `добавлено 19, заменено 0, без изменений 0` (49 ассетов) |
| `zapret pack install` (второй раз) | идемпотентно — 0/0/19 |
| `zapret list` | `catalog 41 strategies in 1 group`; `engines 22 nfqws (zapret 1) + 19 nfqws2 (zapret2)` |
| SQLite по группам | `nfqws1 | 22`, `nfqws2 | 19` |

41 = 22 + 19. Оба движка в одной виртуальной группе `zapret` — задача maintainer-а закрыта.

### 7.2 Тесты — обе конфигурации (после стабилизации)

| Прогон | passed | failed | ignored |
|---|---|---|---|
| HEAD `eb8109c`, default | 987 | 6 | 2 |
| **iter 28, default** (warp off) | **884** | **2** | **1** |
| **iter 28, `--features warp`** | **987** | **6** | **2** |

`--features warp` воспроизводит поверхность HEAD **тест в тест и в счёт** (987/6/2) — флаг
поведенчески нейтрален. Дефолт теряет ровно 103 passed / 4 failed / 1 ignored — это и есть
WARP-подсистема, которую флаг убирает.

**Все 6 падений — окружение, не код.** Причина одна: песочница отказывает в `/bin/ps`
(`operation not permitted`), а `neko_platform::ProcessIdentity` на macOS отвечает именно
через `ps`. 2 падения — `neko-platform::identity` (известный базлайн), 4 — `warp::engine`
(`ps failed`; `a_fake_engine_…` падает на `assert!(run_pid.is_file())`, потому что pid-файл
пишется **только** при успешном `ProcessIdentity::current()`, строка 207). Те же 6 падений с
теми же сообщениями воспроизведены на `eb8109c` через `git stash` — см. отчёт, раздел Checks.

### 7.3 Что осталось непроверенным

* `zapret-ctr-build`, `zapret2-lint`, `just zapret-ctr-setup` — Docker/colima недоступны → `not-run`.
* `shellcheck` — не установлен → `sh -n scripts/zapret-ctr.sh` вместо него.
* W-5 (приёмка WARP на трёх ОС) — по-прежнему `not-run`; и по W-0 подсистема на DPI-сети
  бесполезна, поэтому это зафиксировано как known limitation, а не как долг.
* §20.3 (автоустановка пака при первом запуске) — не реализовано: маркер описан (A4), но
  стартовая запись без поверхности для ошибки была признана худшим выбором, чем отсутствие
  фичи. Known limitation.
