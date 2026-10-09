# nekotui-rs — iteration 40 working doc: TUN против WARP-транспорта

Одна цель итерации, словами мейнтейнера:

```
подключаемся к варпу - работает по сокс; включаем тун - не работает
пакеты в тун видны, но браузер ругается на днс
```

Уточнение (мейнтейнер): «проблема лишь когда тун трафик какой захватывает синг бокс пытаемся
подключить на xray серверную часть — вроде подключаемся, пакеты в логах идут, но интернета нет
на машине, браузер ругается на днс».

## 0. Цепочка, которую надо держать в голове

```
приложение -> TUN (sing-box, tun-in) -> socks 127.0.0.1:2208 (tun-bridge-in)
           -> Primary sing-box (2080, правила) -> socks 127.0.0.1:<порт сайдкара>
           -> сайдкар (xray WireGuard / usque MASQUE) -> UDP на endpoint WARP
```

Последнее звено — обычный UDP-сокет к публичному адресу. **Оно и было дефектом.**

## 1. Root cause (измерено, не гипотеза)

Сайдкар говорит WireGuard/MASQUE обычным UDP-сокетом. На macOS его ничто не привязывает к
физическому интерфейсу:

* `transport/internet/sockopt_linux.go` (Xray-core) применяет `syscall.BindToDevice` — **только
  Linux**; macOS-эквивалента нет;
* живой конфиг сайдкара **не содержит `sockopt` вовсе** (проверено на живом `config.json`);
* `xrat` — не образец: там sing-box только пробер, TUN у него нет.

При `auto_route: true` маршрут по умолчанию — TUN, поэтому UDP сайдкара **входит в TUN**. Правило
`process_path: [sing-box, usque, xray, nekotui] → direct` его матчит и отправляет в `direct`, то
есть переиздаёт поток. **Переизданный сеанс WireGuard/MASQUE не выживает.**

### 1.1 Почему DNS виден первым

`dns.servers[remote]` — DoH через `proxy`, то есть через тот же туннель. Сломанный туннель
проявляется отказом разрешения имени раньше, чем отказом TCP. Это не отдельный дефект.

### 1.2 Что прежняя документация говорила неверно

Комментарий теста `the_warp_sidecar_is_excluded_from_the_tun_route_by_process_path` утверждал, что
пакеты сайдкара «захватываются снова» и «аварийный канал становится циклом». Измерение показало
**достаточно одного захвата**: в плече B пакет корректно сматчился и корректно ушёл в `direct`
(`matches = 2`, `direct = 1`) — и туннель всё равно мёртв. Комментарий исправлен.

## 2. Измерение — `scripts/diag-tun-warp-capture.sh`

Скрипт написан по просьбе мейнтейнера: запускает все эксперименты сам, печатает состояния,
в конце убирает за собой. Причина — песочница агента не даёт `sudo`, а TUN без него не поднять.
`sudo` нужен только двум TUN-процессам.

Три плеча: **A** без TUN (база), **B** TUN поднят и endpoint НЕ исключён, **C** TUN поднят и
endpoint в `route_exclude_address`. Выход — **живой Primary** (а не второй xray), чтобы два клиента
WireGuard не дрались за ключ.

Результат (дословно):

```
B) TUN up, endpoint NOT excluded
  FAIL  plain -> curl: (28) Connection timed out after 12006 milliseconds
  FAIL  socks 2080 -> curl: (28) Connection timed out after 12006 milliseconds
  TUN A: captures of 8.47.69.158 = 1; xray process matches = 2; direct packet outbounds = 1
C) TUN up, endpoint 8.47.69.158:903 excluded
  PASS  plain -> ip=104.28.198.244
  PASS  socks 2080 -> ip=104.28.198.244
  TUN B: captures of 8.47.69.158 = 0; xray process matches = 0; direct packet outbounds = 0
  route to the endpoint now: en0
cleanup: utun4 present = 0; default route = 192.168.3.1 en0
```

B FAIL / C PASS — захват и есть причина, исключение маршрута и есть лечение.

### 2.1 Независимая арифметика

Python `ipaddress` воспроизвёл живую таблицу маршрутов (116 предсказанных против 117 наблюдаемых,
включая маршрут интерфейса) и показал, что `162.159.192.7` покрыт `160.0.0.0/5` — совпало с
`route -n get` точно.

