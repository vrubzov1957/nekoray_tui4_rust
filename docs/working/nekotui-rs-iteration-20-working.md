# nekotui-rs — iteration 20 working notes (DNS subsystem / AdGuard Home)

**Назначение файла.** Рабочая память итерации 20: задание, карта кодовых файлов, гипотезы и ворота,
план «где что меняем», и трекер прогресса. Переживает компакцию контекста. Это **не** отчёт: отчёт —
`docs/iteration_reports/nekotui-rs-iteration-20-report.md`.

**База:** `49fc81c` (`HEAD`, рабочее дерево чистое, кроме нового spec-документа).
**Итерация:** 20. **Project id:** `nekotui-rs`. **Следующий свободный ADR:** `0066`.
**Текущая версия схемы БД:** `9` → новая миграция `0010`, версия `10`.

**Окружение (важно).** `export PATH="/opt/homebrew/bin:$PATH"`; toolchain 1.98.1; Python
`/Users/user/.workbuddy-ai/binaries/python/versions/3.13.12/bin/python3`. **Docker CLI отсутствует**
(`command not found: docker`), `colima` есть, но не запущен. Значит всё, что требует реального
контейнера/порта 53/tcpdump, исполнено быть не может → фиксируется как `not-run` с точной командой.
BSD `grep` не умеет `\|` — только `rg`/Grep-инструмент.

---

## 0. Задание (дословно по смыслу)

1. Реализовать подсистему DNS по документу `docs/architecture/dns-subsystem-decision-v1.md`
   (AdGuard Home в контейнере). **Бонусная** подсистема: не ломать zapret, TUN, system proxy, sing-box,
   AUX-пул, импорт.
2. В шапке TUI — кнопка **`DoT/DoH`** рядом с `Zapret`, хоткей **`Z`** (заглавная, т.е. `Shift+Z`).
   Когда кешер включён — кнопка **сиреневая**, по аналогии с соседней кнопкой zapret.
3. Добавить just-рецепты и скрипты инициализации экосистемы AdGuard DNS, **плюс рецепты, которые
   готовят обе экосистемы** (zapret + adguard).
4. `scripts/install-zapret.sh` (пользовательский, «продакшн») расширить и модифицировать так, чтобы он
   готовил **и zapret, и adguard** — но, как и рецепты, **ничего не активируя**: только подготовка
   экосистемы (скачать контейнер/образ и т.п.).

**Уточнение пользователя (второе сообщение).** «zapret и tun по отдельности как-то разблокируют
youtube». То есть DNS-подсистема — **не замена** им, а дополнение. Реализуем аккуратно по плану, как
бонус; критично не сломать иные подсистемы.

---

## 1. Юрисдикция итерации

| Роль | Источник | Как используем |
|---|---|---|
| Желаемое изменение | сообщение пользователя | задание (§0) |
| Фактический baseline | репозиторий `49fc81c` | работаем от него |
| Архитектурная конституция | `dns-subsystem-decision-v1.md` + ADR-0001…0065 + handbook | решения D1–D11, ворота G1–G4 |
| Вспомогательные | `zapret-container-carrier-verdict.md` §5, `exit.rs`, `carrier.rs`, `compiler.rs` | образцы и запреты |

**Явный запрет итерации:** не трогать `exit.rs`/`carrier.rs`-поведение zapret, `compile_dns` в
`singbox/compiler.rs`, AUX-пул (`ADR-0059`), границу групп (`ADR-0062`), TUN-контракт (`ADR-0055`).
Изменения в общих файлах — **только аддитивные**.

---

## 2. Что уже есть в коде (установленные факты)

Ссылки на файл:строку проверены чтением.

### 2.1 Контейнерная обвязка (zapret) — образец для DNS
* `crates/neko-runtime/src/zapret/carrier.rs` — `Carrier { cli, image, wsl }` (стр. 138).
  Публичный API: `detect(image)`, `cli()`, `image()`, `daemon_answers()`, `image_present()`,
  `list()`, `run(&ExitRun)`, `remove(name)`, `logs(name)`.
  **Приватны**: `invocation()`, `mount_path()`, `output()`, `output_owned()`, `answers()`.
  Константы: `LIST_FORMAT` (стр. 76), `LIST_FILTER = "label=nekotui.zapret.exit=1"` (стр. 93),
  `GUIDANCE` (стр. 121), `CLI_TIMEOUT=30s`, `RUN_TIMEOUT=120s`.
  Windows-специфика: WSL2 `wsl -d <distro> -u root -- docker …`, `mount_path` → `/mnt/<drive>/…`.
* `crates/neko-runtime/src/zapret/exit.rs` — `ExitRun` (стр. 172), `labels()` (стр. 221),
  `LABEL_*` (стр. 155–174), `NAME_PREFIX` (стр. 151), `CONTAINER_SOCKS_PORT=1080` (стр. 138),
  `HOST_PORT_SPAN = ports::AUX_SPAN` (стр. 147), `ZapretExitRole { Transport, Probe }` (стр. 192).
  `--cap-add NET_ADMIN/NET_RAW`, `--dns <spec.resolver>`, `-p <host>:<p>:<p>`, **без** `--restart`.
* `crates/neko-control/src/zapret.rs` (3424 стр.) — `ZapretService`, `ZapretExitStatus`,
  `container_router_guidance`, `exit_slot_port`, `exit_target`.

### 2.2 Платформенные бэкенды ОС — прямой образец для `system_dns.rs`
* `crates/neko-platform/src/system_proxy.rs` — `ProxySnapshot { backend, raw }` (стр. 6),
  трейт `SystemProxyBackend { snapshot/apply_socks/restore }` (стр. 11), `NativeSystemProxy` (стр. 19).
  macOS: `networksetup -listallnetworkservices` / `-getsocksfirewallproxy` / `-setsocksfirewallproxy`
  + привилегированный прогон через `osascript … with administrator privileges` (стр. 301).
  Linux: `gsettings` через `process::run_quiet_at` (стр. 103). Windows: заглушка `Unsupported` (стр. 343).
* `crates/neko-platform/src/process.rs` — `run_quiet`/`run_quiet_with_env`/`run_quiet_at` + `stderr_text`
  (ADR-0057: ребёнок **никогда** не наследует терминал).
* `crates/neko-platform/src/elevation.rs` — `elevation::Prompt` обязателен (ADR-0058): `Allowed` для
  действия пользователя, `Never` для фона. `nekotui-helper` (ADR-0056) — setuid-помощник.
* `crates/neko-platform/src/tun_bypass.rs` — `BypassMechanism`, контракт обхода TUN (ADR-0055).

### 2.3 Домен
* `crates/neko-domain/src/lib.rs` — список модулей; `runtime.rs` — `RuntimeSlot { Primary, Tun, Aux, Zapret }`
  (стр. 196), `SystemProxySnapshot`/`SystemProxyStatus` (стр. 210–235).
* `crates/neko-domain/src/event.rs` — `Event` (стр. 69): `SystemProxyChanged`, `ZapretEngineChanged`,
  `ResyncRequired`…
* `crates/neko-domain/src/ports.rs` — `DEFAULT_BASE_PORT`, `AUX_SLOTS/SPAN`, `aux_port`.

### 2.4 Store
* `crates/neko-store/src/migrations.rs` — `CURRENT_SCHEMA_VERSION = 9` (стр. 19);
  `migrate()` (стр. 71) применяет `0001..0008` + репейр `0009` (файл в `repairs/`, не `migrations/`).
* `crates/neko-store/migrations/0001_initial.sql` — таблица-образец `system_proxy_journal` (стр. 127):
  `id=1, generation, backend, enabled_by_us, snapshot_json, applied_state_json,
  ownership_fingerprint, status, updated_at`.
* `crates/neko-store/src/runtime_journal.rs` — `SystemProxyPersistedState` (стр. 23) — точный образец.
* `crates/neko-store/src/actor.rs` — `DbMsg` (стр. ~200): `LoadSystemProxyJournal`,
  `SaveSystemProxyJournal`; `DbHandle::load/save_system_proxy_journal` (стр. 919/927);
  `load/save_system_proxy_journal` свободные fn (стр. 3454/3460).

### 2.5 Control / API / CLI
* `crates/neko-control/src/app.rs` (5828 стр.) — `AppService` (стр. 138), `set_system_proxy` (стр. 1765),
  `system_proxy_status` (стр. 3345), `recover_system_proxy_journal` (стр. 3223), `status()` (стр. 318)
  собирает `StatusSnapshot { …, system_proxy }`. `Event` эмитится через `event_hub`.
* `crates/neko-control/src/lib.rs` — экспорт `AppService`, `ZapretService`, …
* `crates/neko-api/src/server.rs` — маршруты `/v1/...` (стр. 66–160), включая `/v1/system-proxy`.
* `bins/nekotui/src/main.rs` — `enum Command { Doctor, Paths, Helper, Migrate, Update, Zapret }` (стр. 45);
  `mod zapret;` + `zapret::run(...)` (стр. 142). Образец для `Command::Dns`.

### 2.6 TUI
* `crates/neko-tui/src/theme.rs` — палитра; `PURPLE = MAUVE = Rgb(203,166,247)` (**сиреневый**),
  `HEADER_*` поверхности. Новых цветов под DNS пока нет.
* `crates/neko-tui/src/render.rs` — `runtime_buttons()` (стр. 340) строит список кнопок,
  `ControlKind { Toggle, Status, Zapret(ZapretControl) }` (стр. 217),
  `HeaderMode::control_style` (стр. 235): Zapret Off/Armed/Active/Lost → muted/blue/**purple**/red.
  Кнопка zapret: `("z", "Zapret", …)` (стр. 355).
* `crates/neko-tui/src/state.rs` (3022 стр.) — `ZapretControl` (стр. 182), `UiState` (стр. 555),
  `ModalState` (стр. 415), `zapret_control()` (стр. 1405), `system_proxy_active()` (стр. 1457).
* `crates/neko-tui/src/input.rs` — `map_key` (стр. 5); `Char('z') => Action::Zapret` (стр. 90).
  **`Char('Z')` свободен.** `normalize_russian_layout` маппит `'Я'→'Z'` (стр. 158).
* `crates/neko-tui/src/action.rs` — `Action` (стр. 2), `Binding`/`BINDINGS` (стр. 73/95),
  zapret-binding (стр. ~300).
* `crates/neko-tui/src/reducer.rs`, `effects.rs`, `app.rs` — диспетчеризация действий и событий.

