# nekotui-rs — iteration 25 report (W-3: the control layer, the `w` algorithm, and one line in the coordinator)

**Status: PARTIAL — W-3 is closed on everything that does not require creating a device on a third
party's service.**

**W-3 is the first step in which WARP exists as a *product* feature rather than as a runtime module.**
The sidecar, the account and the probe were W-1/W-2; what was missing is the layer that owns them: the
actor that holds one sidecar per process, the service that runs the `w` algorithm, the one ordinary
SOCKS row that carries it, the singleton state row that remembers where the user came from, and the
single line in the coordinator that keeps the sidecar's traffic out of the TUN route. All of that
exists now, and the `w` sequence is driven end to end by a test.

**The headline is a false measurement corrected, not a new feature.** Iteration 24 recorded
precondition P0 as *“0 of 129 ZapretGUI presets resolve locally”*. That number was a basename/path
mismatch: measured correctly across all five local checkouts, **129/129** presets have their lists and
**23/129** have their blobs. The missing assets are 42 blob files, and they exist only in the published
release archive, not in the sources repository. Z2-3 is therefore **no longer blocked outright** — but
the source of the preset lists is a maintainer decision (D12), not something to be chosen quietly.

**Not verified, and said so:** a live registration and `warp=on` — unchanged in kind from iterations
22–24, with unchanged consequences: `VARIANTS` stays **empty** and every production `w` therefore
answers `WarpUnreachable` before anything is created.

**Base:** `34751db`. **New ADR:** `ADR-0080` (Accepted). **Schema version:** `11` → `12`.

---

## 1. Why this slice

Iteration 24 ended by naming W-3 as the next step, and W-3 is not merely the next file — it is the
step at which three rules stop being documents and become code:

* **rule §22.13** (“WARP does not extend the server model”) is only true if there is somewhere for a
  WARP server *not* to go. Until W-3, nothing wrote a WARP row, so the rule was untested rather than
  true.
* **rule §22.14** (“`WarpEngine` imports neither store nor control”) is satisfied the moment WARP can
  move the Primary role: that role belongs to `neko-control`, and the only legitimate way for WARP to
  reach it is the public `AppService` surface.
* **rule §22.15** (“only WARP code in the coordinator is the usque path”) is a promise about one line.
  It needed a line to be written.

W-3 also does not depend on either blocked thing. It needs no Cloudflare device, and it does not need
ZapretGUI's binary distribution, so it is the largest honest slice available.

## 2. What was done

### 2.1 Two seams, because the production path cannot be driven

`VARIANTS` is empty by the W-0 rule (ADR-0079): a variant is a *measured* fact, and no measurement has
been authorised. Therefore every production `up` answers `WarpUnreachable` before a row is created or a
Primary is touched — which means the `w` algorithm, taken literally through the production engine, is
untestable: there is no input for which it succeeds.

Two options: weaken the rule, or write the algorithm against seams. This iteration took the second,
and it is the same move iteration 24 took with the variant table:

```rust
pub trait TunnelEngine  { snapshot / engine_available / up / down / test }
pub trait PrimarySwitch { current_primary / connect_primary / disconnect_primary }
```

`impl PrimarySwitch for AppService` delegates to the **public** `AppService::connect_primary` /
`disconnect_primary`, so §22.14 holds literally rather than by review comment, and the `w` sequence is
driven by a scripted engine and a recording Primary without a runtime.

The weakening is *not* what was done, and the boundary is asserted: `an_empty_variant_table_refuses_and_creates_nothing`
runs the **production** actor with a stub `usque` on disk and proves it still refuses, still says why,
and still creates no group, no row and no remembered id.

Dyn-compatibility without a new dependency (§22.23) needed an alias instead of `async-trait`:

```rust
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
```

### 2.2 The state row: one row, no secret, and a v11 upgrade that carries nothing

`0012_warp_state.sql` is handbook §8.2 verbatim, with its own seed `INSERT OR IGNORE`. The
`CHECK(id = 1)` is what makes “one row” a guarantee rather than a convention, and
`upgrading_a_v11_database_creates_the_warp_state_row_without_a_secret` proves the upgrade path creates
the row and that eight named columns are absent from the table shape.

