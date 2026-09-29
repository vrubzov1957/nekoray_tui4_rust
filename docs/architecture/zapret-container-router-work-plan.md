# Zapret container-router — the work plan for the current task set

Status: **working note** (not an ADR, not a handbook chapter). Written 2026-09-29 to survive a
context reset: read this first, then the ADRs it names, then the code.

This is the "where we are and what to change" document for seven tasks the user reported after the
raw tier moved onto the **container exit** (ADR-0041/0042/0044/0045). It is deliberately concrete:
every task names the files, the functions, and the shape of the change.

---

## 0. How to use this document

1. Read §1 for the state of the tree (there is uncommitted work from a previous session).
2. Read §2 for the one-page domain model — without it the tasks read as unrelated UI tweaks.
3. Read §4 for the file map.
4. For each task in §5, the plan says *what* changes and *where*.
5. §6 is the port-pool design (task 2 + 7), which is the one genuinely architectural change.
6. §7 is the two ADRs that must be written; §8 is how to verify.

The user's own words for the task list are quoted under each task in §5 so the intent cannot drift.

---

## 1. State of the tree

Branch `main`, four local commits ahead of `origin/main`. Last commit `d3e6e04`
"feat(zapret, tui): arm the tier on `z`, and let the AUX keys start an exit".

**Status: implemented 2026-09-29 — this note is now a record, not a to-do.** All seven tasks below are
done and the tree is green. The uncommitted tester work this section used to describe was finished
(the duplicated `seed_rate_limit` was deleted), and the two ADRs §7 names exist:

* `docs/adr/ADR-0046-the-connectivity-probe-enters-the-exit.md`
* `docs/adr/ADR-0047-an-exit-publishes-from-the-shared-aux-pool.md`

The old `12081` range is gone from the code and from every living document (only the accepted ADRs that
predate the change, and the CHANGELOG history, still name it). The shared pool is `HOST_PORT_BASE =
2081`, span 14, allocated by `ports::allocate_reserved` with the runtime's ports and the running exits
reserved. The analysis that started task 1 is `docs/architecture/zapret-tester-ctl-ref.md`.

---

## 2. Domain model in one page

Everything below is already decided and implemented; this is the compressed version.

- **The engine is a Linux container exit** (ADR-0041). One exit = one container = one netns = one
  nftables rule = one `nfqws` = one strategy. The netns *is* the scope: a client connects to a SOCKS
  listener, `sing-box` opens a new connection inside the namespace, and `nfqws` desynchronises that.
  Nothing host-side is touched. Teardown is free (the netns dies with the container).
- **An exit is AUX-only** (ADR-0042): it can never be the Primary. `Enter` on a strategy row refuses
  with a modal; `+` / `shift+<n>` start and stop the exit.
- **`z` arms, it does not activate** (ADR-0045). `ZapretEngineStatus::Armed` = "the placement was
  verified available and the strategies are reachable, no exit started yet". `z`-off is `disable`,
  which tears down the exits and the deprecated host engine.
- **`l` in the virtual group is a sweep** (ADR-0040): activate → probe → record, one strategy at a
  time, from the cursor down, restoring the datapath afterwards.
- **There is no host↔container protocol** (ADR-0042 decision 3). The host compiles the strategy into
  a directory, `docker run` mounts it, and traffic crosses over the published loopback port.
- **The per-platform engines are deprecated but alive** (ADR-0044): `enable` tries the container
  first and falls back to the host engine only when the container tier cannot serve. The reason
  travels in `ZapretEnablePlacement`.

### The data path (after task 1 + 2)

```
app → 127.0.0.1:<208x> (published port = the container's SOCKS) → nfqws → out
```

The **probe** enters at `127.0.0.1:<published>` (task 1, `ProbeRoute::Socks`). The published port comes
from the **same pool** the AUX listeners use (task 2, ADR-0047): a client points at `127.0.0.1:2083`
whether 2083 is a VPN AUX server or a zapret exit.

### The relevant ports (after task 2)