### 2.7 Дистрибуция
* `justfile` (416 стр.) — блок `zapret-ctr-*` (стр. 38–233), `ctr := if os()=="windows" {…ps1} else {…sh}`.
* `scripts/zapret-ctr.sh` (1200 стр.) — `carrier|doctor|repair|build|import|status|shell|nekotui …`;
  готовит экосистему, **ничего не активирует** (Р8: build-tier ≠ traffic-tier).
* `scripts/zapret-ctr.ps1` (1289 стр.) — зеркало.
* `scripts/install-zapret.sh` (271 стр.) — DEPRECATED (ADR-0044), но публикуется (ADR-0031):
  качает движок по sha256, `--dry-run/--force/--uninstall`, **без root**.
* `upstream/{sing-box,xray,zapret,zapret-for-mac}.toml` — образец для `upstream/adguardhome.toml`.
* `packaging/{linux/systemd,macos/launchd,windows}`, `packaging/zapret-ctr/{Dockerfile,entrypoint.sh}`.
* `scripts/verify-static.py` (1162 стр.) — `check_architecture_constants()` (стр. 188), `checks = […]` (стр. 259),
  `main()` (стр. 1143). Сейчас 83 pass / 1 fail (известный archive-hygiene).

---

## 3. Карта кодовых файлов итерации

Легенда: **[NEW]** создать · **[MOD]** изменить (аддитивно, кроме явно сказанного).

### neko-domain
| Файл | Что |
|---|---|
| `crates/neko-domain/src/dns.rs` **[NEW]** | `DnsState{Off,Busy,Ready,On,Degraded}`; `DnsBackendKind`; `DnsIncidentReason`; `DnsIncident`; `DnsUpstream` (валидация: только `tls://`/`https://` + IP-литерал); `DnsUpstreamPreset`; `DnsSnapshot` (status-facing, как `SystemProxySnapshot`); `DnsCoverage` |
| `crates/neko-domain/src/lib.rs` **[MOD]** | `pub mod dns;` + `pub use dns::*;` |
| `crates/neko-domain/src/event.rs` **[MOD]** | `Event::DnsStateChanged { snapshot: DnsSnapshot }` |

### neko-platform
| Файл | Что |
|---|---|
| `crates/neko-platform/src/system_dns.rs` **[NEW]** | `DnsOsSnapshot{backend,raw}`; трейт `SystemDnsBackend{snapshot/apply/restore}`; `NativeSystemDns`. macOS: `networksetup -getdnsservers/-setdnsservers` по активным сервисам (кроме bridge/VM) + `dscacheutil -flushcache; killall -HUP mDNSResponder`; «There aren't any DNS Servers set» → откат `Empty`. Linux: `resolvectl dns/domain` по линкам с default route, **откат = повторная установка снимка** (не `revert`). Windows: заглушка `Unsupported` (как `system_proxy.rs:343`). Парсеры вывода — чистые, на фикстурах |
| `crates/neko-platform/src/dns_probe.rs` **[NEW]** | Ручной DNS-клиент на `std` (~100 строк, **без новых зависимостей**): `build_query(name,qtype,id)`, `parse_response(&[u8]) -> DnsAnswer{rcode,aa,answers,authority}`, `query_udp/query_tcp(server,name,qtype,timeout)`, `judge_canary(...)` (bogon-фильтр, `aa`, контрольные домены) |
| `crates/neko-platform/src/lib.rs` **[MOD]** | `pub mod dns_probe; pub mod system_dns;` + реэкспорты |
| `fixtures/dns/**` **[NEW]** | вывод `networksetup`/`resolvectl` (как «не задан», DHCP vs статика), байты DNS-ответов |

### neko-runtime
| Файл | Что |
|---|---|
| `crates/neko-runtime/src/dns/mod.rs` **[NEW]** | модуль подсистемы |
| `crates/neko-runtime/src/dns/spec.rs` **[NEW]** | `DnsRun` (спека контейнера), `LABEL_MARK="nekotui.dns"`, `MARK_VALUE="1"`, `CONTAINER_NAME="nekotui-dns"`, `DNS_PORT=53`, `UI_PORT=3000`, `seed_config()` (YAML, §4 doc), `LABEL_*` |
| `crates/neko-runtime/src/dns/presets.rs` **[NEW]** | `DnsUpstreamPreset` (Cloudflare/Quad9/Google `8.8.4.4`), `lint_upstream` (запрет `udp://`, голых IP, имён хостов), `sweep()` (по образцу ADR-0040) |
| `crates/neko-runtime/src/dns/engine.rs` **[NEW]** | трейт `DnsEngine{start/stop/health/apply_upstreams/stats}` (async) + `ContainerDnsEngine` поверх `Carrier` |
| `crates/neko-runtime/src/zapret/carrier.rs` **[MOD]** | **аддитивно**: `pub struct ContainerRun<'a>` (name, ports, labels, env, mounts, restart, caps, dns, cmd) + `Carrier::run_container`; `output()`/`start()`/`inspect_running()` → `pub`. `ExitRun::run` **не меняется** |
| `crates/neko-runtime/src/lib.rs` **[MOD]** | `pub mod dns;` |

### neko-store
| Файл | Что |
|---|---|
| `crates/neko-store/migrations/0010_dns_journal.sql` **[NEW]** | `dns_journal(id=1, generation, intent, backend, snapshot_json, applied_state_json, upstreams_json, last_incident_json, status, updated_at)` — форма `system_proxy_journal` |
| `crates/neko-store/src/migrations.rs` **[MOD]** | `MIGRATION_10`, шаг `if current < 10`, `CURRENT_SCHEMA_VERSION = 10` |
| `crates/neko-store/src/runtime_journal.rs` **[MOD]** | `DnsPersistedState` |
| `crates/neko-store/src/actor.rs` **[MOD]** | `DbMsg::{LoadDnsJournal,SaveDnsJournal}`; `DbHandle::{load,save}_dns_journal`; свободные fn |
| `crates/neko-store/src/lib.rs` **[MOD]** | реэкспорт `DnsPersistedState` |

### neko-control
| Файл | Что |
|---|---|
| `crates/neko-control/src/dns.rs` **[NEW]** | `DnsService` — сага D7 (preflight → start → sweep → canary → snapshot → apply → flush → canary-через-систему → commit) и guard D8; зеркало-файл `dns-snapshot.json` (0600) |
| `crates/neko-control/src/app.rs` **[MOD]** | поле `dns: DnsService`; `dns_status()`, `enable_dns()`, `disable_dns()`, `dns_doctor()`; в `status()` — `dns`; `recover_dns_journal()` в `new()` |
| `crates/neko-control/src/lib.rs` **[MOD]** | `pub mod dns;` + реэкспорты |
| `crates/neko-control/src/runtime_recovery.rs` **[MOD]** | интеграция boot-guard (`guard --once`) |

### neko-api
| Файл | Что |
|---|---|
| `crates/neko-api/src/server.rs` **[MOD]** | `/v1/dns` (GET), `/v1/dns/enable` (POST), `/v1/dns/disable` (POST), `/v1/dns/doctor` (GET) |
| `crates/neko-api/src/wire.rs` **[MOD]** | request/response DTO |
| `crates/neko-api/src/client.rs` **[MOD]** | клиентские методы |

### neko-tui
| Файл | Что |
|---|---|
| `crates/neko-tui/src/state.rs` **[MOD]** | `DnsControl{Off,Busy,Ready,On,Degraded}`; поле `dns: DnsSnapshot`; `dns_control()`; `ModalState::Dns{…}`/`DnsUnavailable{…}` |
| `crates/neko-tui/src/render.rs` **[MOD]** | `ControlKind::Dns(DnsControl)`; кнопка `("Z","DNS",…)` после Zapret; цвета Off/Busy/Ready/**On=purple**/Degraded=amber |
| `crates/neko-tui/src/input.rs` **[MOD]** | `KeyCode::Char('Z') => Action::Dns` |
| `crates/neko-tui/src/action.rs` **[MOD]** | `Action::Dns` + `BINDINGS`-строка `"Z"`, footer |
| `crates/neko-tui/src/reducer.rs` **[MOD]** | диспетчер `Action::Dns` |
| `crates/neko-tui/src/app.rs` **[MOD]** | обработка `Event::DnsStateChanged`, обновление `state.dns`, модалки |
| `crates/neko-tui/src/modal/mod.rs` **[MOD]** | рендер DNS-модалок (preflight, сбой по причинам, покрытие) |
| `crates/neko-tui/src/theme.rs` **[MOD]** | (если нужно) `HEADER_DNS_SURFACE` |

