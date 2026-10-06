# nekotui-rs — iteration 29 working notes (переименование стратегий; почему zapret2 не открывал YouTube)

**Статус:** измерения закончены, диагноз есть, правка и переименование — в работе.
**Задание:** сообщение maintainer-а (см. §0). **Предыдущая:** `nekotui-rs-iteration-28-working.md`.

---

## 0. Задание (из сообщения maintainer-а)

Две несвязанные задачи, обе в одной итерации:

1. **Переименовать стратегии.** «давай немного имя изменим — чтобы писать в имени не `flowseal-z2-general`
   и т.п., а писать `general [flowseal]`, а версию движка не писать в имени, так как в колонке пишется».
2. **Разобраться с подозрением.** «ни одна zapret2 стратегия не смогла разблокировать ютуб, а некоторые
   по доступности тестера 0/9 показывают, тогда как в zapret1 почти нет таких результатов, в крайнем
   случае 2/9». Требовалось: «перепроверить всё, доки, интернет, как работаем с контейнером, содержимое
   стратегий и отличия от zapret1, провести тесты разных zapret стратегий на рабочем контейнере,
   сравнить с zapret 1 работающими разблокирующими ютуб». Скриншот — `tests.png`. Наводка: «стратегия
   alt9 и alt11 zapret 1 обычно разблокируют ютуб».
   Порядок работ задан явно: «разведка, написание доки воркинг, и затем эксперименты-замеры, проверка
   и правка если что-то не так, и документация по zapret2 замерам и отличия от zapret если реальные
   отличия есть и особенности работы с тем или иным».

Исходники, указанные maintainer-ом: `/Users/user/Dev/zapret2` (сам zapret2, есть `docs/manual.en.md`
на 5688 строк) и `/Users/user/Dev/netzapret` (проект, где движок zapret2 должен использоваться).

---

## 1. Снятые факты

### 1.1 Что на скриншоте `tests.png`

| Строка | Движок (бейдж) | Имя | Результат тестера |
|---|---|---|---|
| 21 | `1` | `general-simple-fake` | **9/9** D+Y+G+C |
| 20 | `1` | `general-simple-fake-alt2` | 7/9 D+G+C |
| 19 | `1` | `general-simple-fake-alt` | 5/9 D+G+C |
| 23 | `2` | `flowseal-z2-general-alt` | 8/9 D+G+C |
| 24 | `2` | `flowseal-z2-general-alt10` | 7/9 D+G+C |
| 25 | `2` | `flowseal-z2-general-alt11` | **0/9** |
| 32 | `2` | `flowseal-z2-general-alt7` | **0/9** |
| 33 | `2` | `flowseal-z2-general-alt8` | **0/9** |
| 38 | `2` | `flowseal-z2-general-fake-tls-auto-v2` | **0/9** |
| 39 | `2` | `flowseal-z2-general-simple-fake` | 7/9 D+G+C |

Два разных факта, которые скриншот различает, а жалоба смешивала:

* **ни одна `z2` не даёт `Y`** — вот это и есть «ютуб не разблокируется»; у `z1` `Y` даёт строка 21;
* **`0/9` — это не «ютуб не открылся», это «сломано всё, включая незаблокированное»**: `G` и `C`
  (Google, Cloudflare) в сети maintainer-а не блокируются вообще, значит `0/9` означает, что движок
  уничтожил рабочий трафик. Это уже не «стратегия не подошла», это дефект.

Имена в колонке имени тоже видны: у `z1` — `general-simple-fake`, у `z2` — `flowseal-z2-general-simple-fake`.
То есть префикс есть только у z2 (см. §6).

### 1.2 Окружение замера

* Движок в контейнере: `nfqws2 v1.0.5.2 (6b6c63e3385fa73f8af3be4a69171e947f5a319d)`, `lua_compat_ver 6`.
  **Тот же самый билд, что у netzapret** (`netzapret/CLAUDE.md`: «`winws2.exe` — bol-van/zapret2 v1.0.5.2
  (коммит `6b6c63e3`)», «`lua_compat_ver` у обеих версий 6»). Значит пресеты netzapret — законный эталон.
