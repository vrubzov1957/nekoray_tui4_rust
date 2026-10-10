# NekoTUI — Implementation Chain Handbook v1

**Статус:** проект на утверждение. После утверждения документ становится архитектурной конституцией для bootstrap и последующей разработки цепного режима (chain).

**База:** `nekotui.zip` (workspace 0.1.2, ADR-0001…0123), `nekotui-chain-research-v3.md` (направление принято, этот документ его не переписывает, а переводит в исполнимые решения), `idea.md` (желаемое поведение заказчика).

**Связанные документы:** `docs/architecture/implementation-foundation-handbook-v1.md` — базовая конституция проекта. Этот документ её расширяет для chain и не отменяет. `docs/upstream-pinning.md`, `docs/release.md`, `docs/adr/`.

**Назначение.** Следующая LLM или разработчик должен реализовать chain по этому документу, не проектируя систему заново. Там, где research оставлял выбор, здесь выбран один вариант и записана цена. Если этот документ противоречит принятому ADR, побеждает ADR, а документ исправляется отдельным изменением, а не обходится в коде.

---

## 0. Как пользоваться

Читать в таком порядке: раздел 1 (зафиксированные решения), раздел 4 (контракты и состояния), раздел 7 (UI), раздел 8 (операции и ошибки), раздел 3 (порядок работ). Остальное справочно, но его правила обязательны.

Слова «должен» и «нельзя» означают обязательность. Отклонение от раздела 16 требует ADR.

Chain встраивается в механизмы, которые уже есть в проекте: primary и пул AUX (ADR-0047, ADR-0059, ADR-0064), семантика Enter (ADR-0043), сайдкар WARP на узел (ADR-0118), подтверждения и поколения (ADR-0039, ADR-0121), редакция секретов (`warp/redact.rs`, ADR-0078), пины (ADR-0123). Chain не вводит новых типов процессов, новых подсистем, новых библиотек и новых таблиц. Единственное персистентное изменение — одна колонка в существующей таблице результатов замеров.

---

## 1. Зафиксированные решения

Каждое решение ниже действует, пока не отменено ADR. Колонка «цена» — то, что мы осознанно отдаём.

| ID | Решение | Цена |
|---|---|---|
| CD-01 | Chain-режим — это план (intent). Он хранится только в памяти runtime-актора как `DesiredRuntime.chain: Option<ChainSession>`; `Some` означает intent = on. Ничего не пишется в SQLite и конфиг. При старте приложения chain выключен. | Нет памяти между запусками. Зато нет устаревшего плана. |
| CD-02 | Фактическое состояние (`AppliedRuntime.chain`) отделено от плана и выставляется только при успешном apply. UI показывает оба состояния, когда они расходятся. | Два поля вместо одного. Соответствует ADR-0037. |
| CD-03 | Топология: каждый aux остаётся отдельным процессом sing-box. Его proxy-outbound получает `detour: "chain-hop"`, а `chain-hop` — это socks-outbound на loopback-вход `chain-in` primary. | Один лишний процесс и один loopback-хоп. Зато изменения aux не перезапускают primary. |
| CD-04 | WGx-aux (WARP через Xray-сайдкар): хоп ставится внутрь конфига сайдкара через `streamSettings.sockopt.dialerProxy: "chain-hop"`. Detour на стороне aux для WG не используется, потому что UDP сайдкара его обходит. | Нужно слияние с `finalmask` (P0.4). Включение зависит от гейта S3. |
| CD-05 | `chain-in` — socks-inbound primary на `127.0.0.1`. Никогда не на LAN, даже при `share_lan`. Порт берётся из диапазона `20000…32767` по bind-пробе. Логин `chain`, пароль — 32 байта криптографического генератора на сессию. Порт и пароль фиксированы на всё время intent = on. | Порт может занять чужой процесс: тогда повтор, затем `PortBusy`. Без пароля любой локальный процесс мог бы пользоваться primary. |
| CD-06 | Правило `inbound: ["chain-in"] → outbound: "proxy"` стоит первым в `route.rules`. При chain = off в конфиге primary нет ни inbound, ни правила, и конфиг остаётся байт-в-байт прежним. | Конфиг primary меняется при включении и выключении chain. |
| CD-07 | Включение chain, выключение chain и смена primary в chain перезапускают primary тем же механизмом, что уже принят для TUN. Факт перезапуска озвучен в модалках M-2 и M-4. | Текущие соединения primary обрываются. Q-03 закрыт в пользу перезапуска. |
| CD-08 | В chain-конфигах aux и тестов у proxy-outbound удаляется ключ `domain_resolver`. Значение не меняется, ключ удаляется. Non-chain конфиги не трогаются, включая существующую DNS-утечку (R5). | Утечка в обычном режиме остаётся до отдельной задачи после релиза. |
| CD-09 | `epoch` — счётчик перезапусков primary в chain. Растёт при каждом (пере)запуске chain-in. WGx-сайдкары ключуются по `(node, epoch)` и перезапускаются при смене epoch. Конфиг aux от epoch не зависит. | Сайдкары перезапускаются после каждого перезапуска primary, это секунды. Зато нет висящего UDP-потока через мёртвый хоп. |
| CD-10 | Сайдкар WGx при перезапуске сначала пытается занять свой прежний порт. Если порт занят, берёт новый, и план aux пересобирается штатным apply. | Небольшое усложнение сайдкара. В норме aux не перезапускаются. |
| CD-11 | `ChainSupport` — чистая функция от `ServerSpec` в `neko-domain`, таблица в разделе 4.5. Политика: разрешено по умолчанию, запрещено только известно неработающее. Mu и Xray-required — `Unsupported`. Hy2 и TUIC — `Warned`. | Таблицу поддерживают вручную. Это и есть аварийный выключатель (CD-20). |
| CD-12 | Fail-closed. Aux или замер, которому нужна цепочка, без applied chain не идут напрямую ни в одном пути. Ошибка `ChainRequiresPrimary`. | Пользователь видит отказ, а не «работает напрямую». |
| CD-13 | Zapret. Включение chain останавливает все zapret-exit. Подключение zapret при chain = on показывает M-6 и подключает zapret напрямую. Через `chain-in` zapret не ходит никогда в этом релизе. | Zapret и chain не сочетаются. Это совпадает с idea.md. |
| CD-14 | Результат замера пишется в существующее поле строки сервера. Добавляется одна колонка `measured_via_chain` (миграция 0019, аддитивная, default 0). Отдельных записей под chain и не-chain нет. | Одна колонка. Без неё результат после перезапуска выглядит обычным и вводит в заблуждение (ADR-0052). |
| CD-15 | Если intent = on и пользователь подключает primary, chain применяется автоматически в том же apply: `chain-in` попадает в первый конфиг primary. Модалки нет, в футере короткое сообщение. | Нет отдельного шага «применить». intent = on и primary работает всегда означают applied = on. |
| CD-16 | Все изменения chain — это изменение `DesiredRuntime` через существующий путь `apply`. Отдельной команды `SetChain` нет. Один актор, одна очередь, `desired.generation`. | Меньше новых путей, apply длиннее. |
| CD-17 | Клавиша `Shift+C`, плюс `Shift+С` через `normalize_russian_layout`. Заголовок не меняется. | Нет. |
| CD-18 | Визуал: `CHAIN_FOOTER_SURFACE` — производная от `PEACH`, предварительно `Rgb(84, 58, 39)`, точное значение утверждает дизайн. Кнопка chain в стиле `BLUE` при intent = on. Футер в chain всегда содержит текстовое состояние («план» или «активна»), а не только цвет (ADR-0037). | Нет. |
| CD-19 | Модалки — это презентация TUI. Daemon проверяет инварианты: fail-closed, таблицу поддержки, актуальность цели. `POST /v1/runtime/chain` принимает `{enabled, expected_generation?}` без поля подтверждения. | Удалённый клиент без модалки может включить chain. Принято: API — доверенный локальный канал (ADR-0056). |
| CD-20 | Cargo-feature для chain нет. Аварийное отключение протокола — запись в таблице `ChainSupport` и патч-релиз. | Код chain нельзя вырезать на сборке. Код изолирован и простой. |
| CD-21 | Секреты: `SecretString` в домене. Пароль не попадает в снимок, API, TUI и логи. `warp/redact.rs` получает ключи `password` и `pass`. Приватная запись файлов — один helper в `neko-platform` вместо двух существующих копий `write_private_json`. | На Windows приватность конфигов держится на ACL профиля (раздел 6). |
| CD-22 | TUN bridge port: 2208 остаётся значением по умолчанию. Если блок `base…base+15` содержит 2208 (то есть base в `2193…2208`), TUN bridge становится `base+16`. Функция `tun_bridge_port(base)` заменяет литерал `TUN_BRIDGE_PORT`. | Меняется TUN-конфиг только у редких баз. Значение по умолчанию не меняется. |
| CD-23 | P0.1 (`with_primary`): удаление по признаку роли `primary == true`, а не по индексу 0. | Нет. |
| CD-24 | P0.3: ключ сайдкара WARP включает хеш спецификации (секреты, `epoch`, chain). Это намеренно меняет обычный WARP-режим, потому что текущее поведение — баг. | Сайдкар перезапускается при смене спецификации, и это и есть исправление. |
| CD-25 | Mu (usque) в chain — `Unsupported`. Пересмотр только если S6 покажет upstream-прокси в пинованной версии. | Требование idea.md «Mu если можно» в v1 не выполняется. Обоснование: usque не умеет upstream-прокси (раздел 14). |
| CD-26 | Пины не меняются: sing-box 1.14.3, Xray 26.3.27, usque 4.2.1. Исходники в архивах — dev-снимки, только для справки. | Не получаем фич dev-линии. |
| CD-27 | Релиз 0.2.0. P0-исправления идут отдельными PR в том же релизе. | Нет. |