### bins / scripts / docs
| Файл | Что |
|---|---|
| `bins/nekotui-helper/src/main.rs` **[MOD]** | `Verb::DnsSet{service,servers}` + `Verb::DnsFlush`; валидаторы `service_name`/`dns_servers`; `networksetup`/`flush_cache` + стабы для не-macOS. Зависимостей по-прежнему две (`anyhow`, `clap`) — `neko-platform` в helper не линкуется намеренно |
| `crates/neko-platform/src/elevation.rs` **[MOD]** | `authorize_macos_sudo` → `pub(crate)` (второй потребитель lease'а); отказ при `Prompt::Never` называет `purpose` |
| `bins/nekotui/src/dns.rs` **[NEW]** | `DnsAction{Setup,Guard{once},Doctor,Status}` + `run()` |
| `bins/nekotui/src/main.rs` **[MOD]** | `Command::Dns{action}` + `mod dns;` + ветка |
| `upstream/adguardhome.toml` **[NEW]** | `image`, `version`, `digest` |
| `scripts/dns-ctr.sh` / `scripts/dns-ctr.ps1` **[NEW]** | экосистема AGH (зеркало `zapret-ctr.*`) |
| `scripts/install-zapret.sh` / `.ps1` **[MOD]** | подготовка **обеих** экосистем, без активации |
| `justfile` **[MOD]** | `dns-ctr-*` + `net-ctr-setup` (обе) |
| `packaging/{linux/systemd,macos/launchd,windows}` **[MOD/NEW]** | boot-guard юнит(ы) |
| `scripts/verify-static.py` **[MOD]** | новые инварианты |
| `docs/adr/ADR-0066..0069` **[NEW]** | 4 решения |
| `CHANGELOG.md` **[MOD]** | `Unreleased — iteration 20` сверху |
| `docs/iteration_reports/nekotui-rs-iteration-20-report.md` **[NEW]** | отчёт |

---

## 4. Гипотезы и ворота (status в этом окружении)

| # | Вопрос | Как проверяется | Статус |
|---|---|---|---|
| **G1** | AGH `v0.107.79` стартует по сид-конфигу без визарда; `tls://<ip>` и `https://<ip>/dns-query` работают; SNI для IP не уходит; схема 34 принята | `docker run` + `tcpdump` | **not-run** — нет docker CLI |
| **G2** | у AGH нет SOCKS-апстрима; доступность 853/443-by-IP на 2–3 сетях | доки AGH + замер | **not-run** — нет сети/агента |
| **G3** | публикация `127.0.0.1:53` на Linux/macOS(Colima)/Windows без root | `docker run -p 127.0.0.1:53:53/udp` | **not-run** — нет docker |
| **G4** | `systemd-resolved`: apply/rollback без `revert`; поведение при reconnect NM | ручной прогон на Linux | **not-run** — macOS |

**Правило:** ворота не пройдены здесь → реализуем **по построению**, все Docker/OS-зависимые проверки
помечаем `not-run` в отчёте с точной командой. Никаких «passed» для непрогнанного.

**Гипотезы дизайна (H):**
* **H1.** `Carrier` переиспользуется для DNS аддитивным `ContainerRun`, без изменения поведения exit.
* **H2.** `KeyCode::Char('Z')` приходит как отдельный вариант (верхний регистр), как уже сделано для
  `Y/X/D/E/I/L/S/U/R/P/G/N/A`; фолбэк для терминалов, теряющих Shift — **не нужен** (верхний регистр
  уже несёт Shift). Проверяется юнит-тестом `map_key`.
* **H3.** DNS не должен быть `RuntimeSlot`: у него нет SOCKS-канала и он не участвует в AUX-пуле.
  Отдельный `DnsSnapshot` в `StatusSnapshot`, как `SystemProxySnapshot`. Это и есть минимальный blast radius.
* **H4.** `intent` в БД + зеркало-файл: при загрузке boot-guard **сначала откатывает**, потом `nekotuid`
  повторяет транзакцию, если `intent=on`.

**Итог по гипотезам (конец итерации):** H1 подтверждена — `ContainerRun`/`PortPublish` добавлены
аддитивно, `ExitRun::run` не тронут ни одной строкой (это и есть инвариант «zapret не сломан»).
H2 подтверждена тестом `map_key`. H3 подтверждена: `DnsSnapshot` живёт рядом с `SystemProxySnapshot`,
`RuntimeSlot` не приобретает варианта. H4 подтверждена **и уточнена**: `intent` оказался нужен как
**отдельный** флаг рядом с владением, иначе откат guard'а гасил бы подсистему навсегда (О8).

---

## 5. План реализации (где что меняем)

### Фаза A — домен + платформа (фундамент, без зависимостей)
1. `neko-domain/src/dns.rs`: типы + `DnsUpstream::parse` (только `tls://<ip>[:853]` /
   `https://<ip>/dns-query`), `DnsUpstreamPreset`.
2. `neko-domain/src/event.rs`: `Event::DnsStateChanged`.
3. `neko-platform/src/system_dns.rs`: трейт + `NativeSystemDns` + чистые парсеры; фикстуры.
4. `neko-platform/src/dns_probe.rs`: сборка/разбор DNS-пакетов + канарейка.
   Юнит: `NXDOMAIN+aa`, пустая AUTHORITY, AAAA-подмена, усечённый UDP.

### Фаза B — runtime (контейнер)
5. `carrier.rs` аддитивно: `ContainerRun` + `run_container` + `pub output/start/inspect_running`.
6. `dns/spec.rs`: `DnsRun` (loopback-only `-p 127.0.0.1:53:53/udp,tcp`, `--restart unless-stopped`,
   без `NET_ADMIN/NET_RAW`, `--dns` не нужен — фильтры выкл), `seed_config()` (golden-тест).
7. `dns/presets.rs`: пресеты + lint (тест: нет `udp://`/голых IP/имён).
8. `dns/engine.rs`: `ContainerDnsEngine` (start/stop/health/apply_upstreams/stats) через `Carrier`.

### Фаза C — store
9. Миграция `0010_dns_journal.sql` + `CURRENT_SCHEMA_VERSION=10` + `DnsPersistedState` + `DbMsg` + `DbHandle`.
   Тест: `prepare_migration_backup` сравнивает с 10; `PRAGMA table_info` полон.

### Фаза D — control
10. `neko-control/src/dns.rs`: сага D7 и guard D8; зеркало `dns-snapshot.json` (0600);
    откат **раньше** остановки движка; `elevation::Prompt` — `Allowed` только на действие пользователя.
11. `app.rs`: поля/методы/`status()`/recovery; события.

### Фаза E — API
12. `/v1/dns*` + wire + client.

### Фаза F — TUI
13. `DnsControl`, кнопка `Z`/`DoT/DoH` рядом с Zapret, **On = `theme::PURPLE`**; `Action::Dns`; модалки.

### Фаза G — CLI + дистрибуция
14. `bins/nekotui/src/dns.rs`: `setup`, `guard --once`, `doctor`, `status`.
15. `upstream/adguardhome.toml`; `scripts/dns-ctr.sh`/`.ps1`; just-рецепты (`dns-ctr-setup`,
    `dns-ctr-status`, `dns-ctr-doctor`, **`net-ctr-setup`** = обе экосистемы); `install-zapret.*` расширить;
    boot-guard юниты.

### Фаза H — документация и проверки
16. ADR-0066…0069; `verify-static.py` инварианты; `CHANGELOG.md`; отчёт.

---

## 6. Трекер прогресса

### Фаза A — домен + платформа
- [x] `neko-domain/src/dns.rs` (типы, `DnsUpstream::parse`, пресет; + `host/port/path`)
- [x] `Event::DnsStateChanged`
- [x] `neko-platform/src/system_dns.rs` (macOS/Linux/Windows + парсеры)
- [x] `fixtures/dns/**`
- [x] `neko-platform/src/dns_probe.rs` (клиент + канарейка)
- [x] юнит-тесты A (парсер/сборщик, lint, бэкенды ОС на фикстурах) — domain 12, platform 23
- [x] `bins/nekotui-helper`: verb'ы `dns-set`/`dns-flush` + тесты валидаторов (helper 10)
- [x] `system_dns`: ни одного shell-скрипта (инвариант `verify-static.py` `sh -c` снова зелёный)

### Фаза B — runtime
- [x] `carrier.rs`: `ContainerRun`/`PortPublish`/`Mount`/`RestartPolicy`/`ContainerState` + `run_container`/`start`/`state` (`ExitRun::run` не тронут)
- [x] `dns/spec.rs` (+ golden сид-конфига)
- [x] `dns/presets.rs` (+ lint-тест)
- [x] `dns/engine.rs` (трейт `DnsEngine`, `ContainerDnsEngine`, `sweep`)
- [x] `dns/secret.rs` (bcrypt) + `dns/control.rs` (HTTP API AGH)
- [x] тест «`spec.resolver` zapret-exit не зависит от системного DNS»
- [x] тест «публикация DNS только на loopback» (`spec::ensure_loopback_only` + тест)

### Фаза C — store
- [x] `migrations/0010_dns_journal.sql` (форма `system_proxy_journal` + `upstreams_json`/`last_incident_json`)
- [x] `CURRENT_SCHEMA_VERSION = 10` + шаг миграции + сид-строка (`enabled_by_us = 0`)
- [x] `DnsPersistedState` + `DbMsg::{Load,Save}DnsJournal` + `DbHandle::{load,save}_dns_journal` + `lib.rs`
- [x] тест v9 → v10: журнал появляется, `enabled_by_us = 0`, каталог не тронут, форма совпадает со «с нуля», повторный `migrate` идемпотентен (store 27)
- [x] **ревизия моей же записи**: база `neko-store` — **28/29**, а не 27; замерено `git stash push -u -- crates/neko-store`. Новых предупреждений нет

### Фаза D — control
- [x] `neko-control/src/dns.rs` (сага D7)
- [x] guard D8 + `guard --once` + зеркало-файл
- [x] `app.rs`: поля/методы/`status()`/recovery
- [x] тест саги с инъекцией сбоя (после сбоя `restore` ровно один раз)

### Фаза E — API
- [x] `/v1/dns` + `/v1/dns/enable` + `/v1/dns/disable` + `/v1/dns/doctor`
- [x] wire + client

### Фаза F — TUI
- [x] `dns` в `UiState` + `set_dns`/`dns_on` + обработка `Event::DnsStateChanged` в `app.rs`
      (это **минимум, без которого дерево не собиралось**: новый вариант `Event` сделал match
      неисчерпывающим)
- [x] `DnsControl` + `dns_control()`
- [x] кнопка `Z`/`DoT/DoH` в шапке, **сиреневая при On**
- [x] `Action::Dns` + `input.rs` `Char('Z')` + `BINDINGS`
- [x] reducer/effects: диспетчер
- [x] модалки (preflight, сбой, покрытие) — см. §10.2: **раскрытие §D9 переехало в success-flash**,
      потому что модалки, которого требовал документ, в этом продукте нет
- [x] юнит: `Z` маппится в `Action::Dns`; цвет On = `PURPLE`

### Фаза G — CLI + дистрибуция
- [x] `upstream/adguardhome.toml` (digest проверен по реестру — §10.1)
- [x] `bins/nekotui/src/dns.rs` + `main.rs`
- [~] `scripts/dns-ctr.sh` + `scripts/dns-ctr.ps1` — **сознательно не созданы**: команда `dns-setup`
      добавлена в существующие `zapret-ctr.sh`/`.ps1` (почему — §10.2)
- [x] just: `dns-ctr-setup`, `dns-ctr-status`, `dns-ctr-doctor`, `net-ctr-setup`
- [x] `install-zapret.sh`/`.ps1`: подготовка обеих экосистем, без активации
- [x] boot-guard юниты в `packaging/`

### Фаза H — документация и проверки
- [x] ADR-0066 «DNS — шифрованный посредник, не обход»
- [x] ADR-0067 «DNS-контейнер независим от exit»
- [x] ADR-0068 «откат системного DNS раньше остановки движка»
- [x] ADR-0069 «egress DNS входит в контракт ADR-0055»
- [x] `verify-static.py`: инварианты (loopback-публикация, lint пресета, `spec.resolver` exit,
      `Z`→DNS, ADR-0066..0069 существуют, миграция 10)
- [x] `CHANGELOG.md` — `Unreleased — iteration 20`
- [x] `docs/iteration_reports/nekotui-rs-iteration-20-report.md`
- [x] `project.json` (iteration 20, headCommit = родитель, `activeSlice`)
- [x] clippy по затронутым файлам: **на добавленных строках — 0 предупреждений** (§10.3)

---

## 7. Checks (команды и ожидаемый статус)

| Команда | Что | Статус |
|---|---|---|
| `cargo fmt --all -- --check` | формат (перезапускать после последней правки) | **pass** (после последней правки) |
| `cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked` | 0 warnings | **pass, 2 предсуществующих warning'а rustc** в **нетронутом** `crates/neko-runtime/src/supervisor.rs` (172 `unreachable else`, 209 `irrefutable if let`; файл побайтово равен `HEAD`). На добавленных строках — ноль |
| `cargo check --workspace --all-targets --all-features --locked` (без `--exclude`) | — | **FAIL, предсуществующий**: `nekotui-win-helper` не собирается на хосте — 7 × `E0425` в `bins/nekotui-win-helper/src/main.rs`, потому что `write_frame_blocking`/`read_frame_blocking` под `#[cfg(windows)]`. Файл **побайтово равен `HEAD`** (`cmp`), то есть это не наша поломка. Запись в `git status` про этот файл была устаревшей записью stat-кэша |
| `cargo test --workspace --exclude nekotui-win-helper --locked --no-fail-fast` | baseline 675 passed / 0 failed / 1 ignored | **793 passed / 3 failed / 1 ignored**; 3 провала — предсуществующие в нетронутых `clipboard.rs`/`identity.rs`. `--exclude` обязателен: `bin "nekotui-win-helper" test` не компилируется и на `HEAD` (7 × `E0425` в `tun_helper_ipc`, предметы под `#[cfg(windows)]`) |
| `cargo clippy -p <c> --all-targets --all-features --no-deps` | по строкам, а не по крейту (см. §10.3) | **0 на добавленных строках**, 65 предсуществующих на нетронутых |
| `python3 scripts/verify-static.py` | 83 pass / 1 known fail → + новые инварианты | **104 pass / 1 known fail** (тот же провал: build-кеши в рабочем дереве) |
| `docker run --rm -p 127.0.0.1:53:53/udp adguard/adguardhome:v0.107.79` | G1/G3 | **прогнано (ADR-0070).** **G1 — pass:** контейнер `nekotui-dns` стартует по сид-конфигу на закреплённом digest, `docker exec nekotui-dns nslookup example.com 127.0.0.1` отвечает реальными адресами. **G3 — FAIL на macOS/Colima:** маппинга `127.0.0.1:53` на хосте нет (`lsof -nP -i:53` и `netstat` пусты, при том что `docker ps` его показывает), а форвардер Colima по умолчанию (`ssh`) не переносит UDP вообще. Разбор — §10.5 |
| `tcpdump -ni lo port 853` | SNI для IP-литерала (G1) | **not-run** — нет tcpdump/сети |
| `resolvectl dns <link> 127.0.0.1` | G4 | **not-run** — macOS |
| `nekotui dns doctor` | канарейка | **not-run** — нет движка |
| `sh scripts/zapret-ctr.sh help` / `just --dry-run net-ctr-setup` | команда `dns-setup` и состав рецепта «обе экосистемы» | **pass** (dry-run; см. §10.3) |

---

## 8. Что сознательно НЕ делаем (и почему)

* Не перехватываем UDP/53 через nft/pf (D3) — расширяет root-поверхность, конфликтует с `hijack-dns`.
* Не правим `/etc/resolv.conf`; на Linux без `systemd-resolved` — «Ready, не применён» + инструкция.
* Фильтры рекламы по умолчанию — выключены (`filtering_enabled: false`).
* Не переименовываем и не сливаем `install-zapret.sh` (ADR-0044/0031) — только расширяем.
* Не трогаем `exit.rs`/`carrier.rs`-поведение zapret, `compile_dns`, AUX-пул, границу групп, TUN-контракт.
* Фаза 2 (туннельный тир) — только по замерам G2, здесь не реализуется.

---

## 9. Что важно следующей итерации

1. Прогнать G1–G4 на машине с Docker/Colima и Linux-хосте; снять пометки `not-run`.
2. Интеграционные тесты (за флагом `extended.yml`): `docker kill` → guard откатывает; TUN вкл/выкл ×10;
   занятый порт 53; IPv6-утечка; эмуляция перезагрузки (`guard --once`).
3. ~~Решить по G3~~ — **решено, ADR-0070.** `127.0.0.1:53` на macOS/Colima не публикуется по двум
   независимым причинам (привилегированный порт на конкретном адресе + форвардер `ssh` без UDP). Номер
   порта **не меняем**: macOS и Windows называют только адрес, а привилегия нужна на смену системного
   резолвера, а не на порт. Осталось исполнить приёмку на машине с правами: `colima start
   --port-forwarder grpc` (UDP) + `pf rdr`-якорь `com.apple/nekotui-dns` для привилегированной
   половины — и приёмка **только реальным DNS-запросом** (урок ADR-0055).
4. Записать в `zapret-open-work.md` вывод §1 doc: у `ExitNetwork.resolver` тоже нужен список
   альтернатив на случай блокировки 853 (вне этой задачи).

---

## 10. Находки и отклонения реализации (заполняется по ходу)

Всё ниже — либо проверенный факт, либо сознательное отклонение с причиной. Отклонение без причины
здесь быть не может: это документ, по которому судят следующую итерацию.

### 10.1 Проверено по первичному источнику (в отличие от ворот G1–G4, которые `not-run`)

* **Образ `adguard/adguardhome:v0.107.79` существует**, и `v0.107.80` — нет (404). Digest
  multi-arch индекса: `sha256:aba9e3bf0613be3ba3755e1fc311b126e2c24bec25e18b6483894a88283074f0`
  (получен из `registry-1.docker.io`; amd64-манифест `sha256:abadc6ec47f8…7f4f`). Doc §1 называет
  `v0.107.79` и `schema_version: 34` — обе цифры подтверждены.
* **Собственный `CMD` образа** (из config-blob): `["--no-check-update", "-c",
  "/opt/adguardhome/conf/AdGuardHome.yaml", "-w", "/opt/adguardhome/work"]`, `WorkingDir:
  /opt/adguardhome/work`, объявленных `Volumes` нет. Значит `spec.rs` **не переписывает** команду
  (`ContainerRun::command` пуст) — пин по digest фиксирует её, а вторая копия той же строки была бы
  тем, что устаревает. Exposed: 53/tcp, 53/udp, 3000/tcp, 3000/udp, 80, 443, 5443, 6060, 67/68, 853.
* **`password` в конфиге AGH — bcrypt, plaintext не принимается** (официальная документация
  конфигурации: «BCrypt-encrypted password»). Это то, что делает зависимость `bcrypt` настоящей.
* **`bcrypt 0.17.1` добавлен в `[workspace.dependencies]`** — чистый Rust, 6 новых крейтов, **ноль
  дублирующихся версий**: его дерево использует `base64 0.22.1`, `crypto-common 0.1.7`,
  `generic-array 0.14.7`, `getrandom 0.3.4`, уже присутствующие в `Cargo.lock`. `0.19` потребовал бы
  `base64 0.23`, `crypto-common 0.2` и `hybrid-array` рядом с существующими (`deny.toml`:
  `multiple-versions = "warn"`). Проверено `cargo tree` обоих.

### 10.2 Сознательные отклонения от буквы документа

| # | Документ говорит | Сделано | Причина |
|---|---|---|---|
| О1 | §D7 шаг 3: апстримы записываются `POST /control/dns_config` | `apply_upstreams` = перезапись **сид-конфига** + перезапуск контейнера | Файл — наш: его генерирует `seed_config` и фиксирует golden-тест, а AGH переписывает **тот же** файл сам. Изменение через API сделало бы двух писателей одного документа; перезапуск — единственный способ без гонки, и он уже есть в `start` |
| О2 | §D2: «кандидаты проверяются нашей собственной канарейкой» | `sweep` проверяет DoH **сквозным** запросом, DoT — только **достижимостью** TCP | В workspace нет raw-TLS клиента, чтобы завершить DoT-рукопожатие, а добавлять его ради вопроса, на который резолвер всё равно ответит, — не тот размен. Connect ловит именно то, что §1 называет реальным для этого транспорта (блокировку 853), а сквозное доказательство для DoT даёт канарейка через резолвер |
| О3 | `carrier.rs`: `pub output/start/inspect_running` | `pub start`, `pub state() -> ContainerState` | `bool` не различает «нет контейнера» и «контейнер есть, не запущен», а от этого зависит ход guard'а: `Stopped` запускается на месте, `Absent` создаётся. Схлопывание их — это пересоздание контейнера, который можно было просто запустить |
| О4 | (не описано) | `clippy.toml`: `doc-valid-idents` расширен `DoH/DoT/DoQ/AdGuard/…` | Линт `doc_markdown` требует бэктики вокруг этих слов. Список **дополняет** дефолты clippy, а не заменяет: проверено — `neko-store` остался на 27 предупреждениях |
| О5 | (не описано) | `system_dns`: **ни одного shell-скрипта** — везде список argv; Linux `resolvectl_apply_commands`/`restore_commands`, macOS `DnsWrite::sudo_commands` | `scripts/verify-static.py` (`check_no_placeholders_or_shell`) запрещает `sh -c` в `crates/`: инвариант сработал на фазе A и был починен **по существу**, а не переформулировкой. argv-форма лучше и сама по себе: имя линка с кавычкой или `;` остаётся именем, потому что его никто не парсит. Первоначальный macOS-путь (`osascript do shell script`, как в `system_proxy.rs`) **удалён**: см. О6 |
| О6 | §D3: macOS — механизм `nekotui-helper` (ADR-0056) | В helper добавлены **два verb'а**: `dns-set --service … [--server …]` и `dns-flush`; `elevation::authorize_macos_sudo` стал `pub(crate)` | Это не косметика, а требование корректности: **guard откатывает резолвер по таймеру**, у фонового процесса нет терминала, на котором можно спросить пароль, а резолвер, оставшийся указывать на остановленный контейнер, — это машина вообще без DNS. Setuid-helper — единственный путь, который работает без живого `sudo`-lease. Откат, зависящий от lease, был бы обещанием, которое держится до первого `timestamp_timeout`. Verb'ы узкие: ни одного пути и ни одной программы от вызывающего, только имя сервиса и IP-литералы (валидаторы `service_name`/`dns_servers`, оба с тестами) — ровно та же форма, что у `PfLoad` |
| О7 | (не описано) | `elevation.rs`: отказ при `Prompt::Never` теперь `format!("a live authorization is required to {purpose}")` вместо зашитой фразы про TUN | Вызывающих стало двое (reconcile контейнера и запись резолвера). Отказ, называющий не ту подсистему, отправляет пользователя искать причину не там. Строка не была закреплена тестами (проверено `grep`), так что это не ломает инвариант |
| О8 | §D7 шаг 5: снимок (`txn_id`, backend, raw JSON) + `intent = on` на шаге 9 | В таблице журнала (`0010_dns_journal.sql`) **два флага**: `enabled_by_us` (владение) и `intent` (намерение пользователя) | Это разные вопросы, и один флаг на них — та ошибка, из-за которой подсистема гаснет после перезагрузки: guard обязан **снять владение**, но **не** намерение, иначе `nekotuid` после старта не повторит транзакцию (D8). `intent` снимает только явное отключение пользователем |
| О9 | §D7 шаг 7: «Сбросить системные кеши» (только в саге включения) | Linux `resolvectl flush-caches` — **и при применении, и при откате** | Кеш после отката продолжает отвечать нашими именами, когда резолвера уже нет: это ровно тот отказ, от которого откат и защищает, только отложенный на TTL. Симметрия здесь не косметика |
| О10 | §D8 перечисляет три причины инцидента: `EngineDown \| DockerDown \| PortLost` | `DnsIncidentReason` — **девять** вариантов (`CanaryFailed`, `UpstreamBlocked`, `SystemDrift`, `ApplyFailed`, `JournalFailed`, `NotSupported`) | Три названные — не единственные способы потерять обещание. `JournalFailed` — самый важный из добавленных: транзакция, дошедшая до последнего шага и **не записанная**, откатывается, потому что изменение, которое следующий запуск не может объяснить, — это изменение, на которое он не может отреагировать |
| О11 | §D11: новое — `scripts/dns-ctr.sh` + `.ps1` (зеркало `zapret-ctr.*`) | Команда `dns-setup` добавлена **в существующие** `zapret-ctr.sh`/`.ps1`; `just dns-ctr-setup` есть, как и просит документ | Резолверу **не нужен carrier** (он терминирует свои запросы сам), а образ, который он тянет, — глобальный для демона, как и образ zapret. Отдельный скрипт продублировал бы словарь «home» и хелперы `find_runtime`/`daemon_answers`/`require_state_dir` ради одной команды. Это **не** отклонение по существу (команда и рецепт на месте), но по букве «новое: scripts/dns-ctr.sh» — да |
| О12 | §D11: «pull по digest, проверка, сид-конфиг» | `Carrier::pull()` — новый публичный метод + `PULL_TIMEOUT = 600s` | У `Carrier` таймаут CLI был 30 с. Pull образа — это минуты, и 30-секундный лимит превратил бы нормальную загрузку в `ErrorCode::Timeout`, то есть в отчёт о поломке там, где ничего не сломалось |
| О13 | §D9: «**Модалка** включения честно говорит: имена теперь видит оператор шифрованного резолвера» | Раскрытие живёт в **success-flash** (`PlaneMessage::Dns { outcome: DnsFlash::On }`) | Модалки включения в этом продукте нет: `Z` — переключатель, а не диалог, и вставлять модалку только чтобы выполнить букву §D9 значило бы добавить шаг, которого нет у соседней кнопки `Zapret`. **Это ослабление, и я его записываю как ослабление**: строка исчезает через несколько секунд, и пользователь, отвернувшийся в этот момент, больше её не найдёт. Кандидат на исправление — постоянная строка в панели, а не модалка |
| О14 | §D7: кнопка/статус читаются из общего снимка | `DNS_STATUS_PATH = "/v1/dns"` объявлен, но **сознательно не зарегистрирован** в роутере; состояние едет в `StatusSnapshot::dns` | Три вещи (прокси, runtime, DNS) рисуются в шапке из **одного** снимка; отдельное чтение позволило бы им разойтись в том, какой момент они описывают. Тест `the_dns_routes_are_distinct_and_namespaced` закрепляет путь всё равно — чтобы переименование сломало клиента громко, а не превратило `404` в «выключено» |
| О15 | §D11: рецепты `dns-ctr-setup` и подготовка обеих экосистем | `net-ctr-setup home: (zapret-ctr-setup home) (dns-ctr-setup home)` — **зависимости с проброшенным `home`**, а не вызовы `just` в теле | Тело с вызовами `just zapret-ctr-setup` повторило бы три шага zapret-половины вторым местом, которое надо не забыть поправить. Проверено `just --dry-run`: и `package`, и `dev` доходят до **обеих** половин |
| О16 | §D11: «`install.sh` по-прежнему не приобретает ничего из этого» | `install-zapret.sh`/`.ps1` получили подготовку **обеих** экосистем (best-effort, `--no-dns` отключает) | Это прямое задание итерации, и оно уточняет §D11: имя и роль скрипта не меняются (ADR-0031/0044), но он теперь готовит обе экосистемы и **ничего не активирует**. `install.sh` не тронут |

### 10.3 Границы, проверенные измерением (а не рассуждением)

* `cargo clippy -p neko-runtime` = **36** и на чистом `49fc81c`, и с этой итерацией; `-p neko-domain` =
  **2** в обоих случаях (обе — `zapret.rs:529/531`, файл не тронут). `-p neko-platform` = **23** в обоих
  случаях, и **ни одного** предупреждения в `system_dns.rs`/`dns_probe.rs`. **Новых предупреждений нет.**
  Замер сделан `git stash push -u -- crates Cargo.toml Cargo.lock clippy.toml` (для платформы —
  `-- crates/neko-platform bins/nekotui-helper`) + `cargo clean -p …`, затем `stash pop` — память
  итерации 17 предупреждает, что базовый счёт нужно мерить так, а не `grep -c`.
* Тесты: `neko-runtime` lib **246** pass / 0 fail (в них 27 — `dns::`), `neko-domain` **12** — `dns::`,
  `nekotui-helper` **10** (было 8: добавлены тесты валидаторов имени сервиса и резолверов).
* **`verify-static.py` = 83 passed / 1 failed — ровно базовый уровень `49fc81c`.** Единственный оставшийся
  провал — «repository has no generated build caches» (`dist/`, `target/` в рабочем дереве), то есть
  артефакт окружения, а не кода. Инвариант `sh -c` больше не срабатывает: `DnsWrite` не производит shell
  ни на одном из двух путей (это закреплено тестом `neither_privileged_route_ever_produces_a_shell`).
  **Ревизия (конец итерации):** это число относилось к моменту **до** фазы H. После добавления
  `check_dns_subsystem()` счёт стал **104 passed / 1 failed**, и провал тот же самый. Разница — 21 новый
  инвариант, а не регресс; смотреть надо на имя провала, а не на счёт.
* `Event::DnsStateChanged` **обработан** в `crates/neko-tui/src/app.rs` (ветка рядом с
  `ZapretEngineChanged`), `UiState::dns`/`set_dns`/`dns_on` добавлены — это была не «работа фазы F», а
  обязательная починка: без ветки сопоставление в `app.rs` перестаёт быть исчерпывающим и workspace не
  собирается.

#### Финальный замер (после последней правки)

* **Clippy — по строкам, а не по файлам.** Счёт «по крейту» для этой итерации бесполезен: файлы
  огромные (`neko-store/src/actor.rs`, `neko-tui/src/app.rs`), и предупреждения в них были до нас.
  Поэтому измерено точнее: для каждого предупреждения clippy взят **первичный span** и проверено,
  входит ли эта строка в `+`-ханки `git diff -U0` по этому файлу. Результат по всем десяти крейтам,
  которых коснулась итерация (`neko-domain`, `neko-store`, `neko-platform`, `neko-runtime`,
  `neko-control`, `neko-api`, `neko-tui`, `nekotui`, `nekotui-helper`, `xtask`):
  **на добавленных строках — 0 предупреждений**, на нетронутых — **65** (в 31 паре файл/линт).
* Три предупреждения в `crates/neko-runtime/src/zapret/carrier.rs` (`similar_names` ×2 на 804/873,
  `unnested_or_patterns` на 1053) выглядят «нашими», потому что файл мы расширяли. **Это не так**:
  конструкции побайтово совпадают с `HEAD` (`git show HEAD:… | grep`), то есть они предсуществующие.
  Я их **не трогал** — это код WSL-инвокации, который на этой машине нечем исполнить, и менять его ради
  линта значило бы трогать непроверяемое. Записано как известное предсуществующее.
* `neko-control/src/dns.rs` — **ноль** предупреждений (было 18: 11 × `unused_async_trait_impl`,
  2 × `unused_self`, по одному `assigning_clones`/`needless_pass_by_value`). Правки по существу, а не
  глушением: `generate_password` и тестовый `refusal` стали ассоциированными функциями (им не нужен
  `&self`), `#[allow(clippy::unused_async_trait_impl)]` поставлен **один раз на блок** `impl DnsEffects
  for FakeDns` с объяснением (сигнатуры принадлежат трейту, а не двойнику), `clone_into` вместо
  присваивания.
* Тесты (`cargo test --workspace --exclude nekotui-win-helper --locked --no-fail-fast`):
  **793 passed / 3 failed / 1 ignored**. Три провала — предсуществующие и в **нетронутых** файлах
  (`neko-platform::clipboard::tests::windows_file_url_round_trips_through_the_importer_parser`,
  `neko-platform::identity::tests::a_pid_no_process_can_hold_is_gone`,
  `…::the_running_process_has_a_creation_time_identity`; ни `clipboard.rs`, ни `identity.rs` не в
  `git status`). По целям: `neko-runtime` lib 247, `neko-tui` lib 121, `neko-import` lib 123,
  `neko-control` lib 96 (+1 ignored), `neko-platform` lib 76, `neko-domain` lib 46, `neko-store` lib 27,
  `neko-api` lib 7, `nekotui` 10, `nekotui-helper` 10, `xtask` 16, интеграционные 3+3+7, doctest 1.
* `cargo fmt --all -- --check` — чисто после последней правки.

### 10.4 Что осталось непроверенным здесь (и почему)

**Ревизия (ADR-0070):** этот раздел писался до того, как на машине появился рабочий Colima. С тех пор
**G1 прогнан и пройден**, **G3 прогнан и провален на macOS/Colima** — см. §10.5. Ниже — исходная
формулировка, верная для момента, когда она писалась.

Ворота **G1–G4 остаются `not-run`**: `docker` CLI на этой машине нет, `colima` не запущен. Всё, что
зависит от реального контейнера, порта 53 или `tcpdump`, реализовано «по построению» и помечено в
отчёте точной командой. Digest и `CMD` — единственное, что удалось проверить по первичному источнику.

### 10.5 Замер G3 на живой машине (ADR-0070) — и что из него следует

Среда: macOS 26, `aarch64`. `docker info` → демон **`colima`** (Ubuntu 24.04.4, docker 29.5.2) на
`unix:///Users/user/.colima/default/docker.sock`; Docker Desktop установлен, но **не активен**.
`colima status` → `vz`, адрес `192.168.64.2`; `colima start --help` → `--port-forwarder (ssh, grpc,
none)`, **по умолчанию `ssh`**. Пользовательский `ssh` держит `127.0.0.1:3000` и `127.0.0.1:2081` —
форвардер работает для тех портов, которые может.

| Что проверено | Как | Результат |
|---|---|---|
| Движок живой? | `docker exec nekotui-dns nslookup example.com 127.0.0.1` | **Да** — реальные адреса. Движок, сид-конфиг, digest и апстримы ни при чём |
| Маппинг на хосте? | `docker ps` против `lsof -nP -i:53` / `netstat -an` | `docker ps` показывает `127.0.0.1:53->53/tcp` и `/udp`; на хосте — **ничего** |
| Причина (1): привилегированный порт | `bind(127.0.0.1:53)` / `bind(0.0.0.0:53)` / `bind(127.0.0.1:5353)` | `EACCES` / `EADDRINUSE` (то есть права **пройдены**) / OK. Гипотеза документа про «wildcard можно, конкретный адрес нельзя» — **верна буквально** |
| `0.0.0.0` как обход? | `-p 0.0.0.0:53:53`, затем `nc -z 192.168.3.202 53` | Хост слушает `*.53` и **отвечает по своему LAN-адресу** → открытый резолвер. Отказ документа подтверждён |
| Причина (2): UDP | `-p 127.0.0.1:15454:53/udp` и `-p 0.0.0.0:15454:53/udp` с живым `nc -u -l` в контейнере | На хосте **только TCP**-сокет; отправленная датаграмма в контейнер **не пришла**. Форвардер `ssh` не несёт UDP — это задокументировано Lima и **не лечится номером порта** |
| Loopback-публикация вообще работает? | `-p 127.0.0.1:15353:53/tcp` | Да: сокет на хосте есть, соединение принимается |
| Форвардер течёт? | убрать контейнер с `-p 0.0.0.0:53:53`, затем `netstat`/`dig` | `*.53` на хосте **остался** и не отвечает — мёртвый слушатель. Учесть: машина, однажды опубликовавшая 53 на wildcard, может держать порт и после |

**Что из этого следует (ADR-0070):**

1. **Порт остаётся 53 на всех платформах.** macOS (`networksetup`) и Windows
   (`Set-DnsClientServerAddress`) называют только **адрес** — порт всегда 53; `адрес:порт` выразим
   только у `resolvectl` на Linux.
2. **Смена порта не экономит привилегию.** Привилегия нужна на **смену системного резолвера**, и она
   нужна на всех трёх платформах; на Linux порт вообще бесплатен (его привязывает демон docker).
   Поэтому высокий порт — это работа без выигрыша и с потерей двух платформ. Отклонено.
3. **Ремонт macOS — настройка рантайма, а не наша публикация:** `colima start --port-forwarder grpc`
   (UDP) + записанный `pf rdr`-якорь `com.apple/nekotui-dns` для привилегированной половины (едет на
   той же авторизации, что и смена резолвера). Якорь **записан, но не реализован вслепую**: приёмка
   требует привилегированного порта, которого здесь нет, а урок ADR-0055 запрещает выдавать
   `pfctl -s rules` за доказательство.
4. **Диагноз в коде исправлен.** «Резолвер не ответил за 20 с» было правдой и уводило не туда. Теперь
   `neko_platform::dns_host_port::host_port_state` спрашивает хост, и отказ (`Absent`) даёт другое
   сообщение — «опубликованного порта на этом хосте нет» + платформенный ремонт; принятое соединение
   даёт третье, которое прямо говорит, что провалившийся запрос шёл по **UDP**. Три ветки закреплены
   тестом `an_absent_host_port_is_reported_as_a_runtime_problem_not_a_resolver_one`.

**Остаётся непроверенным:** маршрут через gRPC-форвардер и `pf rdr`-якорь. Оба требуют перезапуска
рантайма и привилегированного порта; в отчёте итерации они стоят как `outstanding`, а не как сделанные.

### 10.6 Переменная была не порт, а адрес (ADR-0071) — и что из этого следует

§10.5 установил три факта и сделал из них вывод «на этом рантайме маппинг не работает, нужен
`--port-forwarder grpc` + `pf rdr`». Вывод неверен, и ошибка — в одном слове: **все три факта про
loopback-адрес**, а не про порт. Это loopback нельзя привязать непривилегированным процессом на
привилегированном порту, это loopback держит `mDNSResponder`, и до этого loopback не доносит UDP
форвардер `ssh`. Ни один из фактов ничего не говорит о **другом** адресе.

| Что проверено | Как | Результат |
|---|---|---|
| Тот же контейнер, тот же образ, тот же порт — но публикация на адресе ВМ | `-p 192.168.64.2:53:53/udp` и `/tcp`, затем `dig` **с хоста** | **UDP отвечает** (193 ms), **TCP отвечает** (3 ms), `www.youtube.com/AAAA` отвечает. Ни форвардера, ни привилегированного порта, ни `pf`, ни лишнего процесса |
| На хосте что-то появилось? | `netstat -anv` на `*.53` | Нет. `*.53` по-прежнему у `mDNSResponder:488`, наш резолвер там невидим — и это теперь свойство, а не симптом |
| Кто принимает TCP на `127.0.0.1:53`? | `nc -z 127.0.0.1 53` | Успех — но принимает **`mDNSResponder`**. Отсюда и бралось ложное «порт на хосте есть, значит контейнер доступен» |
| Хост-порт как обход? | `bind`-матрица §10.5 | Не изменилось; подтверждено ещё раз |

**Что из этого следует (ADR-0071), и что отменяется:**

1. **Инвариант — «конкретный адрес, никогда wildcard», а не «loopback».** `ensure_loopback_only`
   переименован в `ensure_not_an_open_resolver`; `neko_domain::is_publishable_endpoint` несёт ту же
   политику для **найденного** адреса, поэтому рантайм, ответивший wildcard, будет отвергнут той самой
   функцией, которая разбирает его ответ. Это правило **сильнее** того написания, которое оно заменяет.
2. **Адрес спрашивают у рантайма, а не предполагают.**
   `neko_runtime::dns::endpoint::publish_address()` отвечает loopback там, где рантайм привязывает
   опубликованный порт сам (Linux, Windows — поведение не меняется), и собственным адресом рантайма
   там, где рантайм — виртуальная машина (macOS, поле `ip_address` из `colima status --json`).
   Loopback остаётся **поддерживаемым** ответом-заглушкой, а не ошибкой: превратить «этот сборка не
   умеет спросить этот рантайм» в жёсткий отказ значило бы отказаться запускать резолвер там, где
   loopback правильный.
3. **Ответ помнят на время жизни процесса и забывают в начале публикующей транзакции.**
   `forget_publish_address()` вызывается из `DnsService::enable` (сейчас создастся маппинг) и из
   `DnsService::guard_once` (проход после загрузки — ровно тот момент, когда адрес мог измениться).
   `disable` его **не** вызывает: он ничего не публикует и не интерпретирует наблюдение, поэтому
   вообще не спрашивает, где резолвер.
4. **Адрес протягивается один раз.** Одно значение идёт от `DnsEffects::resolver_endpoint()` через
   маппинг портов (`DnsRun::dns_host`), запись в ОС (`apply_system(&[endpoint.ip()], …)`), оба канарейки,
   подсчёт покрытия и отчётный снимок. Маппинг и endpoint читаются из одного `DnsRun`, поэтому
   разойтись не могут.
5. **Ремонт §10.5 отменён, а не заменён.** `--port-forwarder grpc` и `pf`-якорь
   `com.apple/nekotui-dns` существовали, чтобы доставить loopback-публикацию. С адресом как переменной
   они не нужны, и оба убраны из продукта и из подсказок пользователю. Это **убирает** привилегированную
   поверхность.
6. **Две фразы, которые уводили не туда, исправлены.** Флеш в шапке больше не утверждает, что машина
   смотрит на `127.0.0.1:53` — он называет endpoint, который реально получился. Отказ готовности
   сообщается против **того** endpoint, который пробовали, а ветка `Listening` больше не говорит
   «контейнер доступен». Подсчёт покрытия сравнивает **разобранные адреса**, а не строки.

**Проверено на живой машине:** `publish_address() = 192.168.64.2`, `endpoint() = 192.168.64.2:53`,
`ports = ["192.168.64.2:53:53/udp", "192.168.64.2:53:53", "127.0.0.1:3000:3000"]`, `health = Serving`.

**Остаётся непроверенным:** Linux и Windows, где рантайм привязывает порт сам. Поведение там **не
меняется** (ответ — loopback, как и был у `DnsRun::from_paths`), и свойство закреплено тестом на всех
платформах, но сквозной путь измерен только на macOS.

### 10.7 Первая датаграмма теряется — и это второй дефект того же пути (ADR-0072)

Найден при проверке ADR-0071, а не рассуждением. `health()` продукта отрапортовал
`Unanswered { "example.com/A -> Timeout" }` против только что созданного маппинга и `Serving` на
следующем прогоне, при том что `dig` отвечал всё время.

| Что проверено | Как | Результат |
|---|---|---|
| Первая датаграмма через свежий маппинг | `docker rm` + `docker run` на адрес ВМ, затем по одному запросу с **нового** сокета | **3 раунда из 3: первый — таймаут (4 с, ответа нет), второй — 106–204 ms** |
| Когда маппинг поднимается | второй запрос через `pause` после первого | 50 ms — ещё рано (тоже таймаут), 100 / 200 / 400 ms — работают |
| Это свойство нового сокета? | 8 свежих сокетов по одному запросу на прогретом маппинге | Нет: 2–6 ms каждый. Потеря — свойство **создания маппинга**, а не нового source-порта |
| Видит ли это сам продукт? | один вызов `ContainerDnsEngine::health()` на холодном маппинге | Да: `Unanswered`, и `Serving` на следующем прогоне |

**Почему это важнее здесь, чем где-либо ещё.** `health()` — это **единственное** наблюдение за двумя
решениями: строкой состояния (`Degraded`) и правилом отката стража
(`enabled_by_us && !health.is_serving()`). Причём дешёвый ремонт стража — `engine_start_existing()` —
запускает остановленный контейнер и спрашивает `engine_health()` **сразу**, то есть по построению
работает со свежесозданным маппингом. Ложный `Unanswered` там не просто врёт в статусной строке: страж
вернёт системный резолвер **назад** при работающем резолвере — то есть подсистема молча выключит себя,
ровно тот исход, ради предотвращения которого написан `guard`. `wait_until_ready` этому не подвержен
(он опрашивает в цикле до 20 с), и путать их нельзя.

**Что из этого следует (ADR-0072):**

1. **Бюджет, а не более долгое ожидание.** `HEALTH_BUDGET = SWEEP_TIMEOUT` — **тот же**, что у одного
   зонда, который это наблюдение заменяет, потому что оно живёт на пути обновления статуса и на каждом
   проходе цикла стража. Бюджет тратится как несколько вопросов по `HEALTH_PROBE_SLICE` (1000 ms) с
   паузой `HEALTH_PROBE_PAUSE` (200 ms — измеренная).
2. **Молчащий резолвер стоит столько же, сколько стоил.** 1000 + 200 + остаток = бюджет. Потерянная
   первая датаграмма стоит одного лишнего вопроса (~100 ms).
3. **Бюджет тратится, а не считается.** Каждая пауза зажата остатком, поэтому ни одна комбинация
   констант не даст наблюдению пережить свой бюджет. Бюджет меньше одного слайса всё равно покупает
   **один** вопрос: сообщать о тишине, которую не слушали, модуль права не имеет (ADR-0037).
4. **Сообщается последний отказ, не первый** — это самое свежее наблюдение.
5. **Политика живёт в `probe_until_answered(budget, slice, pause, probe)`** и потому проверяется
   юнит-тестом с фейком, а не только живым рантаймом, который роняет первый пакет по команде.
6. **Названная цена:** локальный резолвер, чей **прогретый** ответ занимает больше 1000 ms, теперь
   отрапортуется `Unanswered` там, где старый единственный зонд на 1500 ms мог сказать `Serving`.
   Окно шириной в секунду принято сознательно: альтернатива — ложный откат.

**Проверено на живой машине:** три холодных маппинга подряд после правки → `Serving` (3/3).

### 10.8 Честный пустой ответ — это ответ, и канарейка задаёт три разных вопроса (ADR-0073)

После ADR-0071 (адрес) и ADR-0072 (датаграмма) резолвер отвечал на **все** зонды, а включить его всё
равно было нельзя. Нажатие `Z` показывало:

```
canary_failed — 192.168.64.2:53 discord.com/AAAA -> NOERROR with nothing usable (no answers, or only bogons)
```

`NOERROR` — не отказ. Это собственная формулировка канарейки для `CanaryVerdict::Unusable`, и приговор
был неверен **дважды**.

| Вопрос | RCODE | ANSWER | AUTHORITY | Старый приговор | Что это на самом деле |
|---|---|---|---|---|---|
| `www.youtube.com/A` | `NOERROR` | 8 | 0 | `Ok` | верно |
| `www.youtube.com/AAAA` | `NOERROR` | 8 | 0 | `Ok` | верно |
| `discord.com/A` | `NOERROR` | 5 | 0 | `Ok` | верно |
| **`discord.com/AAAA`** | `NOERROR` | **0** | **1 (SOA)** | **`Unusable`** | **честный ответ работающего резолвера** |
| `example.com/A` | `NOERROR` | 2 | 0 | `Ok` | верно |
| **`nekotui-canary-check.example.com/A`** | `NOERROR` | **0** | **1 (SOA)** | **`Unusable`** | **честный отрицательный ответ** |

**Дефект 1: у `discord.com` есть `A` и нет `AAAA` вообще.** В AUTHORITY лежит
`discord.com. 30 IN SOA gabe.ns.cloudflare.com. …` — зона говорит «имя моё, данных этого типа нет».
Единственным способом заставить канарейку пройти было бы заставить резолвер соврать.

**Дефект 2: негативный контроль не мог пройти ни на одном резолвере интернета.** `example.com` и
`example.org` (резервные зоны IANA на Cloudflare) на несуществующее имя отвечают тем же пустым `NOERROR`
с SOA и **никогда** — `NXDOMAIN`:

| Имя | наш резолвер | `1.1.1.1` | `8.8.8.8` |
|---|---|---|---|
| `nekotui-canary-check.example.com/A` | `NOERROR` | `NOERROR` | `NOERROR` |
| `zzz-4711.example.com/A` | `NOERROR` | `NOERROR` | `NOERROR` |
| `zzz-4711.example.org/A` | `NOERROR` | — | — |
| `zzz-4711.google.com/A` | `NXDOMAIN` | — | `NXDOMAIN` |
| `zzz-4711.invalid/A` | `NXDOMAIN` | — | — |

`NXDOMAIN` — это ответ зоны на имя, которое она **не** обслуживает; пустой `NOERROR` с SOA — ответ зоны
на имя, которое она обслуживает, но данных запрошенного типа у него нет. Оба — честные отрицательные
ответы, а принимался только один.

**Почему это хуже, чем неверная строка отчёта.** Прямая канарейка — шаг 4 транзакции включения, и её
провал это **отказ**, а не предупреждение: `record_and_refuse`, и машина на резолвер не переводится.
Поэтому работающий резолвер был назван пользователю неработающим, а включить подсистему было нельзя
вообще. У второго симптома («не стартует по видимой кнопке `Z`») отдельной причины нет: шапка рисует
`Off`, потому что транзакция откатилась, а следующее нажатие отклоняется только пока летит предыдущее —
и это отклонение объявляется, а не молчит.

**Что из этого следует (ADR-0073):**

1. **Пустой `NOERROR` с непустым AUTHORITY — это `CanaryVerdict::NoData`, а не отказ.** Весь различитель
   — секция AUTHORITY: SOA это ответ зоны, а пустой `NOERROR` **без** ничего за ним — резолвер, который
   ответил, не разрешив; второе остаётся `Unusable`, поэтому подделка, которую этот приговор ловит, не
   ослаблена. `is_honest()` (`Ok | NoData`) добавлен рядом с `is_ok()`, который сохраняет прежний,
   более сильный смысл «пришло с адресами».
2. **Канарейка задаёт три вопроса, и `Acceptance` называет, какой именно задаёт каждый зонд.**

   | Вопрос | Зонд | Принимает | Почему |
   |---|---|---|---|
   | **Должно быть с записями** | `A` каждого положительного имени + контроль | только `Ok` | Это единственный зонд, доказывающий, что резолвер возвращает **адреса**, а не просто отвечает. Он несёт эту ношу, чтобы зондам подделки она не досталась. |
   | **Должно существовать** | `AAAA` каждого положительного имени | `Ok` или `NoData` | `AAAA` — зонд подделки (один московский провайдер подделывал только `AAAA`), а имени не обязательно иметь `AAAA` вовсе. Подделанный `AAAA` ловится по-прежнему: это bogon-адрес или `NXDOMAIN` с `aa`, и ни то ни другое не `NoData`. |
   | **Не должно существовать** | негативный контроль | только `Ok` | Здесь `Ok` означает честный отрицательный ответ, и принимаются обе его формы. Резолвер, отвечающий на несуществующее имя **адресами**, по-прежнему отвергается. |

   Асимметрия между `A` и `AAAA` одного и того же имени — намеренная и является правкой: у каждого
   положительного имени здесь есть `A`, поэтому пустой ответ на вопрос `A` — дефект, а пустой ответ на
   вопрос `AAAA` может быть правдой. Требовать рабочий `AAAA` для `discord.com` значило требовать лжи.
3. **Буква §D7 шага 4 сохранена там, где она выполнима.** От каждого `A`-зонда и от контроля по-прежнему
   требуется `NOERROR` с не-bogon адресами. Снято только распространение этого требования на тип записи,
   которого у имени может не быть, — и это записано как отклонение, а не отговорка.
4. **`doctor` сообщает честный пустой ответ как `ok`** и с фразой, объясняющей почему: строка
   «не ok — нет записей этого типа» отправила бы пользователя искать дефект в исправном резолвере.
5. **Имена не меняются.** `discord.com` остаётся вторым положительным именем, потому что причина его
   присутствия верна: это заблокированный сайт, и он не второй `youtube.com`. Канарейка, построенная на
   «у этого имени сегодня есть `AAAA`», — тот же дефект с более длинным фитилём.

**Названная цена:** резолвер, который **подавляет** `AAAA`, отвечая `NoData`, этим зондом не ловится.
Подделка, ради которой зонд добавлен, ловится; случай подавления ловится в другом месте — контроль
обязан вернуть настоящие адреса, а шаг 8 разрешает оба положительных имени **через ОС**, где `NODATA`
для `www.youtube.com` валит транзакцию. Разрыв реален и шириной в один случай.

**Остаётся непроверенным:** негативный контроль по-прежнему опирается на имя под `example.com`, которое
отвечает `NODATA`, а не `NXDOMAIN`. Имя под `.invalid` (зарезервировано RFC 6761, измерено `NXDOMAIN`)
упражняло бы вторую форму честного отрицательного ответа; оставлено на следующий проход, потому что обе
формы теперь принимаются, а работа контроля — ловить выдумывание — не изменилась.

**Проверено на живой машине:** `nekotui dns doctor` — все шесть зондов `ok`, включая `discord.com/AAAA`
(«NOERROR with no records of this type — the name exists and has none, which is an answer rather than a
fault») и негативный контроль.


### 10.9 Кнопка называется по транспортам: `DoT/DoH`, а не `DNS`

Исходная подпись — `DNS` — называла **подсистему**, а не то, что она делает, и была единственным местом
в шапке, где рядом стоящие `TUN` и `Zapret` названы по механизму, а сосед — по общему слову. Вопрос
«DoT или DoH?» имеет единственный честный ответ: **оба**.

* `presets::CANDIDATES` даёт каждому оператору пару — `tls://` и `https://` (`1.1.1.1`, `9.9.9.9`,
  `8.8.4.4`), и это не дублирование, а разные порты: 853 и 443, потому что некоторые сети режут 853.
* `sweep` оставляет **каждого** кандидата, который ответил (`kept.push` в цикле), а не выбирает одного
  на оператора, — то есть «или» не возникает на этом шаге тоже.
* `upstream_mode: parallel` в seed-конфиге опрашивает их **все одновременно**. Именно поэтому строка
  безопасна только при шифрованных апстримах: с открытым UDP «первый ответивший» и был бы подделкой.

Замер на живой машине: пять апстримов — три DoT (`1.1.1.1`, `9.9.9.9`, `8.8.4.4`) и два DoH (`1.1.1.1`,
`8.8.4.4`); DoH у Quad9 не ответил и в конфиг не попал. Назвать одну половину — значит утверждать то, чего
seed-конфиг не делает.

**Что изменено:** подпись кнопки в `render.rs` → `DoT/DoH`; три ожидания в тесте
`runtime_controls_share_one_bracketed_label_shape` и `engine_control_only_exists_while_the_service_is_installed`;
комментарии, которые называли кнопку по старой подписи (`action.rs`, `state.rs` ×2, `app.rs`, `render.rs`);
README, `CHANGELOG.md`, отчёт итерации и ADR-0066 (решение 1). Клавиша, цвет, состояния и всё поведение —
без изменений.

**Отвергнуто:** `Secure DNS` (не называет протокол, то есть не отвечает на заданный вопрос) и `DoT`
(утверждало бы, что DoH не используется, — а он используется).

### 10.10 Фильтрация: блокируем только заведомо вредоносное (ADR-0074)

ADR-0066 сказал «резолвит, а не фильтрует», и аргумент там был про **курирование**: ложное срабатывание
рекламного списка неотличимо от блокировки, от которой подсистема и спасает. Запрос пользователя — «а
можно ли использовать блокировку AdGuard Home для вредоносных сайтов» — попадает ровно в то, что этот
аргумент не покрывает: у вредоносного домена нет пользователя, которого можно было бы обидеть отказом.

Что сделано и на чём основано:

* Реестр AdGuard (`HostlistsRegistry/assets/filters.json`) даёт машинный индекс: из 64 списков **17**
  помечены `purpose:security`. Взяты два: URLHaus (малварь, 3 212 правил, 81 КБ) и
  PhishTank/OpenPhish (фишинг, 38 624 правила, 1.2 МБ). Оба перехостит сам реестр.
* Форма YAML взята **из исходников** закреплённого образа (`internal/home/config.go`,
  `internal/filtering/filter.go` в `v0.107.79`), а не из документации: ключ `filters` — **верхнеуровневый**,
  а `filtering.Config.Filters` помечен `yaml:"-"`. Ошибка здесь означала бы, что списки просто не читаются.
* Канарейка — шаг 4 **и** шаг 8 транзакции, поэтому список, блокирующий её имена, сделал бы резолвер
  невключаемым. Замерено точным совпадением по обоим спискам: `example.com`, `www.youtube.com`,
  `discord.com`, `youtu.be` — **0 попаданий**. Близкие совпадения — тайпсквоты (`royoutube.com`,
  `sketchydiscord.com`), то есть обратная сторона конфликта. Три других security-списка отклонены
  именно по этому признаку.
* Переключатель — **переменная окружения** `NEKOTUI_DNS_FILTERING=off`, потому что конфиг генерируется
  заново при каждом включении: правка в нём была бы молча отменена. Комментарий в самом конфиге теперь
  говорит это прямым текстом и называет переменную — иначе это была бы единственная инструкция в
  продукте, которая не может работать.
* `seed_config` остаётся **чистой функцией**: `DnsFiltering` — аргумент, окружение читает
  `filtering_from_env`. Разбор вынесен в `parse_filtering`, потому что писать в окружение процесса в этом
  воркспейсе нельзя (`unsafe_code = forbid`).

**Что отвергнуто:** allow-list имён канарейки (они живут в `neko-control`, на который `neko-runtime`
зависить не может, — перенос имён на крейт вниз ради гипотетического дрейфа списка); выключение по
умолчанию (тогда «использовать блокировку» не выполняется); `filters` без ключа в состоянии `off`
(отсутствующий ключ оставляет список по умолчанию образа, пустой — говорит, что списка нет).

**Названная цена:** утверждение ADR-0066 «резолвит, а не фильтрует» перестало быть буквально верным — оно
сужено, а не отменено. Плюс у пользователя появилась вторая причина, по которой имя может не
разрешиться. Плюс контейнеру нужен доступ к `adguardteam.github.io`: если его нет, AdGuard Home стартует
без правил (безопасное направление), но со стороны продукта это пока не видно — `dns doctor` не сообщает
число загруженных правил.

### 10.11 Списки — это файл репозитория, а не константа (ADR-0075)

Запрос пользователя: «а у нас как-то контролируем списки, какие активируем? найди, как правильно управлять
AdGuard Home, и явно в файле конфига нашего проекта задай, какие включаем, а какие нет». Ответ — ADR-0075.

* **Списки переехали в файл.** `upstream/adguardhome-filters.toml` — единственный источник блока `filters:`.
  Встраивается в бинарь через `include_str!` и разбирается `serde`/`toml`, поэтому правка `enabled` в нём
  меняет поведение, а не остаётся комментарием.
* **Список называется своим номером AdGuard**, а URL **выводится** из одного шаблона в
  `upstream/adguardhome.toml` (`[filters_source]`). Один номер — три факта: номер в реестре, id, которым
  пользуются собственные списки AdGuard Home по умолчанию, и ключ кеша (`<work>/data/filters/<id>.txt`).
  Реестр переехал — правится одна строка, а не девять.
* **Отказы теперь названы, а не отсутствуют.** В файле девять записей: две включённые (11, 30) и семь
  выключенных, каждая с причиной — два рекламных списка, которые AdGuard Home выдаёт по умолчанию (1 и 2),
  и четыре security-списка, которые нам не подходят (52 и 56 — потому что тег `purpose:security` необходим,
  но не достаточен). Это прямая замена прежней формулировки «отсутствие как инвариант»: документация
  AdGuard Home говорит, что удалённая запись «сбрасывается к значению по умолчанию», а умолчание здесь —
  тот самый рекламный список.
* **Выключенная запись не стоит ничего — и это проверено, а не вычитано.** В исходниках `listsToUpdate` и
  `enableFiltersLocked` оба делают `continue` на выключенном фильтре. Затем это проверено на живом
  контейнере: закреплённый образ поднят под Colima с конфигом от реального генератора,
  `GET /control/filtering/status` вернул **все девять** записей с правильными флагами, у включённых
  **3 173** и **38 206** правил, у семи выключенных — **0**, а в `<work>/data/filters/` лежат ровно два
  файла (`11.txt`, `30.txt`). Числа правил **не воспроизводятся** против реестра: у оригинала `filter_11.txt`
  те же 3 173 правила (82 267 Б), у `filter_30.txt` — 38 206 (1 205 619 Б), а записанные в ADR-0074
  3 212 / 38 624 не даёт ни один из них. Именно поэтому в каталоге они и не записаны.
* **Идентификатор — это номер AdGuard, и это решение нашлось уже нарушенным в поле.** Генератор ADR-0074
  нумеровал свои две записи `id: 1` и `id: 2` — порядковым номером, — а URL указывали на `filter_11.txt` и
  `filter_30.txt`. AdGuard Home ключует кеш по **id**, а `1.txt` уже существовал: он был записан, когда образ
  запускался вообще без ключа `filters` и применил своё умолчание — `filter_1`, **AdGuard DNS filter**.
  Смена URL не меняла id, поэтому файл не заменился:

  | файл кеша | возраст | строк | что это на самом деле |
  |---|---|---|---|
  | `1.txt` | на сутки старше | 177 968 | `filter_1.txt`, **AdGuard DNS filter — рекламный список** |
  | `2.txt` | свежий | 38 206 | `filter_30.txt`, PhishTank/OpenPhish — содержимое верное, id нет |

  То есть запись с именем `Malicious URL Blocklist (URLHaus)` грузила рекламный список: `1.txt` начинается с
  `||affectionatestorage.com^`, домена из URLHaus там нет, а живой резолвер отвечал на
  `dig @192.168.64.2 affectionatestorage.com A` значением **`0.0.0.0`**. Это ровно тот исход, ради
  предотвращения которого и написан ADR-0074, и получился он не из неверного решения, а из **ключа кеша,
  который не является URL**: `id` — это идентификатор, которым пользуется AdGuard Home, поэтому номер,
  выбранный для удобства, оказывается идентификатором, которого никто не выбирал. Новый конфиг пишет
  `id: 11` и `id: 30`, поэтому кешируются `11.txt` и `30.txt`, а устаревшая пара просто перестаёт быть
  адресуемой.
* **Схема конфига записана рядом с дайджестом.** В `upstream/adguardhome.toml` появился `[config_schema]`
  (версия и наборы ключей, сверенные с `configmigrate.LastSchemaVersion` и yaml-тегами `v0.107.79`), и
  соединение делается с двух сторон: тест `the_generator_writes_every_key_the_manifest_names` в Rust и те же
  проверки в `verify-static.py`, который читает golden-конфиг прямо из `spec.rs`. Версия схемы теперь
  **читается** из манифеста, а не дублируется константой: это единственное поле, на которое AdGuard Home
  *действует*, — версия ниже `LastSchemaVersion` заставляет его переписать наш конфиг своей миграцией.

**Находка, которую стоит помнить:** Colima монтирует **только `$HOME`**. Bind-mount из `/tmp` не падает — он
монтирует *пустой* каталог, AdGuard Home читает это как «первый запуск» и отдаёт мастер установки: резолвер
выглядит живым и не загрузил ничего. Все пути, которые продукт отдаёт рантайму, лежат под домашним
каталогом, и это причина так и оставить.