| Port | Owner | Range | What it is |
|---|---|---|---|
| AUX listener **and** published port | nekotui | 2080 (Primary) + 2081..2095 (15 slots) | what an application connects to — server AUX or zapret exit |
| container SOCKS | the image, fixed | 1080 | inside the netns; never touched, never shown |

---

## 3. The seven tasks, in one list

1. **Tester routes through the exit.** Finish the uncommitted work; the probe must be sent through the
   exit's published SOCKS port instead of the host stack, which is why every strategy scored a
   stable 2/9. (Reference: `zapret-tester-ctl-ref.md`, Flowseal's `utils/test zapret.ps1`.)
2. **Exit ports come from the shared AUX pool** (2081+, not 12081), nearest free, accounting for AUX
   VPN servers, and an exit can be **LAN-shared** like a normal proxy.
3. **The virtual zapret table**: column `C` (connected) instead of `S` with `*`; `-` when connected as
   AUX, `=` when also shared to the network. Remove the `platforms` column (the container is Linux on
   every host now).
4. **Test-result colour**: `≤2/9` gray, `3..8/9` blue, `9/9` green (today it is green iff 9, else red).
5. **The `z` button**: purple while on *and* the container router is available; **red** while on but
   the router went away.
6. **On switching to the virtual group**: asynchronously check the container engine; if it is
   unavailable (or does not answer within a couple of seconds), raise a modal naming the engine and
   the ecosystem commands to start it.
7. **In the `m` window**: show the machine's real LAN address at the top; LAN-shared rows print that
   address instead of `0.0.0.0`. Verify a zapret exit is shareable to the network with `shift+-`.

---

## 4. File map

### Runtime — `crates/neko-runtime/src/`

| File | Reach for it when |
|---|---|
| `ports.rs` | the free-port search (`allocate`, `is_free`, `require_free`). Task 2 adds a reserved-aware variant. |
| `zapret/tester.rs` | the probe, `ProbeRoute`, `HttpsProbe`, `ZapretTester`, `ZapretTestReport`, §9.4 rate-limit. Task 1. |
| `zapret/exit.rs` | the host half of an exit: `plan`, `write`, `ExitNetwork`, `ExitRecord`, `parse_records`, the **port constants** (`HOST_PORT_BASE`, `HOST_PORT_SPAN`, `CONTAINER_SOCKS_PORT`), the labels (`LABEL_PORT`, `LABEL_STRATEGY`, `LABEL_QUEUE`, `LABEL_MARK`). Tasks 2, 7. |
| `zapret/carrier.rs` | the runtime CLI adapter: `Carrier::detect`, `run`, `list`, `remove`, `LIST_FORMAT`, `LIST_FILTER`, `ExitRun`, `GUIDANCE`. Tasks 2, 7 (the `-p` mapping and the LAN label). |
| `zapret/mod.rs` | the module table and the re-exports. Any new public constant/type goes here. |
| `coordinator.rs` | `find_available_port` / `assign_missing_ports` — how the runtime picks AUX listener ports. Read it to understand the collision story; do not need to change it if the exit allocator reserves the runtime's ports (task 2 §6). |
| `singbox/compiler.rs` | `listen: 0.0.0.0` vs `127.0.0.1` per AUX `share_lan` (line ~195) — the *server* half of LAN sharing, the precedent for the exit half. |

### Control / service — `crates/neko-control/src/`

| File | Reach for it when |
|---|---|
| `zapret.rs` | everything. `ZapretService::{enable, enable_at, arm, disable, test, sweep_step, exit_up, exit_down, exit_status, plan_test_route}`; `ZapretExitConfig`; `ZapretExit`; `ZapretExitRow`; `ZapretExitStatus`; `exit_slot_port`; `PlannedTestRoute`. Tasks 1, 2, 3 (data), 5, 6, 7. |
| `app.rs` | `AppService` wrappers: `zapret_enable_at`, `zapret_exits`, `zapret_exit_down`, `zapret_arm`, … (around line 3710). Add an exit-LAN wrapper here (task 7). |

### API — `crates/neko-api/src/`

| File | Reach for it when |
|---|---|
| `wire.rs` | `ZapretEnable` (has `selector` + optional `port`), the route path constants (`ZAPRET_EXIT_PATH`, `ZAPRET_EXIT_DOWN_PATH`, `ZAPRET_ARM_PATH`, …). Task 7 adds the LAN route/params. |
| `server.rs` | the axum handlers `zapret_exit`, `zapret_exit_down`, `zapret_enable`, `zapret_arm`. Task 7 adds one. |
| `client.rs` | `zapret_exits`, `zapret_exit_down`, `zapret_enable_at`, `zapret_arm` (both `Embedded` and `Daemon` arms). Task 7 adds one. |

### TUI — `crates/neko-tui/src/`

| File | Reach for it when |
|---|---|
| `state.rs` | `UiState` fields (`zapret`, `zapret_catalog`, `zapret_exits`, `zapret_view`, `zapret_cursor`), predicates (`zapret_enabled`, `zapret_active`, `zapret_exit_port`, `zapret_entry_present`), `ModalState`. Tasks 3, 4, 5, 6, 7. |
| `table.rs` | `zapret_table` (columns + `zapret_widths`), `zapret_test_display` (the colour, task 4), `platform_list` (task 3 deletes its use). |
| `render.rs` | `zapret_group_text`, `zapret_engine_label`, `runtime_buttons`, `ControlKind::{Toggle,Status,Zapret}`, `HeaderMode::{control_style,active_accent}`, `header_line`. Task 5. |
| `modal/mod.rs` | `render` (the `Connections` arm body) and `zapret_exit_rows`. Tasks 6 (new modal), 7 (LAN address). |
| `app.rs` | `perform_action` dispatch, `zapret_aux_toggle`, `zapret_row_refuse_primary`, `zapret_sweep`, `request_plane` / `run_plane_intent` / `apply_pending_plane`, `enter_zapret_view`, `is_server_row_action`, the main `run_blocking` loop and `PendingWork`. Tasks 1, 2, 3, 5, 6, 7. |
| `reducer.rs`, `input.rs`, `action.rs` | cursor motion in the zapret view; key mapping (`+`, `!…(`, `_`); the `Action` enum and `BINDINGS`. Tasks 2 (maybe), 7 (`shift+-` must reach the zapret view). |
| `theme.rs` | the colour constants, incl. `PURPLE`, `RED`, `MUTED`, `BLUE`, `GREEN`. Tasks 4, 5. |

### CLI & docs

| File | Reach for it when |
|---|---|
| `bins/nekotui/src/zapret.rs` | the `exit` subcommands and the port narrative in help text. Task 2 changes numbers. |
| `docs/adr/` | the two new ADRs (§7). |
| `docs/architecture/` | the handbooks/notes that describe the ports (`zapret-container-router-handbook.md`, `zapret-aux-scoping-implementation-plan.md`, `zapret-tester-ctl-ref.md`). Keep in step. |
| `project.json`, `CHANGELOG.md` | the work summary convention — both are updated at the end of an iteration. |

---

## 5. Task plans

### Task 1 — the tester must probe *through the exit*

User: «доработай тестер … потому что мы перешли на контейнер-роутер и нужно по-другому тестировать
(сейчас стабильно неверно на любой стратегии выдаёт 2/9, хотя раньше выдавало разное, включая 9/9)».

**The defect and the fix** are in `zapret-tester-ctl-ref.md`: a container exit's `nfqws` lives in its
own netns, so an ordinary HTTPS request never meets an engine — every strategy scored the *direct*
path, a stable 2/9. The probe must enter the exit at its published port (the second hop of the
documented path).

**Done already (finish it):**

- `tester.rs`: `ProbeRoute::{Host, Socks(u16)}` with `endpoint()`, `proxy_url()` (`socks5h://`, the `h`
  resolves the name at the proxy so the DNS query travels the exit), `describe()`; `ZapretProbe::probe`
  takes a route; `ZapretTestReport::route`; `build_client(proxy)`; `cached_report`.
- `zapret.rs` (control): `test` consults §9.4's window *before* planning a route (planning can start a
  container); `plan_test_route` has three cases (an exit already runs it → use it; the tier can serve →
  start one and remember to tear it down; it cannot → `ProbeRoute::Host`); `probe_and_record`.