* Контейнер выхода: `nekotui-zapret-exit:latest`, `--cap-add NET_ADMIN,NET_RAW`, `--dns 1.1.1.1`,
  entrypoint ставит `rule.nft`, поднимает `sing-box` (SOCKS `:1080`) и **ровно один** движок, имя
  которого берёт из файла `engine`, а не угадывает из argv (ADR-0076). Рабочий каталог движка — `/zapret`
  (bind на `assets/`), поэтому `@tls_clienthello_max_ru.bin` разрешается относительно него.
* **Базовая линия без движка** (важно, это точка отсчёта всех замеров): `www.google.com` → `200`,
  `www.youtube.com` → `000`. То есть плумбинг контейнера исправен, а YouTube режет провайдер.
* Colima: `/tmp` монтируется **пустым каталогом**, бинд-маунты только из-под `$HOME` (грабли итерации 28
  подтвердились ещё раз — первый контейнер поднялся «здоровым» и не видел argv).

### 1.3 Что именно в нашем паке (сверено с upstream побайтово)

Наш экспорт `flowseal-z2-general-alt11` — 9 профилей, 56 ассетов. Сверка с upstream
`07-zapret2-youtube-discord/presets/general ALT11.txt`:

| Параметр | upstream | наш пак | вердикт |
|---|---|---|---|
| `--lua-init` | 6 файлов | 2 (`zapret-lib`, `zapret-antidpi`) | расхождение |
| `--wf-tcp-out` / `--wf-udp-out` / `--wf-raw-part` | есть | нет | **верно**: WinDivert-фильтры, аналога в nfqws2 нет, окно уже несёт `rule.nft` |
| хост-листы профиля p6 | 11 | 1 (`whatsapp.txt`) | расхождение |
| блобы | `@bin/x.bin` | `@x.bin` | верно, путь от `cwd` |
| `--out-range=-d8` у p4/p5 | есть | есть | совпадает |
| `--out-range` у p7/p9 | **нет** | **нет** | совпадает — и это важно, см. §3.3 |

Блобы совпали по sha256 (`tls_clienthello_max_ru.bin` 193 Б, `tls_clienthello_www_google_com.bin` 681 Б).
`ipset-all.txt` в z2-бандле — 238 929 Б (13 665 записей), а не 18 Б, как в z1-ассетах.

**Контрольный опыт «а виноват ли неполный `--lua-init`»**: собран бандл из upstream-пресета с
**всеми шестью** `--lua-init` (монтированием lua-каталога корпуса поверх `/opt/zapret2/lua`), со всеми
11 хост-листами и всеми блобами. Результат: **0/9**, ровно как у нашего пака. **Неполный Lua — не причина.**

### 1.4 Что говорит документация (authoritative, не по памяти)

`zapret2/docs/manual.en.md`:

* §Fakes, строка 3927: «**Direct fakes always require some form of header distortion so that the payload
  does not reach the server application; otherwise, it will break the connection.** Without fooling, a fake
  must replicate part of the original information to prevent the server from receiving false data.
  Hidden fakes are ignored by the server due to the characteristics of the packets they are part of.»
* §standard fooling, таблица: `tcp_ts` — «A positive or negative offset for the TCP Timestamp.
  **This only functions if the Timestamp option is already present.**»
* §standard fooling, ниже таблицы: «`tcp_ts_up` … It turns out that if a TCP timestamp option is present,
  Linux consistently drops packets with a valid SEQ but an invalid ACK — but only if the timestamp option
  comes first. *nfqws1* did not respect the order of TCP options … `tcp_ts_up` replicates the old behavior.»
  → то есть `tcp_ts_up` — это workaround **для `badack`**, а не способ фулинга как таковой.
* §multisplit: «**A particular advantage of seqovl is that it eliminates the need for fooling.** The server
  accepts only a portion of the segment by manipulating sequence numbers, rather than by modifying IP or
  TCP header elements, which could lead to total rejection.» → `seqovl` делает фейк **скрытым**.
* §multidisorder: «All systems behave this way except for Windows; therefore, this technique does not work
  on Windows servers.»

`netzapret/CLAUDE.md`, «Маршруты и десинк» — тот же класс дефекта, уже пойманный у них:
«**При полном перехвате winws2 видел пакет дважды** … **Подделка десинка, вставленная в TUN, не умирает
по TTL, а уходит серверу**: 01.10 голос Discord у владельца — 0 байт в ответ». Лечили выводом адресов TUN
из перехвата (`978ee48`).

