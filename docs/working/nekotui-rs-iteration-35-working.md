# nekotui-rs — iteration 35 working notes

**Тема:** оживить WARP — движок WireGuard через Xray (измеренный рабочий путь), каталог профилей
как виртуальная группа, импорт и генерация конфигов.

**Статус:** ЗАКРЫТО. Recon + WG-0 закрыты; S2–S10 и S12–S13 сделаны. Остаток (S11 TUI-каталог,
HTTP-API профилей, T2) — в отчёте `docs/iteration_reports/nekotui-rs-iteration-35-report.md` §6/§8.

Этот файл — единственный носитель контекста итерации. Читать сверху вниз; чек-боксы в §7 —
прогресс. Всё, что помечено **[И]**, измерено в этой итерации (команды — §4).

---

## 1. Задание

От пользователя:

1. Расширить до поддержки zapret2-движка и его пресетов. — **Уже сделано** в итерациях 30–34
   (`upstream/zapret2.toml`, IR v2, `compile_nfqws2`, пак, 21 z2-стратегия, ADR-0085…0096,
   apply-correctness 203/203). **В этой итерации не трогаем.**
2. Реализовать поддержку Cloudflare WARP. — Основная работа.
3. Реализовать строго по
   `docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md` §2.2/§6.2/§7.2/§8.2/§11.2/§14,
   с учётом поправок `nekotui-warp-integration-supplement-v2.md` (он переписывает handbook в частях
   C1–C12) и измерений `docs/architecture/warp-w0-findings.md` §9–§11.
4. Не сломать существующее: zapret-роутинг и подсистемы проверены на macOS (Colima) и Windows.
5. UX: выделенная виртуальная группа под warp-профили (как zapret), добавление профиля модалкой,
   разделение вердикта «конфиг» и «туннель», честный текст про необходимость незаблокированного
   доступа.
6. Цель: пользователь может **получать** warp-конфиги и **поднимать туннели** современными
   протоколами.

Ключевая подсказка пользователя: «мы видели конфиги warp вообще работают (см `tmp/warp_configs/`)
на нашей сети и просто мы не так используем». — **Подтвердилось** (§4).

---

## 2. Что уже есть в коде (карта)

| Файл | Что | Судьба в этой итерации |
|---|---|---|
| `crates/neko-domain/src/warp.rs` (519) | `WarpPhase`, `WarpVerdict`, `WarpSnapshot`, `WarpIncident`, `WarpProbeReport` | **CHG**: + `WarpEngineKind`, `WarpTunnelKind`, `WarpProfileSummary`; `WarpSnapshot` + `profiles`/`active_profile_id` |
| `crates/neko-runtime/src/warp/mod.rs` (88) | реэкспорты | CHG: + новые модули |
| `.../warp/account.rs` (682) | `WarpAccount` (MASQUE, 10 полей), `AccountStore` (0600, атомарно) | CHG: `WarpSecrets` enum + `WgAccount`; старый путь остаётся |
| `.../warp/register.rs` (1431) | регистрация MASQUE (step 1 + PATCH step 2) | CHG: + WG-ветка (step 1 без PATCH, настоящий X25519) |
| `.../warp/spec.rs` (618) | `render` (usque) → `WarpLaunch{config_json, argv}`; `write_config` 0600 | CHG: `render` → диспетчер; + `render_xray_wg` |
| `.../warp/variants.rs` (414) | `WarpTransport{H3,H2}`, `VARIANTS`, `variants_for` | CHG: варианты становятся свойством движка |
| `.../warp/engine.rs` (952) | `RunningWarp::start(binary, account, variant, port, paths, ct)` → рендерит сам | **CHG (малый)**: `start` принимает готовый `WarpLaunch` — движок перестаёт знать про рендерер (supplement D7) |
| `.../warp/probe.rs` (386) | `probe` через `socks5h` → `cdn-cgi/trace`; `parse_trace` | без изменений |
| `.../warp/redact.rs` (396) | редакция секретов | CHG: + base64/hex-decoy и `secretKey` |
| `.../warp/resolver.rs` (419) | `UsqueResolver` | CHG: обобщить (нужен и `xray`) |
| `crates/neko-store/src/warp.rs` (404) | `warp_state` singleton, `ensure_row` | CHG: + `warp_profiles` CRUD |
| `crates/neko-store/migrations/0012_warp_state.sql` | `warp_state` | без изменений; **NEW 0013** |
| `crates/neko-control/src/warp.rs` (1554) | `WarpEngineHandle` (актор), `WarpService` (setup/up/down/toggle/test/doctor/forget) | CHG: + профили |
| `bins/nekotui/src/warp.rs` (482) | CLI `nekotui warp …` | CHG: + profile-подкоманды |
| `crates/neko-tui/src/{state,app,action,input,render,modal/mod}.rs` | `w`/`W`, `GroupRef{Zapret,Real}`, `UiState::warp` | CHG: `GroupRef::Warp`, таблица профилей, модалка `a` |

