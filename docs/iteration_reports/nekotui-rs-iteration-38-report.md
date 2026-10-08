# nekotui-rs — iteration 38 report (the WARP group's keys are the ordinary group's keys)

**Status: PARTIAL** — for the first pass only; **the pivot and four later passes landed (see §8),
which supersedes the open blockers below and closes the iteration.**

Three of the maintainer's reported differences are fixed and verified: `Enter` is now the ordinary
connect and a landed connect is **silent**; the `test result` column is the tester's column (the ordinary
latency/speed result, `unavailable` when nothing was measured), with the variant verdict moved to the name
cell; `l`/`s` run against the WARP group's row; `t` means TUN again and the sweep moved to `T`; and a paste
into the group is refused. **The per-profile pivot that lets several WARP nodes be live at once is not
done** — it is blocked in three places at once (a single-row `warp_state`, a `WarpControl` holding one
`running` and one `port`, and a UNIQUE index on `warp_profiles.is_active` that the database enforces), and
half of it would leave selectable rows with no sidecar behind them. The design is in
`docs/working/nekotui-rs-iteration-38-working.md` §0.2 (P1–P8) and §4.

## 0. A correction this iteration had to make first

The working doc, `CHANGELOG.md`, `ADR-0110` and the previous revision of **this report** described code
that **was not in the tree**: `paste_refusal`, `warp_row_test`, `enum WarpTest` (TUI), `warp_group_id`,
`test_scope`. `grep -rn 'paste_refusal\|warp_row_test\|enum WarpTest\|warp_group_id' crates/` returned
nothing, and `git status` showed only documents changed. So this iteration implemented the described
behaviour for real, and the checks below were run against the resulting code rather than trusted from the
old report. Where the old text overstated what existed, it has been corrected here and in `CHANGELOG.md`.

## 1. What was done

1. **`Enter` is the ordinary connect, in the ordinary three cases** (`ADR-0111` decision 1). The chosen
   profile already up → **one** `connect_primary(row)` (inline, silent, and the plan it returns replaces
   `state.runtime`); the row already holds the Primary → the ordinary no-op and the ordinary notice;
   otherwise → the start/switch leg, which keeps `warp_toggle` because §7.3's write-ahead
   `previous_primary` lives there and nowhere else.
2. **A landed connect says nothing** (`ADR-0111` decision 2). `WarpOutcome.message` became
   `Option<WarpMessage>`; a successful connect is `None`. The wait notice is kept only for the leg that
   starts a tunnel (that leg can spend `UP_BUDGET`; silence there was the freeze iteration 37 removed).
3. **The `test result` column is the tester's** (`ADR-0111` decision 3). `warp_test_result_display` reads
   the ordinary tester's result off the active profile's row (same function `test_result_display` the
   server table uses), and `unavailable` otherwise. The variant verdict moved to the name cell as a word
   (`warp_verdict_word`: `warp=on`, `нет ответа`, …).
4. **`t` is TUN in the group again; the sweep is `T`** (`ADR-0110` decision 1). `Action::WarpSweep` +
   `T` in the input map and the binding registry; the Russian `Е` reaches it.
5. **`l`/`s` are the ordinary testers, run against the WARP group's row** (`ADR-0110` decision 2,
   `warp_row_test`). The row is named explicitly (`warp.server_id`) because the cursor indexes profiles,
   and the key toggles by its own kind so a second `l` cancels the latency test only. `L`/`S` stay refused
   (they test the whole *current* group, which is the wrong group, and there is one sidecar).
6. **A paste into the group is refused — at the key and at the commit** (`ADR-0110` decision 4,
   `paste_refusal`). This was a **defect**, not a missing guard: `Action::Paste` ended at
   `state.status.current_group_id`, which the virtual view deliberately leaves naming the last *real*
   group (`ADR-0106`), so `p` silently imported servers into a group the user was not looking at. The
   refusal is `Neutral`, not `Error`.

## 2. Changed / new files

| Path | What and why |
|---|---|
| `crates/neko-tui/src/app.rs` | `WarpOutcome` gains `runtime: Option<RuntimeSnapshot>` and `message: Option<WarpMessage>`; `warp_profile_connect` is the three-case ordinary connect; `run_warp_intent` lands the plan and is silent; `request_warp` keeps the wait notice only for the start leg; `apply_pending_warp` applies the runtime then the optional message; `paste_refusal` (one function, two callers: `Action::Paste` and the `ImportPreview` commit); `warp_row_test` (`l`/`s` on the WARP row); the WARP-view match: `Action::Tun` arm removed, `Action::WarpSweep` added, `Action::Latency`/`Speed` routed to `warp_row_test`; the in-view notice text `t tests` → `T sweeps`; the connect test rewritten to `a_landed_connect_says_nothing_and_still_lands_its_plan`. |
| `crates/neko-tui/src/action.rs` | `Action::WarpSweep` variant; a `T` row in `WARP_BINDINGS`. |
| `crates/neko-tui/src/input.rs` | `T` → `Action::WarpSweep`; the Russian `Е` mapping is exercised by the new test. |
| `crates/neko-tui/src/table.rs` | `warp_test_result_display(state, profile)` reads the ordinary tester; `warp_verdict_word` added; `warp_profile_cell` appends the verdict word; `warp_verdict_style` deleted (no longer read); `warp_table` call site updated; the two affected tests rewritten rather than deleted. |
| `docs/working/nekotui-rs-iteration-38-working.md` | The executable map (§0) with per-file coordinates and the P1–P8 pivot plan, plus the maintainer's clarifications (§11), the per-defect edit list (§12) and risks (§13). |
| `CHANGELOG.md` | The iteration-38 entry corrected to describe the code that actually exists. |
| `ADR-0110`, `ADR-0111` | Carried over from the previous revision; both describe behaviour this iteration now implements. |