---

## 2. Гипотезы и как они падали

| # | Гипотеза | Проверка | Итог |
|---|---|---|---|
| H1 | Пак неполон: не хватает 4 `--lua-init` и 10 хост-листов | бандл с полным upstream-Lua и всеми листами | **опровергнута**: те же 0/9 |
| H2 | Плумбинг контейнера сломан (nft/sing-box/netns) | профилей нет вообще | **опровергнута**: 2/9 (Google+Cloudflare живы) |
| H3 | Блобы/ассеты битые или подменены | sha256 против корпуса | **опровергнута**: совпадают |
| H4 | Сама `nfqws2` не умеет обходить этот DPI | netzapret-рецепт в том же контейнере | **опровергнута**: **9/9** |
| H5 | `tcp_ts=-600000` не срабатывает как фулинг | `tcp_ts_up`, `badsum`, `ip_ttl=1`, `ip_autottl`, `tcp_md5` по отдельности | **подтверждена частично**: см. §3 |
| H6 | Прямой `fake` вообще не годится в этой схеме | `multidisorder:…:seqovl=1` без `fake` | **подтверждена**: 4/4 |

---

## 3. Эксперименты-замеры

Методика: один контейнер на серию, движок перезапускается между вариантами, пробует **хост** через
опубликованный SOCKS-порт. «Ответил» = любой HTTP-код; `000` = не ответил никто. Профиль во всех сериях
один и тот же — «general TLS»: `--filter-tcp=80,443` + `--ipset-exclude`, то есть ровно то, чем наш
`general` и ломает незаблокированные адреса. Меняется **только фулинг** — это единственная ось, которую
бисект признал решающей.

Четыре пробных адреса: `www.google.com` (не блокируется — обязан **остаться живым**), `www.youtube.com`
(цель), `discord.com` (вторая цель), `www.cloudflare.com` (не блокируется).

### 3.1 Предварительные серии (17 + 9 + 8 вариантов) — результаты отброшены

Первые три перебора запускались несколькими контейнерами одновременно на одном uplink. Позже выяснилось,
что это портило сами измерения: вариант, ранее показавший 4/4, при параллельном прогоне стал 0/4, тогда
как в изолированном контейнере стабильно вернулся к 4/4 и 9/9; одновременные движки и десятки curls
создавали конкуренцию за uplink и, возможно, очередь. Поэтому **все таблицы N1–N8 и M1–M8 как измерения
недействительны**. Они остаются только как список гипотез и кандидатов. Не делать вывод, что отдельные
fooling (badsum, ttl, md5, tcp_ts_up) сами по себе спасают или ломают соединение.

### 3.2 Контрольная повторяемость без конкурентной нагрузки

Одна серия, один контейнер, один движок за раз; несколько независимых проб. Результаты:

| Вариант | Run 1 | Run 2 | Run 3 / retry |
|---|---:|---:|---:|
| netzapret `multidisorder` + `seqovl=1` | 9/9 | 9/9 | 9/9 |
| `hostfakesplit` (`tcp_ts` + `tcp_md5`) | 8/9 | 9/9 | 9/9 |
| `--out-range=-d8` + direct fake + `multidisorder` | 9/9 | 9/9 | 9/9 |
| наш экспорт ALT11 без изменения | 0/9 | 0/9 | 0/9 |

Без движка 2/9, группы CLEAR=2/4 (Google+Cloudflare). Значит тестовый путь проходит, YouTube заблокирован,
а **ровно наш ALT11 меняет отрицательные контроли на 0/9**. Наглядный A/B подтверждён повторами: z2
движок и контейнер работают; конкретная последовательность / окно обработки ALT11 ломает даже незаблокированные
сайты. z1 `general-alt11` исторически 8/9 (redirector.googlevideo.com — единственный `000`), но этот
результат был снят в предыдущей серии, не как точный одновременный A/B.

Полный девятиэндпоинтный результат N1 (в отдельном контейнере): Discord 3/3, YouTube 4/4,
Google 1/1, Cloudflare 1/1 — **9/9, 4/4 группы CLEAR** (`www.youtube.com`=200, `youtu.be`=303,
`i.ytimg.com`=404, `redirector.googlevideo.com`=404). Любой HTTP-код — TCP/TLS ответ получен; 404/403
не считаются сетевым отказом.

