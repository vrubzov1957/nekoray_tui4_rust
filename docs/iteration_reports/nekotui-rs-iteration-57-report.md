# Iteration 57 — one press is one action on Windows too

**Status:** `SUCCESS`
**Base:** `e7f0ea0` (clean tree at start). No commits made — the work is left uncommitted, as in the
preceding iterations.
**Working document:** `docs/working/nekotui-rs-iteration-57-working.md`
**Record:** `ADR-0155`

---

## 1. The assignment, and where it ended

| # | Task | State |
| --- | --- | --- |
| 1 | Any interface key on Windows acts twice (letters, arrows, `Tab`); macOS is correct | **fixed** |
| 2 | One physical press must produce one action on every platform | **done** (`ADR-0155`) |
| 3 | Held keys must keep repeating; macOS must not regress | **done**, pinned by tests |

There was one reported defect, and it is closed. Nothing in the assignment was left undone or reduced.

---

## 2. The cause — in the dependency, not in the key table

The interface has one event loop on every platform (`crates/neko-tui/src/app.rs:766`), so the
platform difference had to be in what the terminal delivers. It was:

* crossterm **0.29** (the version pinned in `Cargo.lock:557`) added key-release reporting to the
  Windows console backend — its own changelog, under **Version 0.29 / Breaking**:
  *"Add key release event for windows. (#745)"*.
* The Windows parser (`crossterm-0.29.0/src/event/sys/windows/parse.rs:285-292`) converts **every**
  console `KEY_EVENT` record: `key_down` → `KeyEventKind::Press`, otherwise
  `KeyEventKind::Release`. A Windows keystroke therefore arrives as two events with the same
  `KeyCode`.
* The Unix parser (`src/event/sys/unix/parse.rs:343`) emits `Release` only under the Kitty keyboard
  protocol. This program never calls `PushKeyboardEnhancementFlags`, so an ordinary macOS terminal
  sends only the press.

Both key entry points matched on `KeyCode` and ignored `KeyEventKind`:

| Entry point | File | Consumed the release as |
| --- | --- | --- |
| `map_key` | `crates/neko-tui/src/input.rs` | a second global hotkey (`q`, `j`, `Tab`, …) |
| `handle_modal_key` | `crates/neko-tui/src/app.rs` | a second modal command or text character |

Hence every binding ran twice on Windows and once on macOS. Three other explanations were checked
and rejected (the loop reads one event per successful `poll`; no keyboard-enhancement flags are
pushed anywhere; raw mode/alternate screen are entered once) — see the working document §2.3.

---

## 3. The fix

**A release is not an intent.** One predicate in `crates/neko-tui/src/input.rs`:

```rust
pub fn is_actionable(key: &KeyEvent) -> bool {
    matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat)
}
```

It is applied at both entry points:

* `map_key` returns `None` for a release — no global action can fire on key-up;
* `handle_modal_key` returns `Ok(false)` **before** `state.modal.take()` — a release cannot edit a
  field, flip a toggle, submit, close or reopen a modal.

`Repeat` is accepted deliberately: the Kitty protocol reports a held key as `Repeat` and the Windows
console auto-repeat arrives as further `Press` events, so holding an arrow still moves the cursor.

No dependency was pinned back or replaced, and the terminal is not reconfigured: the event stream is
correct, the consumer was not. `ADR-0155` records the decision and the rejected alternatives.

---

## 4. Changed and new files

| Path | What changed and why |
| --- | --- |
| `crates/neko-tui/src/input.rs` | `is_actionable`; gate at the top of `map_key`; test for `Press`/`Repeat`/`Release` |
| `crates/neko-tui/src/app.rs` | gate at the top of `handle_modal_key`; `key_kind_tests`: a release leaves a form field untouched, a press/repeat types exactly one character |
| `docs/adr/ADR-0155-a-key-release-is-not-a-second-press.md` | the decision, its evidence and its accepted limit |
| `CHANGELOG.md` | the iteration 57 block |
| `docs/working/nekotui-rs-iteration-57-working.md` | the iteration's living document |
| `docs/iteration_reports/nekotui-rs-iteration-57-report.md` | this report |

**Not changed:** `Cargo.toml` / `Cargo.lock` (no new dependency), terminal setup, the macOS path.

---

## 5. The regression tests fail on the inherited tree

