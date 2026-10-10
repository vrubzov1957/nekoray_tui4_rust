# nekotui-rs — iteration 43 working doc

**Статус на момент записи:** правки внесены по всем пунктам плана. Компиляция и `cargo test` **не
запускались** (нет сети и Rust-тулчейна в рабочем контейнере). Единственная выполненная проверка:
`python3 scripts/verify-static.py` — **192 passed, 0 failed** (было 189 на исходном репо).

**База:** `nekotui_v42.zip` (iteration 42, base `4fff482`). Рабочая копия: `/home/claude/work/nekotui`.
Нетронутая копия для diff: `/home/claude/work/nekotui-baseline`.

**Источники:** `nekotui-implementation-chain-handbook-v1.md` (конституция, копия в
`docs/architecture/`), `nekotui-chain-research-v3.md` (справочно, копия в `docs/research/`),
`xray.zip` и `sing-box.zip` (dev-снимки, **не пины**).

---

## 1. Задание

1. **Chain-режим** по хендбуку. Полный объём — 4–5 недель (два человека). В этой итерации: PR A
   pure-часть и P0-исправления. Состояние intent, pre-flight, API, TUI, миграция 0019 — **не сделаны**.
2. **Жизненный цикл WGx.** Подтверждено пользователем: интернет пропадает через сутки работы, помогает
   только перезапуск приложения (WARP-группа, WGx-узлы); иногда подключение WGx ждёт >10 с до запроса
   пароля TUN.

## 2. Корневые причины (подтверждены чтением кода)

| # | Причина | Где | Статус |
|---|---|---|---|
| R1 | Сайдкар WARP, умерший во время работы, никем не отслеживается; `poll_exit` только на следующем подключении; снимок показывает «applied» | `neko-control/src/warp.rs` (`up_spec`), координатор следит только за `primary_xray` (`coordinator.rs`, `detect_runtime_exit`) | **исправлено** (раздел 4.3, ADR-0134) |
| R2 | `connect_primary`/`toggle_aux` вызывают `ensure_warp_sidecar` до `apply_runtime`; проба до 40 с (`UP_BUDGET`), на каждый вариант 3+8+2 с; TUN-пароль спрашивается внутри apply | `neko-control/src/app.rs` (`connect_primary`, `ensure_sidecar_for`) | **не исправлено** (см. раздел 6) |
| R3 | `up_spec` не сравнивает спецификацию живого процесса (P0.3) | `warp.rs` | **исправлено** (ADR-0128) |
| R4 | `with_primary` удаляет `conns[0]`, а не primary (P0.1) | `app.rs` | **исправлено** |
| R5 | `TUN_BRIDGE_PORT = 2208` коллидирует с AUX-блоком при базах 2193…2208 (P0.2) | `compiler.rs` | **исправлено** (ADR-0132) |

**Гипотеза «Xray застревает после суток»** (живой процесс, мёртвый туннель): **не проверена**. Исходник
Xray в архиве — не пин. Надзор (R1) ловит смерть процесса, но не мёртвый туннель при живом процессе.

## 3. Прогресс по файлам

Статусы: **написано** — код внесён, не скомпилирован; **проверено статически** — прошло
`verify-static.py` или ручное чтение diff.