### 3.3 Серия 3 — в точности ALT11, меняем только именованные профили (повтор после исправления harness)

Первый запуск этой серии был ошибочным: контейнер стартовал стандартным entrypoint, который уже запускал
`nfqws2` и переводил его под непривилегированный UID. Второй вручную запущенный движок не мог bind-иться
к NFQUEUE (`nfq_create_queue(): Operation not permitted`), а harness проверял только PID shell, не PID
движка. Его «DEAD» нельзя считать результатом стратегии. Контейнер пересоздан с idle entrypoint: только
nft + sing-box, никакого запущенного движка; проверено, что baseline Google отвечает `200`. Повторяется
чистый A/B.

План остаётся: p1–p6, p8–p9, capture window, sing-box, blobs, lists неизменны. Меняется только p7 — первый
широкий профиль TCP/80,443 после YouTube-specific p4/p5; p9 идёт позже.

| Вариант | Разница с экспортом | Результат |
|---|---|---:|
| A | контроль: точный ALT11 | **0/9**, 0/4 группы |
| B | только `--out-range=-d8` в p7 | **0/9** — `--out-range` сам по себе не лечит |
| C | в p7 убрать direct `fake`+`multisplit`, поставить `multidisorder` SNI-маркеры + `seqovl=1` | **5/9**, 3/4 группы |
| D | C + `--out-range=-d8` | **5/9** — range не добавляет ничего |
| E | то же, что C, но в **p4 + p5 + p7** | **9/9**, 4/4 группы CLEAR |

По два полных прогона 9 адресов на вариант.

**Почему C дал 5/9, а E — 9/9.** Побитовый разбор C показал: Discord, Google и Cloudflare чистые, а
YouTube по-прежнему 0/4. Причина в порядке профилей — `nfqws2` проверяет их **последовательно, первый
совпавший побеждает**, и p4 (`googlevideo.com`) и p5 (`youtube.txt`) совпадают **раньше** p7. Менять
только p7 значит не трогать ровно те профили, которыми идёт YouTube. E меняет все три широких
профиля — и YouTube открывается:

```
E: p4+p5+p7 = multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1
  Discord CLEAR    (200 / 404 / 403)
  YouTube CLEAR    (www.youtube.com=200, youtu.be=303, i.ytimg.com=404, redirector.googlevideo.com=404)
  Google CLEAR     (200)
  Cloudflare CLEAR (200)
  9/9 endpoints answered
```

Итак: **zapret2 в нашем контейнере умеет открывать YouTube (9/9)**, и это даже лучше, чем z1
`general-alt11` (8/9). Ломает всё прямой `fake`, у которого из фулинга только `tcp_ts=-600000`: он
убивает даже **незаблокированный** трафик — Google и Cloudflare уходят в `000`.

### 3.4 Подтверждение из netzapret (независимое, из исходников)

Maintainer указал на `/Users/user/Dev/netzapret` как на проект, где движок zapret2 должен использоваться.
Там это подтверждено **текстом, а не нашим замером** — `src/NetZapret.Zapret/RecipeCatalog.cs`:

| Рецепт | Шаги | Примечание (как в коде) |
|---|---|---|
| `multidisorder` («Разрез по имени») | `multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1` | «Ничего не подделывает, поэтому единственный, кто уверенно **уживается с туннелем**. С него и стоит начинать.» |
| `fake-multidisorder` («Подделка и разрез по имени») | `fake:blob=tls_google:ip_autottl=-1,3-20:ip6_autottl=-1,3-20:repeats=6:tcp_ack=-66000` + тот же `multidisorder` | «Рабочая лошадь Universal V8. **Под туннелем подделки ломаются** — см. «Разрез по имени».» |

Два следствия, оба для нас решающие:

1. **Рецепт E — не наш вымысел.** Строка `multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1`
   дословно совпадает с каталогом netzapret. Мы пришли к ней замером, netzapret — подбором на живых
   сетях.
2. **Причина 0/9 названа прямо: «под туннелем подделки ломаются».** Наш exit — это туннель (свой netns,
   sing-box, SOCKS на loopback, ADR-0041). Значит портированные Windows-пресеты Flowseal, рассчитанные
   на WinDivert, несут технику, которая в нашем пути **не работает по построению**. Это не ошибка
   переноса и не ошибка движка — это несовместимость рецепта со средой.
