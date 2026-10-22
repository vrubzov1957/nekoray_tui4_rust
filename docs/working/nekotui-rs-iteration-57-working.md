# Iteration 57 — one press is one action on Windows too

Living document for iteration 57. Started from `HEAD` `e7f0ea0` (clean tree), no commits.

> **Numbering.** Completed reports end at **56** (`docs/iteration_reports/`), so this work is **57**.
> `project.json` remains stale at 30 by the standing precedent (iteration 56 §9.5).

## 1. The assignment

**Reported:** every interface key on Windows acts **twice** — letters, arrows and `Tab` alike — while
the same build on macOS acts exactly once. The task is to make one press produce one action on every
platform, without regressing the platform that already works.

| # | Task | Done when |
| --- | --- | --- |
| 1 | Find the cause of the doubled action | the event that arrives twice is identified from the actual crossterm source, not guessed |
| 2 | Make one physical press produce one interface action on Windows | a key-up event cannot reach `map_key`, `handle_modal_key` or a text field; a press still does |
| 3 | Keep platform parity and key repeat | macOS/Unix input is unchanged; a held key still repeats (arrows, `j`/`k`) |
| 4 | Regression tests | tests that fail on the inherited tree and pass after the fix: global binding, modal text field |
| 5 | Artefacts | working doc, ADR, CHANGELOG block, iteration report |
| 6 | Checks | fmt, check, test, static verifier; clippy judged by attribution |

## 2. Diagnosis

### 2.1 Code path

The interface has exactly **one** terminal event loop: `crates/neko-tui/src/app.rs` around line 766.
`event::read()` yields a crossterm `Event`; only two things consume a key:

| Consumer | File | What it does |
| --- | --- | --- |
| `map_key` | `crates/neko-tui/src/input.rs:5` | maps a global hotkey to an `Action` (letters, arrows, `Tab`, …) |
| `handle_modal_key` | `crates/neko-tui/src/app.rs:3996` | modal commands plus `edit_text` for form fields |

Neither looked at `KeyEvent.kind`. Every `CEvent::Key` was treated as an intent, whatever kind it
was.

### 2.2 Why Windows alone doubles

Verified against the dependency's own source and changelog, not memory
(`crossterm 0.29.0`, the version in `Cargo.lock:557`):