## 3. Решение (`ADR-0120`)

| Файл | Что |
|---|---|
| `crates/neko-domain/src/server.rs` | `ServerSpec::warp_tunnel() -> Option<&Endpoint>` — **отдельный** аксессор; `endpoint()` отвечает у любого узла и его адрес для обычного протокола обязан идти через TUN. Тест `only_a_warp_node_reports_a_tunnel_of_its_own` (Socks с тем же адресом → `None`). |
| `crates/neko-runtime/src/singbox/compiler.rs` | `CompileInput::tun_route_exclude_endpoints`; `tun_config` принимает `&TunExclusions { interfaces, endpoints }` (8 аргументов → 7, без `allow`); `tun_route_exclusions()` = фиксированные 27 в прежнем порядке + endpoints (`/32`, `/128`, отсортированы); хост-имя → ошибка плана. |
| `crates/neko-runtime/src/coordinator.rs` | `Command::Apply`, `RuntimeHandle::apply`, внутренний `apply` и сборка `CompileInput` протаскивают список. |
| `crates/neko-control/src/app.rs` | `load_runtime_specs` читает endpoint со **хранимого** спека **до** подмены на bridged loopback-SOCKS и возвращает `LoadedRuntimeSpecs { specs, tun_route_exclude_endpoints }`. |

### 3.1 Ключевое ограничение

Endpoint **нельзя** вывести из спека плана: к моменту компиляции спек узла — это уже bridged
loopback-SOCKS (`ADR-0117`). Поэтому читаем до подмены и возвращаем рядом, а не прячем в поле —
вход компилятора остаётся чистой функцией от того, что передал вызывающий.

### 3.2 Почему не «исключить всё, что план набирает»

У обычного узла адрес набора — удалённый сервер, и он **обязан** идти через TUN. Исключив его, мы
тихо разжахватили бы ровно тот трафик, ради которого пользователь включил TUN.

## 4. Ворота

| Команда | Результат |
|---|---|
| `cargo fmt --all -- --check` | passed |
| `cargo check --workspace --all-targets --locked` | passed, без предупреждений |
| `cargo check --workspace --all-targets --all-features --locked` | passed |
| `cargo check -p neko-control --no-default-features --all-targets --locked` | passed (ветка `cfg(not(feature = "warp"))`) |
| `cargo test --workspace --locked --no-fail-fast` | A/B тёплый: **HEAD 1130/4/2 → с правкой 1132/4/2**, дельта **+2 passed / +0 failed**. Четыре падения — средовые (песочница не даёт `/bin/ps`): 2 × `neko-platform::identity`, 2 × `neko-runtime::warp::engine`. |
| `cargo clippy --workspace --all-targets --all-features --locked` | **395 предупреждающих строк и на HEAD, и с правкой; множества сообщений идентичны** (сравнение множеств, не числа: число само по себе врёт). |
| `python3 scripts/verify-static.py` | **186 passed / 0 failed / 1 warned** (warn — про кэши сборки). |

**Мутационная проверка невакуумности:** подстановка `&[]` вместо списка endpoints роняет
`the_tun_keeps_the_plans_tunnel_endpoints_out_of_its_route` на строке про `/32` и `/128`.

### 4.1 Ловушка этого проекта, повторённая дважды

`grep` в BSD не понимает `\|` — `grep -c "^warning\|^error"` вернул `0` вместо 395 и выглядел как
успех. Считать только через `grep -E`, а лучше сравнивать **множества** сообщений.

## 5. Открытый вопрос (зафиксирован, не объяснён)

Мейнтейнер наблюдал, что AUX-сайдкар WARP (SOCKS 2081) работает **одновременно** с поднятым TUN.
Транспорт этого сайдкара захватывается тем же правилом, что и в плече B, — по механизму выше он
тоже должен ломаться. В скрипте не воспроизведено (скрипт гоняет живой Primary как выход).
Решение от этого не зависит: исключение закрывает **все** WARP-узлы плана, независимо от роли.

## 6. Что осталось за итерацией

Следующие два дефекта мейнтейнера (зависание на 5 секунд при первом запуске; медленное и
блокирующее переключение WGx) — расследуются после сдачи этой правки.