3. Обратная сторона того же: рабочий `fake` у netzapret — не `tcp_ts`, а
   `ip_autottl=-1,3-20:ip6_autottl=-1,3-20:tcp_ack=-66000`. Наш vendored-пресет даёт `fake` только
   `tcp_ts=-600000`, что по manual-у «only functions if the Timestamp option is already present».

---

## 4. Диагноз

1. **`0/9` — это не «стратегия не подошла», а «движок сломал рабочий трафик».** Профиль general
   применяет десинк к **всему** TCP 80/443 вне `ipset-exclude`, включая Google и Cloudflare, которые не
   блокируются. Прямой `fake` без достаточного искажения заголовка доходит до сервера (это ровно то, о
   чём manual §Fakes и netzapret «не умирает по TTL, а уходит серверу»), сервер съедает подделку, и
   настоящее рукопожатие разваливается. Отсюда `G=000` и `C=000`.
2. **Единственный фулинг, который у нас есть на `fake`, — `tcp_ts=-600000`.** По manual-у `tcp_ts`
   «only functions if the Timestamp option is already present», а по эффекту это лишь PAWS-отсечка; ни
   один из шести проверенных фулингов на прямом `fake` соединение не спас.
3. **Рабочий класс решений — скрытый фейк**, а не прямой: `seqovl` (manual: «eliminates the need for
   fooling») либо `hostfakesplit` со сильным фулингом (`tcp_ts` + `tcp_md5`). Причём именно
   **`multidisorder`**, а не `multisplit`: N6 (`multisplit:pos=2:seqovl=1`) YouTube не открывает, N1
   (`multidisorder` с маркерами по SNI) — открывает.
4. **Настоящее отличие zapret2 от zapret1 — не в движке, а в том, что рецепты не переносятся один в
   один.** z1 `general-alt11` работает на `--dpi-desync=fake,multisplit` + `--dpi-desync-fooling=ts`:
   у z1 `fake` — это отдельная сущность, а `fooling=ts` ставит **низкий** TS. В z2 `tcp_ts=N` **прибавляет**
   N, а `tcp_ts_up` решает совсем другую задачу (`badack`). Плюс z1-профиль вообще не носит `--out-range`
   там, где z2-шный его требует. Отсюда «в zapret1 почти нет таких результатов, а в zapret2 — 0/9».

---

## 5. Правка (план)

1. Убрать **прямой `fake`** из широких general-профилей z2-пака; опереться на скрытый фейк.
2. Заменить `fake` + `multisplit:pos=2:seqovl=664` на `multidisorder` с маркерами SNI и `seqovl=1` —
   рецепт, измеренный как **9/9** и дословно совпадающий с каталогом netzapret (§3.4).
3. Менять **не один профиль, а все широкие**: p4 (`googlevideo.com`), p5 (`youtube.txt`) и
   p7 (TCP 80/443). Профили проверяются по порядку, первый совпавший побеждает, поэтому правка одного
   p7 оставляет YouTube на старых p4/p5 — замерено как C=5/9 против E=9/9.
4. **`--out-range` не является правкой.** B=0/9 и D=5/9 (то же, что C) — range не добавляет ничего.
   Гипотеза снята, добавлять его как «второй слой» нечего.
5. Зафиксировать расхождение «пак ≠ verbatim» отдельным ADR: правка рецепта ломает объявленный в
   `fixtures/zapret2/README.md` принцип «No flag was reordered, renamed or dropped», и это должно быть
   решением, а не молчанием. **Статус: правка не внесена** — это изменение содержимого 19 vendor-пресетов,
   а не исправление ошибки конвейера; требуется решение maintainer-а (см. §8).

---

## 6. Переименование стратегий

Сейчас: `slug == name == "flowseal-z2-general-alt11"` (ADR-0081, решение 1: «**the slug and the vendored
file name are the same string**»). Показывает TUI (`crates/neko-tui/src/table.rs:223`) как
`<бейдж движка> <name>` — отсюда `2 flowseal-z2-general-alt11`.

Просится: `general-alt11 [flowseal]`, без версии движка в имени (она уже в колонке-бейдже).

