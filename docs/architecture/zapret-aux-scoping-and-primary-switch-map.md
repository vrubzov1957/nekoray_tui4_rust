# Карта местности: скоуп zapret на AUX SOCKS и переключение Primary без сброса AUX

Статус: исследование завершено 2026-09-28. Это **карта для старта разработки**, а не план и не ADR:
внутри явно помечено, что проверено в коде, что вычитано в апстримах и что ещё надо верифицировать на
живой машине.

Две задачи из запроса, одна карта:

1. **§1 (Aspect 2)** — переключение primary VPN-сервера не должно сбрасывать AUX-серверы.
2. **§2 (Aspect 1)** — zapret должен реагировать **только** на трафик через AUX входящий SOCKS5-порт,
   а не на весь трафик машины; для macOS разобран `zapret-for-mac`, и поставлена цель «полная
   поддержка всех стратегий Flowseal, включая `general (ALT9).bat`» (§2, §3).

Чтение: §1 и §2 независимы, §3 — ограничения полной поддержки, §4 — порядок работ, §5 — реестр файлов.

---

## 0.0 Сверка с кодом (2026-09-28)

Карта проверена по дереву перед началом работ. **Результат: почти всё подтвердилось**; ниже — что
именно, и три поправки, которые меняют план.

**Подтверждено построчно** (номер строки проверен, расхождения ≤ 5 строк):

| Утверждение карты | Проверено |
|---|---|
| `connect_primary` строит `vec![one]` и теряет AUX | `neko-control/src/app.rs:1260`, `:1273` — **точно** |
| `toggle_aux` строит набор из `current.desired` (эталон) | `:1306-1309`; promotion `:1348-1363`/`:1379-1388`; лимит 16 `:1390` |
| `toggle_tun` безвреден (`vec![one]` только когда рантайма нет) | `:1449-1473` |
| `normalize` — только порядок и лимиты, AUX не восстанавливает | `neko-domain/src/runtime.rs:45-66` |
| `preserve_role_ports` спасает порты только существующих коннектов | `coordinator.rs:1424-1447` |
| `apply_slot`: `(None, Some(_)) → old.stop()` | `:1561-1566` |
| `compile_aux` → `Ok(None)` при `len() <= 1` | `singbox/compiler.rs:176-183` |
| AUX-инбаунды → свои outbound'ы, `final: direct` только для DNS | `compiler.rs:188-217` |
| Handbook §9.3 п.3 «replacing AUX set» | `implementation-foundation-handbook-v1.md:1183` |
| §9.4 AUX-семантика (promotion, 16, дубли) | `:1188-1206` |
| §25 правило 13 (плоскости независимы) | `:3197` |
| Linux-правило наше; скоупинга нет | `zapret/capture.rs:90-111` (ruleset), `:125-129` (rule) |
| macOS `TargetTable`/`<zmt>` есть в апстриме и не используется | `daemon.go:88-93` — дословно «stays empty on purpose» |
| `derived_platforms`: MACOS_DIVERT всегда, MACOS_PROXY по условию | `neko-domain/src/zapret.rs:800-809` |

**Три поправки, меняющие план:**

1. **Shift+Enter/Alt+Enter уже занят и ненадёжен.** `input.rs:29-33` отдаёт Shift+Enter и Alt+Enter под
   `Action::ToggleAux`; §9.4 это и предписывает. Хуже того, `input.rs:17-25` **уже задокументировал**,
   что модификатор на Enter в большинстве терминалов не доходит и приходит голый Enter — именно поэтому
   для модалок завели F2. Значит клавиша «сбросить всё» обязана быть **немодифицированной**; предложение
   «shift+enter» из запроса отклонено по этой причине, а не по вкусу. См. план исполнителя §1.3.
2. **«Сбросить всё» уже существует и уже висит на голом Enter** в одном случае: при
   `active_primary && effective_connection_count() == 1` TUI зовёт `stop_runtime()`
   (`neko-tui/src/app.rs:786-790`), а `stop_runtime` останавливает **всё**, включая zapret-плоскость и TUN
   (`neko-control/src/app.rs:1739` → `coordinator.rs:1758-1772`). То есть симптом пользователя в частом
   случае — это не только потеря AUX, а полный teardown. План обязан разделить «переключить» и «сбросить»
   именно здесь.
3. **Точка входа симптома — `:771-797`, а не `:777-794`**, и в ней **две** ветки, а не одна: `stop` и
   `connect_primary`. Обе надо пересмотреть (см. план §1.4).

**Добавлено к карте:** отдельный документ исполнителя
`docs/architecture/zapret-aux-scoping-implementation-plan.md` (задачи 1 и 2, по шагам) и исследование
`docs/architecture/zapret-linux-container-feasibility.md` (гипотеза Linux-контейнера). **Ключевой вывод
исследования, влияющий на порядок работ: контейнерная гипотеза и Задача 1 перекрываются** — если
выбирается контейнер/сеть-неймспейс, то host-side скоупинг Задачи 1 (uid/mark/daddr) становится
ненужным, потому что границей становится сам netns. Поэтому §4 «порядок работ» карты читать вместе с
§7 того исследования: Задача 2 независима и делается сразу, а Задача 1 расщепляется на «решение о
направлении» и «реализацию».

---

## 0. Резюме (то, что нужно знать до погружения)