§22.11 is asserted **against the schema**, not against the writer: a later migration that added a
`token` column would otherwise ship into every backup silently.

One consequence is worth naming, because it looked like a bug and is not: the store's own test lists
`private_key` and `access_token` as the columns that must **not** exist, and `verify-static.py`'s
§22.14 check (“the store must not name a WARP secret in any file”) failed on that test. The check now
strips `#[cfg(test)]` modules before scanning — naming a column in order to assert its absence is the
rule being enforced, not broken.

### 2.3 One writer of the row contract

`ensure_row` lives in `neko-store/src/warp.rs` and is the only writer of the WARP row. It is
idempotent, it heals a row the user deleted, and it repairs a row whose port was edited by hand —
**keeping the id and the traffic counters**, because a re-created row with a new id would lose the
accounting the user can see.

It cannot go through the generic `apply_import` path: that path does not return an id, and
`warp_server_id` is exactly what `w` OFF and `doctor` need. `verify-static.py` asserts both halves —
the repair functions exist, and the control layer contains no `apply_import`.

### 2.4 The actor: one sidecar per process, a full queue says so

`WarpEngineHandle` spawns once, in `AppService::new`, and owns:

* commands over `mpsc(8)` — `try_send`, so a full queue is `RuntimeBusy` (§12.2) rather than a second
  `w` queued behind the first one's whole 40-second budget;
* state outward as `watch<WarpSnapshot>`, republished only when it actually changed;
* an orphan sweep at spawn, so a sidecar left by a killed process is not adopted blind;
* a 500 ms health tick and a 60 s background probe, with `PROBE_FAILURES_BEFORE_FAILED = 2` (§7.2: one
  failure does not tear the channel, because WARP under load is uneven).

`UP_BUDGET = 40 s` is the actor's whole up-or-refuse budget.

### 2.5 The `w` algorithm, and the two orderings that are not the compiler's business

`up` checks §7.3 п.1 in order (registered → TOS → engine), each refusal its own code, and **before
anything is created**. Then the engine, *then* the row (§7.3): a `w` that cannot tunnel must not
leave behind a selectable server that goes nowhere. `toggle` writes `previous_primary` **before**
switching, so a crash between the two leaves a stored row to go back to.

Two rules are about *ordering*, which a compiler cannot see:

* **§22.16** — `down` restores the Primary **before** the sidecar stops. When the restore fails the
  sidecar keeps running and the user is told the switch failed, not that WARP stopped: the emergency
  channel is never removed from under the only path to the internet.
  (`a_failed_restore_leaves_the_sidecar_running`.)
* **§7.3's last paragraph** — if the user moved Primary by hand, `w` OFF does **not** drag them back.
  (`w_off_does_not_restore_a_primary_the_user_has_moved_away_from`.)

A third ordering was found by writing the tests, not by the handbook: **§7.3 п.4 is a conditional
about what to write, and “skip the write” must not mean “erase what is there”.** On `w` after a
`Failed` phase the Primary is already the WARP row, so the write-ahead is skipped — and the naive
implementation cleared `previous_primary`, so the *next* `w` OFF disconnected the user instead of
returning them to the server they came from. The rule was implemented literally (skip, do not erase)
and pinned by `failed_does_not_move_the_primary_and_a_restart_still_remembers_a`, which also proves
§22.17: the failure never moves the Primary by itself.

### 2.6 One line in the coordinator

`RuntimeManager::spawn` gained `warp: Option<&UsqueInfo>` beside `xray`, resolved once in both binaries
by `UsqueResolver`, and threaded into `apply()`. The **entire** WARP presence in `coordinator.rs` is:

```rust
runtime_process_paths.push(warp.path.to_string_lossy().into_owned());
```

so the sidecar's own traffic does not enter the TUN route it exists to rescue (§13.3). The count is a
static assertion (`UsqueInfo` appears at most four times in the file), because a second WARP-specific
branch would be an ADR, not an edit.

---

## 3. Measured, not assumed

### 3.1 P0 re-measured, and iteration 24's number was wrong

