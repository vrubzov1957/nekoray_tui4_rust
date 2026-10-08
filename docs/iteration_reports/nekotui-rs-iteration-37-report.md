# nekotui-rs — iteration 37 report (the WARP group is polished: notices, a cursor modal, and a connect that does not freeze)

**Status: COMPLETE for the task as asked.** All nine reported items are addressed. Six were defects and are
fixed: the missing footer notice (which turned out to be a wrong-flag toggle — §1 M6), the missing notices on
request/success/failure, the minute-long freeze, the lost enable state after a restart, the modal's navigation,
and the table's columns. Two were design changes (the TOS checkbox is gone; the sweep no longer hammers one
dead address). One — **"several WARP nodes at once, spread across ports"** — is **not** achievable in this
iteration and is recorded as the next one rather than drawn as a capability that does not exist (§6 п.1,
`ADR-0037`).

**The freeze and the "no notice" complaint share a cause**, which is the finding that shaped the iteration: the
notice *was* being set, so the code and the report disagreed; writing the regression test for the reported
symptom produced a second defect (§1 M6). Both are fixed, and the test that found the second one is in the tree.

**Two defects were found by gates rather than by reading, and both are fixed in this iteration** — M6 by the
S1 regression test (§1 M6), and a **test that had stopped running** by the clippy A/B in §5. The second one is
recorded in §5 with its own note rather than folded into §2, because it is a defect of *this* iteration's
editing, not of the subsystem.

The maintainer's task (the second sending, verbatim):

> «хорошо. теперь шлифовка … При включении или отключении виртуальный Warp-группы — нет оповещения внизу в
> нижнем футере оповещений нашем а должно быть; а также оповещения тут при запросе получения warp конфига и
> при ошибке/успехе получения warp конфига нового. … Очень неудобно выбирать в модальном окне получения
> туннеля с warp навигацию между пунктами делать — надо более удобное с курсором списка сделать как в списке
> серверов … Также просьба принять tos тут неуместна и неудобна. Не нужно галочку тут писать, а если
> юридически требуют то просто внизу писать что нажимая получить конфиг вы соглашаетесь с правилами
> cloudflare. Какой то кофинг получили смогли / Just run-package — найди в бд конфиг этот, пробовать
> подключиться через бингарь — понять что получили, почему зависает. Теряется статус включения варп-группы
> после перезапуска … Пытаемся подключиться warp — зависло на минуту весь интерфейс намертво … Визуально
> столбики в warp группе иные сейчас (неверно) — а должны быть как в обычной годовой группе с тестера
> результаты, бейджиком протокола (если wireguard через xray — у нас должен быть коричневый WGx) и т.п. …»

Clarified mid-task on the investigation: «я имел ввиду через xray подключить профиль — чтобы понять работает
ли, и потом через код наш если позволяет код наш по кли подключиться проверить».

zapret was **not** touched. No new crate, no new dependency, no new migration. Secrets stay `0600` files
(§22.11–22.13).

---

## 1. What was measured, and what it changed

This is the first iteration of this subsystem with **live measurements on this network** — the maintainer
enabled TUN so three fresh profiles could be registered and dialled. The measurements are what changed the
shape of the fix rather than only confirming it.

* **M1 — the freeze is a 40-second sweep on the render thread.** `warp_profile_connect` called
  `rt.block_on(client.warp_toggle())` from the render thread; `toggle → WarpControl::up` walks the attempt table
  under `UP_BUDGET = 40 s` with a per-attempt `PROBE_TIMEOUT = 8 s`. Confirmed independently: the maintainer's
  own `nekotui warp profile test` hung "более минуты … не реагируя", and the application log shows two
  `starting the WARP sidecar engine=xray` lines **2 min 11 s apart** with no success between them. → **R2**.
* **M2 — WARP through WireGuard + Xray works here; a single attempt is flaky.** Measured with this project's own
  renderer and the bundled `xray`: `162.159.192.3:2408` **2/3**, `162.159.192.6:4500` **2/3**, nine distinct
  pool addresses **9/10** — but `8.6.112.0:2408`, the address the *registration* returned, **1/5**. So the
  previous "WARP does not work on this network" verdict was a **MASQUE-only** verdict, and `endpoint.v4` is not
  a privileged address but one draw from the same pool. → **R8**.
