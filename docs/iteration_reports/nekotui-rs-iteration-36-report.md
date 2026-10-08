# nekotui-rs — iteration 36 report (the WARP group reaches the interface, and `w` changes meaning)

**Status: COMPLETE for the task as asked.** The WARP catalogue is reachable from the interface: `w` reveals a
dedicated virtual group, `a` opens an add modal with the note at the top, `Enter` connects the profile under
the cursor as the Primary, `+`/`shift+<n>` give it an AUX slot, `t` sweeps it, `d` removes it behind a
confirmation, and `i` opens the same modal on its import arm. The emergency channel's own §7.3 algorithm is
untouched — the key moved, not the algorithm. Everything is verified in both feature configurations, and the
static verifier is **better** than at `HEAD` (§9).

**A defect from iteration 35 was found while gating and is fixed in this iteration** — see **§9**, which has
its own Files and Checks tables. It is a static-guard failure (`§22.14`) that iteration 35 shipped red and did
not notice.

**The maintainer then found that none of §2 was in any build the product makes** — the `warp` feature was on
by default in no manifest, so `just dev`, `just package` and `cargo run` all produced a binary with no `w`
key, no header button and no group. See **§11**, which has its own Files and Checks tables. The default is
now on (`ADR-0105`), with the turn-it-off instruction in each manifest, and no build script was touched.

The maintainer's task:

> «приступай к реализации следующей итерации 36 … выделенная виртуальная группа под warp-конфиги — по
> аналогии с zapret группой … разделение «получение туннеля» и «подключение к туннелю»: `a` → модалка
> создания/получения конфига туннеля … **вверху модалки — примечание**; endpoint создания WARP блокируется
> провайдером ⇒ говорим пользователю, что нужно найти иной сервер и включить TUN … подключение к туннелю —
> как обычные сервера: обычные ноды, AUX по `shift+=`/`shift+<n>`, либо Primary … **смена смысла `w`**
> (сейчас `WarpToggle`, а мы хотим «показать/включить группу») — это ещё и правка `ADR-0100` и его тестов.»

zapret was **not** touched: the routing and the subsystems that are verified on macOS (Colima) and Windows are
byte-identical to `HEAD` except where §9's prose fix lands, which is a doc comment in `neko-runtime`.

---

## 1. What was measured, and what it changed

Nothing new was measured about the network this iteration — iteration 35's findings are inputs here, and the
two that shaped the interface are worth restating because they are what the modal's note is *for*:

* **Cloudflare's registration endpoint is blocked by many providers.** This is why the CLI has `--via` and why
  the add modal says so before it says anything else.
* **A profile can be the Primary; a zapret strategy can never be.** That single difference is why `Enter` is
  re-pointed in the `Zapret` view and carries over unchanged in the `WARP` one, and it is the only place the
  two virtual groups deliberately disagree.

What *was* measured this iteration is the gate state, in both directions (§5), because the previous report's
claim that "the clippy gate is red at `HEAD` for pre-existing reasons, so it is not a usable signal" is only
half true: it is not a *pass/fail* signal, but it is a perfectly good **A/B** signal, and it was used as one.

## 2. What was done

1. **`w` reveals the group** (`ADR-0104`). `Action::WarpToggle` → `Action::WarpGroup`; the subject changed and
   the key did not, which is why this is an amendment to `ADR-0100` rather than a new key outside §14.1. The
   group's presence is the TUI-local `warp_group_shown`, set and cleared by the same key.
2. **`GroupRef::{Zapret, Warp, Real(usize)}`**, order `[Zapret?, Warp?] + groups`, each virtual entry present
   only when its own predicate says so. `group_count`, `current_group_ref`, `group_ref_at` and
   `group_ref_position` were all rewritten against a summed offset, and the two directions stay inverses in
   every combination of the two flags (four tests).
3. **The `warp` button in the header**, inserted **after** `zapret` by *finding* it rather than at a fixed
   index, with three colours: hidden (muted, never drawn), shown (blue), up (purple, only once the probe has
   said `on|plus`).
4. **A separate profile table** — cursor, active marker, row number, `name · label()` with `· чужой ключ` for
   a third-party key, and the verdict cell — with its own widths and its own viewport, so the server cursor
   underneath is untouched.