---

## 2. Repo tree и границы подсистем

### 2.1 Срез дерева, который затрагивает chain

Ниже только то, что меняется или появляется. Остальное дерево не трогается.

```text
crates/
  neko-domain/
    src/chain.rs                    NEW   ChainSession, AppliedChain, ChainSupport, ChainWarning, ChainBlock, CHAIN_USER
    src/runtime.rs                  CHG   DesiredRuntime.chain, AppliedRuntime.chain, ChainSnapshot в RuntimeSnapshot
    src/ports.rs                    CHG   CHAIN_PORT_RANGE, aux_block(base), tun_bridge_port(base); TUN_BRIDGE_PORT уходит
    src/error.rs                    CHG   ErrorCode += ChainRequiresPrimary
    src/server.rs                   CHG   chain_support(&ServerSpec) — тонкая обёртка над таблицей из chain.rs
  neko-platform/
    src/fs_private.rs               NEW   write_private(path, bytes): unix 0600 через OpenOptions::mode, windows — профиль
    src/lib.rs                      CHG   экспорт fs_private
  neko-runtime/
    src/chain.rs                    NEW   чистые построители JSON: chain_in_inbound, chain_hop_socks, chain_hop_xray,
                                          ensure_dialer_proxy (слияние sockopt), strip_domain_resolver
    src/singbox/compiler.rs         CHG   compile_plan / compile_aux / compile_test_config принимают Option<&ChainRoute>
    src/coordinator.rs              CHG   порядок apply для chain, epoch, отмена замеров по generation
    src/ports.rs                    CHG   резервация chain-in через allocate_reserved
    src/warp/xray_wg.rs             CHG   chain-hop в outbound сайдкара, merge с finalmask
    src/tester.rs                   CHG   chain-контекст в тестовом конфиге и в сайдкарах тестов; write_private_json уходит
    src/xray/mod.rs                 CHG   write_private_json уходит на helper из neko-platform
    tests/chain_golden.rs           NEW   golden: chain off байт-в-байт, chain on — зафиксированные примеры
    tests/chain_live.rs             NEW   #[ignore], живые прогоны на пинованных бинарниках (S-CFG, S1, S3, S5)
  neko-store/
    migrations/0019_chain_measured.sql  NEW   ALTER TABLE ... ADD COLUMN measured_via_chain INTEGER NOT NULL DEFAULT 0
    src/…                           CHG   чтение и запись флага в строке результата замера
  neko-control/
    src/chain.rs                    NEW   pre-flight политики: наличие primary, ChainSupport, сообщения для UI-кодов
    src/app.rs                      CHG   set_chain (через apply), with_primary (P0.1), load_runtime_specs с chain
    src/warp.rs                     CHG   up_spec(key, secrets, chain_ctx), хеш спецификации (P0.3), сохранение порта (CD-10)
    tests/chain_slice.rs            NEW   по образцу warp_slice.rs и zapret_slice.rs
  neko-api/
    src/server.rs, client.rs, wire.rs   CHG   POST /v1/runtime/chain, DTO, клиенты Embedded и Remote
  neko-tui/
    src/input.rs                    CHG   Shift+C → Action::ChainMode
    src/action.rs                   CHG   Action::ChainMode, Action::ChainConfirm
    src/modal/mod.rs                CHG   ModalState::Chain(ChainPrompt), варианты M-1…M-10
    src/chain_view.rs               NEW   чистая view-модель: текст футера, кнопки, карты цепи из снимка
    src/render.rs                   CHG   футер (все места MANTLE), кнопка, окно m
    src/theme.rs                    CHG   CHAIN_FOOTER_SURFACE
bins/nekotuid, bins/nekotui         без изменений логики
docs/architecture/nekotui-implementation-chain-handbook-v1.md   этот документ
docs/adr/ADR-0124…ADR-0133          раздел 16.2
```

Номер миграции 0019 — следующий после существующих `0018_warp_group_label_backfill.sql`. Существующий `repairs/0009` не трогаем.

### 2.2 Границы подсистем

`neko-domain` содержит типы, таблицу поддержки протоколов, функции портов и ошибки. Здесь нет ввода-вывода и нет процессов.

`neko-platform` владеет тем, что зависит от ОС: приватная запись файлов. Логики chain здесь нет.

`neko-runtime` строит конфиги, управляет процессами и сайдкарами, держит актор. Он не зависит от `neko-store`, как и раньше.

`neko-store` хранит результаты замеров, включая новый флаг. Больше он ничего о chain не знает.

`neko-control` — единственный писатель `DesiredRuntime` из API и TUI. Он выполняет pre-flight, то есть проверяет primary и поддержку протоколов до того, как поставить задачу актору.

`neko-api` — транспорт. Он не принимает решений о chain.

`neko-tui` не вычисляет фактов о chain. Весь текст футера, кнопки и карты строится из `RuntimeSnapshot` в `chain_view.rs`. Эта функция чистая и покрывается тестами без терминала.

Правило из foundation handbook 3.2 сохраняется: новые рёбра графа зависимостей, которые создают цикл, устраняются переносом контракта вниз. Service locator и глобальное состояние не вводятся.

---

## 3. Bootstrap sequence

Порядок состоит из гейтов. Каждый шаг заканчивается проверяемым выходом. Следующий шаг не начинается, пока предыдущий не прошёл выход.

### 3.1 Шаг 0 — спайки (гейты G0)

Спайки выполняются на пинованных бинарниках через `tests/chain_live.rs` с `#[ignore]`. Результаты записываются в `docs/architecture/chain-spike-results-v1.md`. Оценка времени: 3–4 дня.

Ниже для каждого спайка указано, что делаем, если он даёт отрицательный результат. Решение принято заранее, чтобы не возвращаться к нему во время реализации.

| Спайк | Что проверяем | Блокирует | Если отрицательно |
|---|---|---|---|
| S-CFG | sing-box 1.14.3 принимает `users` в socks-inbound и `username`/`password` в socks-outbound (`sing-box check`) | PR A | Исправляем имена полей. Архитектуру не меняем. |
| S1 | Aux без `domain_resolver` при `detour` на 1.14.3: `check` проходит, ноль DNS-запросов на `udp/53` | PR A | Если `check` требует резолвер, резолвер задаём как DNS-сервер, доступный через `chain-hop` (вариант «резолв через цепь»). Локальный DNS при chain не используем. |
| S3 | `finalmask.noise` и `sockopt.dialerProxy` вместе на Xray 26.3.27. Живой прогон: curl через WGx-aux, в логе primary виден UDP | Включение WGx в chain | WGx в chain переводится в `Unsupported(WgDisabled)` с понятным текстом. Остальные протоколы работают. Ничего больше не меняется. |
| S5 | Удалённый primary недоступен, процесс жив: aux-запрос падает и не уходит напрямую | PR A | Блокер. Продукт не выпускаем, пока fail-closed не доказан. |
| S9 | Репродукция P0.1 и P0.2 до исправления | P0 | Тесты-репродукции становятся регрессионными тестами. |
| S2 | detour на socks-сайдкар для WG не работает (ожидаемо) | Нет | Решение CD-04 не зависит от результата. Для WG используем хоп в сайдкаре во всех случаях. |
| S4 | Матрица протоколов в chain с потерями 0, 1 и 3 % | Нет (для релиза — да) | Без результата: Hy2 и TUIC остаются `Warned`, SS-плагины `Supported`. Это значения таблицы из раздела 4.5. |
| S-PORT | Эфемерный диапазон ОС не пересекается с `20000…32767` | Нет | Документируем исключение (раздел 6). Диапазон не меняем. |
| S-R12 | Нужен ли перезапуск WG-сайдкара при перезапуске primary | Нет | CD-09 действует в любом случае. Спайк может его когда-нибудь отменить. |
| S6 | Есть ли upstream-прокси в usque 4.2.1 | Нет | Mu остаётся `Unsupported` (CD-25). |
| S8 | MTU через цепочку | Нет | Не меняем MTU. Фиксируем измерение в документации. |
| S10 | Открытые issue Xray на момент релиза | Обновление Xray | Пин не меняем (раздел 14). |