* **M3 — `endpoint.ports` is not a constant.** One registration advertised **50** ports, two advertised **4**,
  the MASQUE one **0**. So "the profile's address × every advertised port" is not a predictable-length sweep —
  it is 50 attempts for whoever drew the whole pool. → **R8**.
* **M4 — MASQUE is still dead.** `h3` and `h2` both `Unreachable` after 8002 ms, confirming iteration 35. The
  only working path is WireGuard through Xray, which is exactly what item 8 asks the badge to show. → **R6**.
* **M5 — `*` and `is_active` are not the same fact.** `warp profile list` drew `*` on a profile whose
  `is_active` was `0`. Noted so the new `c` column does not become a second source of truth. → **R6**.
* **M6 — `w` toggled the wrong flag, which is why the group could not be hidden.** This is the one that came
  out of writing the test rather than out of reading the code, and it is worth recording how: `set_warp_view`
  **already** set a notice in both directions, so the report and the code disagreed. The test written to settle
  it (`app::warp_group_notice_tests`) passed — proving the notice *is* set — and the *fixture* of that test then
  failed against the presence rule `ADR-0106` introduces. The actual defect: `Action::WarpGroup` called
  `set_warp_view(state, !state.warp_view)`, toggling the **view** rather than the **presence**. The two come
  apart in a state the interface produces on purpose — `switch_group_index` clears `warp_view` when a real
  group is selected and deliberately leaves the presence alone, so that `]` does not take the group out of the
  bar. From there `w` *re-opened the table* instead of putting the group away:

  | state | `warp_group_shown` | `warp_view` | what `w` did |
  |---|---|---|---|
  | just shown (`w`) | `true` | `true` | hides, notice "WARP group hidden" ✓ |
  | left for a real group (`]`) | `true` | `false` | **re-opens the table**, group stays in the bar ✗ |
  | hidden, then left | `false` | `false` | shows ✓ |

  A second, smaller effect of the same root: `set_warp_view` with `open == true` and the view already open
  returned **above** the `set_notice` call, so "show the already-shown" was the one path with no message at any
  entry. → **R5**.

## 2. What was done

1. **The group survives a restart, and `w` toggles it** (`ADR-0106`, amending `ADR-0104` decision 2). Presence
   is **derived**: `!warp_group_hidden && !warp.profiles.is_empty()`. The catalogue decides whether there is
   anything to show; the new **gated** `warp_group_hidden` is the session's own hide. Nothing is persisted, and
   nothing needs to be — the group comes back after a restart *because it has profiles*. `warp_group_shown`
   stays a `cfg`-free `bool` (four navigation functions read it) and is kept equal to the derivation by
   `reconcile_warp_presence`, which runs **once before the first frame** and again on the tick.
2. **`Action::WarpGroup` toggles the presence** (`let target = !state.warp_group_shown`), and `set_warp_view`
   sets its notice **before** the early return. The notice has **three** answers, not two — "asked for" and
   "there" are different facts, so a fresh install with no profiles gets "no WARP profiles yet · a adds one —
   the group appears with its first profile" rather than "shown" over an empty bar.
3. **Connecting no longer freezes the interface.** `warp_profile_connect`, `warp_profile_test` and the modal's
   create moved onto the pending-work machinery that the plane switch already used: `enum WarpIntent`,
   `struct PendingWarp`, `WarpOutcome`/`WarpMessage`, `request_warp`, `run_warp_intent`, `apply_pending_warp`, a
   slot in `PendingWork`, polling in the main loop, and a `cfg`-free `PendingWork::warp_in_flight` so that
   `refuse_while_switching` can guard the WARP half as well as the plane half. `apply_pending_warp` is the
   **only** writer, so the header marker, the table and the footer cannot disagree about what happened.
4. **Notices on every transition, with a severity** (R1). Requesting a config is a `Neutral` notice **before**
   the work; a landed connect/sweep/AUX is `Success`; a refusal is `Error` rather than a grey hint. The AUX flash
   reads its direction off the runtime that just landed, because the key is a toggle and "on AUX slot 3" after a
   press that took the row *off* slot 3 would be the same class of lie as a stop reported as a start.