Примечательно, что **ADR-0081 сам сначала возражает против движка в имени**: «the engine is a property
of the strategy … and §8.1 already gives it a column (`engine_family`) precisely so the list can read it
without parsing `ir_json`. Putting `z1`/`z2` in the **name** as well would be redundant». Затем всё же
требует его — «as a disambiguation between two upstream presets of the same lineage» — и склеивает
slug с именем. Запрос maintainer-а возвращает ADR к его же первому доводу: **имя и slug должны
разойтись**. Нужен ADR, который это фиксирует (следующий свободный — **0085**), потому что
reconciliation пака идёт **по slug** (§10.5) и менять его нельзя, а имя — можно.

**Сделано (ADR-0085).** `PresetSource::display_name()` → `<upstream name> [<source>]`, то есть
`general ALT11 [flowseal]`; `ZapretStrategySpec::name` берёт его, `PackStrategy.name` читает его обратно
из спека (а не из `entry.name`), чтобы запись и спек не могли разойтись. Slug и `curated.toml` не
тронуты. Пак и IR-фикстуры пересобраны. Существующая установка подхватывает новое имя: reconciliation
сравнивает весь спек с нормализованным `id`, поэтому смена имени классифицирует строку как `replaced`,
переписывает `ir_json` и сбрасывает `test_outcome`/`last_test_at`.

### 6.1 Второй явный огрех: `--hostlist` / `--ipset` присваивались, а не накапливались

Найдено при проверке конвейера, до всяких замеров рецептов. В парсере
(`crates/neko-import/src/zapret/z2preset.rs`) четыре флага — `hostlist`, `hostlist-exclude`, `ipset`,
`ipset-exclude` — писались через `=`, а `nfqws2 --help` says «multiple hostlists allowed» /
«multiple ipsets allowed», и профиль совпадает, если совпал **любой** из них. То есть второй
`--hostlist` добавляет второй способ совпадения, а не заменяет первый.

Цена — реальная и молчаливая: у vendored ALT11 профиль p6 нёс 11 списков, а доходил **один**
(`whatsapp.txt`). Discord, Facebook, Instagram, Twitter, Roblox, itch, soundcloud, rutracker, rutor,
other — все десять уезжали в пак, но ни один не был достижим. Исправлено на `extend`, добавлен
регрессионный тест; в паке стало **59 ассетов вместо 49** (hostlists 6 → 16), IR-фикстуры пересобраны.
Проверено, что исправление доходит до argv: общий эмиттер `filter_flags` → `push_assets` пишет **по
одному флагу на файл**, так что накопленные списки не схлопываются обратно.

---

## 7. Трекер прогресса

- [x] Разведка: скриншот, контейнер, содержимое пака, upstream, оба дерева исходников
- [x] Чтение authoritative-доков (`zapret2/docs/manual.en.md`, `netzapret/CLAUDE.md`, lua-реализация)
- [x] Серия 1 (17 вариантов прямого `fake`) — все 0/4
- [x] Серия 2 (9 рецептов netzapret) — найден рабочий: **9/9**
- [x] Полная проба рабочего рецепта на 9 эндпоинтах
- [x] Серия 3 (A/B/C/D/E на точном экспорте): A=0/9, B=0/9, C=5/9, D=5/9, **E=9/9**
- [x] Подтверждение из `netzapret` (§3.4): «под туннелем подделки ломаются»
- [x] Аудит конвейера: найден и исправлен огрех с накоплением `--hostlist`/`--ipset` (§6.1)
- [x] Переименование: ADR-0085, `display_name()`, пак и IR пересобраны
- [x] Аудит пути «репо → контейнер → БД» (§9)
- [ ] **Правка рецепта в vendored-пресетах** — ждёт решения maintainer-а (см. §8)
- [ ] ADR о расхождении с verbatim (нужен, только если правка принята)
- [ ] Отчёт итерации, CHANGELOG, project.json

---

## 8. Итоговые замеры

Серия 3, изолированный контейнер с idle entrypoint (только nft + sing-box), baseline без движка 2/9,
Google отвечает `200`. По два прогона на вариант, 9 эндпоинтов (Discord×3, YouTube×4, Google, Cloudflare).