### 3.2 Шаг 1 — предусловия для WGx

Сначала пишем P0.4 (слияние `sockopt` для WG-outbound) с golden-тестом «конфиг WG без chain не меняется». Затем P0.3 (ключ сайдкара по спецификации, раздел 4.6). Только после них выполняем S3, потому что S3 использует эти механизмы.

Выход: golden-тест P0.4 зелёный, тест P0.3 показывает перезапуск сайдкара при смене decoy, S3 записан с результатом.

### 3.3 Шаг 2 — независимые исправления P0

P0.1 (`with_primary`), P0.2 (коллизия 2208 через `tun_bridge_port`, CD-22). Каждый — отдельный PR с регрессионным тестом из S9. Оба не зависят от chain и могут идти параллельно с шагом 1.

P0.1 — тест: aux A и B без primary, добавляется C, A и B остаются. P0.2 — тест: база 2200 с восемью aux и включённым TUN, без коллизии. Для базы 2080 TUN-конфиг байт-в-байт прежний.

Выход: оба PR смержены, changelog содержит раздел «Исправления».

### 3.4 Шаг 3 — PR A: домен, runtime, control, без UI

Содержимое: `ChainSession`, `AppliedChain`, `ChainSupport`, `chain-in` в primary, `chain-hop` в aux, хоп в WGx-сайдкарах, `epoch`, порядок перезапусков (раздел 5.2), pre-flight в control, резервация порта, `measured_via_chain` с миграцией 0019, тесты.

Выход (все пункты обязательны):
- golden chain = off зелёный и совпадает с прежними фикстурами;
- `chain_slice` и `chain_golden` зелёные;
- `chain_live` зелёный для primary sing-box и aux sing-box (S-CFG, S1, S5);
- WGx-живой тест зелёный, если S3 прошёл;
- `prevalidate` отвергает невалидный chain-конфиг до остановки живых слотов;
- миграция 0019 проходит правило side-by-side из foundation handbook 7.1 и 7.7.

### 3.5 Шаг 4 — PR B: API и TUI

Содержимое: `POST /v1/runtime/chain`, клиенты Embedded и Remote, `Shift+C`, футер, кнопка, окно `m`, модалки M-1…M-10, маркер «через chain» у результатов, `chain_view.rs`.

Выход:
- TUI-снимки футера, кнопки, модалок и карты зелёные;
- API-тесты: включение без primary (план), включение с primary, отказ при `expected_generation` старше текущего, отказ aux без primary;
- ручной сценарий S-A…S-K из раздела 4.3 пройден на Linux.

### 3.6 Шаг 5 — hardening

Содержимое: S-TUN (chain и TUN одновременно, нет петель, aux-сокеты исключены по `process_path`), S-R12, S-LAT (таймаут chain-замеров: существующий таймаут × 2, это решение по умолчанию), хаос-тесты: убийство primary в chain, сеть с потерями 1 % и 3 %, перезапуск primary во время WG-трафика.

Выход: ни одного зависания интерфейса (ADR-0039), ни одного прямого соединения при сбое цепи, ни одного утёкшего процесса после выхода из приложения.

### 3.7 Шаг 6 — документация и выпуск

ADR-0124…ADR-0133 (раздел 16), CHANGELOG, абзац в `docs/upstream-pinning.md`, обновление `docs/release.md`, смоук на macOS arm64 и Windows x86_64. Релиз 0.2.0 блокируется, пока смоук на обеих платформах не пройден. Стенд — требование проекта, а не опция (Q-T2).

### 3.8 Оценка и распределение

Срок: 4–5 недель календарного времени для двух человек при параллельной работе. Человек A ведёт runtime (шаги 1, 3, 5). Человек B ведёт API, TUI и документацию (шаги 4, 6). Шаг 2 берёт тот, кто освободился. Оценка без буфера под результаты спайков. Если S3 провалится, WGx уходит из MVP и срок сокращается на 3–4 дня.

---

## 4. Structures, contracts, state flow

### 4.1 Доменные типы

```rust
// neko-domain/src/chain.rs
pub const CHAIN_USER: &str = "chain";

/// Существует, пока intent = on. Порт и пароль фиксированы на всё это время.
pub struct ChainSession {
    pub port: u16,                 // loopback-вход chain-in primary
    pub password: SecretString,    // 32 байта CSPRNG, base64
    pub generation: u64,           // desired.generation в момент включения
}

/// Фактическое состояние. Выставляется только после успешного apply.
pub struct AppliedChain {
    pub session_generation: u64,
    pub epoch: u64,                // +1 при каждом (пере)запуске chain-in
    pub primary: ServerId,
}

pub enum ChainSupport {
    Supported,
    Warned(ChainWarning),
    Unsupported(ChainBlock),
}
pub enum ChainWarning { QuicInChain, QuicOverQuic }
pub enum ChainBlock   { Mu, XrayRequired, WgDisabled }
```

`DesiredRuntime.chain: Option<ChainSession>` и `AppliedRuntime.chain: Option<AppliedChain>`. Инвариант: `applied.chain.is_some()` возможно только при `desired.chain.is_some()` и живом primary. Обратное не требуется: intent может быть on при applied off.

Секрет живёт только в `ChainSession` и в конфигах, которые пишет `write_private`. В `Debug`, `Serialize` и снимках он не появляется.

### 4.2 Снимок и API

```rust
pub struct ChainSnapshot {
    pub intent: bool,             // desired.chain.is_some()
    pub applied: bool,            // applied.chain.is_some()
    pub primary: Option<ServerId>,
    pub members: Vec<ServerId>,   // aux, которые идут через цепь; пусто, если applied = false
}
```

В снимок не попадают порт, пароль и epoch. Epoch виден только в диагностике.

`POST /v1/runtime/chain`, тело `{"enabled": bool, "expected_generation": u64 | null}`. Ответ — обычный `RuntimeSnapshot`. Если `expected_generation` задан и не совпадает с текущим `desired.generation`, ответ `StaleRevision` (409). Остальные эндпоинты не меняются; карта цепи в окне `m` берётся из существующего `GET /v1/runtime/flows`, в него добавляется поле `chain_member` на строку.

### 4.3 Сценарии и переходы состояний

Таблица описывает поведение. Колонки intent и applied — значения после события. Колонка «пользователь видит» — то, что должно быть на экране.

| ID | Событие | intent | applied | Побочный эффект | Пользователь видит |
|---|---|---|---|---|---|
| S-A | Shift+C, primary не подключён | on | off | Порт и пароль созданы, apply не нужен | M-1, футер «план», aux не подключаются |
| S-B | Shift+C, primary подключён | on | on | Остановлены aux и zapret; primary перезапущен с chain-in; epoch+1 | M-2, затем футер «активна» |
| S-C | Подключение aux при applied = on | on | on | aux стартует с `detour: chain-hop` | Строка в карте `m`; M-9 или M-10 при необходимости |
| S-D | Shift+C при applied = on | off | off | Остановлены aux; primary перезапущен без chain-in | M-3 перед действием |
| S-D′ | Shift+C при intent = on, applied = off | off | off | Только сброс intent, primary не трогаем | Без модалки |
| S-E | Пользователь отключает primary | on | off | Остановлены aux; primary выключен | M-8 перед действием; футер «план» |
| S-F | Смена primary при applied = on | on | on | Primary перезапущен с тем же портом и паролем; epoch+1; WG-сайдкары перезапущены; aux не перезапускаются | M-4 перед действием |
| S-G | Процесс primary упал | on | off | Остановлены aux и TUN (существующая логика); статус Failed | Сообщение о сбое, цепь в плане |
| S-H | Удалённый сервер primary недоступен, процесс жив | on | on | Ничего; aux-запросы падают, без прямого выхода | Ошибка соединения в aux |
| S-I | Замер узла при applied = on | on | on | Замер идёт через `chain-hop`, результат с `measured_via_chain = 1` | Метка «chain» в строке результата |
| S-I′ | Замер узла при applied = off | on | off | Замер не запускается | Ошибка `ChainRequiresPrimary` в строке |
| S-I″ | Изменение chain во время замера | — | — | Замер отменяется по generation | Статус «отменено», не «ошибка» |
| S-J | Подключение zapret при intent = on | on | on | Zapret стартует напрямую, через chain-in не ходит | M-6 перед действием |
| S-K | Перезапуск приложения | off | off | Ничего не восстанавливается с диска | Цепь выключена |
| S-L | Подключение primary при intent = on | on | on | chain-in попадает в первый конфиг primary (CD-15) | Однострочное сообщение в футере, без модалки |
| S-M | Подписка удалила primary или импорт его перезаписал | on | off | Системное действие, не пользовательское | Сообщение в статусе; модалки нет (раздел 8.3) |