5. **The add modal is a cursor list** (`ADR-0109`). Four rows — `Source`, `Transport`, `Path`, `Create` — with a
   `>` marker on the cursor's row. `Up`/`Down` move the cursor, `Left`/`Right`/`Space` change the value **on the
   row the cursor is on**, `Enter` **activates** the row. `Tab`/`Shift+Tab` are kept as the second way, because
   they are what the old modal taught and nothing about a cursor list makes them wrong. The row logic is a pure
   `warp_add_row_key`, so the navigation is testable without a backend.
6. **The TOS checkbox is gone** (`ADR-0107`). One line under the rows states that creating a profile registers a
   new device and accepts Cloudflare's terms, and that importing registers nothing. The backend gate is
   unchanged — still one function in `AppService`, still refusing with `WarpTosRequired` — and the generate
   action passes `accept_tos: true`, because the keypress *is* the acceptance. §11.4 forbids acceptance **by
   default**; a client that opened with the flag already set would be accepting on the user's behalf, and that
   is the thing the rule is about.
7. **The create is deferred too**, which is what makes the "obtaining a config…" notice possible at all: a
   notice drawn while the render thread is blocked in the registration request would appear *after* it, which is
   a report rather than a notice. A refusal reopens the modal with the fields intact and the cursor on the row
   that failed.
8. **The profile table takes an ordinary node group's shape** (R6). Columns `""`, `c`, `#`, `proto`, `address`,
   `name`, `test result` — the server table's columns and its header names. `proto` is the new **`WGx`** badge
   in the new `theme::BROWN` for WireGuard through the Xray sidecar; the other three combinations are muted,
   because `WGx` is the one this project measured as working. `test result` is the domain's own verdict plus the
   variant that produced it — in this subsystem the question is not "how fast" but "which path worked".
9. **The sweep draws from the endpoint pool and is bounded** (`ADR-0108`). `MAX_ATTEMPTS = 4`, and the number is
   arithmetic: `UP_BUDGET` 40 s ÷ `PROBE_TIMEOUT` 8 s is five attempts wide. One own-address attempt plus three
   pool draws fails about 3 × 10⁻⁴ of the time at the measured per-attempt rate. The own address leads once, on
   `2408` when the device advertises it — the port every successful measurement used, where `500` and `854`
   produced 0 of 1 each. **Found by the tests:** once the table is mostly random draws, a remembered
   `wg:addr:port` is almost never in it, so `promote_remembered` was needed to *insert* it and truncate back to
   `MAX_ATTEMPTS`; reordering alone silently forgot "try what worked last time, first".

## 3. Files