5. **The group bar and the header counter** report the profile table, not the real groups: `2 prof · active:
   one` and `(row, total, "WARP Profiles", "prof")`.
6. **`a` opens one add modal, with the note at the top**: source (generate / import), transport, path, and a
   **terms checkbox that starts unticked**. `Ctrl+Enter`/`F2` creates; plain `Enter` moves between fields,
   because a four-field modal is one where `Enter` is the key that moves on.
7. **The terms gate is one function in `AppService`** (`require_warp_tos`), and the HTTP handler carries the
   flag rather than re-judging it. A client that defaulted it to `true` would be accepting Cloudflare's terms
   on the user's behalf (§11.4).
8. **`Enter` connects**, `+`/`shift+<n>` AUX the running profile's row, `t` sweeps the active profile, `d`
   removes behind a confirmation, `i` opens the modal on its import arm, `e`/`l`/`s`/`u`/`x` are refused out
   loud as server-row keys.
9. **Obtaining does not connect**: a newly added profile is placed under the cursor and is *not* made active.
10. **The profile surface** — five `AppService` methods, five HTTP routes, six `Client` methods — which is what
    makes any of the above possible at all. `ADR-0100` decision 7's "the TUI's profile view is outstanding" is
    now discharged.

## 3. Files

| File | Change |
|---|---|
| `crates/neko-control/src/lib.rs` | re-export `WarpProfileAdded` |
| `crates/neko-control/src/app.rs` | six `AppService` profile methods; `require_warp_tos`; the gate in `warp_profile_add_generated`; `warp_tos_tests` |
| `crates/neko-api/src/wire.rs` | four path constants; `WarpProfileAddRequest` (`accept_tos` on the generate arm only); two wire tests |
| `crates/neko-api/src/server.rs` | router + five handlers; the consent check removed from the handler (one gate, in `AppService`) |
| `crates/neko-api/src/client.rs` | six client methods; `accept_tos` threaded instead of hardcoded `true` |
| `crates/neko-tui/src/state.rs` | `GroupRef::Warp`; `WarpControl`; four fields; the four order functions; `warp_entry_present`/`reconcile_warp_view`/`place_warp_cursor`/`reconcile_warp_cursor`; six `warp_*` accessors; `ModalState::{WarpAdd, WarpRemoveConfirm}`; `test_warp_snapshot`; `warp_group_tests` (8 tests) |
| `crates/neko-tui/src/render.rs` | `ControlKind::Warp` + its `control_style` arm; the header insert; `warp_group_text`/`warp_header_subject` (`cfg`-paired); the `render_server_panel`/`header_line` branching; `warp_group_render_tests` (4 tests) |
| `crates/neko-tui/src/table.rs` | `warp_table` (`cfg`-paired), `warp_widths`, `warp_profile_cell`, `warp_verdict_style`; `warp_table_tests` (4 tests) |
| `crates/neko-tui/src/action.rs` | `WarpToggle` → `WarpGroup`; the registry row and its comment |
| `crates/neko-tui/src/input.rs` | the `w` mapping and its test |
| `crates/neko-tui/src/app.rs` | `is_backend_action`; the `warp_view` preamble (a `cfg`-gated match); the `Action::WarpGroup` arm; `set_warp_view`; `warp_profile_connect`/`warp_aux_toggle`/`warp_profile_test`/`warp_sweep_summary`; the `GroupRef::Warp` arm in `switch_group_position`; `switch_group_index`; the reconcile call; the two modal arms; the gated `WarpTunnelKind` import |
| `crates/neko-tui/src/reducer.rs` | `open_warp_add`; `cursor_pos`; `row_count`; `set_pos`; the `AddServers`/`Delete` routing; `warp_view_cursor_tests` (5 tests) |
| `crates/neko-tui/src/modal/mod.rs` | the two render arms; the gated `WarpTunnelKind` import |
| `docs/adr/ADR-0104-*.md` | **new** — the key change, the reveal, the modal, the gate |
| `docs/adr/ADR-0100-*.md` | two amendment pointers (decisions 1 and 7) — the decisions themselves are not rewritten |
| `CHANGELOG.md` | an "Unreleased — iteration 36" section, above iteration 35 |
| `docs/working/nekotui-rs-iteration-36-working.md` | the working doc (recon → decisions → roadmap → progress) |
| `scripts/verify-static.py` | the `w` binding repointed; the WARP-surface guard extended with the profile routes; a new guard for the ADR pair |
| `docs/iteration_reports/nekotui-rs-iteration-36-report.md` | this file |