### 4.4 Конфиги

Ниже форма, а не полный текст. Полный текст строит `neko-runtime/src/chain.rs`. Имена ключей проверяет S-CFG.

Primary sing-box при chain = on. Вход `chain-in` добавляется, правило стоит первым:

```json
{
  "inbounds": [
    {"type": "socks", "tag": "socks-in", "listen": "127.0.0.1", "listen_port": 2080},
    {"type": "socks", "tag": "chain-in", "listen": "127.0.0.1", "listen_port": 20417,
     "users": [{"username": "chain", "password": "<session>"}]}
  ],
  "route": {
    "rules": [
      {"inbound": ["chain-in"], "outbound": "proxy"}
    ]
  }
}
```

Aux sing-box при chain = on. У proxy-outbound нет `domain_resolver`, и добавлен `detour`:

```json
{
  "outbounds": [
    {"type": "vless", "tag": "aux-proxy-1", "server": "example.net", "server_port": 443,
     "uuid": "…", "detour": "chain-hop"},
    {"type": "socks", "tag": "chain-hop", "server": "127.0.0.1", "server_port": 20417,
     "version": "5", "username": "chain", "password": "<session>"}
  ]
}
```

Конфиг aux не содержит `epoch`. Поэтому при смене primary он не меняется.

WGx-сайдкар при chain = on. Хоп ставится в `sockopt`, существующий `finalmask` сохраняется:

```json
{
  "outbounds": [
    {"tag": "proxy", "protocol": "wireguard", "settings": {"…": "как сейчас"},
     "streamSettings": {
       "finalmask": {"…": "как сейчас"},
       "sockopt": {"dialerProxy": "chain-hop"}
     }},
    {"tag": "chain-hop", "protocol": "socks",
     "settings": {"servers": [{"address": "127.0.0.1", "port": 20417,
       "users": [{"user": "chain", "pass": "<session>"}]}]}}
  ]
}
```

Правила слияния: `streamSettings` создаётся, если его нет. Ключ `sockopt` добавляется рядом с существующими. `domainStrategy` в `sockopt` не задаётся. Endpoint WG всегда литерал `IP:port`, как сейчас.

Конфиги chain = off генерируются тем же кодом без новых ключей. Golden-тест это гарантирует (раздел 11).

### 4.5 Таблица поддержки протоколов (`ChainSupport`)

| Тип aux | Результат | Гейт | Текст пользователю |
|---|---|---|---|
| VLESS (TCP, WS, gRPC, Reality), VMess, Trojan | `Supported` | S4 | Нет |
| SS без chacha20, SOCKS | `Supported` | S4 | Нет |
| SS с obfs-local или v2ray-plugin | `Supported` | S4 | Нет |
| Hysteria2, TUIC | `Warned(QuicInChain)`; при QUIC-primary — `Warned(QuicOverQuic)` | S4 | M-10 |
| WGx (WARP WireGuard) | `Supported`; при провале S3 — `Unsupported(WgDisabled)` | S3 | M-7 с текстом про WGx |
| Mu (WARP MASQUE, usque) | `Unsupported(Mu)` | S6 | M-7 |
| XHTTP, vision-udp443, uTLS unsafe / randomizednoalpn / hello*, SS chacha20 | `Unsupported(XrayRequired)` | — | Текущий отказ `UnsupportedProtocol` |

Политика: по умолчанию разрешено. Запрещено только то, что известно как неработающее. Функция `chain_support` принимает `ServerSpec` и не читает состояние. Таблица живёт в одном месте, в `neko-domain/src/chain.rs`, и её правят только вместе с записью в журнале решений.

Если primary не несёт UDP, WGx-aux отказывает с `WarpUnreachable` и подсказкой «primary должен передавать UDP». Все поддерживаемые primary на пине передают UDP, поэтому на практике эта проверка не срабатывает. Её оставляем, потому что это дешёвая страховка для будущих primary.

### 4.6 Ключ сайдкара, epoch и порты

Ключ сайдкара WGx — тройка `(node_id, epoch, spec_hash)`. `spec_hash` — SHA-256 от канонической спецификации: секреты WG, decoy, порт и пароль chain-hop. Если любой элемент изменился, сайдкар останавливается и запускается заново (P0.3, CD-24). Это исправляет текущее поведение `up_spec`, которое возвращает живой процесс без сравнения.

Порт сайдкара выбирает ОС (ADR-0118). При перезапуске сайдкар сначала пытается занять прежний порт (CD-10). Если порт занят, берётся новый, и план aux пересобирается штатным apply. Это единственный случай, когда aux перезапускается из-за chain при смене primary.

Порт `chain-in` — из диапазона `20000…32767`, резервируется через `allocate_reserved`, освобождается при выключении chain. Блок AUX (`base…base+15`), `tun_bridge_port(base)` и порты сайдкаров не переносятся в этот диапазон. Если сам базовый порт попадает в `20000…32767`, bind-проба и резервация исключают блок AUX, а `chain-in` выбирает другой свободный порт.

---

## 5. Concurrency и event model

### 5.1 Владельцы

Актор `coordinator` (`neko-runtime`) владеет `DesiredRuntime`, `AppliedRuntime`, процессами, сайдкарами и `ChainSession`. Только он выставляет `applied`.

`AppService` (`neko-control`) — единственный писатель `DesiredRuntime` из API и TUI. Он принимает команды, выполняет pre-flight и ставит задачу актору.

TUI и API не держат собственного состояния о цепи. Они читают снимок и отправляют команды.

### 5.2 Порядок apply для chain

1. `AppService` строит новый `DesiredRuntime`. Pre-flight: для каждого aux проверяется `ChainSupport`, для aux при intent = on проверяется наличие applied primary. Если проверка не прошла, процессы не трогаются, возвращается ошибка.
2. Актор: если intent переходит в on, выбирается порт chain-in (bind-проба, до двух повторов) и создаётся `ChainSession`. Если порт не выбран, возвращается `PortBusy`, ничего не меняется.
3. Компиляция всех затронутых конфигов: primary, aux, WGx-сайдкары.
4. Prevalidate каждого изменённого конфига выбранным бинарником (`sing-box check`). Ошибка возвращается до остановки живых слотов.
5. Остановка в порядке: сначала aux, которые идут через цепь; затем zapret-exit (если включается chain); затем WGx-сайдкары, которые держат хоп; затем primary при его перезапуске.
6. Запуск primary. Ждём готовности существующей проверкой. Если chain = on, `epoch` увеличивается.
7. Запуск или перезапуск WGx-сайдкаров с новым хопом. Ждём, пока каждый сообщит порт.
8. Запуск aux. Их конфиги компилируются уже с известными портами сайдкаров.
9. Публикация `applied` и нового снимка.

Правило неудач. Если ошибка случилась на шагах 1–4, ничего не остановлено, `intent` не меняется, возвращается ошибка. Если ошибка случилась после шага 5, `intent` остаётся таким, каким его задал пользователь, `applied` отражает реально запущенное, в `last_error` записывается причина. Намерение не откатывается молча (ADR-0037).

### 5.3 Поколения

`desired.generation` растёт при любом изменении плана, включая intent, primary и состав aux. Это существующий механизм.

`ChainSession.generation` выставляется при включении intent. `AppliedChain.session_generation` берётся из него.

`epoch` растёт ровно на единицу при каждом успешном запуске chain-in. Сайдкары ключуются по epoch.

Замер запоминает `desired.generation` при старте. Если к моменту окончания генерация изменилась, результат помечается `Cancelled`, а не `Error`, и не записывается как «неудача узла».

### 5.4 Правила для UI

TUI никогда не ждёт ответа актора в потоке отрисовки (ADR-0039, ADR-0121). Команда уходит, снимок приходит через существующий канал событий.

Модалка запоминает намерение (вид действия и id цели), а не готовую команду. При подтверждении TUI отправляет команду с `expected_generation`. Если генерация устарела, daemon отвечает `StaleRevision`, TUI заново строит текст модалки из нового снимка и показывает его.

### 5.5 Инварианты

I1. В любой момент не больше одного перезапуска primary. Перезапуск выполняет только apply.

I2. Aux в chain компилируется только при `applied.chain.is_some()`. Конфиг aux без хопа при активном chain не строится.

I3. `epoch` увеличивается ровно при успешном запуске chain-in.

I4. Chain-state публикуется через существующий `RuntimeSnapshot`. Новых типов событий нет.

I5. Никакой путь не уводит трафик aux в прямой выход при chain = on. Проверяется golden-тестом и тестом S5.

### 5.6 Модель событий

Изменения цепи приходят в TUI и API через существующую шину событий `event_hub` и существующее событие снимка. Полного опроса состояния приложения нет (foundation 10.7). Новых каналов не добавляется. Для сайдкаров используется существующий `try_send` с `RuntimeBusy` при переполнении (`warp.rs`).