| File | Change |
|---|---|
| `crates/neko-tui/src/state.rs` | `warp_group_hidden` (gated) + init; `warp_presence()`; `reconcile_warp_presence()`; `set_warp_group_hidden()`; `warp_group_shown`'s doc rewritten as derived; `ModalState::WarpAdd` loses `accept_tos` and `field` changes meaning to "the row under the cursor"; one new test in `warp_group_tests` |
| `crates/neko-tui/src/app.rs` | `PendingWarp`, `WarpIntent`, `WarpOutcome`, `WarpMessage`; `request_warp`, `run_warp_intent`, `apply_pending_warp`; the `warp` slot in `PendingWork` and `warp_in_flight()`; polling; `refuse_while_switching`'s WARP half; `set_warp_view` rewritten; `warp_view_notice`; `Action::WarpGroup` repointed; the startup read + per-tick reconcile; `flip_transport`; pure `warp_add_row_key`; `warp_aux_toggle` takes `&PendingWork`; `warp_profile_connect`/`warp_profile_test` became requests; three new test modules (`warp_group_notice_tests` 6, `warp_transition_tests` 4, `warp_add_row_tests` 6) |
| `crates/neko-tui/src/table.rs` | `warp_table` rewritten to 7 columns; `warp_protocol_badge`, `warp_badge_style` (`BROWN` for `WGx` only), `warp_profile_cell`, `warp_test_result_display`; `warp_widths` at four breakpoints; `warp_table_tests` rewritten (4 → 8) |
| `crates/neko-tui/src/modal/mod.rs` | the `WarpAdd` render rewritten as a cursor list (precomputed row markers) with a terms statement line instead of the checkbox |
| `crates/neko-tui/src/theme.rs` | `pub const BROWN: Color = Color::Rgb(180, 138, 92);` |
| `crates/neko-tui/src/reducer.rs` | `open_warp_add` no longer sets `accept_tos` |
| `crates/neko-runtime/src/warp/wgconf.rs` | `pool_endpoint_port()`; `own_endpoint_port()`; `OWN_ENDPOINT_PORT = 2408` |
| `crates/neko-runtime/src/warp/profile.rs` | `attempts_for`'s WireGuard arm rewritten (own address once on `2408`, then pool draws); `MAX_ATTEMPTS = 4`; `promote_remembered()`; tests rewritten + `a_remembered_endpoint_is_added_and_the_table_stays_bounded` |
| `docs/adr/ADR-0106-*.md` | **new** — presence is derived from the catalogue |
| `docs/adr/ADR-0107-*.md` | **new** — the terms are accepted by the action, not by a checkbox |
| `docs/adr/ADR-0108-*.md` | **new** — a WireGuard sweep draws from the endpoint pool and is bounded |
| `docs/adr/ADR-0109-*.md` | **new** — the add modal is a cursor list and its last row is the action |
| `docs/adr/ADR-0104-*.md` | three amendment pointers (decisions 2, 5, 7) — the decisions themselves are not rewritten |
| `docs/adr/ADR-0101-*.md` | one amendment pointer (decision 4) |
| `CHANGELOG.md` | an "Unreleased — iteration 37" section, above iteration 36 |
| `docs/working/nekotui-rs-iteration-37-working.md` | **new** — the working doc (task → code map → measurements M1–M6 → decisions R1–R9 → roadmap S1–S10 → progress) |
| `docs/iteration_reports/nekotui-rs-iteration-37-report.md` | this file |
| `scripts/verify-static.py` | five new guards (§5) |
| `crates/neko-runtime/tests/warp_render_scratch.rs` | **deleted** — the reconnaissance stand, deliberately not part of the delivery |

## 4. Decisions

Recorded in full in `ADR-0106`…`ADR-0109`. The ones that were live choices rather than consequences:

1. **Presence is derived, not persisted** (`ADR-0106`). Persisting the flag was the obvious fix and the wrong
   one twice over: it would put TUI-local view state into the daemon's tables (`ADR-0062`), and it would keep
   the group's presence answerable by a bit rather than by its content. The group returning after a restart
   *because it has profiles* is the fix by the right reason.
2. **The user-owned half is a new gated field, and the flag stays ungated.** `warp_group_hidden` is gated
   because nothing on a `cfg`-free navigation path reads it; `warp_group_shown` stays a plain `bool` for exactly
   the reason `ADR-0104` gives.
3. **The terms gate does not move** (`ADR-0107`). What changes is who fills the flag in. Two copies of a
   security rule is two chances for the one that drifts to be the one that lets a request out, so the gate
   stays in `AppService` and the TUI passes `true` on the strength of a keypress.
4. **The sweep is bounded by arithmetic, not by taste** (`ADR-0108`). `MAX_ATTEMPTS` is `UP_BUDGET /
   PROBE_TIMEOUT`, and the measured per-attempt rate is what says four is enough.
5. **`warp_aux_toggle` stayed on the render thread, deliberately.** It is **one** call with no sweep behind it —
   the same `toggle_aux` the server list's `+` makes — and moving only the WARP half would make the two AUX keys
   behave differently for no reason a user could observe. It does take the in-flight refusal.
6. **The table has 7 of the server table's 9 columns, and the two absent ones are absent on purpose.** `s` marks
   the row `Enter` will connect to, and in this view `Enter` acts on the **cursor**, which is the first column
   already; `traffic` is per-server accounting a WARP profile has no counterpart for. A column blank in every
   row is a hole, and drawing nine to look symmetric would be claiming a symmetry that is not there
   (`ADR-0037`).

## 5. Checks

