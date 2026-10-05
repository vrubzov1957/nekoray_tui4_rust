# nekotui-rs — iteration 23 working notes (W-1: WARP domain, port, account, registration)

**Назначение файла.** Рабочая память итерации 23: задание, карта кодовой базы, снятые факты, гипотезы и
ворота, план «где что меняем», трекер прогресса. Переживает компакцию контекста. Это **не** отчёт:
отчёт — `docs/iteration_reports/nekotui-rs-iteration-23-report.md`.

**База:** `HEAD` на 2026-10-05 (после итерации 22). **Свободный ADR:** `0078` (пишем здесь).
**Схема БД:** `11` — W-1 не трогает хранилище (миграция `0012_warp_state.sql` — это W-3).

---

## 0. Задание и разбор

Задание (без изменений с итерации 21): zapret2-движок + пресеты и Cloudflare WARP, строго по
`docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md`.

Закрыто: `Z2-0` (итерация 22), `Z2-1`, `Z2-2` (итерация 21), `W-0` частично (итерация 22, 3 из 4).
Осталось по §5: `W-1 → Z2-3 → W-2 → Z2-4 → W-3 → Z2-5 → W-4 → W-5`.

**Объём итерации 23 — W-1 целиком.** Причина выбора: отчёт итерации 22 и §9 рабочей доки называют W-1
следующим шагом, и он является первым шагом, который **не упирается в невыполненный W-0**: Z2-3 упирается
в предусловие P0 (дистрибутив ZapretGUI с `lists/`+`bin/`, §1.4), W-2 упирается в `VARIANTS`, которые по
закону W-0 наполняются только вариантами, давшими `warp=on`, а такого измерения нет. W-1 от заблокированных
шагов не зависит: это домен, порт, файл аккаунта и HTTP-клиент регистрации, проверяемые мок-сервером без
сети и без третьей стороны.

---

## 1. Первичные данные, снятые в этой итерации (не из памяти)

### 1.1 `usque` v4.2.1 — пин

| Факт | Значение | Как снято |
|---|---|---|
| `releases/latest` | `v4.2.1` | `api.github.com/repos/Diniboy1123/usque/releases/latest` |
| архив `usque_4.2.1_darwin_arm64.zip` | `762e2dc875669566207a3c776a53dc6bb50770da25f90e1ab69fbc53e91f8da1` | GitHub API `digest` **и** `shasum` скачанного — совпали |
| член `usque` (darwin/arm64) | `4ed783d8e3a404a35503a20e9d9281750ef25d4cac0e58270afe882c5b071e78` | из архива |
| лицензия | `LICENSE.md` = MIT (в архиве каждого релиза) | прочитано из архива |

Полный список digest'ов всех 14 ассетов снят и лежит в `upstream/usque.toml` для пяти релизных платформ.

### 1.2 Баннер: `usque version`, **а не** `usque --version`

```
$ ./usque --version
Error: unknown flag: --version          # exit 1
$ ./usque version
usque version: v4.2.1
Commit: 6aa03fc97d12848dce34eedbd187fb1077b5d1ea
Build Date: 2026-07-20T06:44:04Z
```

Это **не** замерено в W-0. Handbook §13.2 говорит «`usque --version` (или эквивалент из W-0)» — эквивалент
это подкоманда `version`. Уже работающая в xtask `version_flag("usque") == "version"` для этого годится,
но факт надо было снять, а не предположить.

### 1.3 Ключевая поправка к handbook: X25519 **не нужен**

Handbook X5 и §11.4 п.1 требуют `x25519-dalek` («валидный X25519-ключ для первого `POST /reg`»).
Прочитано в исходнике **пинованного** usque v4.2.1 (`6aa03fc97`), `internal/utils.go:49`:

```go
func GenerateRandomWgPubkey() (string, error) {
    publicKey := make([]byte, 32)
    if _, err := rand.Read(publicKey); err != nil { return "", err }
    return base64.StdEncoding.EncodeToString(publicKey), nil
}
```

Это **32 случайных байта в base64**, без криптографии Curve25519. `grep -rn 'curve25519|x25519' *.go`
по всему дереву даёт **одно** совпадение — строковую константу `KeyTypeWg = "curve25519"`
(`internal/consts.go:12`). Ни `curve25519-dalek`, ни `golang.org/x/crypto/curve25519` в `go.mod` нет.