`ADR-0104` was amended by the previous agent (pointer to `ADR-0110` decision 9); it is unchanged here.

## 3. Important architectural decisions

* **The ordinary connect is split by state, not by key.** A landed connect must be silent *and* land its
  plan, so the plan travels in `WarpOutcome` and the message is `None` on success. "Silent" is therefore
  not "did nothing" — the test asserts both halves.
* **The verdict and the latency are two quantities and now live in two cells.** The `test result` column
  belonged to the tester and was showing a probe verdict; the verdict moved to the name cell because it
  answers a different question.
* **The paste guard is one function read from two places** (the key and the commit), because the commit is
  reachable without the key and is the only place text becomes servers.
* **Not decided here, still open:** several WARP nodes live at once (P1–P8 in the working doc). Until the
  single-row / single-port / single-sidecar blocker is lifted, the view can test and AUX only the profile
  whose tunnel is up.

## 4. Checks

Commands run from the repository root, after `export PATH="/opt/homebrew/bin:$PATH"`.

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | **passed** (after `cargo fmt --all`; only the four changed source files were touched) |
| `cargo check --workspace --all-targets --locked` | **passed**, no warnings |
| `cargo check --workspace --all-targets --all-features --locked` | **passed**, no warnings |
| `cargo test -p neko-tui --all-features --locked` | **passed** — 169 tests |
| `cargo test -p neko-tui --locked` (default features) | **passed** — 169 tests |
| `cargo test --workspace --locked --no-fail-fast` | **1 failed, rest passed.** The failure is `neko-control` `warp_slice::a_sidecar_that_cannot_tunnel_refuses_and_creates_nothing`, which sees `PortBusy` instead of `ExternalProcessFailed` because a real `xray` process already holds `127.0.0.1:2096` on this machine (`lsof -nP -i :2096` → `xray`, pid 46642). It is **environmental and independent of this iteration's changes** (no `neko-control`/`neko-store` file was touched). |
| `cargo clippy -p neko-tui --all-features --all-targets --locked` | **279 warnings, identical to HEAD's 279** — measured warm-vs-warm by stashing the four changed files. No new warning. |
| `python3 scripts/verify-static.py` | **179 passed, 1 failed** — the failure is the local build-cache check (`target/`, `dist/`); **HEAD is also 179/1**, so nothing regressed. The old report's "180/1" was inaccurate. |
| `cargo check -p neko-tui --no-default-features --all-targets --locked` | **failed** — 1 error: non-exhaustive `Event::WarpStateChanged` in `app.rs`. **Identical on HEAD** (verified by stashing), so it is pre-existing and not touched here. |

## 5. Exact commands to build / run / verify

```sh
export PATH="/opt/homebrew/bin:$PATH"
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test  --workspace --locked --no-fail-fast
python3 scripts/verify-static.py
```

Manual verification of the changed behaviour needs a live WARP tunnel (`w`, `a` in the group): `Enter` on
the up profile connects silently and the marker moves; `l`/`s` measure the row and the `test result`
column shows the result; `T` sweeps; `p` refuses with a neutral notice.

## 6. Known limitations

* **Several WARP nodes at once is not implemented** — the blocker in §0/§3 is unchanged. AUX on a profile
  that is not the running one is still refused.
* `L`/`S` (all) are still refused inside the view.
* The no-default-features build of `neko-tui` fails on a pre-existing non-exhaustive event match; this
  iteration neither caused nor fixed it.
* The `neko-control` `warp_slice` failure above is environmental (port 2096 held by a running `xray`).

## 7. What the next iteration must do

* Execute the pivot `P1–P8` in `docs/working/nekotui-rs-iteration-38-working.md` §0.2: migration `0016`,
  `WARP_SLOTS`/`warp_port_at`, `ensure_rows` per profile, a per-profile engine set, then remove
  `warp_table`/`warp_cursor`/`place_warp_cursor` and the eight key redirections so the group is drawn by
  `server_table` and the differences are exactly D1/D2/D3.
* The pivot must be done as a unit: a partial one leaves selectable rows with no sidecar behind them,
  which is the lie `WarpService::up`'s comment forbids.