| # | Факт | Где |
|---|---|---|
| 1 | AUX — это **отдельный процесс sing-box** со своим конфигом (не секция primary). Скоуп «по процессу» поэтому вообще возможен. | `singbox/compiler.rs:176` `compile_aux`, `slot(RuntimeSlot::Aux, …, privileged=false, …)` |
| 2 | Primary-переключение уничтожает AUX на **первом же шаге**, до координатора: `connections: vec![one]`. Координатор лишь честно исполняет план. | `neko-control/src/app.rs:1260` (`:1273` — `vec![one]`) |
| 3 | Контракт «replacing AUX set» записан в Base Handbook и **реализован буквально** — править надо контракт + код + тесты. | `implementation-foundation-handbook-v1.md:1183` (§9.3 п.3) |
| 4 | `toggle_aux` — готовый эталон: он начинает с `current.desired.connections`, а не с пустого списка. | `neko-control/src/app.rs:1306` |
| 5 | Скоупинга на трёх платформах **нет нигде** — только исключения (`user { > root }`, `<zmx>` exclude, mark `0x40000000`). Окно = порты, поэтому «весь трафик в портах окна». | `capture.rs:99-132`, `anchor.go:494-600`, `compiler.rs:1297-1303` |
| 6 | На Linux правило скоупинга **наше** (мы владеем nft-таблицей) → добавление `meta skuid`/`meta mark` — дешёвая правка. | `capture.rs:54-127` |
| 7 | На macOS правила рисует **апстрим**, а апстрим **качается готовым бинарём** (`ADR-0028: nothing is compiled`). Любой патч pf-правил = либо PR в `naladwepo/zapret-for-mac`, либо переключение на сборку из исходников (Go toolchain). | `upstream/zapret-for-mac.toml`, `ADR-0028` |
| 8 | Дешёвый рычаг на macOS уже существует в коде апстрима: `TargetTable`/`TargetPrefixes` → pf-таблица `<zmt>` (скоуп по адресам назначения). Демон его **намеренно не задаёт**. | `divert.go:233/598/606`, `cmd/zapretd/daemon.go:91` |
| 9 | Скоуп «только AUX» меняет **семантику матчинга**: на леге 1 SNI — это имя прокси-сервера, а не discord/youtube, поэтому hostlist-стратегии перестанут совпадать. Это продуктовый вопрос, не технический (§2.2). | — |
| 10 | `general (ALT9).bat` требует инъекции пакетов (`fake`, `--ip-id=zero`, fake-quic/discord/stun/unknown-udp) → на macOS годится **только `divert`-транспорт**; `proxy`-транспорт не покрывает. | `zapret-for-mac/docs/limits.md:55-72` |
| 11 | Разрыв покрытия: `general-alt13` есть в `.bat`-корпусе, но **нет опубликованного TOML** → его вывод не сверяется с эталоном (`BAT_ONLY`). | `zapret_toml_golden.rs:79,299,354` |
| 12 | Отдельный дефект, найденный при разборе: nfqws по умолчанию метит свои инжекты `0x40000000`, zapret-правила это исключают, **наше правило — нет**. | `capture.rs:127` vs README zapret (`--dpi-desync-fwmark`, default `0x40000000`) |

---

## 1. Aspect 2 — переключение Primary не должно сбрасывать AUX

### 1.1 Что происходит сейчас

```
TUI Action::SelectConnect (второй Enter на выбранной строке)
  crates/neko-tui/src/app.rs:777-794
      └ если это уже primary и он единственный → stop_runtime()
      └ иначе → client.connect_primary(id)                ← вот здесь
             POST /v1/runtime/connect → neko-api/server.rs:447
                 └ neko-control/src/app.rs:1260 connect_primary
                        desired.connections = vec![ RuntimeConnection{ primary: true } ]   (:1273)
                        → apply_runtime → coordinator::apply
```

В `coordinator::apply` (`coordinator.rs:1040-1130`):

1. `DesiredRuntime::normalize` (`neko-domain/src/runtime.rs:45-66`) — только чинит порядок (primary
   на индекс 0) и лимиты; **AUX-записи уже потеряны** к этому моменту, потому что их не было в `vec`.
2. `preserve_role_ports` (`coordinator.rs:1072`, `:1424-1443`) — сохраняет **порты** у тех коннектов,
   которые есть. Пустой список не спасает.
3. `compile_aux` (`singbox/compiler.rs:176-191`) возвращает `Ok(None)` при `connections.len() <= 1`.
4. `apply_slot(aux, plan.aux=None, …)` (`coordinator.rs:1269-1276`) попадает в ветку
   `(None, Some(_)) → old.stop()` (`coordinator.rs:1561-1566`) — **AUX-слот останавливается**.

Итого: первопричина — `connect_primary`, а координатор работает правильно относительно пришедшего плана.

### 1.2 Контракт, который надо изменить

* `docs/architecture/implementation-foundation-handbook-v1.md:1183` (§9.3, UX-контракт):
  *«otherwise → make it the only Primary SOCKS connection, **replacing AUX set**»*.
  Это «UX contract, not an incidental Go behavior» — код дословно его исполняет.
* Противоречащее правило — там же `:3197` (§25 правило 13): *«Three runtime planes: Primary, TUN and
  AUX are **independently planned/supervised**»*.