---

## 6. Platform-specific layer

Chain не добавляет платформенных веток в логику. Отличия концентрируются в трёх местах: приватная запись файлов, выбор порта chain-in и исключение из TUN.

| Аспект | Linux | macOS | Windows |
|---|---|---|---|
| Loopback-вход `chain-in` | `127.0.0.1` | `127.0.0.1` | `127.0.0.1` |
| Диапазон `chain-in` | `20000…32767` вне стандартного эфемерного `32768…60999` | Вне `49152…65535` | Вне `49152…65535` |
| Приватная запись | `write_private` с 0600 | 0600 | Файл в профиле пользователя; ACL не меняем |
| Запуск процессов | существующий `Command` | то же | `creation_flags(console_hiding_flags())` |
| Исключение aux из TUN | `tun_exclude_interfaces` и `process_path` | `process_path` | `process_path` |
| Сайдкар WGx | Xray, `noKernelTun` | то же | то же |
| Zapret | контейнер (ADR-0041, ADR-0044) | не в этом релизе для chain | не в этом релизе для chain |

Исключение из диапазона. Если на конкретной машине эфемерный диапазон ОС настроен шире, `chain-in` может пересечься с ним. Тогда bind-проба или исходящее соединение займут порт, и сработает повтор либо `PortBusy`. Ошибка видна пользователю, тишины нет. Мы не читаем системные настройки эфемерного диапазона, потому что это платформенный код ради редкого случая.

Приватность на Windows. Пароль `chain-in` попадает в конфиги, которые лежат в профиле пользователя. Отдельные права на файл не выставляем: профиль по умолчанию закрыт от других локальных пользователей. Это задокументированный предел, а не скрытая дыра. Если появится требование строже, решение принимает ADR.

TUN. Aux-процессы тот же бинарник sing-box, что и primary. Их исходящие сокеты исключаются по `process_path` так же, как сейчас (`runtime_process_paths`). Chain-трафик идёт по loopback и TUN его не захватывает, но это проверяет S-TUN.

Все платформенные отличия живут в `neko-platform` и существующих местах. Новых `#[cfg(target_os)]` в `neko-runtime/src/chain.rs` и `neko-control/src/chain.rs` быть не должно.

---

## 7. UI foundation и interaction model

### 7.1 Клавиши

| Клавиша | Действие |
|---|---|
| `Shift+C` или `Shift+С` (русская раскладка) | Переключить intent chain, `Action::ChainMode` |
| `c` без Shift | Ничего (занята только `Ctrl+C` для выхода) |
| `Enter`, `Esc`, `y`, `n` в модалке | Как у существующих подтверждений `ResetRuntimeConfirm` |

Заголовок и его клавиши не меняются.

### 7.2 Визуальный язык

Футер в chain (intent = on) окрашивается в `CHAIN_FOOTER_SURFACE`. Все места, которые в `render_footer` используют `MANTLE`, переходят на этот цвет. Кнопка chain в шапке использует стиль активной кнопки (`BLUE`) при intent = on, иначе обычный стиль.

Заголовок не меняется. Chain — план, а не владелец runtime, и заголовок показывает владение (ADR-0037).

Цвет дополняется текстом. Состояние в футере всегда названо словом, а не только оттенком.

### 7.3 Текст футера

Тексты строятся в `chain_view.rs` из снимка. Шаблоны:

| Состояние | Текст в футере |
|---|---|
| intent = off | Обычный футер |
| intent = on, primary нет | «ЦЕПЬ · план: подключите primary» |
| intent = on, primary есть, applied = off | «ЦЕПЬ · план: primary не работает» |
| intent = on, applied = on | «ЦЕПЬ · активна через «{primary}»» |

Подсказки клавиш в футере сохраняются, как и оповещения.

### 7.4 Карта цепи в окне `m`

Окно `m` показывает карту для каждого aux, который идёт через цепь:

```text
Цепь: активна
  «{primary}» → «{aux}» → цель
  «{primary}» → «{aux2}» → цель        статус: работает
Удалённый сервер видит IP primary, а не ваш.
```

Если intent = on и applied = off: «Цепь ждёт primary». Строка подсказки про IP всегда присутствует при applied = on (R-18).

Метка «chain» у результата замера — короткий суффикс в строке, например «· chain».

### 7.5 Модалки

Все модалки — подтверждения с двумя кнопками, кроме тех, где указано иное. Текст строится при открытии из снимка. Термины реализации (`chain-in`, `dialerProxy`, `detour`) в тексте не используются.

| ID | Когда | Кнопки | Текст (суть) |
|---|---|---|---|
| M-1 | Shift+C при intent = off, primary нет | «Включить план» / «Отмена» | Цепь работает через primary. Сейчас primary не подключён. Режим включится как план, aux подключатся после primary. |
| M-2 | Shift+C при intent = off, primary есть | «Включить» / «Отмена» | Текущий primary станет входом для всех aux и замеров. Скорость и задержка — это цепочка из двух серверов, она медленнее и менее стабильна. Если primary перестанет работать, связанные aux отключатся. Включение перезапустит primary, его текущие соединения будут разорваны. Текущие aux отключатся, zapret остановится. Удалённый сервер aux видит IP primary, а не ваш. Включайте, только если понимаете, что делаете. |
| M-3 | Shift+C при applied = on | «Выключить» / «Отмена» | Выключить цепной режим? Все aux отключатся. Primary продолжит работать как обычно. |
| M-4 | Смена primary при applied = on | «Сменить» / «Отмена» | Сменить primary на «{new}»? Все aux будут перестроены и пойдут через новый primary. Текущие соединения через «{old}» будут разорваны. |
| M-5 | Подключение aux при applied = off | «Понятно» | Сначала подключите primary. В цепном режиме aux подключаются только через подключённый primary. |
| M-6 | Подключение zapret при intent = on | «Подключить напрямую» / «Отмена» | Zapret-стратегии не работают через цепной режим. Zapret будет подключён напрямую, в обход цепочки. |
| M-7 | Подключение Mu или WGx при `Unsupported` | «Понятно» | Этот протокол нельзя пустить через цепочку. Используйте другой узел. Для WARP — WGx-узел, если он доступен. |
| M-8 | Пользователь отключает primary при intent = on | «Отключить» / «Отмена» | Отключить primary? Все aux, связанные с ним, будут отключены. Цепной режим останется включённым как план. |
| M-9 | Aux совпадает с primary | «Да» / «Нет» | Этот сервер совпадает с primary. Цепочка из одного сервера не даёт выигрыша. Подключить всё равно? |
| M-10 | Первое подключение Hy2 или TUIC в chain за сессию | «Подключить» / «Отмена» | QUIC-протоколы плохо работают поверх другого туннеля, особенно когда primary тоже QUIC. Соединение может рваться или быть медленным. Подключить всё равно? |

M-10 — новая модалка. Она появилась при решении Q-08 и не относится к исходному тексту research.

Модалки M-2 и M-4 могут содержать условные строки. Строку про QUIC добавляем, только если primary или выбранный aux QUIC-протокольный.

### 7.6 Правила презентации

Любое окно chain строится из снимка и `chain_view.rs`. TUI не вычисляет, поддерживается ли протокол, и не решает, есть ли primary. Это делает daemon, а TUI показывает результат.

Системные события (подписка, сбой процесса, импорт) модалок не вызывают. Они меняют статус и выводят сообщение (раздел 8.3).

---

## 8. Domain operations, errors и conflicts

### 8.1 Операции

| Операция | Предусловия | Успех | Ошибки |
|---|---|---|---|
| ChainOn | Нет (план разрешён) | intent = on; если primary работает, apply и applied = on | `PortBusy`, `SingBoxCheckFailed`, `RuntimeBusy`, `StaleRevision` |
| ChainOff | Нет | intent = off; если applied, остановка aux и перезапуск primary без chain-in | `RuntimeBusy`, `StaleRevision` |
| ConnectPrimary (intent = on) | primary выбран | applied = on в том же apply (CD-15) | Как у обычного apply |
| DisconnectPrimary (intent = on) | primary работает | aux остановлены, primary выключен, intent сохранён | `RuntimeBusy` |
| SwitchPrimary (applied = on) | новый primary выбран | primary перезапущен с тем же портом и паролем, epoch+1, сайдкары перезапущены, aux не перезапускаются | `RuntimeBusy`, `SingBoxCheckFailed` |
| ConnectAux (applied = on) | `ChainSupport` не `Unsupported` | aux стартует через `chain-hop` | `ChainUnsupportedProtocol` с именем протокола |
| ConnectAux (applied = off) | — | Нет | `ChainRequiresPrimary` (M-5) |
| MeasureNode (applied = on) | — | замер через цепь, `measured_via_chain = 1` | `ChainRequiresPrimary`, `Cancelled`, `Timeout` |
| ConnectZapret (intent = on) | — | zapret стартует напрямую после M-6 | Нет |