All commands run from the repository root with `export PATH="/opt/homebrew/bin:$PATH"`.

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` (after the last edit) | **clean** |
| `cargo check --workspace --all-targets --locked` | **clean, warning-free** |
| `cargo check --workspace --all-targets --all-features --locked` | **clean, warning-free** |
| `cargo test --workspace --locked --no-fail-fast` | **1163 passed, 6 failed, 2 ignored** |
| `cargo test --workspace --features warp --locked --no-fail-fast` | **1163 passed, 6 failed, 2 ignored** |
| `cargo clippy --workspace --all-targets --all-features --locked` | **383 findings — two *fewer* than `HEAD`'s 385** (A/B, below) |
| `python3 scripts/verify-static.py` | **179 passed, 1 failed** — versus **174 passed, 1 failed** at `HEAD` |

**The A/B protocol was used, not a pass/fail reading.** `git stash push -- <the twelve tracked files>` /
measure / `git stash pop` gives **1140 passed, 6 failed, 2 ignored** at `HEAD`. So the delta is **+23 passed**
and the failure count is unchanged — the +23 is exactly the new tests, and no existing test changed state.

The clippy A/B is warm-vs-warm on the same toolchain: **385 at `HEAD` → 383 here**. Note that the 353
recorded in iteration 36's report **no longer reproduces** — `HEAD` measures 385 today, which is the toolchain
bump the project's memory warns about ("the bump added lints on untouched files"). The number that means
something is the delta, and this iteration's delta is **negative**.

The six failing tests are the known environmental set, and they are the same six at `HEAD`:

* `neko-platform::identity::{a_pid_no_process_can_hold_is_gone, the_running_process_has_a_creation_time_identity}`
  — the sandbox refuses `/bin/ps`.
* `neko-runtime::warp::engine::tests::{a_pid_file_whose_identity_does_not_match_is_left_alone,
  a_stale_pid_file_for_a_dead_process_is_swept_without_killing_anything, an_orphan_with_our_own_identity_is_terminated,
  a_fake_engine_that_binds_the_port_reaches_ready}` — the same cause.

The one static-verifier failure is `repository has no generated build caches` (`dist/`, `target/`, `.git`), the
known one: it is an artefact of verifying a working tree that contains build output, and the verifier is
**175/0** on an unpacked delivery archive. **No test was deleted, skipped or renamed to make anything pass.**

**New tests: 23** — 6 in `app::warp_group_notice_tests`, 4 in `app::warp_transition_tests`, 6 in
`app::warp_add_row_tests`, 1 in `state::warp_group_tests`, 4 in `table::warp_table_tests` (rewritten from 4 to
8), 1 in `neko-runtime::warp::profile::tests`, and **1 that was dead and is now live** (below). The
`table::warp_table_tests` rewrite and the `warp::profile::tests` rewrite replaced tests rather than adding to
them, which is why the delta is 23 and not higher.

**A dead test was found while running the clippy A/B, and it is a defect of this iteration.**
`warp::profile::tests::a_host_name_endpoint_is_refused_rather_than_resolved` had its `#[test]` attribute
absorbed into the end of its doc comment by an earlier edit of this iteration, so the function existed, read as
a test, and **never ran** — clippy's `dead_code` lint is what surfaced it, because a `#[test]` function is
"used" and a bare one is not. Restored: it passes unchanged, including its `"6 of 6"` assertion, which is the
measurement `ADR-0108` cites. This is the second defect of the iteration found by a gate rather than by
reading, and the reason the clippy A/B is run at all.

**Five new static guards** (`verify-static.py`), one per decision plus the iteration's own invariant: presence
derived (`ADR-0106`), the terms by the action (`ADR-0107`), the bounded pool sweep (`ADR-0108`), the cursor
list (`ADR-0109`), and "a WARP transition never blocks the render thread and always leaves a notice". Each
asserts the ADR is `Accepted` **and** that the amended ADR carries the forward pointer, because an amendment
the amended decision does not mention leaves the old sentence reading as current.

**Not run, and why:** no live network measurement in this iteration's gate suite. The measurements of §1 were
taken during reconnaissance with TUN enabled and are the input to `ADR-0108`; re-running the matrix would
measure the same network, not the same code. It is re-run on any Xray pin change.

## 6. Known limitations and what the next iteration needs