* `crossterm-0.29.0/CHANGELOG.md:102` under **Version 0.29, Breaking**: *"Add key release event for
  windows. (#745)"*.
* `crossterm-0.29.0/src/event/sys/windows/parse.rs:285-292` turns every console `KEY_EVENT` record
  into `KeyEventKind::Press` when `key_event.key_down`, otherwise `KeyEventKind::Release`. The
  Windows console reports **both** edges for each keystroke.
* The Unix backend (`src/event/sys/unix/parse.rs:343`) emits `Release` only when the Kitty keyboard
  protocol is negotiated. This program never pushes `PushKeyboardEnhancementFlags` (verified: no
  occurrence in the repository), and the macOS terminal therefore sends only the press.

So the same unguarded handler sees one event on macOS and two on Windows — exactly the reported
asymmetry. The release carries the same `KeyCode`, so a binding fires on both edges.

### 2.3 Hypotheses rejected

| Hypothesis | Check | Result |
| --- | --- | --- |
| The loop reads each event twice (`poll` + `read` misuse) | `app.rs:766-767` — one `read` per successful `poll` | rejected: would double on macOS too |
| Keyboard enhancement flags are pushed somewhere | repository-wide search for `KeyboardEnhancement` / `PushKeyboard` | rejected: no occurrence |
| Raw mode / alternate screen entered twice | `TerminalGuard::enter` (`app.rs:5747`) is the only setup, called once | rejected |
| `map_key` returns two actions | it returns `Option<Action>`; one call per event | rejected |

## 3. Decision

A **release is not an intent**. One predicate in `input.rs`, applied at both key entry points:

* `is_actionable(&KeyEvent)` is `true` for `Press` **and** `Repeat`, `false` for `Release`.
* `map_key` returns `None` for a release, so no global action can fire on key-up.
* `handle_modal_key` returns `Ok(false)` before taking the modal, so a release cannot edit a field,
  flip a toggle, submit, or close a modal.

`Repeat` is deliberately accepted: the Kitty protocol reports a held key as `Repeat`, and Windows
console auto-repeat arrives as further `Press` events. Ignoring it would break holding an arrow.

`ADR-0155` records this. No dependency change, no terminal reconfiguration: the event stream is
correct, the consumer was not.

## 4. Code map

| File | Role | Change |
| --- | --- | --- |
| `crates/neko-tui/src/input.rs` | key → `Action` table | `is_actionable`; gate at the top of `map_key`; tests for `Press`/`Repeat`/`Release` |
| `crates/neko-tui/src/app.rs` | event loop, modal keys | gate at the top of `handle_modal_key`; regression test for a release in a form field |
| `docs/adr/ADR-0155-…` | decision record | new |
| `CHANGELOG.md` | user-visible note | iteration 57 block |
| `docs/iteration_reports/nekotui-rs-iteration-57-report.md` | report | new |

**Not changed:** `Cargo.toml`, `Cargo.lock` (no new dependency), terminal setup, macOS code path.

## 5. Plan and state

- [x] working doc created
- [x] diagnosis confirmed from crossterm 0.29 source and changelog
- [x] `is_actionable` + `map_key` gate
- [x] `handle_modal_key` gate
- [x] regression tests (global binding, modal text field)
- [x] ADR-0155
- [x] CHANGELOG block
- [x] checks
- [x] iteration report

## 6. Risks and what must not break

| Risk | Guard |
| --- | --- |
| macOS/Unix input regresses | `Press` is accepted exactly as before; `Repeat` too |
| held arrow / `j` stops repeating | `Repeat` and repeated `Press` are accepted; pinned by a test |
| a release closes a modal or submits a form | the modal gate runs **before** `state.modal.take()`; pinned by a modal test |
| Alt+numpad Alt-codes stop working | they did reach text fields before, because crossterm reports such a character on the **release** of `Alt`. Refusing releases loses that; recovering it would require a second release path that could double Alt+key text. Accepted and recorded in `ADR-0155` |
| a future event path forgets the gate | the predicate is in `input.rs` and both current entry points call it; a new path is visible in review |

## 7. Check log

All cargo runs used `CARGO_TARGET_DIR=C:\Users\User\AppData\Local\Temp\opencode\neko-target` and
`CARGO_INCREMENTAL=0` (the D: volume is short on space; this is a build location, not a repository
artifact).

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | **pass** |
| `cargo check --workspace --all-targets --locked` | **pass** |
| `cargo check --workspace --all-targets --locked --all-features` | **pass** |
| `cargo test --workspace --locked --no-fail-fast` | **pass** — 1519 passed, 0 failed, 8 ignored across 31 suites |
| `python scripts/verify-static.py` | **pass** — 234 passed, 0 failed, 1 warned (the standing "no generated build caches" warning) |
| `cargo clippy -p neko-tui --all-targets --locked --all-features` | exit 0; **0 warnings on this iteration's lines** (by attribution) |
| `cargo check -p neko-tui --all-targets --locked --no-default-features` | **fails at `HEAD` too** — the `raw_tier_tests` fixture does not pass `Option<UsqueInfo>` and the two `warp_*_resolver` fields; pre-existing, untouched by this iteration (verified by stashing this iteration's two source files) |

### 7.1 The regression tests fail on the inherited tree

The two new tests were run with the gates temporarily removed and everything else intact:

* `input::tests::a_release_is_not_a_binding_and_a_repeat_still_is` — failed with
  `left: Some(Down), right: None`;
* `app::key_kind_tests::a_release_does_not_edit_a_modal_field` — failed with
  `a release is not an edit`.

Both pass with the gates restored.

### 7.2 What could not be measured automatically

The real Windows console is not drivable from this harness: the fix is pinned at the level where
the doubled event was consumed, and the cause is confirmed in the dependency's own source. The
remaining end-to-end check is the manual one in the report (press, arrow and `Tab` once each on
Windows; verify one action; hold an arrow and verify repeat).