* Смежный контракт §9.4 (`:1188-1197`) про `+`/Shift+Enter: там AUX-семантика уже «не сбрасывательная»
  (promotion, лимит 16, запрет дублей) — это готовая модель поведения, которой должен следовать и §9.3.

Следовательно: **правится §9.3 п.3 (формулировка) + `connect_primary` + тесты**; §25 правило 13 не
меняется, оно на нашей стороне.

### 1.3 Эталон поведения уже есть: `toggle_aux`

`neko-control/src/app.rs:1295-1417`:

* `:1306-1309` — набор строится из `current.desired.connections` (а не с нуля);
* `:1344-1360` — при снятии Primary старый primary не выбрасывается, а **promote** выбирается
  `min_by_key(socks_port)`, а порт primary-роли переносится;
* `:1388-1392` — финальный цикл `conn.primary = index == 0` (инвариант, который держит `normalize`).

`toggle_tun` (`:1446-1478`) тоже безвреден: `vec![one]` он строит **только** в ветке
«runtime вообще не запущен».

### 1.4 Варианты исправления

| Вариант | Поведение | Цена |
|---|---|---|
| **A. Перенос (рекомендую)** — новый primary ставится на индекс 0, все прежние коннекты (включая бывший primary) остаются как AUX, `primary` пересчитывается | Ничего не теряется; бывший primary переезжает в AUX на свой порт, новый получает стабильный primary-порт | Маленькая правка в `connect_primary`; нужна защита от дублей (сервер уже есть в наборе → перемещение, а не вторая запись) |
| B. Перенос, но бывший primary **выбрасывается** | AUX-набор сохраняется, старый primary исчезает | Дешевле, но сюрприз для пользователя (исчезает активный SOCKS) |
| C. «Только если target ≠ текущий primary» — при повторном Enter на активном primary ничего не делать | Чинит главный симптом (повторный Enter не убивает AUX) | НЕ чинит реальное «переключение» на другой сервер |

Пороговые случаи, которые обязаны покрыть тесты:

1. cursor = текущий primary, AUX есть → ничего не должно упасть, AUX остаются (симптом пользователя);
2. cursor = **один из AUX** → promote в primary, бывший primary демотируется (вариант A), порты не едут;
3. cursor = новый сервер → primary-порт занимает он, AUX не трогаются;
4. лимит 16 (`runtime.rs:49`) и запрет дублей (§9.4) при promote;
5. `share_lan` и `socks_port` переживают пересборку (их читает `preserve_role_ports`, но не весь коннект);
6. `load_compatible_server` отклоняет сервер, несовместимый с профилем — до пересборки.

Смежное поведение, которое надо решить **сознательно** (решение зафиксировать в §9.3):

* падение primary **останавливает AUX** и чистит `applied.connections`
  (`coordinator.rs:1675-1701`); падение Xray-сайдкара — так же (`:1625-1650`);
* падение самого AUX оставляет primary живым, но выкидывает AUX-записи (`:1714-1719`).
  Первое — «аварийная деградация», второе — «потеря соседа»; для задачи «сброса быть не должно» это
  разные случаи, и их нельзя молча менять вместе с фиксом `connect_primary`.

### 1.5 Точки правок

| Файл | Что |
|---|---|
| `docs/architecture/implementation-foundation-handbook-v1.md:1183` | Переформулировать §9.3 п.3: «make it the Primary, **keeping the remaining connections as AUX**» + promotion-правило |
| `crates/neko-control/src/app.rs:1260-1291` | `connect_primary`: строить `connections` из `current.desired`/`current.applied`, а не `vec![one]` |
| `crates/neko-tui/src/app.rs:777-794` | Проверить, что `Action::SelectConnect` не имеет собственной логики сброса (сейчас нет — только выбор `stop`/`connect`) |
| тесты | `neko-control` интеграционный срез (`tests/zapret_slice.rs` — там только zapret; нужен новый/расширенный срез для runtime-коннектов), unit-тесты `normalize`/`preserve_role_ports` |
| `crates/neko-api/src/server.rs:119` (`POST /v1/runtime/connect`) | Контракт API не меняется, но семантика — в доку/описание |

---

## 2. Aspect 1 — zapret только для трафика через AUX SOCKS5

### 2.1 Топология потока: что реально видит ТСПУ

```
  приложение ──TCP/UDP──▶ 127.0.0.1:<aux socks_port>     ← inbound aux-socks-in-N (loopback,
                                    │                       мимо pf/nft-окна вообще)
                                    ▼
                      sing-box (слот Aux, отдельный процесс, unprivileged)
                                    │ outbound aux-proxy-N
                                    ▼
                    ═══ лег 1: клиент → endpoint прокси-сервера ═══   ← ЕДИНСТВЕННОЕ,
                                    │                                    что ТСПУ видит
                                    ▼                                    снаружи
                      прокси-сервер → discord/youtube        ← лег 2, идёт не с нашего хоста
```

Факты, из которых следует вся остальная часть §2:

* `compile_aux` (`singbox/compiler.rs:176-226`) делает `rules.push({inbound: aux-socks-in-N,
  outbound: aux-proxy-N})` — **весь** трафик AUX-инбаундов уходит на свой outbound, `final: direct`
  достижим только для служебного DNS (`dns final: local`, порт 53 — вне окна).