`crates/neko-runtime/src/warp/profile_store.rs` is in §9, not here.

## 4. Decisions

Recorded in full in `ADR-0104`; the three that were live choices rather than consequences:

1. **`warp_group_shown` is deliberately ungated**, even though only gated code ever sets it. A `cfg`-gated
   predicate would have forced a `#[cfg]` onto `group_count`, `group_ref_at`, `group_ref_position` and
   `current_group_ref` — the four functions every navigation path goes through. The cost is one `bool` that is
   always `false` in a default build, where `GroupRef::Warp` is unreachable rather than absent.
2. **`cfg`-paired free functions, not `cfg`-ed call sites**, for `warp_table`, `warp_group_text` and
   `warp_header_subject`. This follows the recorded invariant that a `#[cfg]` cannot sit on an or-pattern
   alternative, a nested `use`-tree item, a method-call chain link, or a `vec!` element — so the callers in
   `render.rs` stay `cfg`-free and the gating lives where it is legal.
3. **The terms gate lives in `AppService` only.** The handler carries `accept_tos` rather than re-judging it:
   two copies of a security rule is two chances for the one that drifts to be the one that lets a request out.
   The CLI keeps its own `require_tos` because it calls `WarpService` directly, one layer below.

Two smaller ones worth naming because they are the kind of thing a later reader would "simplify" wrongly:

* **`place_warp_cursor` validates `active_profile_id` against the catalogue.** A test caught the first version
  re-placing a stale cursor *onto the same stale id*, because the active profile had also been removed. The
  active id is an id like any other, and a removal elsewhere can leave it naming a row that is gone.
* **`W` is unchanged.** The window still opens on the doctor report; only `w` moved.

## 5. Checks

