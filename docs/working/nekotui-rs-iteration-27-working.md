# nekotui-rs — iteration 27 working notes (W-4 surface + the live W-0 measurement)

**Назначение файла.** Рабочая память итерации 27. Переживает компакцию контекста. Это **не** отчёт:
отчёт — `docs/iteration_reports/nekotui-rs-iteration-27-report.md`.

**База:** `59e3593` (итерация 26). **Схема БД:** `12`, без изменений.

---

## 0. Задание (из сообщения maintainer-а)

1. Доработать zapret2-движок и пресеты — закрыто в 21–26 (Z2-0…Z2-3).
2. Реализовать Cloudflare WARP — W-0…W-3 закрыты, осталось **W-4** (UI/API/CLI) и **W-5** (приёмка).
3. «Доделывай, проверяй работоспособность warp туннеля, его управление, верно ли встроено;
   собирается ли `zapret-ctr-setup` новый рецепт, всё ли появляется в БД и можно ли запустить».
4. Стратегии из `/Users/user/Dev/zapret-strategies/manifest.json` — «уже должны были интегрировать».

**Область этой итерации:** вертикаль **W** — W-4 (полная поверхность) + живое измерение W-0 +
W-5-приёмка. Плюс проверка DB-пути пака z2. Z2-4/Z2-5 (бейдж/фильтр/встраивание пака) —
следующая итерация, зафиксировано явно.

---

## 1. Снятые факты (не из памяти)

### 1.1 Окружение

| Что | Значение |
|---|---|
| Docker | **недоступен** (`docker info` → not available) |
| colima | не запущен (`empty value`) |
| `usque` | есть: `dist/darwin-arm64/bin/usque`, v4.2.1 |
| сеть | `api.devices.cloudflare.com` **доступен** (404 на `/`, 1051 на плохой ключ); `api.cloudflareclient.com` **заблокирован** (TLS handshake timeout) |
| Cloudflare trace host | `www.cloudflare.com/cdn-cgi/trace` → 200 |

### 1.2 Главный дефект, найденный живым прогоном: argv sidecar-а

`spec::render` строит `argv = ["socks", "-b", "127.0.0.1", "-p", <port>, "-c", <cfg>, …]`.
`engine::RunningWarp::start` передавал в `Command` **`&launch.argv[1..]`**, отрезая `"socks"`.
Итог: каждый запуск sidecar-а падал с `Error: unknown shorthand flag: 'b' in -b`
(cobra не знает `-b` у корневой команды). Это значит, что **WARP не поднимался ни разу**, а
тест W-2 «фейковый usque достиг Ready» этого не поймал (скрипт-заглушка слушал порт независимо
от аргументов). Исправлено: `.args(&launch.argv)` + поправлен doc-комментарий `WarpLaunch::argv`
(`argv[0]` — подкоманда `socks`, а не имя бинарника).

### 1.3 Живая регистрация нашим `warp::register` — успех

Первый живой прогон `register(&RegisterOptions::accepting_tos())` **сработал** через
`api.devices.cloudflare.com`: устройство `2d08e153-…`, `ipv4=172.16.0.2`,
`ipv6=2606:4700:110:…`, `endpoint_v4=162.159.198.2`. Это подтверждает решение W-0/ADR-0078
(свой Rust-регистратор нужен именно потому, что встроенный `usque register` знает только
заблокированный `api.cloudflareclient.com`).

### 1.4 Туннель из этой сети не несёт трафик — измерено

После починки argv sidecar стартует и слушает SOCKS. Но:

| Транспорт | Что видно |
|---|---|
| `h3` (QUIC, дефолт) | SOCKS слушает; `Establishing MASQUE connection to 162.159.198.2:443`; прогресса нет |
| `h2` (`--http2`) | SOCKS слушает; `Establishing MASQUE connection…`; **`Connected to MASQUE server`**; затем `Tunnel connection lost: … read tcp …->162.159.198.2:443: read: operation timed out` |

Свип портов (`-P 2408/500/1701/4500/8443` × h3/h2) — `warp=on` **нигде**; h2 «Connect» отвечает
на любой порт (это локальный HTTP/2 CONNECT, не признак данных), h3 не соединяется ни на одном.
**Вывод:** сеть пропускает рукопожатие к MASQUE-endpoint-у и затем молча роняет поток. Это
DPI-блокировка WARP-endpoint-а, а не дефект аккаунта (сервер принял CONNECT; при неверном
ключе/токене был бы отказ, а не таймаут чтения).

**Следствие по правилу W6/§2.2:** ни один вариант не дал `warp=on` **в этой сети**. Живое
измерение честно записано сюда и в `docs/architecture/warp-w0-findings.md`.

### 1.5 Решение про `VARIANTS` (см. ADR-0083)

Правило «таблица содержит только варианты, давшие `warp=on`» делает WARP **недоступным на любой
сети**, пока пинивший его человек не окажется в сети, где WARP проходит. `ADR-0079` уже
установил, что вариант — это **транспорт** (`h3`/`h2`), документированный движком, а не хост.
ADR-0083 наполняет `VARIANTS` двумя транспортами `h3`+`h2`: проба по-прежнему решает `Up`
(§22.18), поэтому ложного `Up` не возникает, а пользователь в рабочей сети получает WARP, а в
заблокированной — честную таблицу «оба варианта не прошли».

---

## 2. Карта кодовой базы (что где менять)