| Файл | Изменение | Статус |
|---|---|---|
| `crates/neko-domain/src/ports.rs` | `TUN_BRIDGE_DEFAULT_PORT`, `tun_bridge_port(base)`; модуль `tun_bridge_tests` (5 тестов, включая свойство «bridge вне своего блока для всех баз 1..=MAX_BASE_PORT») | написано; проверено статически (diff) |
| `crates/neko-domain/src/chain.rs` | **новый.** `CHAIN_USER`, `ChainWarning`, `ChainBlock`, `ChainSupport`, `chain_support(aux, primary)`, `chain_support_for` (таблица), 4 теста | написано; проверено статически |
| `crates/neko-domain/src/lib.rs` | `pub mod chain;`, `pub use chain::*;` | написано |
| `crates/neko-runtime/src/singbox/compiler.rs` | удалён `pub const TUN_BRIDGE_PORT`; `let tun_bridge = neko_domain::tun_bridge_port(input.primary_preferred_port)`; в тестах 8 замен на `neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT` | написано; `verify-static` проверяет отсутствие литерала |
| `crates/neko-runtime/src/chain.rs` | **новый.** `CHAIN_IN_TAG`, `CHAIN_HOP_TAG`, `chain_in_inbound`, `chain_in_rule`, `chain_hop_socks`, `set_detour`, `strip_domain_resolver`, `ensure_dialer_proxy` (P0.4); 9 тестов | написано; проверено статически |
| `crates/neko-runtime/src/lib.rs` | `pub mod chain;` | написано |
| `crates/neko-control/src/app.rs` | `with_primary` по роли (P0.1) + 2 теста; `SIDECAR_SUPERVISOR_TICK`, `SIDECAR_HEAL_COOLDOWN`; `spawn_sidecar_supervisor`, `supervise_sidecars`; вызов в конструкторе | написано; diff перечитан, doc-комментарии исправлены |
| `crates/neko-control/src/warp.rs` | `Live.spec`; `spec_digest`, `reusable`; `up_spec` сравнивает дайджест; `up_inner` пишет дайджест; `Command::Exited`, `Actor::exited`, `WarpEngineHandle::exited`; модуль `spec_key_tests` (2 теста) | написано; diff перечитан |
| `scripts/verify-static.py` | `check_chain_invariants()` (3 проверки: литерал 2208 только в ports.rs; `CHAIN_USER` один раз; `chain_support` одна функция) | **проверено**: 192/0; негативный тест (подложенный литерал) падает |
| `docs/adr/ADR-0127-…` | таблица ChainSupport | написано |
| `docs/adr/ADR-0128-…` | ключ сайдкара включает спецификацию | написано |
| `docs/adr/ADR-0132-…` | TUN bridge как функция базы | написано |
| `docs/adr/ADR-0134-…` | надзор за сайдкарами applied-плана | написано |
| `docs/architecture/chain-spike-results-v1.md` | все живые гейты `not-run` с причинами; рецепта `just chain-spikes` пока нет | написано |
| `docs/architecture/nekotui-implementation-chain-handbook-v1.md` | копия хендбука | скопировано |
| `docs/research/nekotui-chain-research-v3.md` | копия ресерча | скопировано |
| `CHANGELOG.md` | раздел `Unreleased — iteration 43` | написано |
| `docs/iteration_reports/nekotui-rs-iteration-43-report.md` | итоговый отчёт | см. раздел 7 |
| `docs/working/nekotui-rs-iteration-43-working.md` | этот файл | актуален |

## 4. Решения (для ADR и для следующего исполнителя)

### 4.1 Политика chain-протоколов (ADR-0127)
- `chain_support(aux, primary)`: Mu → `Unsupported(Mu)`; `required_backend == Xray` → `Unsupported(XrayRequired)`; Hy2/TUIC → `Warned(QuicInChain | QuicOverQuic)`; иначе `Supported`.
- Классификация Xray берётся из `ServerSpec::required_backend()`, второго списка нет.
- `WGx` = `Supported`. `WgDisabled` объявлен, не производится до результата S3.

### 4.2 Дайджест сайдкара (ADR-0128)
- SHA-256 от `serde_json` сериализации `WarpSecrets`. Порт не входит (ADR-0118).
- Пустой дайджест не совпадает ни с чем. Только в памяти.

### 4.3 Надзор за сайдкарами (ADR-0134)
- Каждые 2 с: `exited(applied_keys)` у актёра. Мёртвые при cooldown 15 с → `apply_runtime` с `generation = applied + 1` и тем же планом; `load_runtime_specs` поднимает сайдкар через `ensure_sidecar_for`.
- Берётся **applied**-план. Упавший runtime (`Failed`, соединения очищены) надзор не оживляет.
- Занятый актёр (`RuntimeBusy`) — не «мёртв».
- Открытое: мёртвый туннель при живом процессе не ловится.

### 4.4 TUN bridge (ADR-0132)
- Дефолт 2208. Блок `base..=base+15` содержит 2208 (base 2193…2208) → `base+16`. Максимум 2224. Для остальных баз ничего не меняется.

### 4.5 Построители chain (CD-03/04/08, P0.4)
- `ensure_dialer_proxy` единственное место прикрепления хопа к Xray-outbound. Сохраняет `finalmask` и прочие ключи `sockopt`. Нестроковые `streamSettings`/`sockopt` → ошибка, не перезапись.
- `strip_domain_resolver` — только удаление ключа (CD-08).

## 5. Команды проверки (на машине с cargo)