Следствие: добавление `x25519-dalek` произвело бы ключ, **отличный** от того, что отправляет upstream, —
то есть зависимость ради изменения поведения, а не ради требования. Решение: `x25519-dalek` **не**
добавляется; 32 байта берутся из уже имеющегося `rand`. Отклонение от X5 зафиксировано в ADR-0078 и в
отчёте (§22.26: неподтверждённое помечается явно, а не реализуется).

### 1.4 Точный протокол регистрарации (из исходника v4.2.1)

`api/cloudflare.go`, `models/register.go`, `cmd/register.go`, `internal/consts.go`, `config/config.go`.

**Шаг 1** `POST https://<host>/v0a4471/reg`, заголовки из `internal.Headers`:
`User-Agent: WARP for Android`, `CF-Client-Version: a-6.35-4471`,
`Content-Type: application/json; charset=UTF-8`, `Connection: Keep-Alive`.
Тело (порядок полей как в `models.Registration`):

```json
{"key":"<base64 32 случайных байт>","install_id":"","fcm_token":"","tos":"<CF ts>",
 "model":"PC","serial_number":"<8 hex>","os_version":"","key_type":"curve25519",
 "tunnel_type":"wireguard","locale":"en_US"}
```

`tos` формат `2006-01-02T15:04:05.000-07:00` (`internal.TimeAsCfString`).

**Шаг 2** `PATCH https://<host>/v0a4471/reg/<id>` + `Authorization: Bearer <token>`,
тело `{"key":"<base64 PKIX DER>","key_type":"secp256r1","tunnel_type":"masque"}` (+`name`, если задан).