Both new tests were run with only the two gates removed, everything else intact:

| Test | Before the gates | After |
| --- | --- | --- |
| `input::tests::a_release_is_not_a_binding_and_a_repeat_still_is` | FAILED — `left: Some(Down), right: None` | pass |
| `app::key_kind_tests::a_release_does_not_edit_a_modal_field` | FAILED — `a release is not an edit` | pass |

A third test, `a_press_and_a_repeat_still_edit_the_field`, exists so the fix cannot pass by
accidentally disabling form input: `Press` and `Repeat` each type exactly one character.

---

## 6. Checks

All cargo commands used `CARGO_TARGET_DIR=C:\Users\User\AppData\Local\Temp\opencode\neko-target` and
`CARGO_INCREMENTAL=0` (D: is short on space). Nothing was written into the repository by them.

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | **pass** |
| `cargo check --workspace --all-targets --locked` | **pass** |
| `cargo check --workspace --all-targets --locked --all-features` | **pass** |
| `cargo test --workspace --locked --no-fail-fast` | **pass** — 1519 passed, 0 failed, 8 ignored across 31 suites; exit 0 |
| `python scripts/verify-static.py` | **pass** — 234 passed, 0 failed, 1 warned (the standing "no generated build caches" warning) |
| `cargo clippy -p neko-tui --all-targets --locked --all-features` | exit 0; **0 warnings on lines this iteration added** (by attribution; the crate's pre-existing warnings are unchanged and none points at `input.rs` or the new test module) |
| `cargo check -p neko-tui --all-targets --locked --no-default-features` | **fails at `HEAD` too** — pre-existing (see below) |

### 6.1 One old, unrelated failure

`--no-default-features` fails in `raw_tier_tests`' fixture: `RuntimeManager::spawn` is called with
ten arguments (missing `Option<UsqueInfo>`) and `AppServiceConfig` lacks `warp_resolver` /
`warp_xray_resolver`. This was confirmed **at `HEAD`** by stashing this iteration's two source files
and re-running the same command — identical errors. It is not touched by this iteration and is not
a regression; the default and all-features builds are green.

---

## 7. Commands

```sh
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --locked --all-features
cargo test --workspace --locked --no-fail-fast
python scripts/verify-static.py
```

### Manual verification (the part the harness cannot drive)

The real Windows console cannot be driven from this environment, so the end-to-end check is manual:

1. Build and run `nekotui` on **Windows**.
2. Press `j` once: the cursor moves **one** row (not two).
3. Press `Tab` once: the panel switches **once**.
4. Press `q` once: a single quit prompt/action, not a double one.
5. Open a modal with a text field (for example `N` for a new group) and type `abc`: exactly `abc`
   appears, not `aabbcc`.
6. Hold `↓` (or `j`): the cursor keeps moving while held — `Repeat`/auto-repeat was not disabled.
7. On **macOS**, repeat steps 2–6: behaviour must be unchanged (one action per press).

---

## 8. Limits

* **Alt+numpad Alt-codes no longer reach text fields.** crossterm reports such a character on the
  release of `Alt`, and releases are now refused, so a character that used to arrive is lost. This
  is a real, narrow trade: keeping it would require a second release path that could double ordinary
  Alt+key input, and the interface has no Alt-code affordance. Recorded as an accepted limit in
  `ADR-0155`.
* **The fix is verified at the consumer, not on a physical Windows console** in this environment.
  The cause is confirmed from the dependency's source/changelog and the doubled event is exactly the
  `Release` kind that is now refused; the manual steps above close the remaining gap.
* **No macOS run was possible here** (the host is Windows). The macOS path is unchanged by
  construction: `Press` is accepted exactly as before and no terminal flag was added.

---

## 9. What matters for the next iteration

1. **Any new key entry point must call `is_actionable`.** Today there are exactly two
   (`map_key`, `handle_modal_key`), both tested; a third belongs beside them rather than in a new
   event reader.
2. **Do not "fix" a future input problem by pinning crossterm back.** Releases are part of the
   event model on Windows and the Kitty protocol; the accepted set is explicit in one predicate.
3. **The `--no-default-features` test build is still broken at `HEAD`** (§6.1) — a small, separate
   cleanup for an iteration that touches the raw-tier fixture.
4. **Next free ADR number: 0156.**
5. `project.json` is still stale at 30; left alone by the standing precedent.