All commands run from the repository root with `export PATH="/opt/homebrew/bin:$PATH"`.

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` (after the last edit) | **clean** |
| `cargo check --workspace --all-targets --locked` | **clean, warning-free** |
| `cargo check --workspace --all-targets --all-features --locked` | **clean, warning-free** |
| `cargo test --workspace --locked --no-fail-fast` | **943 passed, 2 failed, 1 ignored** |
| `cargo test --workspace --features warp --locked --no-fail-fast` | **1140 passed, 6 failed, 2 ignored** |
| `cargo clippy --workspace --all-targets --all-features --locked` | **352 findings — one *fewer* than `HEAD`'s 353** (A/B, §1) |
| `python3 scripts/verify-static.py` | **174 passed, 1 failed** — versus **171 passed, 3 failed** at `HEAD` (§9) |

The failing tests are the known environmental pair and its WARP-side dependants, not code:

* `neko-platform::identity::{a_pid_no_process_can_hold_is_gone, the_running_process_has_a_creation_time_identity}`
  — the sandbox refuses `/bin/ps`.
* With `--features warp`, `neko-runtime::warp::engine::tests::{a_pid_file_whose_identity_does_not_match_is_left_alone,
  a_stale_pid_file_for_a_dead_process_is_swept_without_killing_anything, an_orphan_with_our_own_identity_is_terminated,
  a_fake_engine_that_binds_the_port_reaches_ready}` — the same cause. This matches the recorded baseline exactly.

The one static-verifier failure is `repository has no generated build caches` (`dist/`, `target/`, `.git`), the
known one. **No test was deleted, skipped or renamed to make anything pass.**

**Not run, and why:** no live network measurement. Nothing in this iteration changes how a tunnel is dialled,
so re-running the `warp-live` matrix would measure iteration 35's code, not this one. It is re-run on any Xray
pin change (§8 п.5).

**New tests: 23** — 8 in `state::warp_group_tests`, 5 in `reducer::warp_view_cursor_tests`, 4 in
`table::warp_table_tests`, 4 in `render::warp_group_render_tests`, 2 in `neko-control::warp_tos_tests`. Two
existing tests were extended rather than added (`input::tests::the_warp_keys_are_in_both_layouts_and_in_the_registry`,
`wire::tests::the_profile_add_request_round_trips`).

## 6. Known limitations and what the next iteration needs

1. **`+`/`shift+<n>` on a profile that is not the running one is refused, not honoured.** There is one sidecar
   on one port (`warp_port`), so a second profile cannot hold an AUX slot at the same time. The refusal names
   the fix ("`Enter` switches to this one") rather than demoting to a silent switch, because the user pressed
   an AUX key and starting a tunnel is not what an AUX key does. Making two profiles live at once is a
   backend change (`ADR-0080`), not a UI one.
2. **`e` (`Details`) on a profile is refused** as a server-row key. The profile's own facts are in the row
   itself (`name · transport · engine · endpoint · decoy`, the verdict, `чужой ключ`), so a details modal would
   restate them; if the verdict grows a history it will want one.
3. **No `--via` field in the modal.** The CLI can register through a SOCKS proxy; the modal cannot, so on a
   network where the registration endpoint is blocked the user is told to use TUN and an unblocked egress
   instead. Wiring a `via` field is small and additive; it was left out because the note was the requirement
   and a second text field is a second thing to validate.
4. **`i` is `Action::Info` re-pointed inside the group.** It works and it is tested, but a reader who knows
   `i` as "info" will need the routing comment in `perform_action` to explain it. If a third re-pointing key
   appears, the routing table deserves to become data rather than a `match`.
5. **`warp` remains a default-off Cargo feature** (`ADR-0084`). The criterion is now satisfied twice over, but
   flipping the default is a packaging decision the maintainer has not confirmed. Unchanged from iteration 35.
6. **`sing-box-extended` (T2) is still deferred** (`ADR-0103`, Proposed). Unchanged.
7. **The clippy gate is still red in absolute terms** (352 findings), so `-D warnings` cannot be turned on
   yet. The A/B protocol is what makes it a usable signal in the meantime; it is recorded in
   `MEMORY.md` so the next iteration does not have to rediscover it.

## 7. How to reproduce / manual verify

```sh
export PATH="/opt/homebrew/bin:$PATH"

# Both configurations must compile — ADR-0084:
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo fmt --all -- --check
python3 scripts/verify-static.py