### 8.2 Ошибки

Новый код `ChainRequiresPrimary` добавляется в `ErrorCode`. Существующие коды `PortBusy`, `StaleRevision`, `RuntimeBusy`, `SingBoxCheckFailed`, `Cancelled`, `Timeout`, `UnsupportedProtocol` используются как есть.

Тексты пользователю не содержат внутренних терминов. Пример: «Сначала подключите primary: цепной режим работает только через него.» Детали (имя протокола, stderr sing-box) передаются в `detail`, который уже проходит редакцию.

### 8.3 Конфликты

Два одновременных действия. Актор сериализует команды. Второе действие с устаревшим `expected_generation` получает `StaleRevision`, и TUI заново строит модалку. Это тот же оптимистичный механизм, что в foundation handbook 9.2.

Системные изменения. Подписка удалила primary, сбой процесса или импорт перезаписал primary. Такие события не открывают модалку, потому что пользователь не выбирал это действие. Система переводит applied в off, сохраняет intent и показывает сообщение в статусе.

Удаление сервера. Если удаляется primary при intent = on, сначала показывается M-8, затем выполняется DisconnectPrimary и удаление. Если удаляется aux, он останавливается без модалки.

Редактирование primary. Изменение настроек без смены сервера перезапускает primary тем же путём, что и SwitchPrimary, но без M-4. Пользователь видит строку статуса «primary перезапущен».

Порт. `chain-in` резервируется через `allocate_reserved`, поэтому выделение AUX его не отдаёт. Блок AUX и TUN bridge не пересекаются с ним.

---

## 9. Diagnostics и logging

Chain пишет в логи под target `chain`. Ниже события, которые обязательно логируются. Каждое событие содержит `generation`, а где уместно `epoch` и `port`.

`chain.intent_changed` — intent сменился, с указанием источника (пользователь, API, системное событие).

`chain.applied` — chain стал applied, с `primary` и `epoch`.

`chain.refused` — действие отклонено: вид действия, причина, протокол при `ChainUnsupported`.

`chain.port_retry` — занят порт chain-in, попытка повтора.

`chain.sidecar_restarted` — WGx-сайдкар перезапущен, причина (`epoch`, `spec_hash`, `port_changed`).

`chain.measure_cancelled` — замер отменён, с исходным и текущим generation.

Пароль `chain-in` в логи не попадает ни при каком уровне. Порт и epoch попадают: они нужны для разбора проблем и секретом не являются.

Если диагностический экспорт включает конфиги sing-box и Xray (это нужно подтвердить при реализации), `warp/redact.rs` получает ключи `password` и `pass` в JSON-конфигах и тесты с фикстурами chain-конфигов. Если экспорт конфиги не включает, ключи всё равно добавляются: это защита от будущих изменений экспорта. Тест проверяет, что строка пароля из сессии не встречается в выходе экспорта. Этот тест входит в список обязательных (раздел 11).

Логи пишутся в существующие ротируемые потоки диагностики (ADR-0016). Новых файлов и новых потоков нет.

Текст ошибок для пользователя не содержит внутренних терминов. Технический текст (stderr sing-box, пути конфигов) остаётся в диагностике.

Телеметрии нет и не добавляется.

---

## 10. Build, dev и just recipes

Существующие рецепты не меняются, кроме `test`, который подхватывает новые тесты автоматически.

| Рецепт | Статус | Что делает |
|---|---|---|
| `just setup` | без изменений | подготовка окружения |
| `just upstreams` | без изменений | скачивает пины с проверкой SHA-256 (`upstream/*.toml`) |
| `just run`, `just dev` | без изменений | запуск TUI из исходников |
| `just test` | без изменений | `cargo test --workspace`; включает `chain_golden` и `chain_slice` |
| `just test-golden` | без изменений | включает golden chain-off |
| `just chain-spikes` | NEW | `upstreams`, затем `cargo test -p neko-runtime --test chain_live -- --ignored --test-threads=1` |
| `just chain-check` | NEW | то же, что `chain-spikes`, плюс TUI-снимки chain и API-тесты; нужен для апгрейда пинов |
| `just lint`, `just fmt` | без изменений | clippy с `-D warnings`, `cargo fmt` |

Спайки и живые тесты требуют пинованных бинарников. Без них `chain-spikes` падает с понятной ошибкой, а не пропускается молча.

Новых шагов в `xtask` не добавляется. `verify-static.py` получает проверку инвариантов раздела 16: отсутствие литерала `2208` вне `neko-domain/src/ports.rs`, отсутствие `domain_resolver` в chain-конфигах, отсутствие `password` в строках, которые попадают в `tracing`.

Dev-режим chain. Разработчик запускает `just dev`, переходит в chain клавишей `Shift+C` и проверяет на двух реальных узлах или на локальном sing-box, который играет роль удалённого сервера.

---

## 11. Tests

### 11.1 Уровни и места

| Уровень | Место | Что проверяет | Обязательность |
|---|---|---|---|
| Unit | `neko-domain/src/chain.rs` | Таблица `ChainSupport`; переходы intent и applied; `aux_block`, `tun_bridge_port` | Да |
| Unit | `neko-runtime/src/chain.rs` | Построители JSON; `ensure_dialer_proxy` (слияние sockopt); `strip_domain_resolver` | Да |
| Golden | `neko-runtime/tests/chain_golden.rs` | Chain off: байт-в-байт прежние фикстуры для primary, aux, WGx-сайдкара, теста. Chain on: зафиксированные примеры из раздела 4.4 | Да |
| Slice | `neko-control/tests/chain_slice.rs` | Pre-flight, порядок apply, отказы без процессов, интент и applied, поколения | Да |
| Live | `neko-runtime/tests/chain_live.rs` (`#[ignore]`) | S-CFG, S1, S3, S5, S9 на пинованных бинарниках | Да перед PR A |
| TUI snapshot | `neko-tui` | Футер, кнопка, модалки M-1…M-10, карта в `m`, маркер «chain» | Да |
| API | `neko-api` | `POST /v1/runtime/chain`: план без primary, включение с primary, `StaleRevision`, отказ aux без primary | Да |
| Regression | `neko-control/tests/chain_slice.rs` | P0.1 (`with_primary`), P0.2 (2208), P0.3 (смена спецификации сайдкара) | Да |
| Redaction | `neko-runtime/src/warp/redact.rs` (тесты) | Пароль chain не попадает в выход диагностики | Да |
| Chaos | `chain_live.rs` (`#[ignore]`) | Убийство primary в chain; потери 1 % и 3 %; перезапуск primary во время WG-трафика | Да перед релизом |
| Manual | Стенд Linux | Сценарии S-A…S-M из раздела 4.3 | Да перед PR B и релизом |
| Manual | macOS arm64, Windows x86_64 | Смоук: включение chain, aux через chain, выключение, выход без утечки процессов | Да перед релизом |

### 11.2 Обязательные регрессии

Среди обязательных тестов регрессии есть несколько прямо из research, и их нельзя ослаблять.

Aux в chain не содержит `domain_resolver` (тест на отсутствие ключа).

Замер узла без applied chain даёт `ChainRequiresPrimary`, а не прямой замер.

Aux с `Xray-required` в chain отказывает так же, как вне chain.

Mu в chain отказывает с M-7.

`with_primary` с aux без primary не теряет aux.

Смена спецификации живого WGx-сайдкара приводит к перезапуску.

Диагностика не содержит пароля chain.

### 11.3 Что не тестируем автоматически

Реальные блокировки и фильтрация по стране. Их проверяют вручную на стенде, потому что воспроизвести блокировку в CI невозможно. Поведение macOS и Windows в полном объёме тоже ручное, в объёме смоука.

### 11.4 Золотые фикстуры

Фикстуры лежат в `neko-runtime/tests/fixtures/chain/`. Их меняем только вместе с решением, которое их меняет. Обновление фикстуры без записи в журнале решений в ревью не принимается.

---

## 12. Packaging, release и update

### 12.1 Что входит в пакеты

Состав бинарников не меняется: sing-box, Xray, usque, `nekotui`, `nekotuid`, `nekotui-helper`, `nekotui-win-helper`. Chain — это код в существующих бинарниках.

### 12.2 Версия

Релиз 0.2.0 (минорная, новый режим). CHANGELOG получает раздел «Цепной режим» и раздел «Исправления» с P0.1–P0.4.

### 12.3 Миграции

Одна миграция, `0019_chain_measured.sql`. Она аддитивная: новая колонка с default 0. Правила миграций из foundation handbook 7.7 выполняются: side-by-side безопасность, тест на копии базы предыдущей версии, откат не требуется, потому что старая версия колонку игнорирует.

### 12.4 Обновление у пользователя

Chain не сохраняется между запусками. Обновление приложения не меняет поведение режима. Конфиги обычного режима не меняются, поэтому миграции конфигов не нужны.