**`config.json`** (`cmd/register.go` → `config.Config`): `private_key` = base64 **SEC1 DER**
(`x509.MarshalECPrivateKey`, не PKCS#8), `endpoint_v4` = `peers[0].endpoint.v4` **без хвоста `:0`**
(upstream срезает ровно 2 символа), `endpoint_v6` = `peers[0].endpoint.v6` без `[` и `]:0`,
`endpoint_h2_v4` = **константа** `162.159.198.2` (`config.DefaultEndpointH2V4`), `endpoint_h2_v6` = `""`,
`endpoint_pub_key` = `peers[0].public_key`, `id`, `access_token` = `token` **первого** шага,
`ipv4`/`ipv6` = `config.interface.addresses.*`.

Три поправки к W-0 findings, которые видно только в исходнике:
1. поле JSON — **`serial_number`**, не `serial` (W-0 §1.2 написано `serial`);
2. `endpoint_h2_v4` — константа клиента, а не ответ API;
3. upstream пишет `config.json` через `os.Create` (0644). Наш файл будет 0600 — это W4, а не совпадение.

---

## 2. Карта кодовой базы (что где менять)

| Файл | Что меняется | Зачем |
|---|---|---|
| `upstream/usque.toml` | **NEW** двойной пин v4.2.1, 5 платформ | §3.1 W-1, §17.2 |
| `tools/xtask/src/main.rs` | `Command::Usque`, строка в `upstream_check`, тесты | `xtask usque` (§17.1/§17.2) |
| `justfile` | `usque`, `upstreams` += usque, `warp-check` | §17.1 |
| `crates/neko-domain/src/ports.rs` | `warp_port`, `WARP_PORT_OFFSET`, `MAX_BASE_PORT` −1 | §5 W-1 критерий 1, §22.19 |
| `crates/neko-domain/src/error.rs` | 4 `ErrorCode` | X3, §6.3 |
| `crates/neko-domain/src/operation.rs` | `WarpSetup`, `WarpApply`, `WarpTest` | §6.3 |
| `crates/neko-domain/src/warp.rs` | **NEW** `WarpPhase`/`WarpVerdict`/`WarpProbeReport`/`WarpIncident`/`WarpSnapshot`, константы | §6.2 |
| `crates/neko-domain/src/lib.rs` | `pub mod warp` | — |
| `crates/neko-platform/src/paths.rs` | `warp_data_dir()`, `warp_runtime_dir()` | §8.3 |
| `crates/neko-platform/src/config.rs` | `usque_path` | §16 |
| `crates/neko-runtime/src/warp/mod.rs` | **NEW** | §4 |
| `crates/neko-runtime/src/warp/account.rs` | **NEW** `WarpAccount`, 0600, атомарная запись, редактированный Debug/Display | §8.3, §15.2, §22.11/12 |
| `crates/neko-runtime/src/warp/register.rs` | **NEW** `register()`, failover хостов, `--via`, редакция | §11.4 |
| `crates/neko-runtime/src/warp/redact.rs` | **NEW** редакция секретов | §15.2 |
| `crates/neko-runtime/Cargo.toml` | `p256` (+ `sec1`) | X5 |
| `scripts/verify-static.py` | утверждения §18.2 про usque | §18.2 |
| `docs/adr/ADR-0078-*.md` | **NEW** | §22.25, X1 |
| `docs/upstream-pinning.md`, `THIRD_PARTY_NOTICES`, `CHANGELOG.md`, `project.json` | записи | принятый конец итерации |

**Не трогаем:** `neko-store` (миграция `0012` — W-3), `neko-control`, `neko-tui`, `neko-api`, оба бинаря,
`coordinator.rs` (§22.15 — одна строка в W-3), `zapret/*` полностью.

---

## 3. Гипотезы и ворота

Итог: **H1–H6 подтверждены**, ни одна не опровергнута.

**H1 требует оговорки, и она важнее самого результата.** Проверка была `cargo tree -d rand_core`, и
она даёт **не** то, что можно было бы ожидать: `rand_core` присутствует в локе **двумя** версиями —
`0.6.4` и `0.9.5`. Но это так было **и на базовом коммите `874e64f`**: `0.6.4` тянул `rand 0.8.8`,
`0.9.5` — `rand 0.9.5`. Проверено сравнением `git show 874e64f:Cargo.lock` с текущим. `p256` не
добавил третьей версии — `crypto-bigint` подтягивает **ту же** `rand_core 0.6.4`, которая уже была в
дереве, поэтому X5 соблюдён: дубликат не появился, а не исчез. Гипотеза была сформулирована как
«не тянет третью `rand_core`», и именно в этой формулировке она и проверена; читать её как
«rand_core уникальна» нельзя, её не было уникальной и до нас. Сравнение дерева пакетов base↔now
показывает добавленные этой итерацией и **ни одного** изменившегося: `base16ct`, `base64ct`,
`const-oid`, `crypto-bigint`, `der`, `ecdsa`, `elliptic-curve`, `ff`, `group`, `hmac`, `p256`,
`pkcs8`, `primeorder`, `rfc6979`, `sec1`, `signature`, `spki`.

Побочная поправка к §2 карты: фичи `sec1` у крейта `p256` нет — приезжает отдельный крейт `sec1`
(0.7.x) как транзитивная зависимость `elliptic-curve`, которую включает её `pkcs8`. Обе DER-функции
(`to_sec1_der`, `to_pkcs8_der`) доступны именно поэтому.

| # | Гипотеза | Проверка |
|---|---|---|
| H1 | `p256` не тянет третью `rand_core` (X5 запрещает дубликат) | `cargo tree -d rand_core` после добавления |
| H2 | `upstream/usque.toml` десериализуется существующим `Manifest` без правок парсера | тест xtask |
| H3 | `--family 1` и все четыре старых манифеста не затронуты | существующие тесты + `upstream-check` |
| H4 | добавление `usque_path` в `AppConfig` не ломает существующий конфиг | serde-default + тесты `neko-platform` |
| H5 | failover по хостам воспроизводится на моке: первый хост молчит → второй отвечает | axum-мок, тест |
| H6 | ответ API с секретами не попадает в `detail` | тест на строку по маркерам |

| Ворота | Вопрос | Как | Статус |
|---|---|---|---|
| G-1 | `warp_port(2080) == 2096`, не пересекается с AUX | тест `neko-domain` | **pass** |
| G-2 | `MAX_BASE_PORT = u16::MAX - AUX_SLOTS - 1`, `parse_base_port(MAX+1)` отвергается | тест | **pass** |
| G-3 | `account.json` 0600 на unix, атомарная запись, каталог 0700 | тест на tempdir | **pass** |
| G-4 | `Debug`/`Display` `WarpAccount` не печатают ни одного секрета | тест на строку | **pass** |
| G-5 | регистрация: успех / failover / не-2xx / битый JSON / редакция / `--via` | axum-мок, 6 тестов | **pass** |
| G-6 | секрет в теле ответа **не** попадает в `detail` | тест на маркеры | **pass** |
| G-7 | TOS не принят → отказ **до** первого запроса | тест (счётчик запросов == 0) | **pass** |
| G-8 | `xtask usque` кладёт бинарник и сверяет digest | запуск + `upstream-check` | **pass** |
| G-9 | ни одного нового дубля `rand_core` | сравнение `Cargo.lock` база↔now | **pass** (две версии были и до нас, третья не добавлена) |
| G-10 | fmt / check / test / clippy / verify-static | §5 | **pass** (893 теста, 0 failed) |

---

## 4. Решения этой итерации

**D1. `x25519-dalek` не добавляется.** Основание — §1.3: пинованный upstream не делает криптографии
Curve25519. Добавление зависимости из X5, которая в действительности не нужна и изменила бы отправляемый
ключ, — хуже, чем отступление от буквы X5. ADR-0078 фиксирует и поправку handbook.

**D2. Хосты: порядок handbook'а сохраняется, и это решение, а не измерение.** W-0 измерил, что с этой
сети оба хоста отвечают одинаково, поэтому порядок `api.devices.cloudflare.com → api.cloudflareclient.com`
не доказан необходимым. Он остаётся, потому что стоит 5 секунд только тогда, когда первый хост молчит, и
потому что именно этот порядок даёт шанс зарегистрироваться из сети, где `cloudflareclient` заблокирован —
единственный сценарий, для которого подсистема существует. ADR-0078.

**D3. Единственный `WarpAccount`, десять полей, без `license`.** Поля — измеренная раскладка
`config.json` (§1.4). `license` удалён: upstream его не пишет никуда (W-0 §2).

**D4. `redact()` — одна функция на подсистему.** Тело ошибки, `detail`, строки лога sidecar-а проходят
через неё; §15.2 требует правило, «которое тестируется», а не «которое помнят».

**D5. Событие `WarpStateChanged` в W-1 не добавляется.** В §4 дерево оно помечено CHG, но публиковать
событие в W-1 некому: актора WARP появляется в W-2/W-3. Вариант без издателя — мёртвый код.

**D6. SEC1 собирается вручную — и это главная находка итерации.** `p256::SecretKey::to_sec1_der()`
выдаёт SEC1 **без** элемента `[0] parameters`, который называет кривую. Go 1.27,
`x509.ParseECPrivateKey` — ровно тот вызов, который делает `usque`, читая `account.json` — такой файл
отвергает: `x509: unknown elliptic curve`. Проверено запуском Go по байтам, которые выдаёт наш крейт.
Если бы мы записали файл кодировщиком p256, он читался бы нашим собственным кодом и **отвергался
движком** — то есть регистрация прошла бы все наши тесты и сломалась бы у пользователя. Поэтому
`sec1_der_p256` собирает структуру вручную (`der_tlv(0xa0, &der_tlv(0x06, &P256_OID))` + OCTET STRING +
`[1] BIT STRING`), и результат запинен побайтово против вектора от `x509.MarshalECPrivateKey` для
скаляра `0102…20`. Негативный контроль проведён: с удалённым элементом `[0]` тест
`sec1_matches_go_byte_for_byte` падает, показывая оба вектора; после восстановления — проходит.
ADR-0078 решение 2. Побочный факт, который стоит помнить: фичи `sec1` у крейта `p256` **нет**,
`to_sec1_der` приезжает из `elliptic-curve`, чей `pkcs8` её включает.

**D7. `cf_timestamp` рендерится в UTC (`+00:00`) и это НЕ проверено.** `internal.TimeAsCfString`
рисует локальный оффсет; набор зависимостей из X5 не даёт источника локального UTC-оффсета, поэтому
ADR-0078 фиксирует UTC. RFC 3339 с явным оффсетом — тот же момент, и **принимает ли API такое
значение, не измерено**: живая регистрация W-0, которую эта итерация не авторизована делать, была бы
единственным способом это выяснить. Если шаг 1 когда-нибудь отвергнет корректное тело — смотреть
сюда в первую очередь.

---

## 5. Команды проверок

```
cargo fmt --all -- --check
cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked
cargo test  --workspace --exclude nekotui-win-helper --locked --no-fail-fast
cargo clippy --workspace --exclude nekotui-win-helper --all-targets --all-features -- --no-deps
cargo tree -d rand_core
cargo deny check
python3 scripts/verify-static.py
cargo run -p xtask --locked -- usque
cargo run -p xtask --locked -- upstream-check
```

**Предсуществующий шум (не наш):** `nekotui-win-helper` не собирается на macOS; `verify-static.py` имеет
один предсуществующий fail про generated caches (`target/`, `dist/`).

---

## 6. Трекер прогресса

### Recon
- [x] handbook §0–§23 + Приложения A/B прочитаны
- [x] отчёты и рабочие доки итераций 21 и 22 прочитаны
- [x] ADR-0076/0077 прочитаны
- [x] исходник usque v4.2.1 (`6aa03fc97`) прочитан по существу для протокола
- [x] бинарник usque скачан, запущен, баннер и `--help` сняты
- [x] карта кодовой базы (domain/ports/error/operation, platform/paths/config, runtime/xray, xtask)
- [x] рабочая дока (этот файл)

### Реализация
- [x] ADR-0078 (восемь решений; D6 и D7 уточнены после измерений)
- [x] `upstream/usque.toml` — двойной пин v4.2.1 на 5 платформ
- [x] xtask `usque` + `upstream-check` + тест пина → `cargo test -p xtask --locked` = 22 passed
- [x] domain: ports / error / operation / warp.rs (warp.rs — 7 тестов)
- [x] platform: paths / config → `cargo test -p neko-platform` = 87 passed
- [x] runtime: warp mod / account / register / redact
- [x] тесты G-1…G-9
- [x] verify-static (148 pass / 1 предсуществующий fail), justfile, docs, THIRD_PARTY_NOTICES, CHANGELOG, project.json

### Найдено по ходу
- [x] **D6 / SEC1**: `p256::SecretKey::to_sec1_der()` нечитаем для `x509.ParseECPrivateKey`.
      Исправлено ручной сборкой, запинено вектором от `x509.MarshalECPrivateKey`, негативный контроль проведён.
- [x] Пять поправок к W-0 findings → `docs/architecture/warp-w0-findings.md` §7, каждая с указанием кода.
- [x] Таблица §6 в W-0 findings была без заголовка (сломанный markdown) — восстановлена, изменённые строки помечены.

### Отчёт
- [x] `docs/iteration_reports/nekotui-rs-iteration-23-report.md`

---

## 7. Что важно следующей итерации

1. **Z2-3** — парсер пресетов и пак. Предусловие **P0** (дистрибутив ZapretGUI с `lists/`+`bin/`) нужно
   либо закрыть, либо принять меньший пак с таблицей исключений G6.
2. **W-2** — `variants/spec/engine/probe/resolver`. `VARIANTS` по закону W-0 наполняется только
   вариантами, давшими `warp=on`, а такого измерения нет: либо авторизовать живой прогон, либо честно
   пустая таблица и `warp up` → `WarpUnreachable`.
3. **`bin/usque` не попадает в релизный архив.** `scripts/archive-release.py` (`REQUIRED_MEMBERS`),
   `scripts/verify-release-bundle.py` и `scripts/install.sh` (`for file in nekotui nekotuid bin/sing-box
   bin/xray`) должны узнать о нём **одной правкой**. Пока этого нет, установка из релиза не может
   зарегистрироваться, а changelog обещает фичу, которую установщик не распаковывает. Это первая
   задача W-2.
4. **`cf_timestamp` в UTC не проверен** (D7) — единственное место в этой итерации, где код соответствует
   рассуждению, а не измерению.
3. **Z2-4** — бейдж `1`/`2`, `doctor` сверяет `lua_compat` образа с пином.