- `Cargo.toml`: `reqwest` `socks` feature.

**Remaining:**

1. Delete the duplicated `seed_rate_limit` in `crates/neko-control/src/zapret.rs` (E0592). Both
   copies are leftovers; `cached_outcome` already does the seeding+lookup. Keep **no** copy unless a
   caller exists (`grep -n seed_rate_limit`), then fix the compile.
2. Re-read `plan_test_route` against ADR-0037: `route` on the report is what makes a verdict honest;
   confirm the `Host`-fallback arm is only taken when the tier genuinely cannot serve, and that a
   daemon that refuses to list is an error rather than a silent fallback (the doc comment says so).
3. Optional, and decide explicitly: Flowseal sends a **ranged POST of 64 KiB** (`--range 0-65535 -X
   POST`), not a ranged GET. Our `HttpsProbe::probe` currently does a ranged **GET**. The route is the
   load-bearing fix; if the numbers still look like the direct path after the route lands, switch the
   method to POST with a 64 KiB body and re-measure. Record whichever is chosen in the ref note.
4. Run the tester tests (`cargo test -p neko-runtime zapret::tester` and `-p neko-control`).

### Task 2 — exit ports from the shared AUX pool, and LAN sharing

User: «нужно выдавать порты для zapret стратегий из aux пула общего (от 2081, а не 12081 …) в выдаче
находя свободный ближайший с учётом aux vpn серверов, и с возможностью расшарить в сеть как и для
обычных прокси … Подумай как грамотнее реализовать чтобы не было кончиков ни в каких подсистемах».