Гейт: `warp` — Cargo-фича, **off by default** (`ADR-0084`). Обе конфигурации обязаны быть зелёными:
`cargo test --workspace --locked` и `… --features warp`.

Ключевые инварианты, которые НЕЛЬЗЯ нарушать (`handbook` §22.11–22.22):
секреты не в SQLite/backup/экспорт/лог/API/события; `WarpAccount` без `Debug`/`Display` с содержимым;
никакого `ServerSpec::Warp`/`GroupKind::Warp`/слота в coordinator (кроме пути бинарника);
`Up` = процесс жив **и** проба `On|Plus`; `Failed` не меняет Primary; OFF возвращает Primary **до**
остановки sidecar; порт вычисляется `ports::warp_port(base)`.

---

## 3. Что было сломано и почему (диагноз)

Текущая реализация — **MASQUE через `usque`**. Измерения `warp-w0-findings.md` §9–§11:
регистрация проходит, sidecar слушает, `h2` доходит до `Connected to MASQUE server`, и **поток
дальше падает** (`read tcp …:443: operation timed out`); `h3` не соединяется вовсе. Сделан вывод
«WARP не работает на этой сети» → фича выключена по умолчанию (`ADR-0084`).

**Этот вывод был неполным.** Он измерял только MASQUE. WireGuard-путь — другой протокол, другой
endpoint, и он **работает** (§4).

---

## 4. WG-0 — измерения (главный результат итерации)

Машина: macOS arm64, egress RU. Инструменты: `dist/darwin-arm64/bin/xray` (Xray 26.3.27),
`dist/darwin-arm64/bin/usque` (v4.2.1). Скрипты замеров — `/tmp/w35/` (spike, не в репозитории).

### 4.1 Сеть (baseline)

| Проба | Результат |
|---|---|
| `curl https://www.cloudflare.com/cdn-cgi/trace` напрямую | `warp=off`, `ip=X.X.X.X`, `colo=ARN`, `loc=RU` |
| `POST https://api.devices.cloudflare.com/v0a4471/reg` (пустое тело) | **400** за 0.26 с (достижим, валидирует) |
| `POST https://api.cloudflareclient.com/v0a4471/reg` | **code=000** через 10 с (заблокирован) — как в §9 |

### 4.2 Движок: Xray + WireGuard + `finalmask` — **РАБОТАЕТ** [И]

`dist/darwin-arm64/bin/xray run -c <cfg>` с outbound `wireguard` (`noKernelTun: true`) и
`streamSettings.finalmask.udp[noise]` → `warp=on` через `socks5h://127.0.0.1:<port>`.

| Конфиг | Маскировка | Результат |
|---|---|---|
| `tmp/warp_configs/XrayWARP_11.json` (стиль 2025: `dialerProxy`+`freedom.noises`), +`noKernelTun` | есть | **8/8** `on@0.30–0.42` |
| то же, маскировка снята | нет | **0/8** `code=000@10.02` |
| `WARP4501618.conf` → `finalmask` (I1 1200 B + Jc) | есть | **8/8** `on@0.21–0.36` |
| то же, маскировка снята | нет | **0/8** |
| `finalmask` с **пустым** списком noise | нет | **0/8** |

**Вывод 1: `finalmask.udp[noise]` — несущая часть.** Без неё — жёсткий hang ровно по бюджету
(bimodal: 10.02 с из 10 с), с ней — 0.2–0.4 с. Это отпечаток drop'а, а не медленности.

**Вывод 2: `finalmask` есть в пине 26.3.27, но `packet` — это base64, а не hex.**
`{"packet":"c700…"}` → `illegal base64 data at input byte 184`. Handbook §6.2 и supplement D7
рисуют hex — **исправить** (ADR-0102). Legacy-стиль (`freedom.noises` + `type:"hex"`) работает, но
`finalmask` — механизм самого пина и предпочтителен.

### 4.3 Рецепт маскировки (несколько прогонов, endpoint фиксирован)