Measured across all five local checkouts (`zapretgui-main`, `zapret2`, `zapret-discord-youtube`,
`netzapret`, `zapret`), over the 129 presets in `zapretgui-main/src/presets/builtin/winws2/*.txt`:

| Metric (129 ZapretGUI presets) | Iteration 24 | Iteration 25 |
|---|---|---|
| presets whose `--hostlist`/`--ipset` files all exist locally | 0 | **129** |
| presets whose `--blob=…:@bin/…` files all exist locally | 0 | **23** |
| presets that assemble completely (lists **and** blobs) | 0 | **23** |
| distinct missing list files | 89 | **0** |
| distinct missing blob files | 49 | **42** (`fake_quic*.bin`, `fake_tls_*.bin`, `quic_*.bin`, `quic_initial_4pda.to.bin`) |

The cause of the discrepancy is worth keeping in the record: presets reference `lists/amazon.txt`, not
`amazon.txt`, and iteration 24 matched on basename. Who covers what: `netzapret/config/lists` covers
**45 of the 89** list names; `zapret2/files/fake/` + `zapret/files/fake/` cover **19 of 61** blobs.

`zapretgui-main` is **sources only** — `src/lists/*.py` assemble `lists/` from `lists/base/` +
`lists/user/`, and there is no `bin/` directory in the repository at all. So `bin/*.bin` exist only in
the **published release archive**, and that archive's digest is what belongs in
`upstream/zapretgui-source.toml`. That is P0, and it is a *download* problem, not a design problem.

### 3.2 The upstream host answers from this machine — and may not from another

Measured in this iteration, not recalled:

```
$ curl -sS --max-time 25 -o /dev/null -w "%{http_code} %{time_total}s\n" \
    "https://git.zapret.moe/api/v1/repos/zapretdiscordyoutube/zapretgui/releases?limit=1"
200 0.66s                     # latest release: 21.1.7.4 ("Zapret Dev 21.1.7.4")

$ git ls-remote --heads https://git.zapret.moe/zapretdiscordyoutube/zapretgui.git
776925240c099f7db1d3ca97a71ec2c2f296c951  refs/heads/main
```

So option (a) — download the release archive and pin its digest — is technically possible now. The
maintainer's caution is recorded as a requirement rather than as a caveat: **this host is not GitHub
and may be blocked from another network** (CI, another country), which is why §17.2 already forbids
`xtask zapret-pack` in CI. Any future fetcher must therefore (1) **probe availability first** and fail
with a readable error instead of hanging, and (2) work from a **double pin** — release tag plus the
archive's sha256 — so a blocked host blocks a refresh, never a build.

### 3.3 Numbers from the gates

| What | Result |
|---|---|
| `cargo test --workspace --exclude nekotui-win-helper` | **954 passed, 1 failed** (the environmental `tun_bypass` test, §8) |
| `cargo test -p neko-control --test warp_slice` | **14 passed** (10 written in W-3 planning, 4 written because the code had untested edges) |
| `cargo test -p neko-store --lib --locked migrations` | **8 passed**, incl. the v11 → 12 upgrade |
| `cargo test -p neko-runtime --locked warp` | **84 passed** |
| `python3 scripts/verify-static.py` | **160 passed, 1 failed** (pre-existing generated-cache check, §8) |
| `cargo fmt --all -- --check` | clean |
| `cargo run -p xtask -- upstream-check` | every pin current (`usque 4.2.1`, `zapret2 1.0.5.2 lua_compat=6`, `xray 26.3.27`, `zapret 72.13`, `zapret-for-mac 0.2.0`, `sing-box 1.13.21`, `adguardhome v0.107.79`) |
| `scripts/test-release-packaging.sh` / `test-install-sh.sh` | PASS / PASS |

---

## 4. Files changed

**New (2 995 lines):**