This is the architectural change → **ADR §7.1 and §6 below**. Outline:

- `exit::HOST_PORT_BASE` became the **first AUX-pool port** (2081), `HOST_PORT_SPAN` stays 14 (15
  auxiliary slots, one per AUX channel the model allows). The `exit.rs` module table and the
  `the_pool_starts_at_the_first_aux_slot_and_stays_below_the_primary_ceiling` test state the new
  contract (container 1080 < pool, pool never reaches the Primary 2080).
- `ports.rs`: the reserved-aware allocator is
  `allocate_reserved(preferred, span, reserved: &[u16]) -> Result<u16>` — nearest free that is
  neither reserved nor bound; `allocate` now delegates to it with an empty reserved set.
- `ZapretService::exit_up` allocates with `reserved` = the runtime's primary + applied/desired AUX
  ports (from `self.runtime()?.snapshot()`) ∪ the existing exits' `host_port`s. This is the "с учётом
  aux vpn серверов" half — it closes the window where the runtime has *planned* a port but sing-box
  has not bound it yet.
- `exit_slot_port(slot)` keeps being the single mapping (slot 1 → 2081). Keep the TUI passing a digit.
- The fallback host engine ignores the port (already documented as open in ADR-0045).

### Task 3 — the `C` column, no `platforms`

User: «колонка … должна быть не S со звёздочками, а C (connected) с `-` когда подключён aux и `=` когда
ещё расшарен в сеть (через shift+`-`)… Убрать отображение platforms колонки … так как мы на всех
платформах теперь полагаемся на контейнер».

- `table.rs::zapret_table`: drop the `platforms` cell (and `platform_list` if it becomes unused);
  header becomes `["", "c", "#", "strategy", "tier", "test"]`; the marker cell is
  `=` if the exit for this strategy is LAN-shared, `-` if it is running (connected), ` ` otherwise.
  Widths: remove the platforms `Constraint`.
- Needs `UiState` to answer "is strategy X connected / shared": derive from `state.zapret_exits`
  (`ZapretExitRow` must gain `share_lan`, task 7). Add a helper next to `zapret_exit_port`, e.g.
  `zapret_exit_row(&self, strategy) -> Option<&ZapretExitRow>`.