| noise | k/n |
|---|---|
| пусто | 0/6 |
| QUIC-подобный пакет 93 B (из `XrayWARP_11.json`) | **6/6** |
| 8 нулевых байт | 3/6 |
| `rand 1-2` ×1 | 5/6 |
| `rand 40-70` ×4 | **0/6** |
| QUIC-пакет + `rand 40-70` ×4 (рецепт генератора) | **6/6** |
| I1 (1200 B) только | 0/6 |
| I1 + `rand 40-70` ×4 (рецепт `.conf`) | **6/6** |

**Вывод 3: рендерить рецепт профиля целиком (I-цепочка **и** `Jc × rand(Jmin-Jmax)`).**
Ни одна половина в одиночку не работает надёжно; вместе — работает. Не «оптимизировать» рецепт.

### 4.4 Импорт: все 6 `.conf` [И]

Все 6 — WARP-профили (`PublicKey` = `bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=`, `S1–S4=0`,
`H1–H4=1..4`). Скомпилированы прототипом (`/tmp/w35/conf2xray.py`) и прогнаны на **общем**
endpoint `162.159.195.1:500` → **6/6 `warp=on`**.

**Важно:** при *своих* endpoint'ах `WARPv1_32`/`WARPv2_48` (`engage.cloudflareclient.com:8742`)
падают. Это **не** дефект рецепта — это заблокированное имя/порт. **Следствие для кода: endpoint
всегда IP:port; hostname из конфига резолвить нельзя** (см. 4.5).

### 4.5 Генерация (регистрация) — **РАБОТАЕТ** [И]

`POST https://api.devices.cloudflare.com/v0a4471/reg` с **настоящим X25519** ключом,
`key_type=curve25519`, `tunnel_type=wireguard`, **без** PATCH → **HTTP 200**.

Форма ответа (это тот golden-fixture, которого не было):

* Ответ **без обёртки** `{"success":…,"result":…}` — устройство лежит в корне. (У
  `api.cloudflareclient.com` обёртка есть — см. `warp-w0-findings.md` §3. Значит `register.rs`
  должен принимать **обе** формы.)
* Корень: `id`, `type`, `key`, `key_type`, `tunnel_type`, `account`, `config`, `token`, `tos`,
  `model`, `name`, `locale`, `created`, `updated`, `enabled`, `warp_enabled`, `place`, `policy`,
  `install_id`, `fcm_token`, `waitlist_enabled`.
* `config.client_id` = 4 символа base64 → **3 байта = Xray `reserved`** (`"dTv8"` → `[117,59,252]`).
* `config.interface.addresses` = **объект** `{v4, v6}`, а не список. Без `/32`,`/128` — добавить.
* `config.peers[0]` = `{public_key, endpoint:{v4, v6, host, ports}}`;
  `endpoint.v4` = `"162.159.192.8:0"` — **порт 0**, брать из `ports = [2408,500,1701,4500]`;
  `endpoint.host` = `engage.cloudflareclient.com:2408` — **заблокированное имя, не использовать**.
* `account.warp_plus = true` у бесплатного аккаунта.
* `token` — 36 символов.

Сквозной прогон (`/tmp/w35/gen_and_tunnel.py`, свой ключ → рендер → туннель):

| вариант | k/n |
|---|---|
| decoy + Jc, endpoint `162.159.192.3:2408` | **3/3 `warp=on`** |
| тот же профиль, маскировка снята | **0/3** |

**Вывод 4: генерация WG-профиля собственными силами работает на заблокированной сети.**
Это закрывает open question №1 supplement и снимает главный риск.

### 4.6 `reserved` и порты [И]

4 порта × `reserved` вкл/выкл, по 2 пробы: **все 4 порта хотя бы раз дали `warp=on`**;
`reserved` решающего влияния не показал (согласуется с докой Xray: нужен лишь части IP).
Остаточная «неровность» (1/2) — свойство сети; **перебор вариантов оправдан** (supplement D6).

### 4.7 Что НЕ проверено

* MASQUE (`usque`) на этой сети — по-прежнему не работает (§9–§11). **Не перепроверялся** в этой
  итерации; считаем прежний результат в силе.
* Windows и Linux — не запускались (нет среды). Код движка платформенно-нейтрален (loopback-процесс).
* Долговременная стабильность (часы), поведение под нагрузкой.
* `--via` через zapret-exit — не проверялся.

---

## 5. Решения (что именно делаем)

Формулировка «было → стало», как в supplement §2.