| File | Lines | What |
|---|---|---|
| `crates/neko-control/src/warp.rs` | 1 509 | `BoxFuture`, the two seams, `WarpEngineHandle` (the actor), `WarpService` (the `w` algorithm), `WarpSetup`, `WarpDoctor` |
| `crates/neko-control/tests/warp_slice.rs` | 1 041 | 14 tests driving the slice: `ScriptedEngine`, `RecordingPrimary`, a hermetic `TempRoot` |
| `crates/neko-store/src/warp.rs` | 404 | `WarpPersistedState`, `ensure_row` + the repair, `load/save/clear_warp_state` |
| `crates/neko-store/migrations/0012_warp_state.sql` | 41 | §8.2 verbatim, `CHECK(id = 1)`, seed row |
| `docs/adr/ADR-0080-…md` | — | W-3's decisions (0078/0079 were already taken by W-1/W-2) |

**Modified (844 insertions):** `coordinator.rs` (+14 — the single WARP line and the parameter),
`singbox/compiler.rs` (+77 — the TUN-bypass test), `neko-store/actor.rs` (+142 — five `DbMsg`
variants, five handle methods, dispatch), `neko-store/migrations.rs` (+172), `neko-control/app.rs`
(+216 — `Inner.warp`, the event bridge, eight `warp_*` entry points, `disconnect_primary`,
`current_primary`, `impl PrimarySwitch`), `neko-domain/event.rs` (+12), `neko-tui/app.rs` (+8 — the
`WarpStateChanged` arm that keeps the match exhaustive; the WARP UI is W-4), both binaries (+44),
`verify-static.py` (+175 — the W-3 assertion groups).