## 8. The pivot and the four later passes (appended; closes the iteration)

Everything in §0–§7 described the **first pass only**. The pivot §7 demanded and four corrective passes
landed in this same iteration; the full narrative with per-defect facts is in
`docs/working/nekotui-rs-iteration-38-working.md` (§4 pivot, §15 «обычная группа», §17 fifth pass).

**What changed after the first pass:**

1. **The per-profile pivot (second pass, §4 W1–W11)** — several WARP nodes live at once: migration `0016`
   (`warp_profiles.server_id`, `sidecar_slot`), the `WARP_SLOTS`/`warp_port_at` port block, per-profile
   rows via `ensure_rows()`, a per-profile sidecar set in the actor, `ADR-0112`.
2. **The node is the tunnel (third pass, `ADR-0113`)** — `ServerSpec::{Wgx, Mu}(WarpNodeSpec)` with
   `tunnel` (what the user reads and tests) and `sidecar` (what the plan dials); no WARP tester, no port
   guessing; the transparent `ensure_sidecar_for` prerequisite on the connect and tester paths.
3. **Rows heal instead of refusing (fourth pass, `ADR-0115`)** — an old `Socks` spec under
   `warp:sidecar:<profile_id>` (this subsystem's own namespace) is repaired in place; the observed
   «Conversion error … a WARP row is not a WARP node» modal on upgraded installations is gone.
4. **The `W` catalogue window is removed; sidecar lifecycle hardened (fifth pass, `ADR-0116`)** —
   `Action::WarpWindow`, `ModalState::Warp`/`WarpRemoveConfirm`, `warp_window_body`, `warp_profile_rows`
   and `state.warp_profiles()` are **deleted**; `WARP_BINDINGS` is one `w`; `run.pid` records the child's
   identity, the port is reserved before any file write, and a busy port never sweeps the live owner's
   files (the reported «port 2100 is already in use» on `shift+3`).
5. **One group-counter walk (`ADR-0114`)** and the shifted-AUX digit encodings replaced without a
   container lookup — both listed in §1's CHANGELOG entry.

### Files (later passes)

| Path | What and why |
|---|---|
| `crates/neko-domain/src/{server,ports,warp}.rs` | `WarpNodeSpec` (tunnel+sidecar+profile_id), `WARP_SLOTS`, `warp_port_at`. |
| `crates/neko-store/migrations/0016_warp_profile_rows.sql` | `server_id`, `sidecar_slot` on `warp_profiles`. |
| `crates/neko-store/src/warp.rs` | `ensure_row_for`/`find_row` return `Option<ServerSpec>`; repair-not-refuse; per-profile rows. |
| `crates/neko-control/src/{warp,app}.rs` | per-profile engine set; `ensure`/`ensure_rows`; `ensure_sidecar_for` on connect/tester paths; `require_warp_tos`. |
| `crates/neko-runtime/src/warp/engine.rs` | per-profile `RunningWarp`; port-before-files ordering; `inspect(child_pid)`; no sweep on busy. |
| `crates/neko-tui/src/{action,input,state,app,reducer,table,theme}.rs`, `crates/neko-tui/src/modal/mod.rs` | ordinary-group behaviour; `W` catalogue deleted; badge from `ProtocolKind`. |
| `docs/adr/ADR-0110…0116` | six records; `ADR-0100`/`0104`/`0111` superseded pointers. |

### Checks (final state, 2026-10-08)

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | passed |
| `cargo check --workspace --all-targets --locked` | passed, no warnings |
| `cargo check --workspace --all-targets --all-features --locked` | passed, no warnings |
| `cargo test --workspace --locked --no-fail-fast` | **1165 passed / 5 failed / 2 ignored** — all five failures are environmental (the sandbox refuses `/bin/ps`: 2 × `neko-platform::identity` were failing at the baseline too, 3 × `neko-runtime::warp::engine` orphan-identity tests join them for the same reason); zero code failures |
| `python3 scripts/verify-static.py` | **186 passed / 0 failed** (the in-tree `dist/` cache note is the standing warning) |
| `cargo clippy` | **RED at `HEAD` before and after** (pre-existing ~386-line debt, tracked separately in §V9 of the working doc); not made worse: measured A/B in earlier passes |

`just package` was **not** run in the closing session — the follow-up iteration (39) rewrites the WARP
backend this packaging would exercise; running it now would verify a surface scheduled for removal.

### What iteration 39 must do

The maintainer's rollback decision: «избавиться от большей части warp кода… весь функционал сводится к
умной модалке по `a` в специальной группе warp (обычная manual-группа с меткой), которая пишет в БД
`WGx`/`Mu` конфиги, понятные любым обычным группам» — credentials **inside** `spec_json` (like ordinary
servers), no `warp_profiles`/`warp_state` tables, no file stores, no per-profile engine actor. The plan
lives in `docs/working/nekotui-rs-iteration-39-working.md`.