- Note: the `tier` column stays (it is about the strategy's capability, not the platform).

### Task 4 — test-result colour

User: «сделать надо 2 из 9 и ниже это серый цвет, от 3 до 8 (из 9) это синий цвет, а 9 из 9 это
зелёный».

- `table.rs::zapret_test_display`: when a `degree` is present, colour by **answered count**, not by
  `outcome`: `answered <= 2` → `theme::MUTED`; `answered == total` (and `total > 2`) → `theme::GREEN`;
  otherwise `theme::BLUE`. Keep `testing…` yellow and the no-degree fallback as-is.
- Generalise honestly: thresholds are on the observed numbers, not a hard-coded 9 (the target set can
  change). `≤2` gray, full green, in between blue.
- Update the doc comment (it currently explains the opposite rule) and any associated test.

### Task 5 — the zapret toggle: purple when on, red when the router is gone

User: «сделать пурпурную запрет-кнопку (частично уже реализовано, но состояние не совсем верно
отслеживается) и когда включён и когда доступен контейнер-роутер. Когда включён, но отвалился
контейнер-роутер — то красной эту кнопку делать».

- Introduce a zapret-control state rather than a `bool`:
  `enum ZapretControl { Off, On, Lost }` (Off = tier off; On = enabled *and* router available; Lost =
  enabled *and* the router is known-unavailable). Feed it from
  `state.zapret_enabled()` + the router-availability predicate (task 6).
- `render.rs`: `runtime_buttons` takes `zapret: ZapretControl`; `ControlKind::Zapret`'s colour becomes
  purple for `On`, red for `Lost`, header-muted/white for `Off`. Do **not** let it borrow the header
  mode accent (it is its own plane).
- Availability source: `state.zapret_exits.as_ref().map(ZapretExitStatus::ready)` (or the dedicated
  field task 6 introduces). When unknown, treat as `On` (do not flash red on absence of data).

### Task 6 — async engine check on entering the virtual group

User: «когда переключаемся на виртуальную группу zapret (edge case: включили подсистему, но потом
пользователь закрыл docker) — асинхронно проверять доступность контейнер-движка и если в течение пары
секунд получены или не получены данные — писать модалку с предупреждением, что движок недоступен, надо
включить; и команды, какие ввести пользователю, чтобы запустить экосистему».

- `state.rs`: new `ModalState::ZapretEngineUnavailable { message: String }` (render in `modal/mod.rs`
  with the guidance block). Dismiss by `Enter`/`Esc` like `ZapretAuxOnly`.
- `app.rs`: in `enter_zapret_view`, spawn the check instead of blocking:
  `rt.spawn(async move { tokio::time::timeout(Duration::from_secs(2), client.zapret_exits()).await })`.
  Add a `PendingWork::engine_check` slot (mirror `PendingImport` / `PendingPlane`) and poll it in
  `run_blocking`, applying the result: store the status, and if `!ready()` (or timeout/err) raise the
  modal with `ZapretExitStatus::advice()` / `guidance`.
- Also refresh availability periodically while `zapret_enabled()` so task 5's red state can be reached
  without reopening the window — the same spawned-check pattern, on a slow cadence (a few seconds).
- Keep everything off the render thread; nothing here may `block_on` a container CLI.

### Task 7 — LAN address in the `m` window, and LAN sharing an exit

User: «в m меню aux соединений вверху писать реальный адрес текущего компьютера в локальной сети.
расшаренные в сеть должны писаться не с 0.0.0.0, а с этим адресом … проверить, что можем и zapret aux
стратегии шарить в сеть (по shift+`-`) как и обычные aux сервера».

- **LAN address helper**: add `neko_platform::net::local_ipv4()` (or a small function in `neko-tui`)
  using the UDP-connect trick (`UdpSocket::bind("0.0.0.0:0")` → `connect("8.8.8.8:80")` →
  `local_addr()`), no new dependency. Cache or call per render; it is cheap but not free.
- **The `m` window** (`modal/mod.rs::render`, `Connections` arm): print the LAN address at the top;
  for each connection with `share_lan`, print `<lan_ip>:<port>` instead of the `0.0.0.0:<port>` that
  `AppliedConnection::socks_addr` carries (the `0.0.0.0` is created in `coordinator.rs` ~1305).
- **Exit LAN sharing**:
  - `exit.rs`: `ExitRecord` gains `share_lan: bool`; add `LABEL_LAN`; `parse_records` reads it.
  - `carrier.rs`: `ExitRun` gains `share_lan: bool`; the `-p` argument is
    `127.0.0.1:<host>:<container>` when off and `0.0.0.0:<host>:<container>` when on; `LIST_FORMAT`
    asks for the LAN label; `ExitRun::labels` writes it.
  - `zapret.rs` (control): `ZapretExit`/`ZapretExitRow` gain `share_lan`; add
    `ZapretService::exit_lan(selector, lan)` that re-points the container (same port, new publish),
    reusing `exit_up` internals with a `share_lan` parameter. Add `AppService` + wire route + client
    wrapper.
  - `app.rs`: handle `Action::ToggleLan` inside the zapret view (`zapret_lan_toggle`), and **remove
    `ToggleLan` from `is_server_row_action`** so the guard does not swallow it (exactly the bug ADR-0045
    documents for `ToggleAux`). Rename `is_server_row_action`'s doc comment accordingly and extend the
    `zapret_view_refusal_tests`.
- The C column (task 3) reads the same `share_lan` flag, so task 3 and 7 share this field.

---

## 6. The port-pool design (task 2 + 7) — read this before touching ports

### The decision

An exit's **published port** is allocated from the **same pool the AUX listeners use** — the "common AUX
pool" — starting at 2081. The container's own SOCKS port (1080) is internal and untouched.

As a consequence the `exit.rs` "three disjoint ranges" contract is **replaced**: the published port is
no longer a range of its own, it is *the next free AUX slot*. That is what makes a zapret strategy "an
AUX channel in the common pool" to the user: a client points at `127.0.0.1:2083` whether 2083 is a VPN
AUX or a zapret exit.

### Why this is safe (the "no loose ends" argument)

A published port and an AUX listener are both a `127.0.0.1:<port>` SOCKS socket, so they must never
both bind the same number. Three facts together guarantee that:

1. **One allocator source of truth.** `exit_slot_port` and `ports::allocate_in_pool` share the pool
   constants; nothing re-derives the range (the existing rule from `exit.rs`).
2. **The runtime's ports are reserved explicitly.** `exit_up` unions the runtime's primary +
   applied/desired AUX ports into `reserved`, so an AUX the runtime has *planned but not yet bound*
   cannot be chosen by an exit.
3. **The bind check closes the race the other way.** The runtime's `find_available_port` already calls
   `ports::is_free` (a real bind test), so a port a running container publishes is skipped by the
   runtime. A LAN-shared exit binds `0.0.0.0`, which also fails the loopback bind test.

### Sequence

```
exit_up(selector, port?)
  resolve strategy
  reserved = runtime primary + applied AUX ports + desired AUX ports
           ∪ existing exits' host_port
  host_port = port (validated in-pool)
             else an exit already running this strategy's port
             else allocate_reserved(2081, 14, &reserved)
  ...
```

### The one honest caveat to record in the ADR

The pool is anchored at the **default** primary port 2080 (`cfg.socks_port`). A non-default
`cfg.socks_port` does not move the exit pool, but the reserved-set union means no collision occurs —
the pool is a *namespace*, and the runtime's real ports always win. Say this in the ADR rather than
leaving a reader to discover it.

---

## 7. ADRs (written 2026-09-29)

The user asked for an ADR whenever the decision is firm and explicit. Two qualify. Follow the house
style (see `docs/adr/ADR-0045-*.md`): `# ADR-00NN: <claim>`, Status/Date, `Extends:`/`Supersedes:`
lines, `## Context`, numbered `## Decision N — …`, `## Consequences` (Positive/Negative/Neutral),
`## References`. An accepted ADR is a fixed document — supersede, do not edit.

### 7.1 `ADR-0046-the-connectivity-probe-enters-the-exit.md`

- Claim: **a strategy verdict is only about a strategy if the probe entered the exit that runs it.**
- Context: ADR-0041 moved the engine into a netns and removed it from the host stack; the probe kept
  measuring the host's direct path, so every strategy scored a stable 2/9 (the reference tester's
  load-bearing assumption — `curl` is direct *and* the engine is in the same stack — died with the
  container).