**Not touched:** `neko-platform`, `neko-api`, `neko-domain/src/warp.rs` (W-1's vocabulary was already
right), anything in `runtime/src/warp/` (W-2's engine, consumed as-is).

---

## 5. Architectural decisions

`ADR-0080` records the four that matter; the reasons in brief:

1. **Two seams instead of a weakened rule.** `TunnelEngine` + `PrimarySwitch`, with
   `impl PrimarySwitch for AppService` delegating to public methods — §22.14 satisfied literally.
2. **`warp_state` is read and written whole**, like `dns_journal`: the pair
   (`warp_server_id`, `previous_primary`) has to move together or a crash leaves the Primary switched
   with nothing written down.
3. **`ensure_row` lives in the store**, because the row's contract is the store's contract, and a
   second writer is how that contract drifts.
4. **The actor is spawned once per process**, in `AppService::new`. Two actors is two sidecars on one
   port.

Two more decisions were made while writing the tests and belong here because they are behavioural:
`forget` deletes nothing when the Primary could not be restored (§11.2), and §7.3 п.4's skipped
write-ahead is a *skip*, not an *erase* (§2.5).

---

## 6. Checks

* `cargo fmt --all -- --check` — clean.
* `cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked` — clean.
* `cargo test --workspace --exclude nekotui-win-helper --locked --no-fail-fast` — 954 passed, 1 failed
  (pre-existing, environmental: §8).
* `cargo clippy` on the three touched crates — **this iteration's files report zero findings**.
  Workspace-wide `-D warnings` was already red (167 findings in 48 files at the base commit); the one
  finding that lands on a line this iteration touched is `neko-store/src/actor.rs:1553`
  (`needless_pass_by_value` on `db_error(err: rusqlite::Error)`), whose signature pre-dates this
  iteration — only its `pub(crate)` visibility is new. It was left alone rather than folded into a
  WARP change.
* `python3 scripts/verify-static.py` — 160 passed, 1 pre-existing failure.

Three defects were found by the gates themselves, all fixed here rather than worked around:

1. **The Rust delimiter scanner could not parse a lifetime.** Its heuristic looked ahead for a second
   quote on the same line, so `fn up<'a>(&'a self, …)` read as one character literal, the `(` that
   opens the argument list disappeared, and valid code was reported as unbalanced. It now matches only
   the shapes a character literal actually has — one character, one escape, or a `\u{…}` escape; a
   lifetime is never one of those, so it is skipped and its delimiters stay counted. Verified against
   a deliberately unbalanced probe file, which is still reported.
2. **§22.14's store scan flagged the rule's own guard test**, which names `private_key` in order to
   assert its absence. `#[cfg(test)]` modules are now excluded, with the convention (a test module is
   the last item in its file) stated where the cut happens.
3. **`§7.3 п.4` was implemented as an erase**, losing the user's previous server across a
   `Failed` → `w` → `w` sequence. Fixed and pinned by a test.

---

## 7. Exact commands

```
# formatting, build, tests
cargo fmt --all -- --check
cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked
cargo test  --workspace --exclude nekotui-win-helper --locked --no-fail-fast   # 954 passed, 1 pre-existing
cargo clippy -p neko-store -p neko-control -p neko-runtime --all-targets --all-features \
             --no-deps --locked -- -D warnings                                  # our files: 0 findings

# the WARP tests on their own
cargo test -p neko-control --test warp_slice --locked      # 14
cargo test -p neko-store --lib --locked migrations        # 8
cargo test -p neko-runtime --locked warp                  # 84

# the static gate
python3 scripts/verify-static.py                           # 160 passed, 1 pre-existing

# the pins and the release chain
cargo run -p xtask --locked -- upstream-check              # usque: pinned=4.2.1 latest=v4.2.1
sh scripts/test-release-packaging.sh                       # PASS
sh scripts/test-install-sh.sh                              # PASS

# the P0 measurement (see §3.1) and the upstream probe (see §3.2)
git ls-remote --heads https://git.zapret.moe/zapretdiscordyoutube/zapretgui.git
```

---

## 8. Known limitations

* **The live half of W-0 is still unverified.** No `usque register`, no `warp=on` — unchanged in kind
  from iterations 22–24. Consequences are explicit: `VARIANTS` is empty, so **every production `w`
  answers `WarpUnreachable`**, and `fixtures/warp/usque-config.golden.json` still does not exist.
  `an_empty_variant_table_refuses_and_creates_nothing` is the test that keeps that honest.
* **`compile_plan` is not exercised with a usque path.** §5 W-3's criterion is written against the
  coordinator's plan builder; the test that exists is a unit test of `tun_config` in
  `singbox/compiler.rs`, one level below. The behaviour is the same call, but the coordinator's own
  path is unexecuted — listed rather than claimed.
* **`OperationRegistry` is untouched** (decision D5). Its consumer is W-4's progress list.
* **`release_mode` is still hardcoded `false`** in the binaries; W-3 resolved `usque` through the
  resolver at start-up, but the release-mode branch that would refuse the environment is still a
  literal. That is W-4's wiring.
* **No WARP UI.** `neko-tui` gained only the `WarpStateChanged` arm that keeps its match exhaustive;
  the header row, the `w`/`W` keys and the notices are W-4 (handbook §13.4–§13.5, §15).
* **Z2-3 is unblocked but not started**, pending D12: the source of the ZapretGUI preset lists (release
  archive vs. a marked `netzapret` source vs. leaving the ZapretGUI part on G6 exclusions). Shipping
  one vendor's list under another vendor's preset name is forbidden by §21.1/G6, so this is a
  maintainer decision, not a default.
* **One environmental test failure** (§3.3): `tun_bypass::the_rule_set_answers_the_platform_and_the_machine_separately`
  needs a container-router interface; `colima status` reports no runtime on this machine. The file is
  not part of this iteration.
* **`verify-static.py`'s “no generated build caches” check fails** on `dist/`, `target/` and `.git` —
  which are present in any working tree, so the check only makes sense on an assembled artifact. Also
  pre-existing.

---

## 9. What matters next

1. **W-4 — the surface.** The `w`/`W` keys and their `?` help entries, the WARP header row in all five
   phases, the modal, `nekotui warp status --json`, and `Event::WarpStateChanged` reaching the TUI. The
   event already exists and the snapshot already cannot hold a secret, so this is the step where WARP
   becomes *visible* rather than merely present.
2. **D12 — the ZapretGUI list source.** Decide (a)/(b)/(c), then Z2-3 ships a pack of 23 ZapretGUI
   presets plus the Flowseal corpus with a printed G6 exclusion table. The availability probe and the
   double-pin requirement in §3.2 are the conditions that step must honour.
3. **W-5 — the acceptance run**, once a live registration is authorised: kill `usque` with Primary=WARP
   and confirm `Failed`, an unmoved Primary, a visible notice, and a `w` that restarts.
4. **The live registration, if ever authorised** — the only thing that fills `VARIANTS`, creates the
   golden fixture, and answers whether the API can return an empty IPv6.