1. **Several WARP nodes at once is not achievable yet** (R7). `warp_state` is a single `CHECK(id = 1)` row and
   `WarpControl` holds one `running` and one `port`; a profile can hold an AUX slot only while *its* tunnel is
   the running one. "Primary and AUX, and several spread across ports" needs a schema change, an engine change
   and a header change — a backend iteration, and the next one. The measurements of M2/M3 are its justification:
   one tunnel is flaky at 2/3, so several live nodes is not a convenience but a reliability measure.
2. **MASQUE remains dead** (M4). `h3`/`h2` both `Unreachable` after 8002 ms. `usque` is unchanged from
   iteration 35 and this iteration did not touch it.
3. **`neko-tui` does not build with `--no-default-features`.** `Event::WarpStateChanged` is uncovered — the
   `neko-tui` `warp` feature and `neko-domain`'s are not the same switch, and feature unification keeps the
   domain's on. **Confirmed pre-existing at `HEAD`** by the same A/B. Recorded, not fixed: it is a
   feature-unification gap, not a regression of this iteration.
4. **The clippy gate is still red in absolute terms** (383 findings), so `-D warnings` cannot be turned on.
   The A/B protocol is what makes it a usable signal in the meantime, and it lives in `MEMORY.md` so the next
   iteration does not have to rediscover it. The recorded 353 baseline is stale — `HEAD` measures 385.
5. **No `--via` field in the modal.** The CLI can register through a SOCKS proxy; the modal cannot, so on a
   network where the registration endpoint is blocked the user is told to use TUN and an unblocked egress. Small
   and additive; still out, unchanged from iteration 36.

## 7. How to reproduce / manual verify

```sh
export PATH="/opt/homebrew/bin:$PATH"

cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo fmt --all -- --check
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py
```

Manual, in the interface (`just run-package`):

1. **`w`** — the group appears, and the footer **says so** ("WARP group shown · Enter connects · a adds a
   profile · t tests · ] leaves the group"). On an empty catalogue the footer says there are no profiles yet
   rather than "shown".
2. **`]`, then `w`** — this is the M6 path. The group goes **away** and the footer says "WARP group hidden";
   `w` again brings it back. It must not re-open the table instead of hiding.
3. **Restart with at least one profile** — the group is in the bar on the first frame, without pressing `w`.
4. **`a`** — the modal opens as four rows under a `>` cursor. `Up`/`Down` move, `Left`/`Right` change the value
   on the cursor's row, `Enter` on `Create` obtains the profile. There is **no checkbox**; one line states the
   terms. The footer shows "obtaining a config…" **while** the request is in flight.
5. **`Enter` on a profile** — the tunnel comes up **without freezing the interface** (the spinner keeps
   turning); on success the footer flashes green and the button turns purple.
6. **`t`** — the sweep runs in the background and the flash reports the outcome; the `test result` column shows
   the verdict **and the variant that worked**.
7. **The table** — seven columns with the server table's header names, and `WGx` in brown on a WireGuard profile
   running through Xray.

## 8. What is important for the next iteration

1. **Iteration 38 is the multi-node WARP work** (§6 п.1): `warp_state` from one row to N, `WarpControl` from one
   `running`/`port` to a set, and the header/table drawn from that. This is what makes "several WARP nodes, AUX
   included, spread across ports" true rather than drawn.
2. **Re-run the `warp-live` matrix on any Xray pin change.** The `finalmask` / `noKernelTun` / base64 details are
   the difference between working and hanging, and Xray's WireGuard `streamSettings` support is undocumented
   upstream.
3. **Turn `-D warnings` on for clippy once the findings are worked down.** The A/B protocol is a workaround, and
   a workaround that lives in a memory file is one bad handover away from being lost.
4. **Decide the `--no-default-features` gap** (§6 п.3) or record it as accepted. It is a feature-unification
   problem between two crates' `warp` features, and it will resurface every time someone tries a
   no-default-features build.

## 9. Delivery

The iteration is delivered as a single archive with the iteration report appended to its root, built
uncompressed, `tar -rf`'d, then gzipped — because concatenating two gzipped tars does not work. The archive
satisfies `verify-static.py`'s own `check_archive_hygiene`, so it excludes `target`, `dist`, `.git`,
`__pycache__`, `.pytest_cache`, `.mypy_cache` and the local `nekotui-export-*.json` subscription dump. An
archive cannot carry its own sha256, so the hash is reported alongside it.