- Decision 1: a probe is **routed** — `ProbeRoute::{Host, Socks(port)}` — and the route is a parameter
  of the run, carried on `ZapretTestReport`.
- Decision 2: the SOCKS route uses `socks5h` so the name is resolved *inside* the exit; `Host` remains
  the route of the deprecated per-platform engine and of a machine with no runtime.
- Decision 3: a test that must start an exit so it can measure, tears it down afterwards (and consults
  §9.4's window *before* starting one, so a cached answer costs no container).
- References: the ref note, ADR-0037, ADR-0040, ADR-0044.

### 7.2 `ADR-0047-an-exit-publishes-from-the-shared-aux-pool.md`

- Claim: **an exit publishes on the shared AUX pool and can be LAN-shared like any other AUX.**
- Extends ADR-0042 (an exit is AUX-only) and ADR-0044.
- **Narrows/supersedes ADR-0045 decision 3** (which says the pinned slot is *not* the 208x range) and
  the `exit.rs` "three ranges" contract. Per the fixed-document rule, supersede with a new record.
- Decision 1: the published port is the next free AUX-pool port from 2081; the pool is 15 slots.
- Decision 2: allocation is nearest-free with an explicit reserved set (runtime ports ∪ existing
  exits), so the pool has one allocator and no subsystem re-derives it.
- Decision 3: an exit can be published on `0.0.0.0` (LAN) and the fact is a container label, so a
  restart preserves it and `exit status` reports it.
- Decision 4: the container's own port stays fixed and internal.
- Consequences: the user address is uniform (`127.0.0.1:208x`); the `m` window and the `C` column read
  one flag; the cost is that a strategy now consumes an AUX *slot number*, so the model's 15-slot
  ceiling applies to exits and VPN AUX servers jointly.
- References: ADR-0042, ADR-0045 decision 3, `exit.rs` module docs, the handbook.

No ADR for tasks 3/4/5/6 individually: they are consequences of ADR-0044 (one Linux container on every
platform), ADR-0037 (do not claim a state you are not in) and ADR-0042/0045 (AUX-only, visible refusal).
Mention them in the CHANGELOG and, where useful, in the two ADRs' Consequences.

---

## 8. Verification

Per `project.json`/handbook convention:

```
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features --locked      # must be warning-free
cargo test  --workspace --locked --no-fail-fast
python3 scripts/verify-static.py                                   # greps render.rs etc.
```

Targeted while iterating:

```
cargo test -p neko-runtime zapret::tester
cargo test -p neko-runtime zapret::exit
cargo test -p neko-runtime ports
cargo test -p neko-control zapret
cargo test -p neko-tui
```

`scripts/verify-static.py` greps for the `Service:`/`Engine:` labels and other strings — check it
before renaming any user-visible text.

---

## 9. Open questions / do-not-forget

- **`zapret_view_refusal_tests`** (bottom of `app.rs`) asserts which actions are refused in the view.
  Task 7 removes `ToggleLan` from the refusal list — update the test in the same commit.
- **`CHANGELOG.md` + `project.json`** carry the iteration summary; update both at the end.
- **Docs that quote the old ports** (`zapret-container-router-handbook.md`, `zapret-ctr-checklist.md`,
  `README.md` line ~64, `bins/nekotui/src/zapret.rs` help text) must stop saying 12081 or say the new
  pool explicitly.
- **ADR-0045's open items** are still open and must not be silently "fixed" by this work: the host
  engine ignoring the pinned port; `exit_up` not consulting the TUN exclusion; `stop_runtime` vs the
  containers; an exit not yet registered as a stored server. Task 2 does not change those.
- **15 slots is the ceiling** for exits + VPN AUX jointly now. The `m` window should keep showing how
  many exits are live (ADR-0042 decision 2).

---

## 10. The stage that followed — the direct engine track removed (iteration 15, 2026-09-29)

This section is the record of the stage `docs/iteration_reports/nekotui-rs-iteration-14-report.md` §8
named as "next": removing what the container made unnecessary. The decisions were taken with the user
before anything was cut:

1. **Depth**: only `zapretd` (macOS) and the winws scaffolding go; the **Linux `nfqws` host engine
   stays** as ADR-0044's deprecated fallback — `enable` still falls back to it when no container
   runtime can serve, and the placement still travels as `HostEngine { engine, reason }`.
2. **The compiler is untouched**: `CompileTarget::ZapretdToml` / `WinwsArgv` and `zapret_toml_golden`
   stay as deprecated, pure, tested code — no path a strategy takes leads to them.
3. **The pins and the installers are marked, not deleted**: `upstream/zapret-for-mac.toml`, the
   Windows members of `upstream/zapret.toml` and `scripts/install-zapret.sh`/`.ps1` carry a
   `DEPRECATED (ADR-0044)` header (the installers are the published ADR-0031 release asset and the
   xtask test asserts their digests).

The method was "disable, verify, delete": each file was first made unavailable (renamed out of the
build, or a block commented out), the gates were run, and only then was the code removed. What was
deleted, and where the seams are:

| Cut | What happened |
|---|---|
| `just zapret-dev-*` (13) + `zapret-pkg-*` (10), `zapret_env`/`proxy_env`/`zapret_cli_env` | removed; `just setup`'s hint now names `just zapret-ctr-setup` |
| `scripts/stage-zapret-engine.sh` | deleted — it existed only for `zapret-pkg-*` |
| `run-package.sh`/`.ps1` engine signposts | replaced with the container's story; `archive-release.py` keeps the ADR-0031 guard |
| `engines/zapretd.rs`, `zapret::ctl`, `neko-platform::zapret_daemon` | deleted |
| `host.rs` macOS arm | compiled out (`#[cfg(any())]`), the platform falls through to `pending`, whose refusal now says "retired (ADR-0044); the raw tier runs in a container exit" |
| `coordinator.rs` `daemon_datapath_running`/`stop_orphan_daemon`/`remove_daemon_jobs`/`install_zapret_jobs`, `recovery.rs` `stop_raw_tier`, `capabilities::foreign_install` | macOS arms compiled out; the everywhere-arms are now the only arms |
| `elevation.rs` `zapret_daemon_commands`/`zapretd_foreground_command`/`zapretd_guard_command` + their tests | block-commented out |
| `nekotui zapret status` placement report, `ZapretService::macos_socket_path` | one line now: `placement container exit …` |
| doc/manifest references to the removed recipes | `docs/release.md`, `docs/upstream-pinning.md`, `docs/zapret-dev-runbook.md` (DEPRECATED banner), `project.json`'s current-state fields, the two upstream manifests' headers |

Gates, run before **and** after the deletions: `cargo fmt --all -- --check`,
`cargo check --workspace --all-targets --locked` (warning-free), `cargo test --workspace --locked`
(0 failed). `scripts/verify-static.py`: 79 checks pass; its one failure is pre-existing
(`check_archive_hygiene` bans `.git`/`target`/`dist` inside any checkout, so it cannot pass where it
is run).

Still deprecated-but-kept (the "not sure enough to delete" set): the compiler's two host targets and
the golden test, the Linux host engine, `capabilities::probe_all`, the Windows pin surface, and
`ZapretPlacement` (threaded through the spawn signatures, now inert — `install_zapret_jobs` answers
`Ok(())` everywhere).