Существующие результаты замеров получают `measured_via_chain = 0`. Это корректно: до релиза chain не существовал.

### 12.5 Аварийное отключение протокола

Если после релиза обнаружен проблемный протокол в chain, он переводится в `Unsupported` в таблице `ChainSupport` (раздел 4.5). Выпускается патч 0.2.x. Отключение всего chain не требуется и не делается.

### 12.6 Выпуск

Релиз собирает существующий `release.yml` вручную. Перед выпуском обязательны: `just chain-check` зелёный, chaos-тесты пройдены, смоук macOS arm64 и Windows x86_64 пройден, ручной сценарий Linux пройден.

---

## 13. CI/CD

Текущая схема: четыре ручных workflow (`ci.yml`, `extended.yml`, `native.yml`, `release.yml`). Chain не вводит новых workflow.

`ci.yml` (CI verification, manual). Шаги `cargo test --workspace`, «API and control tests» и «TUI and golden tests» подхватывают `chain_golden`, `chain_slice`, API-тесты и TUI-снимки автоматически. Изменений в файле нет.

`extended.yml` (Extended verification, manual). Добавляется job `chain-live` на `ubuntu-24.04`: `just upstreams` с кешем, затем `just chain-check`. Запускается вручную перед релизом и при любом изменении пинов.

`native.yml` (Native platform matrix, manual). Для macOS arm64 и Windows x86_64 добавляется шаг `cargo test -p neko-tui chain` и `cargo test -p neko-control chain`. Живые тесты на этих платформах не запускаются в CI, это ручной смоук.

`release.yml` (Release build, manual). Без изменений. Выпуск не запускается, если `chain-live` не был зелёным на том же коммите. Это правило записывается в `docs/release.md`.

Правило для workflow. Новый ручной workflow только по решению в журнале. Автоматический workflow на каждый push не вводим: живые тесты требуют пинованных бинарников и занимают время.

---

## 14. Upstream strategy

### 14.1 Пины

| Компонент | Пин | Источник пина | Для chain |
|---|---|---|---|
| sing-box | 1.14.3 | `upstream/sing-box.toml`, ADR-0123 | Основной движок aux и chain-in |
| Xray | 26.3.27 | `upstream/xray.toml` | WGx-сайдкар и Xray-primary |
| usque | 4.2.1 | `upstream/usque.toml` | Только Mu, который в chain `Unsupported` |

Пины берутся только из стабильных релизов. Pre-release не используем. `releases/latest` GitHub API возвращает последний стабильный тег, и это правильный ориентир.

### 14.2 Исходники в архивах

`sing-box.zip` и `xray.zip` — dev-снимки: `Xray 26.9.30` и `sing-box 1.15.0-alpha.10`. Они не являются пинами. Код на них используется только для понимания механизмов. Все утверждения о поведении проверяются на пинованных бинарниках спайками раздела 3.1.

### 14.3 Правило обновления пина

Обновление sing-box или Xray допускается только при зелёном `just chain-check` на новой версии. Перед обновлением повторяются спайки S1, S3 и S10. При регрессии пин не меняется, заводится запись в журнале, в `upstream-pinning.md` добавляется ссылка на issue.

Отдельное правило для Xray. Issue #5993 (регрессия `dialerProxy` в линейке 26.4.x, закрыт как not planned) — факт, который мы помним. Любое обновление Xray обязано проходить chain-тесты, даже если changelog выглядит безобидным.

### 14.4 Патчи и форки

Патчей к sing-box и Xray не держим. Форков нет. Отправка upstream-PR в рамках chain не планируется. Если для S3 понадобится патч, это отдельное решение с ADR, и без него WGx в chain выключается (CD-04).

### 14.5 Почему Mu не в chain

usque 4.2.1 документирует режимы `socks`, `http-proxy`, `l4-socks`, `nativetun`. Upstream-прокси в публичной документации и флагах не описан. Mu в chain требует либо появления такой опции, либо отдельного хоп-механизма, которого у usque нет. Пока этого нет, Mu остаётся `Unsupported`. Пересмотр — по результату S6.

### 14.6 Документация upstream

В `docs/upstream-pinning.md` добавляется абзац: обновление sing-box и Xray допускается только при зелёном `just chain-check`, и правило этого абзаца не отменяется без ADR.

---

## 15. MVP, deferred scope и non-goals

### 15.1 MVP (версия 0.2.0)

Режим chain: intent, `Shift+C`, модалки M-1…M-10, футер, кнопка, карта в окне `m`, маркер «chain» у результатов.

Хопы: `chain-in` на sing-box primary; aux sing-box (VLESS, VMess, Trojan, SS без chacha20, SOCKS, SS с плагинами по S4); WGx через Xray-сайдкар (по S3); Hy2 и TUIC с предупреждением.

Zapret: остановка при включении chain и отказ с M-6.

Исправления P0.1–P0.4 в том же релизе.

API `POST /v1/runtime/chain`, миграция 0019, документация и ADR (раздел 16.2), CHANGELOG.

### 15.2 Deferred (отложено, с условием возврата)

| Что | Условие возврата | Комментарий |
|---|---|---|
| Xray-required aux (XHTTP, vision-udp443, uTLS unsafe, SS chacha20) | После 0.2.0, зелёные S-XR | Отдельный PR C, оценка 3–5 дней |
| Mu (WARP MASQUE) в chain | S6 находит upstream-прокси в пинованном usque | Иначе не возвращаем |
| Цепь длиннее двух хопов | Подтверждённая реальная потребность | Нужна новая модель, отдельный ADR |
| Общий bridge-порт chain-in и TUN | Стабилизация TUN и chain | Меняет TUN-конфиги, поэтому позже |
| Персистентность chain-режима | Отдельный ADR | Противоречит CD-01 |
| Исправление DNS-утечки в обычном режиме (R5) | Первая задача после 0.2.0 | Отдельно, потому что меняет non-chain конфиги |
| Автоматический выбор primary | Отдельный ADR | Не входит в модель |
| Cargo-feature для chain | Решение о сборках без chain | См. CD-20 |

### 15.3 Non-goals

Замена sing-box или Xray на другой движок. Цепочки для zapret. Chain в настройках, конфигурационном файле или БД. Системная маршрутизация (policy routing, отдельный netns, SO_BINDTODEVICE). Несколько одновременных primary. Обещание анонимности: UI прямо говорит, что удалённый сервер видит IP primary. Оптимизация UDP как отдельная задача.

---

## 16. Архитектурные правила: что нельзя менять без ADR

### 16.1 Правила

| № | Правило | Почему | Что его нарушает |
|---|---|---|---|
| R1 | Intent chain не сохраняется на диск | CD-01, idea.md | Любая запись intent в SQLite или конфиг |
| R2 | Aux не идёт напрямую при intent = on | Fail-closed, CD-12 | Любой fallback в direct в chain-пути |
| R3 | Конфиги при chain = off байт-в-байт прежние | Требование «не ломать обычный режим» | Новый ключ в non-chain конфиге |
| R4 | Конфиг aux не зависит от epoch | Aux не перезапускаются при смене primary | Добавление epoch в aux-конфиг |
| R5 | Глубина цепи — два хопа | Модель и тесты | Chain of chain, рекурсивный detour |
| R6 | `chain-in` слушает только `127.0.0.1` и всегда требует пароль | CD-05, R10 | Режим без пароля, LAN-вход |
| R7 | Zapret не ходит через `chain-in` | CD-13 | Подключение zapret к цепи |
| R8 | UI не вычисляет факты о chain | Единый источник правды | Логика поддержки протоколов или проверки primary в TUI |
| R9 | UI не ждёт актор в потоке отрисовки | ADR-0039, ADR-0121 | `await` в обработчике клавиш |
| R10 | Нет нового типа процесса, нового хранилища, Cargo-feature и библиотеки ради chain | Минимальная сложность | Новый процесс-посредник, второй файл состояния |
| R11 | Секреты не попадают в снимок, API, TUI и логи | CD-21 | Пароль в `Debug`, `Serialize`, в тексте модалки |
| R12 | Политика протоколов живёт только в `ChainSupport` | CD-11 | Проверка протокола в другом месте |
| R13 | Пины не обновляются без зелёного `chain-check` | Раздел 14 | Обновление пина в обход правила |
| R14 | Блок портов определён в `neko-domain::ports`; литералов портов вне него нет | Единый источник портов | `2208` или `20417` в других крейтах |
| R15 | Тексты модалок не содержат терминов реализации | Раздел 7.5 | Слова `chain-in`, `dialerProxy`, `detour` в интерфейсе |
| R16 | Результаты замеров не хранятся отдельно от строк серверов | CD-14, idea.md | Таблица `chain_results` |

### 16.2 Предлагаемые ADR

Номера предварительные. Проверяем по `docs/adr/` в момент записи.