```sh
cd nekotui-rs
python3 scripts/verify-static.py                          # ожидание: 192 passed, 0 failed
cargo fmt --all -- --check                                # не проверено; комментарии >100 симв. rustfmt не переносит, возможна правка
cargo check --workspace --all-targets --locked
cargo test -p neko-domain --locked                        # tun_bridge_tests, chain
cargo test -p neko-runtime --locked                       # chain, singbox compiler
cargo test -p neko-control --locked                       # with_primary, spec_key_tests
cargo test --workspace --locked --no-fail-fast
cargo clippy --workspace --all-targets --all-features --no-deps -- -D warnings
```

Ожидаемые места первых падений, если они будут: импорты в `mod tests` `app.rs` (`GroupId`, `ProfileId`, `ServerId`, `RuntimeConnection`); `serde::Serialize` bound у `spec_digest`; сигнатура `BoxFuture` у `WarpEngineHandle::exited`; `neko_domain::CHAIN_USER` в `neko-runtime/src/chain.rs`.

Ручная проверка надзора (после сборки, на стенде): `just dev`, WGx-узел в плане, `kill -9` процесса xray (`ps` покажет дочерний процесс сайдкара), в логе через ≤ 4 с: «a WARP sidecar exited; restarting the connections that use it», трафик восстановлен.

## 6. Открытые вопросы

| Вопрос | Статус | Что нужно |
|---|---|---|
| R2: задержка TUN-пароля из-за пробы сайдкара | **не исправлено** | Сайдкару нужен порт до компиляции, поэтому пробу нельзя просто вынести за TUN. Авторизация TUN (ADR-0014, ADR-0056) не меняется без ADR. Варианты: предавторизация TUN до подъёма сайдкара, либо параллельный подъём с одним запросом пароля. Сначала замер на стенде |
| Мёртвый туннель при живом процессе | не проверено | Замер долгого прогона WGx на стенде. Если воспроизведётся, нужна короткая проба туннеля по расписанию — отдельный ADR (каждая проба — реальный запрос через туннель) |
| Надзор при повторном падении apply | известное ограничение | Если сайдкар не поднимается, apply повторяется раз в 15 с с записью ошибки. Петли нет, шум есть |
| Chain PR A: intent, pre-flight, API, TUI, миграция 0019 | не начато | Следующая итерация после проверки этой |
| Спайки S-CFG, S1, S3, S5 | **не запущены** | Нужна сеть и пинованные бинарники; рецепт `just chain-spikes` появится с `chain_live.rs` (PR A) |
| Номера ADR | 0124–0133 зарезервированы хендбуком; надзор — 0134 | При записи PR A сверить с `docs/adr/` |
| `project.json` содержит `iteration: 30` | не трогался | отдельно |

## 7. Что положить в архив

1. `docs/iteration_reports/nekotui-rs-iteration-43-report.md` — итоговый отчёт (тот же текст пользователю).
2. `docs/working/nekotui-rs-iteration-43-working.md` — этот файл.
3. `docs/architecture/nekotui-implementation-chain-handbook-v1.md`, `docs/architecture/chain-spike-results-v1.md`, `docs/research/nekotui-chain-research-v3.md`.
4. Архив `nekotui-rs-iteration-43-result.zip` без `target/`, `node_modules`, кэшей и логов агента.
5. Патч `nekotui-rs-iteration-43.patch` (diff относительно `nekotui_v42`) — для ревью без распаковки.

## 8. Журнал

- Распакованы архивы. Прочитан хендбук целиком. Проверено: нет Rust, нет сети.
- Базовый `verify-static.py`: 189/0.
- Подтверждены R1–R5 чтением кода (раздел 2).
- Инструмент `/home/claude/work/tools/edit.py`: точная замена с проверкой числа вхождений.
- Выполнены правки пунктов A–L, ADR (M-часть I), spike-запись, копии документов, CHANGELOG.
- Найдена и исправлена ошибка в собственной правке: константы вставлены между doc-комментарием `with_primary` и функцией (то же для `now_ms` в `warp.rs`, там ещё и дубль функции). Исправлено; diff перечитан.
- Найдена и исправлена неточность в ADR-0128 (неподтверждённое утверждение о пользовательском случае) и в spike-записи (ссылка на рецепт, которого ещё нет).
- Строки >100 символов в добавленном коде исправлены там, где это код; комментарии и строки логов оставлены (rustfmt их не переносит по умолчанию).