* Значит «трафик через AUX SOCKS» = пакеты **от aux-sing-box к endpoint'ам aux-сервера** (+ их DNS).
  Скоуп по uid/mark/process покрывает ровно этот набор; скоуп по адресу назначения — тоже.
* На macOS loopback-трафик вообще не виден движком: `pass quick on lo0 all` первым правилом
  (`anchor.go:501`, `:570`) и «входящий трафик не перехватывается» (`limits.md:43`).

### 2.2 Ключевой вопрос: что такое «трафик AUX» для матчинга стратегий

Это **не** техническая мелочь: три интента дают разную архитектуру.

| Интент | Что значит | Скоуп | Что будет с hostlist-стратегиями |
|---|---|---|---|
| **A. Не трогать чужой трафик машины** (устойчивость/приватность) | десинка применяется только к легу 1, остальное мимо | uid / mark / endpoint | не важно: задача — ограничить радиус, а не победить блокировку ресурса |
| **B. Защищать сам туннель** (чтобы прокси не резали) | десинка лега 1, матчи по endpoint'у | endpoint (ipset/hostlist прокси) | **нужна** endpoint-направленная политика: SNI на леге 1 = домен прокси, не `list-general.txt` |
| **C. Обходить блокировки приложений через AUX** | нужна десинка лега 2 | лег 2 не с нашего хоста → **невыполнимо как есть** | — |

Вариант C-2 (реально исполним и делает scoped-zapret полноценным): дать AUX-правилам возможность
выводить часть трафика в `direct` (сейчас `compile_aux` шлёт всё на outbound). Тогда часть потоков
идёт с нашего хоста напрямую, hostlist/ipset матчат **реальные** назначения, и ALT9 работает как в
Flowseal. Сегодня такого механизма в `compile_aux` нет — это фича, а не фикс.

**Решение по A/B/C нужно до написания кода** — от него зависит, чинить ли `compiler.rs` (специальную
«scoped»-стратегию), или достаточно менять только правила захвата.

### 2.3 Где живёт захват сегодня (три платформы)

**Linux — наше правило** (`crates/neko-runtime/src/zapret/capture.rs`):

```
add table inet nekotui-zapret
add chain  inet nekotui-zapret output { type filter hook postrouting priority 99; }
add rule   inet nekotui-zapret output tcp dport { …окно… } queue num N bypass comment "…"
```

* `capture.rs:90-113` (`ruleset`), `:125-132` (`rule`), `OUTPUT_CHAIN="output"` (`:58`),
  `TABLE="nekotui-zapret"` (`:54`), teardown = `delete table` (`:119-122`).
* Скоупинга нет; тест `a_window_that_reaches_the_ephemeral_range_steers_our_own_replies`
  (`:485-527`) **специально запечатлел** отсутствие `skuid`/`ct state`/`sport` — документ `zapret-open-work.md §5.2`
  перечисляет опции и помечает их «none of them decided».
* Смежный дефект: zapret-правила вычитают `meta mark and 0x40000000 == 0`, потому что nfqws
  по умолчанию метит свои инжекты (`--dpi-desync-fwmark`, default `0x40000000`) — иначе возможны
  рекурсия/дедлок. Наше правило метку **не** проверяет.

**macOS — правила апстрима** (`/Users/user/Dev/zapret-for-mac/internal/netcfg/anchor.go`):

* `SteerOpts` (`:416-470`) / `LogDropOpts` (`:548-566`): окно портов (`TCPPorts/UDPPorts`),
  `ExcludeTable` (`<zmx>`, nozapret), `TargetTable` (`<zmt>`, **пусто**), `ExemptRoot`
  (`user { > root }` — только исключение), `Iface`, `BlockQUIC`.
* `SteerRules` (`:494-537`), `LogDropRules` (`:566-605`); итоговый вид:
  `pass out quick route-to (utun9 198.18.0.2) inet proto tcp from any to ! <zmx> port {80 443} user {> root} no state`
  `block out log (all, to pflog9) quick on en0 inet proto udp from any to ! <zmx> port {…} user {> root} no state`
* `destClause` (`:710-719`): если задан `TargetTable` — `to <zmt>`, иначе `! <zmx>`, иначе `any`.
  **Это уже готовый механизм destination-скоупинга.**
* Демон его не использует: `cmd/zapretd/daemon.go:82-97` —
  *«TargetTable stays empty on purpose: the steered set is the strategy's PORT window»*;
  `ExcludePrefixes` (ipset-exclude) при этом загружаются (`:105-130`).
* Пустой `TargetTable` → `TargetPrefixes` молча не заливаются: `divert.go:606-623` (`syncTable` выходит
  при пустом имени).
* Два транспорта: `divert` (полный паритет) и `proxy` (байтовые трюки) — `limits.md:47-72`.
* Наша интеграция: `neko-platform::zapret_daemon` (anchor `nekotui-zapret`, сокет
  `/var/run/nekotui-zapretd.sock`, plist `dev.nekotui.zapretd.plist`) — `zapret-bootstrap-z4.md:43`;
  клиент `neko-runtime::zapret::ctl` (`version/status/use/stop/caps`).

**Windows — окно внутри argv winws** (`compiler.rs:1297-1303`):