# The WARP tests, which are gated:
cargo test --workspace --features warp --locked --no-fail-fast
```

Manual, in the interface (`just run-package`, or `cargo run -p nekotui --features warp`):

1. **`w`** — the `Warp` button appears in the header next to `zapret`, muted-blue, and the group bar shows
   `G:WARP  0 prof · active: - · w to hide` on an empty catalogue. The group is at the **end** of the group
   list, after `Zapret` if the raw tier is armed.
2. **`w` again** — the group disappears and the server table comes back on the row it was on.
3. **`w`, then `a`** — the add modal opens with the blocked-endpoint note **at the top**, then the source, the
   transport, the path and the unticked terms box. `Tab` moves; `Ctrl+Enter` with the box unticked refuses
   **inside the modal**, with the reason next to the box.
4. **Tick the box, `Ctrl+Enter`** — on a network that reaches `api.devices.cloudflare.com`, the profile is
   created, the flash names it, and the cursor lands on the new row. It is **not** connected: the active
   profile is unchanged.
5. **`Enter` on a profile** — the tunnel comes up and takes the Primary (§7.3); the button turns purple. A
   second `Enter` takes it down and restores the previous Primary.
6. **`+` / `shift+2`** — the running profile's row gets an AUX slot; `+` again releases it. On a profile that
   is not the running one, the refusal names `Enter`.
7. **`t`** — the variant sweep runs and the flash reports `n/m variants on WARP · best <ms> ms`; the verdict
   column updates from the backend's own re-read.
8. **`i`** — the same modal, opened on the import arm, where the terms line reads `[–] … not asked for on an
   import`.
9. **`d`** — a confirmation, then the profile and its `0600` file go. On the active profile or the legacy
   `account.json` one, the backend refuses with a notice.
10. **`]`** — leaves the group and returns to the server group, with the server cursor where it was.

## 8. What is important for the next iteration

1. **Decide the `warp` feature default** now that the criterion has been satisfied twice, and extend `doctor`
   with the Xray version allowlist (iteration 35 §6 п.7). Both are packaging/`doctor` work, not subsystem work.
2. **A `via` field in the add modal** (§6 п.3) is the one gap a user on a fully-blocked network will hit, and
   it is small: the CLI already takes it, the wire type already carries it, and the modal has the field slot.
3. **If two profiles should ever be live at once** (§6 п.1), that is an `ADR-0080` change — one sidecar per
   profile, a port each — and the AUX refusal is the placeholder that says so.
4. **Re-run the `warp-live` matrix on any Xray pin change.** The `finalmask` / `noKernelTun` / base64 details
   are the difference between working and hanging, and Xray's WireGuard `streamSettings` support is
   undocumented upstream.
5. **Turn `-D warnings` on for clippy once the 352 findings are worked down.** The A/B protocol is a
   workaround, and a workaround that lives in a memory file is one bad handover away from being lost.

---

## 9. A defect found while gating, from iteration 35

**Found by:** `python3 scripts/verify-static.py`, while running the gate suite at the end of this iteration. It
was **red at `HEAD`** — the check `no file in the WARP runtime reaches for the store or the control layer
(rule §22.14)` failed, and iteration 35's report did not record it. An A/B run (`git stash push -- crates docs
scripts`, measure, `stash pop`) confirmed it was pre-existing and not caused by this iteration's changes: 3
failures at `HEAD`, 2 of them before this iteration's fix.

**What it was:** `crates/neko-runtime/src/warp/profile_store.rs` named the store crate in a doc-comment
intra-doc link — `` [`neko_store::WarpProfileDraft`] `` — while importing only `neko_domain` and `super::*`.
The **code** boundary was correct; the prose tripped a guard that reads text and cannot tell a `use` from a
link.

**Why it was not fixed by weakening the guard:** the guard's own comment says why it exists ("a new module
under `warp/` that imported the store to remember a secret would be the exact breach the rule exists to
prevent"). Loosening it to skip comments would let that module through in a doc-adjacent form, and the cheap
fix for a false positive is the wrong trade when the rule is a secret boundary. The sentence was rewritten to
name the type in prose instead, and the guard stayed as strict as it was written.

**A second, smaller item in the same guard run:** the WARP-surface check pinned the literal text
`KeyCode::Char('w') => Some(Action::WarpToggle)`. With the key renamed, the guard would have failed — which is
the guard working, and the fix is to **repoint** it to the new binding (as this repository's convention says:
an invariant naming a changed symbol is repointed, not removed) and to extend it with the profile routes it
should always have covered.

| File | Change |
|---|---|
| `crates/neko-runtime/src/warp/profile_store.rs` | the module doc names the draft type in prose instead of a crate-qualified intra-doc link |
| `scripts/verify-static.py` | the `w` binding repointed to `Action::WarpGroup`; the WARP-surface guard extended with `WARP_PROFILES_PATH`, `WARP_PROFILE_USE_PATH`, `warp_profile_use`, `warp_profile_add_generated` |
| `scripts/verify-static.py` | **new** guard: ADR-0104 exists and is Accepted, ADR-0100 carries both amendment pointers, and `Action::WarpGroup`/`warp_group_shown` exist — so the change of meaning cannot be undone without failing a check |

| Check | At `HEAD` | Now |
|---|---|---|
| `python3 scripts/verify-static.py` | 171 passed, **3 failed** | **174 passed, 1 failed** |
| — of which `§22.14` | FAIL | PASS |
| — of which the WARP surface | FAIL | PASS |
| — of which generated build caches | FAIL (`dist/`) | FAIL (`dist/`, known and environmental) |
| `cargo clippy --workspace --all-targets --all-features --locked` | 353 findings | 352 findings |

---

## 10. Delivery

The iteration is delivered as a source drop, **`nekoray_tui4_rust-iteration-36.tar.gz`** (≈5.4 MB, 1482
members), unpacking to `nekoray_tui4_rust-iteration-36/`. The archive cannot carry its own sha256 — editing
this file changes the hash — so the hash of the drop as handed over is reported alongside it rather than in
it.

**What is in it:** the whole tree — `crates/` (11 source crates + `app`/`core`), `bins/`, `benches/`,
`fixtures/`, `packaging/`, `upstream/`, `assets/`, `tools/`, `scripts/`, `docs/` (ADR-0001…0104, all
iteration reports, all working notes, the architecture handbooks), `Cargo.toml` + the frozen `Cargo.lock`,
`justfile`, `project.json`, `CHANGELOG.md`, the licence files and `THIRD_PARTY_NOTICES`.

**What is not, and why:** `target/`, `dist/`, `tmp/`, `node_modules/`, `.git/`, `__pycache__/`,
`.pytest_cache/`, `.mypy_cache/` and `.DS_Store` — this is exactly the set `scripts/verify-static.py`'s
`check_archive_hygiene` bans, so the rule is the project's own rather than a judgement made here.
`nekotui-export-*.json` is also dropped: it is a subscription dump with live credentials, which is why it is
in `.gitignore`.

**A consequence worth recording.** The verifier is **fully green on the delivered tree**:

| Tree | `verify-static.py` | Why the difference |
|---|---|---|
| working tree | 174 passed, 1 failed | the failure is `repository has no generated build caches`, tripped by `dist/` and `.git/` |
| **delivered archive** | **175 passed, 0 failed** | `dist/` and `.git/` are not in the archive, so the check passes and its count is one higher |

That is the honest reading of the "known environmental failure" that the last several reports have carried:
it was never a code defect, and it disappears the moment the artifact is packed the way the project says to
pack it. `cargo metadata --locked --no-deps` also succeeds on the extracted tree, so `Cargo.lock` matches the
manifests in the drop.

The git history is **not** in the archive (`.git/` is banned by the same check), so the delta of this
iteration is the one described in §3 — and the archive carries a second copy of this report at its root, as
`nekotui-rs-iteration-36-report.md`, so the summary travels with the drop.

---

## 11. The interface was in no build the product makes (found by the maintainer, fixed here)

**Found by:** the maintainer, after this iteration was reported complete — «мы так и не видим кнопку вверху
warp w рядом с zapret и doh. и виртуальная группа не добавляется при нажатии w ни в циклическом списке [ ]
клавиш ни в списке групп G».

**What it was.** Nothing in §2 was missing. The `warp` feature was declared in all eight manifests that
carry the subsystem, forwarded correctly through `neko-control` into `neko-api` / `neko-tui` /
`neko-runtime`, and every module behind it was `#[cfg]`-gated as `ADR-0084` required. What was missing is
that **no build path ever passed `--features warp`**:

| Path | What it actually ran | Result |
|---|---|---|
| `just dev` → `scripts/run-dev.sh` | `cargo run -p nekotui --locked --` | no `w` key, no header button, no group |
| `just run-package` → `scripts/run-package.sh` | the staged `dist/<platform>/nekotui` | same |
| `just package` → `scripts/package.sh` | `cargo build --workspace --release --locked` | same |
| `cargo run -p nekotui` / `cargo build` | — | same |

The only two recipes that passed the flag were `warp-check` and `warp-live` — the two that exist to test the
subsystem. So the flag was not hiding the interface from the product; it was **keeping the interface out of
every artifact the product is made from**, and the iteration that built the interface verified it in the one
configuration nobody ships.

`ADR-0084`'s consequence had claimed the opposite protection: "a release that forgot `--features warp` gets a
build without the subsystem rather than one with half of it." Nothing remembered the flag, so the outcome was
not protection from a half-build — it was a guarantee of a *complete* absence, which from the outside reads
exactly like the feature never having been written.

**Why this is the removal criterion being discharged, not a reversal of it.** `ADR-0084` did not hide the
subsystem permanently. Its *Removal criteria* №1 says the flag comes off when "there is a network where WARP
passes and the channel is wanted", and it names the measurement that would establish it. Iteration 35 took
that measurement — WireGuard through Xray passing 8/8, 6/6, 3/3 where the unmasked transport passed 0/8 — and
both the iteration-35 and iteration-36 reports recorded the criterion as satisfied while leaving the default
alone. Flipping it is the ADR being carried out.