| Файл | Что меняется | Статус |
|---|---|---|
| `crates/neko-runtime/src/warp/engine.rs` | `argv[1..]` → `argv` | **сделано** |
| `crates/neko-runtime/src/warp/variants.rs` | наполнить `VARIANTS` (ADR-0083), заменить «пустой» тест | TODO |
| `crates/neko-runtime/tests/warp_live.rs` | живой тест (opt-in, `--ignored`) | **сделано** |
| `docs/adr/ADR-0083-*.md` | решение про варианты | TODO |
| `bins/nekotui/src/warp.rs` | **NEW** подкоманда `warp` (status/setup/up/down/toggle/test/doctor/forget) | TODO |
| `bins/nekotui/src/main.rs` | `Command::Warp` + `mod warp` | TODO |
| `crates/neko-api/src/server.rs` + `wire.rs` | `/v1/warp` и `/v1/warp/*` | TODO |
| `crates/neko-tui/src/{input,action,reducer,render,app,state}.rs` | клавиши `w`/`W`, заголовок, модалка | TODO |
| `justfile` | `warp-live` | TODO |
| `docs/architecture/warp-w0-findings.md` | дописать §живого измерения | TODO |
| `CHANGELOG.md`, `project.json`, `THIRD_PARTY_NOTICES` (если нужно) | записи | TODO |

**Не трогаем:** z1-путь, `0012`, `neko-store/src/warp.rs`, `neko-control/src/warp.rs` (W-3 API уже
правильный), `coordinator.rs` (одна строка W-3), FAQ zapret-пака.

---

## 3. Гипотезы и ворота

| # | Гипотеза | Проверка |
|---|---|---|
| H1 | sidecar стартует с полным argv | живой тест: `SOCKS proxy listening` |
| H2 | регистрация через `api.devices.cloudflare.com` проходит | живой тест: device_id напечатан |
| H3 | `VARIANTS=[h3,h2]` → `w` пытается оба и честно падает | новый тест + живой прогон |
| H4 | `nekotui warp status --json` стабилен | snapshot-тест |
| H5 | `/v1/warp` отдаёт `WarpSnapshot` без секретов | API-тест |
| H6 | `w`/`W` и `ц`/`Ц` мапятся | input-тест |
| H7 | `pack install` идемпотентен (DB-путь) | существующий тест 26 перезапустить |

| Ворота | Статус |
|---|---|
| G-A argv fix | живой прогон |
| G-B variants populated | тест |
| G-C CLI/API/TUI | тесты + `cargo check` |
| G-D fmt/check/test/clippy/verify-static | §5 |

---

## 4. Команды проверок

```
cargo fmt --all -- --check
cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked
cargo test  --workspace --exclude nekotui-win-helper --locked --no-fail-fast
cargo clippy -p neko-runtime -p neko-control -p neko-api -p neko-tui --all-targets --all-features --no-deps --locked -- -D warnings
python3 scripts/verify-static.py
NEKOTUI_USQUE=dist/darwin-arm64/bin/usque \
  cargo test -p neko-runtime --test warp_live --locked -- --ignored --nocapture
```

**Не может быть запущено в этой среде:** всё, что требует Docker/colima (`just zapret-ctr-setup`,
`zapret-ctr-build`, `zapret2-lint`) — Docker недоступен, colima не запущен. Точная команда и статус
`not-run` — в отчёте.

---

## 5. Трекер прогресса (финальный)

### Recon
- [x] хендбук §5 (W-4/W-5), §13.5, §14, §15.3, §20.6, §22
- [x] отчёты и рабочие доки 21–26
- [x] окружение (docker/colima/usque/сеть)
- [x] `usque` v4.2.1 `--help`/`socks --help`/`register --help`
- [x] живая регистрация + измерение транспортов + **ручная проверка sidecar (`lsof`, `warp=off` baseline)**
- [x] дефект argv найден и исправлен

### Реализация
- [x] argv fix + doc
- [x] живой тест `warp_live.rs` (+ **два дефекта самого теста исправлены: резолв пути и подсчёт «started»**)
- [x] ADR-0083 + `VARIANTS`
- [x] CLI `warp` (9 подкоманд, проверено на чистом home)
- [x] API `/v1/warp/*` (8 маршрутов)
- [x] TUI `w`/`W`
- [x] `just warp-live`
- [x] findings (`warp-w0-findings.md` §9.6–9.8) / CHANGELOG / project.json
- [x] verify-static: 2 новых утверждения

### Найдено и исправлено сверх плана
- [x] **противоречивые ADR-0083 сообщения** в `variants.rs` / `probe.rs` (ветка пустой таблицы)
- [x] **`forget` возвращал устаревший снапшот** — `TunnelEngine::refresh` + регресс-тест
- [x] **`referenced_assets` не видел zapret2** → **19/19 пакетов не запускались** (`exit_clean(1)`),
      документ `zapret2-export-assets-findings.md`

### Проверки
- [x] fmt / check / test / clippy / verify-static
- [x] живой тест (ожидаемо Failed на этой сети — записано как есть, §9 findings)
- [x] DB-путь пака z2: 19 строк `nfqws2`, идемпотентно
- [x] **полнота экспорта: 19/19 bundle самодостаточны** (54–59 assets вместо 4)
- [x] zapret-ctr-setup: **not-run** (нет Docker)

### Известные проблемы, оставленные следующей итерации
- [ ] **flake**: `warp::engine::tests::a_sidecar_that_dies_is_observed_and_swept` — гонка порта в
      `free_port()` (bind+release, потом `nc` берёт порт заново). 1/9 полных прогонов, 0/12 в одиночку.
      Пре-существующая (`59e3593` идентичен), в этом коде не трогалась.
- [ ] `zapret2-lint` и `zapret-ctr-setup` не проверены — нужен Docker
- [ ] `zapret_assets` (таблица-реестр) не имеет production-вызывающего
- [ ] W-5 приёмка — нужна сеть, где WARP проходит