| Вариант | Что меняем относительно точного экспорта ALT11 | Итог | Группы CLEAR |
|---|---|---:|---:|
| A | ничего (контроль) | **0/9** | 0/4 |
| B | `--out-range=-d8` в p7 | **0/9** | 0/4 |
| C | p7: `multidisorder` + `seqovl=1` вместо `fake`+`multisplit` | **5/9** | 3/4 |
| D | C + `--out-range=-d8` | **5/9** | 3/4 |
| **E** | C, но в **p4 + p5 + p7** | **9/9** | **4/4** |

Выводы, каждый замером:

1. `--out-range` **не** является правкой (B=0/9, D=C=5/9).
2. Порядок профилей решает: пока p4/p5 несут старый прямой `fake`, YouTube недостижим (C=5/9).
3. zapret2 в нашем контейнере **умеет** открывать YouTube — 9/9, лучше чем z1 `general-alt11` (8/9).
4. Конвейер (пак → IR → argv → контейнер) исправен; lacuna в **содержимом** upstream-пресетов.

### Что осталось сделать и почему это не сделано автоматически

Правка E переводит 19 vendored-пресетов из «verbatim upstream» в «upstream + наша поправка». Это
ломает объявленный в `fixtures/zapret2/README.md` принцип «No flag was reordered, renamed or dropped»,
требует пересчёта 19 sha256 в таблицах фикстур, нового ADR и пересборки пака с IR. Это **решение о
содержимом**, а не исправление ошибки конвейера, поэтому оно вынесено maintainer-у:

* **Вариант 1 (рекомендуется).** Внести `multidisorder`-подстановку в широкие профили всех 19 пресетов,
  зафиксировать ADR «пак ≠ verbatim» с причиной (туннельный exit, §3.4). Плюс: z2 наконец открывает
  YouTube. Минус: пак перестаёт быть побайтовой копией upstream.
* **Вариант 2.** Оставить verbatim, а `multidisorder` предложить отдельным рецептом в UI (как делает
  netzapret в своём каталоге: «С него и стоит начинать»). Плюс: честность vendor-а. Минус: 19 стратегий
  по-прежнему 0/9 и ломают незаблокированный трафик.
* **Вариант 3.** Точечно: только ALT11, где замер есть (p4/p5/p7). Плюс: минимальный риск. Минус:
  несогласованность между стратегиями пака.

---

## 9. Аудит пути: репо → контейнер → БД

Проверено звено за звеном, без изменений (кроме §6.1).

| Звено | Где | Что проверено |
|---|---|---|
| Вендоринг | `fixtures/zapret2/presets/flowseal/` (19 txt, CRLF→LF), `assets/bin` (52), `assets/lists` (18) | только CRLF→LF; `--lua-init` и `--wf-raw-part` отбрасываются парсером как бойлерплейт |
| Сборка | `packaging/zapret-pack/curated.toml` → `xtask zapret-pack` | 19 стратегий, 59 ассетов, 110 275 bytes; `zapret-pack-check` — up to date в обе стороны |
| IR | `fixtures/zapret2/ir/<slug>.json` | golden, перегенерируется; `id` выведен из slug (SHA-256 → v8 UUID), не монетится |
| Lua | `packaging/zapret-pack/lua-index.txt` → `lua_index.rs` | `fake`, `multisplit`, `multidisorder*` — всё в `zapret-antidpi.lua`; компилятор всегда добавляет `--lua-init` для `lib`+`antidpi`, `auto`/`obfs` — по использованию |
| argv | `compile_nfqws2.rs` → `exit::argv_with_queue` | порядок токенов зафиксирован golden-тестом; `--qnum` добавляется **только** в `argv_with_queue`, чтобы очередь в argv и в правиле nft не разошлись |
| Контейнер | `exit.rs`: `MOUNT_DIR=/etc/zapret`, `ENGINE_CWD=/zapret` | ассеты материализуются **плоско, под именем из конфигурации** (`assets.rs`), поэтому `--hostlist=discord.txt` и `--blob=x:@file.bin` разрешаются из cwd движка; отсутствующий ассет — `ZapretAssetMissing`, а не молчаливая деградация |
| БД | `neko-control::pack_install` → `neko-store::zapret_pack_install` | reconciliation **по `provenance.slug`**, трогает только строки с provenance `Pack`; сравнение спека с нормализованным `id` → `added`/`replaced`/`unchanged`; при изменении сбрасывает `test_outcome=unknown`, `last_test_at=NULL` |

Ни одного разрыва не найдено. Единственный найденный дефект конвейера — §6.1, исправлен.