**The fix, on the maintainer's instruction** («по дефолту включаем это в нашем рат коде, с
комментарием-инструкцией в коде как отключить если решим отключить»): `default = []` → `default = ["warp"]`
in the eight manifests, and **no build script touched**.

| File | Change |
|---|---|
| `crates/neko-{domain,store,runtime,control,api,tui}/Cargo.toml`, `bins/{nekotui,nekotuid}/Cargo.toml` (8) | `default = ["warp"]`, each carrying the turn-it-off instruction above it; every crate-specific rationale preserved (the unconditional migration, the `dep:` form, the five-of-six asymmetry) |
| `docs/adr/ADR-0105-the-warp-subsystem-is-on-by-default.md` | **new**: the decision, why the switch belongs in `default` rather than in the recipes, what is unchanged, and this ADR's own removal criteria |
| `docs/adr/ADR-0084-…-default-off-feature.md` | amendment pointer at the top, and a "Discharged by `ADR-0105`" note under removal criterion 1 |
| `scripts/verify-static.py` | the guard repointed from `default = []` to `default = ["warp"]`, retitled, and extended to assert the instruction text is present in every manifest |
| `project.json`, `justfile`, `crates/neko-control/tests/warp_slice.rs`, `crates/neko-runtime/tests/warp_live.rs`, `docs/architecture/nekotui-warp-integration-supplement-v2.md` | prose repointed — none of them may still claim the subsystem is off by default |
| `CHANGELOG.md`, `docs/working/nekotui-rs-iteration-36-working.md` | the iteration 36 entry extended; S10 added |

**One trap the guard has to avoid, and it is a real one.** The instruction comment *quotes* the replacement,
so `"default = []" in manifest` is now true for a manifest whose real default is `["warp"]` — and would be
equally true for one that had been silently reverted. The guard therefore asserts `'default = ["warp"]'` and
the instruction text as two separate clauses rather than inferring one from the other.

| Check | Before this section | After |
|---|---|---|
| `cargo check --workspace --all-targets --locked` | warning-free (feature off) | warning-free (feature on) |
| `cargo check --workspace --all-targets --all-features --locked` | warning-free | warning-free |
| `cargo test -p neko-tui --lib -- --list` | 125 tests | **147 tests**, 22 of them the subsystem's |
| `cargo test --workspace --locked --no-fail-fast` | 943 passed / 2 failed / 1 ignored | **1140 passed / 6 failed / 2 ignored** |
| `cargo test --workspace --locked --no-fail-fast --features warp` | 1140 passed / 6 failed / 2 ignored | **1140 passed / 6 failed / 2 ignored** |
| `python3 scripts/verify-static.py` | 174 passed / 1 failed | 174 passed / 1 failed (the same environmental `dist/`) |
| `cargo clippy --workspace --all-targets --all-features` (warm vs warm) | 386 findings | **385 findings** |

**The failure count went *up* from 2 to 6, and that is the fix rather than a regression.** The four extra
failures are `neko-runtime::warp::engine`'s, which the feature-off build never compiled; all six are the
environmental `/bin/ps` refusals that `project.json` already records (`2 × neko-platform::identity`,
`4 × warp::engine`). The old 2 was the *feature-off* number, and the repository's own note says exactly what
that means: a lower failure count there meant fewer tests ran, not a fix. The two configurations now report
the same numbers, which is the property this change was supposed to buy.

**A correction to the recorded measurement recipe.** The `awk` field indices this repository had written down
for `test result:` lines were wrong by two: the correct fields are **`$4` passed / `$6` failed / `$8`
ignored**, not `$4`/`$7`/`$10` — libtest puts `ok.` or `FAILED.` in `$3`, which shifts everything after it,
and `$7` is the literal word `failed;` (non-numeric, so `awk` silently sums it as zero) while `$10` is
`measured`. The bad indices under-report failures as 0 and ignored as 0. The numbers in this section were
re-measured with the corrected indices, and `MEMORY.md` is corrected.

**What is not claimed.** `W-5` — the three-platform acceptance — is still not run, and this section is about
which builds contain the subsystem, not about whether it works on a given network. `ADR-0105` records that
acceptance explicitly: a release now ships a `w` key whose usefulness is network-dependent, which is the same
bargain the zapret exits already make.