| # | Решение | Почему |
|---|---|---|
| **R1** | **Движок WG = Xray** (уже вшит, пин 26.3.27), `usque` остаётся для MASQUE. `singbox_ext` — opt-in, **не в этой итерации** | Измерено: Xray-WG работает, MASQUE — нет (§4.2, §9–§11) |
| **R2** | **Профиль — сущность каталога.** `warp_profiles` (миграция 0013), файл секретов на профиль `warp/profiles/<id>.json` 0600, `WarpSecrets::{Wg,Masque}` | Supplement D4/C6. Старый `account.json` материализуется как профиль `WARP (MASQUE)` лениво, в коде |
| **R3** | **Endpoint — всегда `IP:port`.** `host` из ответа/конфига не резолвится. Порт — из `ports` регистрации (или из `.conf`) | §4.4/§4.5: `engage.cloudflareclient.com` заблокирован |
| **R4** | **Рендер faithful:** I-цепочка → `finalmask.udp[noise]` (base64!) **плюс** `Jc × rand(Jmin-Jmax)`; `noKernelTun: true` обязательно; `reserved` из `client_id` | §4.2/§4.3; `noKernelTun` — иначе конфликт routing table с Xray из ADR-0015 |
| **R5** | **`RunningWarp::start` принимает готовый `WarpLaunch`** — движок не знает про рендерер | Supplement D7; убирает знание об аккаунте из процесса |
| **R6** | **`GroupRef::Warp`** — виртуальная группа (как `Zapret`), строка-«канал» живёт в скрытом `GroupKind::Warp` | Supplement C7; ADR-0062/0036 |
| **R7** | **Вердикт конфига и вердикт туннеля — две строки**; без канарейки вердикт `Inconclusive`, а не `Blocked` | Supplement D8, ADR-0092/0095 |
| **R8** | **Не вводить новых крейтов/зависимостей**, кроме `x25519-dalek` (нужен для WG-регистрации — настоящий ключ) | Handbook X5; supplement C5 |

Новые ADR: **0099** (движок — свойство варианта; WG в scope), **0100** (каталог профилей,
`GroupRef::Warp`, `warp_profiles`, клавиши), **0101** (WG-регистрация: настоящий X25519, без PATCH),
**0102** (Xray как WG-движок: `finalmask` base64, `noKernelTun`, allowlist версий).

---

## 6. Гипотезы, которые надо подтвердить кодом (а не рассуждением)

| # | Гипотеза | Как проверяется | Статус |
|---|---|---|---|
| H1 | `finalmask`-форма из §4.2 — то, что нужно рендерить | golden-тест рендера + `xray run -test` на пине | **подтверждена** §4.2 |
| H2 | `packet` = base64 | `xray run -test` принимает base64 и отвергает hex | **подтверждена** §4.2 |
| H3 | Рецепт = I-цепочка + Jc-junk (обе половины) | матрица §4.3 | **подтверждена** |
| H4 | Ответ `api.devices.cloudflare.com` без обёртки | живой запрос §4.5 | **подтверждена** |
| H5 | `client_id` → `reserved` (3 байта) | §4.5 + прогон с `reserved` | **подтверждена** (нужен не всегда) |
| H6 | Xray 26.3.27 принимает `finalmask` на wireguard-outbound, хотя доки это отрицают | §4.2 | **подтверждена** |
| H7 | Замена `RunningWarp::start` на приём `WarpLaunch` не ломает существующие тесты | `cargo test --features warp` | открыта |
| H8 | Ленивая материализация `account.json` → профиль не ломает старые тесты `warp_slice` | `cargo test --features warp` | открыта |

---

## 7. Роадмап с чек-пойнтами

Порядок — по возрастанию риска. Каждый пункт заканчивается прогоном своих тестов.

- [x] **S0. Recon** — карта кода (§2), диагноз (§3).
- [x] **S1. WG-0 замеры** — §4. Сеть, движок, рецепт, импорт, генерация, `reserved`/порты.
- [x] **S2. Домен** — `WarpEngineKind`, `WarpTunnelKind`, `WarpProfileSummary`, `WarpProfileSource`,
      `WARP_LEGACY_PROFILE_NAME`; `WarpSnapshot` + `profiles`/`active_profile_id`; 2 новых кода ошибок.
      5 тестов serde round-trip. **Зелёно.**
- [x] **S3. Компилятор decoy** — `warp/decoy.rs`: I-цепочка (`<b 0x…>`, `<r N>`) → noise-энтри
      (**base64** + `rand`/`delay`); `Jc × rand(Jmin-Jmax)`; golden QUIC-вектор 93 B; 10 тестов.
      **Зелёно.** `parse_chain` отказывает тексту вне токена (`junk<b 0x00>` — не цепочка).