ADR-0124 — цепной режим: intent и applied, сессия без персистентности (CD-01, CD-02).

ADR-0125 — топология: aux остаётся отдельным процессом, chain-in на primary (CD-03, CD-06).

ADR-0126 — WGx в chain: хоп в сайдкаре через `sockopt.dialerProxy` (CD-04, CD-09, CD-10).

ADR-0127 — `ChainSupport`: политика протоколов и гейты (CD-11).

ADR-0128 — ключ сайдкара включает спецификацию (CD-24).

ADR-0129 — безопасность chain-in: loopback, пароль на сессию, редакция (CD-05, CD-21).

ADR-0130 — отказы chain: fail-closed, замеры без primary, правила неудач apply (CD-12, раздел 5.2).

ADR-0131 — DNS aux в chain: удаление `domain_resolver` (CD-08).

ADR-0132 — TUN bridge port вычисляется из блока портов (CD-22).

ADR-0133 — замер через chain помечается постоянным флагом (CD-14).

---

## 17. Definition of done

### 17.1 Общее для каждого PR

Тесты пакета зелёные. `cargo fmt`, `clippy -D warnings`, `cargo deny check` чистые. Golden chain-off не изменился, если PR его не менял намеренно и не записал это в журнал. В CHANGELOG есть строка. Если PR меняет решение из раздела 1, добавлен ADR.

### 17.2 P0.1–P0.4

Регрессионный тест из S9 воспроизводит баг до исправления и проходит после. Нет изменения поведения, не описанного в CHANGELOG.

### 17.3 PR A

Все пункты шага 3.4 выполнены. Chain-in и chain-hop появляются только при intent = on. Прямой выход aux при chain невозможен: тест на это есть.

### 17.4 PR B

Все пункты шага 3.5 выполнены. Футер, кнопка и модалки совпадают с разделом 7. Ни одна строка текста не содержит терминов из R15. `Shift+C` работает и на русской раскладке.

### 17.5 Релиз 0.2.0

Все пункты раздела 12.6 выполнены. Chaos-тесты пройдены. Нет утёкших процессов после выхода из приложения. Журнал решений актуален. ADR-0124…0133 записаны.

---

## 18. Открытые вопросы research: принятые решения

Research v3 оставлял двенадцать вопросов заказчику и три вопроса команде. Каждый вопрос закрыт здесь, с решением, которое действует, если заказчик не ответит иначе. Ответ заказчика отменяет решение только через ADR.

| Вопрос | Решение | Где зафиксировано |
|---|---|---|
| Q-01 Xray-required aux в 0.2.0 | Нет. PR C после релиза | 15.2 |
| Q-02 Hy2 и TUIC с предупреждением | Да, с гейтом S4 | 4.5, M-10 |
| Q-03 Перезапуск primary при включении и выключении | Принято | CD-07 |
| Q-04 Метка «через chain» у результатов | Да, постоянный флаг | CD-14 |
| Q-05 DNS-утечка в обычном режиме | Отдельная задача после релиза | CD-08, 15.2 |
| Q-06 Mu вне chain | Да | CD-25 |
| Q-07 aux с `share_lan` в chain | Разрешено. M-2 говорит, что LAN получает доступ через primary | 7.5 |
| Q-08 QUIC поверх QUIC | Предупреждение, без блокировки. M-10 и условная строка в M-2 | 4.5, 7.5 |
| Q-09 Chain без primary | План. M-1 «Включить план» | S-A, 7.5 |
| Q-10 aux совпадает с primary | Предупреждение M-9, подключение разрешено | 7.5 |
| Q-11 M-3 при выключении с aux | Да, если applied = on | S-D, 7.5 |
| Q-12 Подключение primary при chain | Без модалки, однострочное сообщение | CD-15, S-L |
| Q-T1 Владелец S1 и S3 | Владелец — тот, кто ведёт runtime-часть (шаги 1 и 3). Результаты спайков обязательны до PR A | 3.8 |
| Q-T2 Стенд для Windows и macOS | Требование выпуска. Без смоука на обеих платформах релиз 0.2.0 не выходит | 3.7, 12.6 |

---

## 19. Журнал проверки этого документа

### 19.1 Что проверено чтением кода в этой итерации

`with_primary` (`neko-control/src/app.rs`, около 5955): удаляет `conns[0]` без проверки признака роли. Баг подтверждён, это P0.1.

`up_spec` (`neko-control/src/warp.rs`, около 498): возвращает живой процесс по ключу без сравнения спецификации. Баг подтверждён, это P0.3.

`TUN_BRIDGE_PORT = 2208` (`neko-runtime/src/singbox/compiler.rs`, строка 13) — литерал. `MAX_BASE_PORT = u16::MAX - AUX_SLOTS` (`neko-domain/src/ports.rs`, строка 132): база 2200 допустима, и её блок содержит 2208. Коллизия реальна, это P0.2.

Порт сайдкара WARP выбирает ОС на каждом запуске (`neko-control/src/warp.rs`, документация модуля, ADR-0118). Research этого не учитывал. Учтено в CD-10.

`write_private_json` существует в двух копиях: `neko-runtime/src/tester.rs` и `neko-runtime/src/xray/mod.rs`. Учтено в CD-21.

`warp/redact.rs` знает ключи `private_key`, `access_token`, `license`, но не `password` и `pass`. Учтено в CD-21 и разделе 9.

Xray primary: `coordinator.rs` (строки около 1176–1230) поднимает Xray отдельным сайдкаром `primary_xray`, а sing-box primary ходит в него через `synthetic_socks_spec`. Значит `chain-in` всегда живёт в sing-box, и Xray-primary в chain не требует отдельной ветки. Это упрощение подтверждено.

Пины: `sing-box.toml` — 1.14.3, `xray.toml` — 26.3.27, `usque.toml` — 4.2.1. Исходники в архивах: `Version_x/y/z = 26.9.30` (`xray/core/core.go`), верхняя запись changelog — 1.15.0-alpha.10.

sing-box, `common/dialer/dialer.go`, строка 65: условие резолва до дозвона `RemoteIsDomain && (!hasDetour || ResolverOnDetour || DomainResolver.Server != "")` подтверждено. Это основа CD-08. Проверка на 1.14.3 — S1, потому что код взят из dev-снимка.

Xray, `infra/conf/xray.go`, строки 267–268: `proxySettings` удалён и возвращает `PrintRemovedFeatureError`. `dialerProxy` парсится только в `sockopt` (`infra/conf/transport_sockopt.go`, около 51). Подтверждено, как research и требовал.

sing-box, `option/simple.go`: socks-inbound имеет `users`, socks-outbound имеет `version`, `username` и `password`. Точное имя полей для 1.14.3 проверяет S-CFG.

ADR-0037, ADR-0039, ADR-0043, ADR-0052, ADR-0059, ADR-0064, ADR-0118, ADR-0121, ADR-0122 прочитаны по вводным частям (статус, контекст, решение). Правила, которые из них вытекают, учтены в разделах 4, 5, 7 и 8. Полный текст секций «Последствия» не сверялся и должен быть прочитан перед PR A.

Workflow: `ci.yml`, `extended.yml`, `native.yml`, `release.yml` — все запускаются только вручную (`workflow_dispatch`), это подтверждено. Существующая схема описана в разделе 13.

### 19.2 Что не проверено

Поведение пинованных бинарников не запускалось. Все утверждения о sing-box 1.14.3 и Xray 26.3.27 — гипотезы, которые закрываются спайками раздела 3.1. Это S-CFG, S1, S3 и S5 для PR A и остальные по таблице.

Поведение finalmask вместе с `sockopt.dialerProxy` на 26.3.27 не проверено (S3). Research ссылается на PR #5643, но пин его не покрывает.

Реальные блокировки и поведение на macOS и Windows не проверялись.

### 19.3 Расхождения с research v3

Research предлагал команду `SetChain`. Здесь она не нужна: изменения идут через существующий `apply` (CD-16).

Research предлагал Cargo-feature `chain`, включённую по умолчанию. Здесь feature нет (CD-20), аварийный выключатель — таблица поддержки протоколов.

Research предлагал для P0.2 отвергать опасные базы или резервировать 2208. Здесь выбрано смещение TUN bridge (CD-22): отказ от базы ломает существующие конфиги пользователей, а смещение меняет TUN только у узкого диапазона баз.

Research оставлял метку «через chain» на усмотрение. Здесь она постоянная (CD-14), иначе после перезапуска результат будет выглядеть обычным, что противоречит ADR-0052.

Research предлагал при провале применения откатывать intent. Здесь правило другое (раздел 5.2): до остановки процессов intent не меняется, после остановки — не откатывается молча.

Research не учитывал смену порта WARP-сайдкара при перезапуске. Добавлено как CD-10.

---

*Конец документа. Изменения вносятся через ADR или через запись в журнале решений в разделе 19.*