* `--wf-tcp=<csv>`, `--wf-udp=<csv>`; в `nfq/nfqws.c` они под `#ifdef __CYGWIN__`.
* Апстрим умеет больше: `--wf-raw-part=<filter>|@file`, `--wf-raw=<filter>` (полный язык WinDivert,
  лимит 16 Кб), `--wf-save=<file>` для отладки, `--wf-iface`, `--wf-l3`, `--wf-filter-lan`
  (`zapret/docs/windows.md`).
* unix-специфичных `--uid/--user` в winws **нет** (там же).

### 2.4 Матрица механизмов скоупинга

Легенда: ✅ есть/дёшево, ⚠️ есть с условиями, ❌ нет, 🔍 требует верификации.

| Механизм | Linux | macOS | Windows | Цена / условия |
|---|---|---|---|---|
| **Окно портов** (сейчас) | ✅ `dport {…}` | ✅ `port {…}` | ✅ `--wf-tcp/--wf-udp` | Не разделяет потоки вообще; при включённом game-filter окно становится `1024-65535` = «всё» |
| **uid/skuid** | ✅ `meta skuid <uid>` (запечатлено в zapret: `nft … meta skuid != tpws`) | ⚠️ `user { == uid }` — **патч апстрима** (сейчас только `> root`); синтаксис `==` ожидаем валиден, 🔍 | ❌ (`--uid/--user` исключены из winws) | Нужен **отдельный uid** для aux sing-box: запуск через `sudo -n -u <user>`/LaunchDaemon — доп. привилегированный шаг |
| **socket mark** | ⚠️ nft `meta mark` + sing-box outbound `routing_mark` 🔍 (в 1.13) | ❌ (в pf нет соответствия mark'е сокета) | ❌ | Без привилегий; проверить поддержку в sing-box 1.13 и не пересечься с `0x40000000` (нужен свой бит, напр. `0x00010000`) |
| **process** | ❌ (netfilter не знает процесс; через cgroup v1 `net_cls` — хрупко) | ❌ | ⚠️ WinDivert `process.Name`/`process.Id` через `--wf-raw-part` 🔍 (доки reqrypt в сессии не открылись) | PID меняется при рестарте aux → пересборка winws либо rename-копия бинаря (`neko-aux-singbox.exe`) под стабильным именем |
| **destination (endpoint aux)** | ✅ `ip daddr {…}` | ✅ **механизм уже в апстриме**: `TargetTable`/`TargetPrefixes` → `<zmt>`; нужен флаг/поле в `zapretd`, т.е. патч или PR | ✅ `--wf-raw-part='ip.DstAddr == …'` | Нужен резолв endpoint'ов + обновление при смене сервера/DNS-ротации; если primary и aux используют один endpoint — не развести |
| **source interface / oifname** | ✅ `oifname` | ✅ `on <iface>` уже в `LogDropOpts.Iface` | ✅ `--wf-iface` | Не разделяет aux vs primary, если оба выходят одним ifc |
| **отдельный инстанс zapretd/winws/nfqws** | ⚠️ вторая очередь nft | ❌ `block out log quick` терминален + окно портов общее; два инстанса возможны только с **непересекающимися** окнами; свои anchor/state/flock уже поддерживаются (`instance.go:18`), pflog-слотов 23 (`pflog9..31`) | ⚠️ «можно, но не пересекайте фильтры» (`windows.md`) | Не даёт процесс-скоупа — только сдвигает порты; усложняет отладку |
| **proxy-tier / Mode A** | ⚠️ `tpws --socks` (TCP, только байтовые трюки; без UDP/fake) | ⚠️ транспорт `proxy` (`limits.md:47-51`) | ❌ (нет winws-аналога; WSL-tpws — крайний случай) | **Не покрывает ALT9** (fake, ip-id, UDP) → как основной путь не годится; в коде уже зарезервирован (`proxy.rs` — заглушка, `CapabilityTier::ProxyOnly`, §1 п.6/§2.2) |
| **отдельный uid + `user {==}`** (сводка по mac) | см. uid | ✅ самый честный | ❌ | Единственный mac-путь, который семантически равен «трафик этого процесса», но требует патча апстрима **и** привилегированного запуска aux |

Вывод по матрице: **единый кросс-платформенный механизм ровно один — destination (endpoint)**, и он
уже наполовину готов на macOS. **uid** — самый точный, но самый дорогой (патч апстрима + отдельный
uid). Windows придётся решать отдельно (`--wf-raw-part`).

### 2.5 Рекомендация по платформам

1. **Linux — поэтапно:**
   * сначала закрыть дефект `0x40000000` (без него любой mark-скоуп вообще не работает);
   * затем endpoint-скоуп (`ip daddr {…}`) как дешёвый общий знаменатель;
   * затем uid-скоуп (`meta skuid`) для семантики «только AUX», когда появится механизм запуска aux
     под отдельным uid.
2. **macOS — destination через `<zmt>` первым** (уже в коде апстрима, нужен путь подать
   `TargetPrefixes` из нашего `zapretd`-конфига/флага), параллельно **апстрим-PR на `user { == uid }`**
   в `SteerRules`/`LogDropRules` + отдельный uid для aux sing-box. Помнить ADR-0028: патч = либо PR,
   либо «сборка из исходников» — это осознанное изменение политики доверия, а не мелочь.
3. **Windows — `--wf-raw-part`** (endpoint, затем process) + правка `compiler.rs` (сейчас там только
   два флага).
4. Стратегию скоупа выбрать **после** решения вопроса §2.2 (A/B/C) — от него зависит, нужны ли
   endpoint-матчи или достаточно process-матча.

### 2.6 Механика: кто пересобирает скоуп при смене AUX

Запертая зависимость: по §25 правило 13 zapret-плоскость **не зависит** от Primary/TUN/AUX по
владению сокетом/портом (`zaprs-implementation-foundation-handbook-v1.md:842-845`), то есть сегодня
никто не сообщает координатору, что AUX изменился. Для скоупинга нужен явный триггер:

* источник истины — `DesiredRuntime.connections` (порты) + `ServerSpec` endpoint'ов (адреса);
* точка — `coordinator::apply`, после применения слотов: пересчитать capture-batch/`TargetPrefixes`
  и, если изменился, переустановить nft-таблицу / pf-таблицу / пересобрать argv winws;
* деградация: скоуп снимается тем же кодом, что и полное выключение (`ZapretStop` → `delete table` /
  flush anchor), чтобы «AUX пропал» не оставлял висящие правила на чужих адресах;
* отдельно решить: перезапускать ли сам raw-engine при смене окна (сейчас `prevalidate_changed` +
  `apply_slot` перезапускают слот только при смене `semantic_hash` — `coordinator.rs:1567`).

### 2.7 Открытые вопросы на верификацию

1. WinDivert 2.2: поддерживает ли фильтр `process.Name`/`process.Id` (и как это ложится в `--wf-raw-part`).
2. sing-box 1.13.21: наличие outbound-опции `routing_mark` (и `bind_interface`/`bind_addr4` как
   запасной вариант source-скоупа).
3. macOS pf: `user { == <uid> }` в filter-правиле (в апстриме используется `user { > root }` — `==`
   ожидаем валиден; проверить `man 5 pf.conf` + `pfctl -n -f -`).
4. macOS: можно ли получить `sudo -n -u <aux-user>` из уже существующего
   `authorize_macos_sudo` (`neko-platform/src/elevation.rs:368`), либо нужен отдельный LaunchDaemon.
5. Идентичность матчинга (§2.2): какая из стратегий A/B/C/C-2 вообще нужна продукту.
6. `meta mark` и `meta skuid` одновременно: совместимость с правилом `0x40000000` и с `bypass`.

---

## 3. Полная поддержка Flowseal-стратегий на macOS (включая ALT9)

### 3.1 Что уже есть

* **Модель платформ утверждает полный паритет**: `PlatformMask::MACOS_DIVERT` выставляется
  **каждой** стратегии безусловно, `MACOS_PROXY` — только когда профили не требуют инъекции
  (`neko-domain/src/zapret.rs:792-810`).
* Корпуса (всё закоммичено, сеть не нужна — `zapret_toml_golden.rs:1-45`):

  | Корпус | Источник | Файлов |
  |---|---|---|
  | `fixtures/zapret/bat` | Flowseal tag `1.10.3` | 22 `general*.bat` (+ `service.bat` в репо, в тест не входит) |
  | `fixtures/zapret/bat-parity` | Flowseal commit `3b6023c` | 21 (нет `general-alt13`) |
  | `fixtures/zapret/toml` | `naladwepo/zapret-for-mac` v0.2.0 (`strategies/*.toml`) | 22 (нет `general-alt13.toml`, есть `cloud-gaming.toml`) |

* `general (ALT9).bat` парсится (`neko-import/…/batconv.rs` поддерживает все его опции: `fake`,
  `hostfakesplit`, `--dpi-desync-fake-quic/discord/stun/unknown-udp`, `fooling=ts,md5sig`,
  `--ip-id=zero`, `--dpi-desync-any-protocol`, `--dpi-desync-cutoff`, `hostfakesplit-mod=host=`,
  `altorder`) и компилируется в `zapretd`-TOML.
* Три способа отказать задокументированы в `compiler.rs:57-70`: `Technique::Tamper`/`Unknown` —
  отказ в TOML, проходят в argv; `Block`/`TlsRec` — отказ в argv; мульти-значные fake — схлопываются
  с пометкой в `dropped`. Плюс `dropped`/`IncompatibleField` идут в `zaprctl caps` как
  `Unsupported`/`Degraded` (`zapret-for-mac/internal/strategy/load.go:122-165`).

### 3.2 Что требует ALT9 именно по технике

| Клауза ALT9 | Техника | `divert` | `proxy` |
|---|---|---|---|
| `--filter-udp=443 … --dpi-desync=fake --dpi-desync-fake-quic=…` | инъекция UDP-декой | ✅ | ❌ (UDP не видит) |
| `…discord,stun --dpi-desync-fake-discord/stun=ACTIVE_DISCORD_UDP.bin` | инъекция + правильный исходный порт/`ttl` | ✅ | ❌ |
| `--filter-tcp=443 --hostlist=list-google --ip-id=zero --dpi-desync=hostfakesplit` | правка `ip.id` | ✅ (BPF) | ❌ |
| `…--dpi-desync-fooling=ts,md5sig …` | правка опций TCP/чек-суммы | ✅ | ❌ (поля у ядра) |
| `--dpi-desync-fake,multisplit --dpi-desync-split-seqovl=681` (в ALT13) | снижение TCP seq | ✅ | ❌ |
| `--dpi-desync-any-protocol=1 --dpi-desync-cutoff=n4` | матчинг вне L7 | ✅ | ❌ (`Proto::Any`) |
| hostlist/ipset/`--new`/`cutoff` | userspace-матчинг | ✅ | ✅ |

**Вывод: «полная поддержка ALT9» = `divert`-транспорт** (и он же — единственный, кто закрывает
Discord-голос: `limits.md:74-84`). `proxy`-транспорт остаётся как degraded-вариант для стратегий без
инъекции (`ProxyOnly`, §1 п.6).

### 3.3 Честные пределы (зафиксировать в UI, не прятать)

Из `zapret-for-mac/docs/limits.md` — **не реализуемо на Darwin в принципе**:

* `--oob`/`--disoob` (BSD доставляет URG inline, ClientHello ломается);
* `synack`/`--synack-split` (входящее направление не перехватывается);
* `--wf-iface`/`--ssid-filter`/`--nlm-filter`;
* трафик процессов, запущенных от root (тот же `user { > root }`);
* `--ip-id` для UDP (`known-issues.md §3.4`), `--wssize` без деградации, `tlsrec`+удлиняющие tamper —
  только proxy-транспорт (`limits.md:130-135`).

Плюс наши ограничения продуктового плана: платформенные маски (`PlatformMask`) — это заявка
намерения, а доказательство — `zaprctl use` с `--force`-отказом и `caps`. Для честности UI нужно,
чтобы `Unsupported`/`Degraded` доезжал до TUI (сейчас `ctl.rs` умеет `caps`, см. `zapret-bootstrap-z4.md:44`).

### 3.4 Разрыв покрытия: `general-alt13`

* есть в `fixtures/zapret/bat`, **нет** в `fixtures/zapret/toml` и в `bat-parity`;
* `zapret_toml_golden.rs:79` держит `BAT_ONLY = "general-alt13"`, `:299` и `:335-338` — тесты его
  пропускают со словами «nothing to compare» (`:354`);
* следствие: вывод компилятора для ALT13 **никогда не сверялся с эталоном** — только то, что он
  парсится;
* как закрыть: (а) прогнать апстримовский `cmd/batconv` над `general (ALT13).bat` у себя и закоммитить
  результат как эталон (апстрим его не публикует — надо обосновать в тесте), либо (б) сверять с
  ближайшей по семантике опубликованной стратегией, либо (в) зафиксировать как осознанный gap;
  вариант (а) предпочтительнее, потому что ALT13 — именно та стратегия, которую заказчик назвал.

---

## 4. Порядок работ (быстрый старт)

> **Читать вместе с планом исполнителя.** Пошаговый план с решениями, правками по файлам и тестами —
> `zapret-aux-scoping-implementation-plan.md`; исследование гипотезы Linux-контейнера —
> `zapret-linux-container-feasibility.md`.
>
> **Решение о направлении принимается ДО Этапа 2.** Задача 1 (host-side скоупинг: uid/mark/daddr) и
> гипотеза контейнера/netns решают **одну и ту же** проблему двумя способами. Если выбирается
> структурный вариант (netns/контейнер), то Этап 2 и Этап 3 в части скоупинга **не нужны** — границей
> становится сам netns, а не правило. Этап 1 (Aspect 2) и дефект `0x40000000` от этого выбора **не
> зависят** и делаются сразу.

**Этап 0 — верификации (½–1 дня, без правок):** вопросы §2.7 (WinDivert process, sing-box
`routing_mark`, pf `user {==}`, `sudo -n -u`). От результатов зависит выбор механизма на Windows/mac.

**Этап 1 — Aspect 2 (изолированно, маленький PR):**
1. переписать §9.3 п.3 в Base Handbook (формулировка + promotion-правило + что делать при падении
   primary);
2. `connect_primary` → перенос существующего набора (вариант A, §1.4);
3. тесты на 6 пороговых случаев §1.4;
4. отдельно решить (не вмешивая в фикс) судьбу «падение primary убивает AUX» (`coordinator.rs:1675-1701`).

**Этап 2 — Linux-скоуп (наш код, быстро):**
1. дефект `0x40000000` → исключение mark в `capture.rs` (+ тест на слово в батче);
2. endpoint-скоуп в `ruleset()` (параметр `daddr`), триггер пересборки из `DesiredRuntime`
   (§2.6);
3. после решения §2.2 — uid-скоуп (`meta skuid`) + механизм запуска aux под отдельным uid.

**Этап 3 — macOS-скоуп:**
1. destination: подать `TargetPrefixes` в `zapretd` (сейчас пусто по `daemon.go:91`) — это правка
   апстрима → PR + версия/пин в `upstream/zapret-for-mac.toml`; параллельно — решение по ADR-0028;
2. uid: PR в `SteerRules`/`LogDropRules` (`user { == uid }`) + запуск aux sing-box под отдельным uid;
3. проверка на живой машине: `zaprctl probe` (10 стадий, `limits.md:109-112`), `pfctl -a
   nekotui-zapret -s`, сравнение sha256 `/etc/pf.conf`.

**Этап 4 — Windows-скоуп:** `--wf-raw-part` в `compiler.rs` (+ отладка через `--wf-save`),
верификация фильтра процесса.

**Этап 5 — полная поддержка Flowseal на macOS:** эталон для `general-alt13` (§3.4), прогон всех 22
стратегий через `zaprctl use` + `caps` на живой машине, сверка `Unsupported/Degraded` с таблицей
§3.3 и с `limits.md`.

Зависимости: этап 2 и 3 не блокируют этап 1; этап 5 зависит от этапов 3 (транспорт) и от решения
§2.2 (иначе тест на «работает» будет врать — стратегии не сработают из-за матчинга, а не из-за
транспорта).

---

## 5. Реестр файлов

**Наш репозиторий**

| Файл | Почему важен |
|---|---|
| `crates/neko-control/src/app.rs:1260,1295,1446` | `connect_primary` (баг), `toggle_aux` (эталон), `toggle_tun` |
| `crates/neko-tui/src/app.rs:777-794` | `Action::SelectConnect` — точка входа симптома |
| `crates/neko-domain/src/runtime.rs:45-66` | `normalize`, лимит 16, «primary = индекс 0» |
| `crates/neko-runtime/src/coordinator.rs:1040-1130,1269,1424,1554,1609-1740` | `apply`, `preserve_role_ports`, `apply_slot`, `detect_runtime_exit` |
| `crates/neko-runtime/src/singbox/compiler.rs:176-226` | `compile_aux` — отдельный процесс AUX, `final: direct` |
| `crates/neko-runtime/src/supervisor.rs:51-120` | запуск слотов; `plan.privileged` |
| `crates/neko-runtime/src/zapret/capture.rs:54-132,485-527` | nft-правило; тесты, запечатлевшие отсутствие скоупинга |
| `crates/neko-runtime/src/zapret/compiler.rs:1297-1303` | Windows: только `--wf-tcp/--wf-udp` |
| `crates/neko-runtime/src/zapret/proxy.rs` | заглушка Mode A (`ZapretEngineUnavailable`) |
| `crates/neko-domain/src/zapret.rs:60-120,786-810` | `PlatformMask`, `derived_platforms`, `proxy_transport_capable` |
| `crates/neko-runtime/tests/zapret_toml_golden.rs:79,275-350` | корпусты, `BAT_ONLY`, deviation-таблицы |
| `docs/architecture/implementation-foundation-handbook-v1.md:1183,3197` | §9.3 п.3 (править), §25 правило 13 |
| `docs/architecture/zapret-open-work.md:299-365` | §5.2 — предыдущая работа по скоупингу SOCKS, таблица опций |
| `docs/adr/ADR-0028-zapret-engine-acquisition.md` | движки только качаются, не собираются; Linux `nfqws` — **статический ELF** (это и делает контейнер дешёвым) |
| `docs/architecture/zapret-aux-scoping-implementation-plan.md` | **план исполнителя** по обеим задачам: решения, правки по файлам, тесты, критерии приёмки |
| `docs/architecture/zapret-linux-container-feasibility.md` | **исследование** гипотезы Linux-контейнера: реализуемость, сравнение с зоопарком, перекрытие с Задачей 1 |
| `docs/architecture/zapret-container-router-handbook.md` | **хендбук реализации** контейнер-выхода: образ, пайплайн сборки, рецепты `zapret-ctr-*`, запуск, интеграция в nekotui |
| `docs/adr/ADR-0041-zapret-engine-is-a-linux-container-exit.md` | **принятое решение о направлении**: контейнер-выход основной, native-пути legacy |
| `docs/adr/ADR-0042-zapret-exits-are-aux-only-plural-and-protocol-free.md` | **форма трека** (второй раунд): выход только AUX, их несколько с независимыми стратегиями, протокола нет, образ под арку хоста → артефакты |
| `docs/architecture/zapret-bootstrap-z4.md:43-44` | mac-интеграция: anchor/сокет/`ctl` |
| `upstream/zapret-for-mac.toml`, `upstream/sing-box.toml` | пины: zapret-for-mac v0.2.0 (prebuilt arm64), sing-box 1.13.21 |

**Апстримы**

| Файл | Почему важен |
|---|---|
| `/Users/user/Dev/zapret-for-mac/internal/netcfg/anchor.go:416-605,710` | генерация pf-правил; `TargetTable`, `ExemptRoot`, `destClause` |
| `/Users/user/Dev/zapret-for-mac/internal/transport/divert/divert.go:233,598,606` | `<zmt>` + `TargetPrefixes` — готовый destination-скоуп |
| `/Users/user/Dev/zapret-for-mac/cmd/zapretd/daemon.go:82-130` | почему `<zmt>` пуст; exclude-списки |
| `/Users/user/Dev/zapret-for-mac/docs/limits.md` | таблица `divert` vs `proxy`, нереализуемое на Darwin |
| `/Users/user/Dev/zapret-for-mac/docs/known-issues.md`, `docs/parity.md` | побайтовый паритет, §3 «где мы приближаем nfqws» |
| `/Users/user/Dev/zapret-for-mac/cmd/zaprctl/commands.go:421-856` | `use --force`, `Unsupported`/`Degraded`, `notHonouredCell` |
| `/Users/user/Dev/zapret-discord-youtube/general (ALT9).bat`, `general (ALT13).bat` | эталоны стратегий |
| `bol-van/zapret` README/docs (в сессии собран в tool-output) | `--dpi-desync-fwmark`, nft/iptables-паттерны, `tpws --socks`, `--wf-*` |