- [x] **S4. Парсер `.conf`** — `warp/wgconf.rs`: wg-quick + AmneziaWG → `WgAccount` + `WarpDecoy`;
      классификация (peer-ключ WARP, `S=0`, `H=1..4`) с отказом **по имени поля**; пул endpoint'ов
      (13 `/24`, 54 порта, провенанс MIT) + `REGISTERED_ENDPOINT_PORTS`. 14 тестов. **Зелёно.**
- [x] **S5. Рендер Xray-WG** — `warp/xray_wg.rs`: `WgAccount`+`WarpDecoy`+endpoint+port →
      `WarpLaunch` (JSON + argv `["run","-c",path]`); `noKernelTun: true` всегда; `reserved` из
      `client_id`; пустой decoy ⇒ **нет** `streamSettings`; hostname-endpoint отвергается с указанием
      на пул. 10 тестов. **Зелёно.**
- [x] **S6. Движок** — `RunningWarp::start` принимает `WarpLaunch`; диспетчер по `WarpEngineKind`;
      резолвер `xray`; лог-файл нейтрален (`engine.log`).
- [x] **S7. Store** — миграция **`0015`** (не 0013 — 0013/0014 уже заняты zapret) `warp_profiles` +
      `neko-store::warp` CRUD профилей; порядок — oldest-first, тай-брейк по insertion order.
- [x] **S8. Регистрация WG** — `register.rs::register_wg` (step 1, настоящий X25519, без PATCH);
      `x25519-dalek` 2.0.1 в workspace + `dep:` в фиче `warp`. Ответ читается как есть (без обёртки).
- [x] **S9. Control** — `WarpService`: `profile_add_generated`/`profile_add_import`/`profile_list`/
      `profile_use`/`profile_remove`/`profile_test`; `up`/`test` берут `active_secrets`; ленивая
      материализация `account.json` → профиль `legacy-masque` в актёре.
- [x] **S10. CLI** — `nekotui warp profile {add,import,list,use,remove,test}` (локально, без демона).
      **HTTP `/v1/warp/profiles*` — не сделан** (см. отчёт; CLI не требует демона).
- [ ] **S11. TUI** — `GroupRef::Warp` + таблица профилей + модалка `a` **не сделаны**. Ключи `w`/`W`
      уже поднимают **активный** профиль (через S9), так что туннель поднимается, но без каталога в UI.
- [x] **S12. ADR 0099–0103** + `CHANGELOG.md` (iteration 35).
- [x] **S13. Отчёт** — `docs/iteration_reports/nekotui-rs-iteration-35-report.md`;
      §12 в `warp-w0-findings.md`.

**Остаток честно записан в отчёт:** S11 (TUI-каталог), HTTP-API профилей, T2 (`sing-box-extended`,
`ADR-0103` Proposed). S2–S10 закрыты: WARP оживает end-to-end через WireGuard+Xray, каталог работает
из CLI, `w`/`W` поднимают активный профиль.

---

## 8. Прогресс-лог

* **S0** — карта кода собрана: warp-подсистема ~9.7k строк в 4 крейтах + 2 бинаря; гейт `warp`
  off by default (ADR-0084); zapret2-вертикаль закрыта (iter 30–34).
* **S1** — WG-0 закрыт. Главный результат: **Xray+WireGuard+`finalmask` даёт `warp=on`**, MASQUE не
  даёт. `finalmask.packet` — base64. Рецепт = I-цепочка + Jc-junk. Генерация WG-профиля работает.
  `engage.cloudflareclient.com` не использовать.

---

## 9. Точные команды замеров (повторить при сомнении)

```sh
# baseline
curl -s --max-time 10 https://www.cloudflare.com/cdn-cgi/trace
curl -s -o /dev/null -w 'code=%{http_code}\n' --max-time 10 -X POST https://api.devices.cloudflare.com/v0a4471/reg
curl -s -o /dev/null -w 'code=%{http_code}\n' --max-time 10 -X POST https://api.cloudflareclient.com/v0a4471/reg

# движок: один прогон
/tmp/w35/try.sh <cfg.json> <socks-port> <label>          # 3 с на старт, 15 с на пробу
# движок: повторяемость (главное)
/tmp/w35/matrix.py 8 <cfg.json> …
# импорт: .conf -> xray
/tmp/w35/conf2xray.py tmp/warp_configs/WARP4501618.conf /tmp/w35/c.json 21999
# генерация + туннель
/tmp/w35/gen_and_tunnel.py 3
```

Ключи для чтения результата: `warp=on|plus` = успех; `code=000@<бюджет>` = жёсткий hang (drop),
а не медленность; `xray run -test -c <cfg>` = «Configuration OK.» — валидация без запуска.
