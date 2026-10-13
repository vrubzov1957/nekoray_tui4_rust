# nekotui-rs — iteration 53 working document (LAN share modal)

Base: `HEAD` = `1e66cdc` (iteration 52 merged, tree clean; the two handbooks are untracked new files).
Branch: `main`. Environment: macOS arm64, Rust 1.99.0, `export PATH="/opt/homebrew/bin:$PATH"`.

Specification: `docs/architecture/nekotui-lan-share-implementation-handbook-v1.md` (**the
constitution**, referred to below as `HB`) and
`docs/architecture/nekotui-lan-share-supplement-research-v2.md` (motivation/history). `HB` §5 fixes
the bootstrap order `B0`…`B8`; §13 fixes the rules `R-01`…`R-16`; §2 fixes the decisions `D-01`…`D-24`.
Both were delivered at the repository root and are moved into `docs/architecture/` in `B7`, which is
where every other handbook in this project lives.

---

## 0. The task, split into numbered items with a checkable done-criterion

| # | Item (HB §3.1) | Done-criterion |
| --- | --- | --- |
| 1 | Action `Share` on `n`, `ModalState::Share`, openable from the main screen and from the `m` window | `n` maps to `Action::Share` in `input.rs`; the action opens the modal on both surfaces; the registry carries the row (`footer = false`) |
| 2 | Stages Pick → Enabling → Ready with address, interface, URI, QR, hint | `share_stage()` is a pure function of `applied` + pending + `ShareState`; all three stages render per `HB` §9.6 |
| 3 | `set_lan(id, enabled)` in control with `move_gate`; `toggle_lan` rewritten through `lan_move` | `HB` B3 tests green; `toggle_lan` no longer calls `apply_runtime` directly |
| 4 | Resolver `resolve_lan` + `lan_candidates`, fallback fixed | `HB` B2 table green; a TUN-only machine returns `None` |
| 5 | `share_uri` in `neko-domain` | `share_uri(192.168.3.2, 2080) == "socks5://192.168.3.2:2080"`; IPv6 unrepresentable |
| 6 | QR rendered in half blocks, level M, explicit colours | `qr_matrix`/`half_block_lines` with explicit RGB; quiet zone 4; 37×19 |
| 7 | URI copied via the clipboard; on failure the URI is shown in the modal | `y` copies; a clipboard error leaves the URI on screen |
| 8 | API: capability `lan_share`, route `POST /v1/runtime/lan/set`, `Client::set_lan` on both arms | Remote and Embedded give the same result; the old route stays |
| 9 | UI texts of `HB` §9.6, including the open-SOCKS risk and the restart cost | every literal present, verbatim |
| 10 | Russian-layout normalisation in the command keys of Share and Connections | `н`→copy, `к`→refresh, `т`→open Share; text fields keep raw characters |
| 11 | Guard `check_lan_share_invariants` in `scripts/verify-static.py` | `verify-static.py` reports 0 failed with the new check |
| 12 | ADR-0145, comment/doc fixes of `HB` §11 | ADR-0145 exists at a free number; the two handbook rows are corrected; the stale `=` comment is fixed |

**Deferred, deliberately** (`HB` §3.2): LAN password, zapret-exit sharing in this modal, live address
refresh, mDNS, OSC 52, QR inversion, a separate TUN-bridge split, alternative URI formats, Share from
the Zapret view.

---

## 1. Code map — what each module owns, what changes, what to check

| File | Owns | Change |
| --- | --- | --- |
| `crates/neko-domain/src/lan.rs` | pure LAN types | **new**: `CAP_LAN_SHARE`, `LAN_SHARE_API_MINOR`, `share_uri` |
| `crates/neko-domain/src/lib.rs` | module list | `pub mod lan;` + `pub use lan::*;` |
| `crates/neko-platform/src/net.rs` | the machine's LAN address | `resolve_lan`, `lan_candidates`, fix `lan_interface`'s fallback, comments, tests |
| `crates/neko-control/src/app.rs` | one command surface | `Inner.move_gate`, `LanIntent`, `lan_move`, `set_lan`, `toggle_lan`, gate the other public moves, capability, `api_minor` |
| `crates/neko-api/src/wire.rs` | wire types | `LAN_SET_PATH`, `LanSetAction` |
| `crates/neko-api/src/server.rs` | HTTP routes | route + handler |
| `crates/neko-api/src/client.rs` | Embedded/Remote client | `Client::set_lan` |
| `crates/neko-tui/src/action.rs` | the binding registry | `Action::Share`, binding `n` |
| `crates/neko-tui/src/input.rs` | key mapping | `Char('n') → Share` |
| `crates/neko-tui/src/state.rs` | `UiState`, `ModalState` | `ShareState`, `ShareStage`, `share_stage`, `ModalState::Share` |
| `crates/neko-tui/src/app.rs` | reducer, pending work | `ConnectOrigin`, `PendingConnect.origin`, `ConnectIntent::LanSet`, `try_request_lan`, error routing, `handle_modal_key` |
| `crates/neko-tui/src/qr.rs` | QR matrix + half-block render | **new** |
| `crates/neko-tui/src/modal/share.rs` | Share modal render | **new** |
| `crates/neko-tui/src/modal/mod.rs` | modal geometry, m-window | `(74, 96)` for Share, `n share` in the `m` footer |
| `scripts/verify-static.py` | static invariants | `check_lan_share_invariants()` |

**Not touched** (`HB` §4.1): `crates/neko-runtime/**`, `crates/neko-store/**`,
`crates/neko-platform/src/clipboard.rs`, `bins/**`. The flag and the apply already work; only control,
the platform resolver and the UI change.

### The five facts the change is built on (verified by reading the tree, `HB` App. C)

- `F-3` `apply_failure` keeps `desired` as the attempt and leaves `applied` — that is *why* an absolute
  intent is required (`D-03`).
- `F-12` `lan_interface()` ends with `choose_lan(...).or_else(|| hint.map(without_name))` on a list
  built from `get_if_addrs().unwrap_or_default()`, so the route hint is the answer whenever
  `choose_lan` returns `None` **even on a successful enumeration** — the C8 defect.
- `F-15`/`F-16` the listen address is part of the config JSON, so flipping `share_lan` changes the
  slot's `semantic_hash` and restarts the whole slot (`D-15`/`R-15`).
- `F-33` the `ModalState::Connections` arm ends in `_ => {}` then `state.modal = Some(modal)`, so it
  swallows every key; the Share key has to be handled there explicitly.
- `F-35` `normalize_russian_layout` maps `к→r`, `н→y`, `т→n`, `р→h`, `с→c`, `С→C`; `handle_modal_key`
  compares `key.code`, so the modal arms must compare the **mapped** key (`D-18`).

---

## 2. Hypotheses about the defects, how each was checked, and the result

| ID | Hypothesis | Check | Result |
| --- | --- | --- | --- |
| H-1 | `lan_interface` falls back to the route hint on a *successful* enumeration | read `net.rs:54–58` | **confirmed** — `unwrap_or_default()` erases the `Err`, then `.or_else(hint)` runs unconditionally |
| H-2 | `toggle_lan` inverts `desired`, so a retry after a failure turns the feature **off** | read `app.rs:2004` | **confirmed** — `conn.share_lan = !conn.share_lan` |
| H-3 | generation is `applied + 1`, so after a failure the number repeats | read `app.rs:2006` | **confirmed** — `D-20` changes it to `max(applied, desired) + 1` |
| H-4 | `toggle_lan`'s comment says `=` while the key is `_` | read `app.rs:1089` | **confirmed** — a stale comment |
| H-5 | `toggle_tun` etc. take no read-modify-write gate, so two moves can lose an update | read `app.rs:479–492` | **confirmed** — `ensure_runtime_free` `try_lock`s and drops at once |
| H-6 | `zapret_enable_at` calls `toggle_aux`, so gating both would deadlock | grep `self.toggle_aux(` | **confirmed** — the only nesting in the crate; `toggle_aux` needs a gate-free inner |
| H-7 | `qrcode` is reachable and `default-features = false` keeps `image` out | `cargo search qrcode`; `cargo tree -i image` after adding | see §4 `E-1` |
| H-8 | `PendingConnect` has no `origin`, so a Share error goes to `show_error` and closes the modal | read `app.rs:85`, `apply_pending_connect` | **confirmed** |

---

## 3. Plan, with progress marks

Legend: `[ ]` not started · `[~]` partial · `[x]` done.

- `[x]` **B0** baseline recorded (§4).
- `[x]` **B1** `neko-domain/src/lan.rs`.
- `[x]` **B2** `neko-platform` resolver fix — 9 tests, not the 4 the table implied; the tunnel-only,
  container-bridge-only and failed-enumeration cases each needed their own.
- `[x]` **B3** control `move_gate` + `set_lan`. **Scope widened** (`D-05`): the gate is taken by every
  public runtime read-modify-write move, not only the LAN one — see §5. **Tests: 6 of the 11 written**
  (`crates/neko-control/tests/lan_slice.rs`); the other 4 need a stand, named in the report §1.3.
- `[x]` **B4** API route + client.
- `[x]` **B5** TUI logic.
- `[x]` **B6** QR + Share render. **One deviation** (`D-10`): the QR version is pinned to 3, because the
  encoder's own choice would make the modal's "needs 37×19" sentence false for a short address.
- `[x]` **B7** `ADR-0145`, the two handbook rows, `check_lan_share_invariants` (12 assertions), the
  `CHANGELOG` entry, this report, and the two handbooks moved into `docs/architecture/`.
- `[x]` **B8** checks run and recorded (§6); the manual matrix is documented, not run (needs a stand).

### What was found while executing, and was not in the plan

- **`api_minor_is_two_and_declares_layer`** (`crates/neko-control/tests/layer_slice.rs`) pins the old
  pair. The static guard failed loudly on the version bump, as designed; this test failed *silently* by
  comparison, because nothing pointed at it. It is renamed and re-pinned, and it now reads the
  capability from `neko_domain::CAP_LAN_SHARE` — which the guard then caught it spelling as a literal,
  exactly the class of mistake the guard exists for (report §9).
- **14 clippy findings landed on added lines** on the first attribution pass. All 14 were fixed rather
  than allowed; the added set is now empty. This is the first iteration here where the count was
  two-digit, and the categories (`doc_markdown`, `similar_names` on `stage`/`state`,
  `field_reassign_with_default`, `collapsible_if`, `needless_borrow`) are recorded so the next one
  writes around them.
- **The verifier's `production()` boundary was wrong** for this tree: five files carry inline
  `#[cfg(test)]` helpers, so cutting at the token would have blinded the new guard to the rest of each
  file. The boundary is the first test-gated **module**.

---

## 4. Evidence log

| ID | Command | Result |
| --- | --- | --- |
| E-0 | `df -h .` | 23 GiB free, 95 % — enough for an incremental build; `target/` is 7.1 GiB and is kept |
| E-1 | `cargo search qrcode` | reachable: `qrcode 0.14.1`; added with `default-features = false` |
| E-2 | `git status --porcelain` | only the two handbook files are untracked; no work-in-progress to reconcile |
| E-9 | `cargo test -p neko-tui --lib` | 288 passed — the 28 new TUI tests included |
| E-10 | `cargo test -p neko-control --test lan_slice` | 6 passed in 0.21 s — the engine-free fixture works |
| E-11 | gate removed from `lan_move`, test re-run ×3 | `two_moves_do_not_lose_updates` **FAILED 3/3** — `C6`/`V12` non-vacuous |
| E-12 | `LanIntent::Set` made to invert (the `C1` defect) | `asking_again_after_a_failed_enable_keeps_asking_for_on` **FAILED** — the defect detector |
| E-13 | generation reverted to `applied + 1` (`D-20`) | `the_generation_climbs_across_a_failed_apply` **FAILED** |
| E-14 | `app.rs` restored from the pre-probe backup | `sha256 86c8d8a1…` matches, all 6 green again |
| E-15 | `/tmp/it53-probe/probe.py` | **14 of 14 mutations detected**, shadow green after each restore |
| E-16 | `grep -c 'Operation not permitted'` in the test log | 6 — the failures are the known environmental ones |
| E-17 | clippy attribution, pass 1 | **14 findings on added lines** → all fixed |
| E-18 | clippy attribution, pass 2 | **added set EMPTY** |
| E-19 | test-attribute count at `HEAD` vs the working tree | 1466 → 1520 = **+54**; plus 1 doctest = +55 executed |

(Checks E-3… are appended in §6 as they are run.)

---

## 5. Decisions taken here, and the risks

- **`D-05` scope.** `HB` `D-05` and §8.1 say the gate covers "read-modify-write LAN **and other
  moves**", and `D-05` states the gate closes the `_`-versus-TUN race (C6). A gate taken only by
  `lan_move` would not close that race. The gate is therefore taken by every **public** runtime
  read-modify-write move (`lan_move`, `connect_primary`, `toggle_aux`, `toggle_tun`, `set_system_proxy`,
  `set_chain`, `disconnect_primary`), and the one nested caller (`zapret_enable_at` → `toggle_aux`) goes
  through a gate-free inner function, exactly as the restore paths already go through internals.
  Recorded in `ADR-0145`.
- **Do not break what works.** The `_` key keeps its meaning (`D-02`); the chain's `Shift+C` and the
  free plain `c` are untouched (`ADR-0136`); the old `/v1/runtime/lan` route stays (`R-09`).
- **What must not break:** the `m` window's address line; `local_ipv4()`'s callers; the restore paths
  that call `apply_runtime` directly; the eight-manifest `warp` feature gate.
- **`D-10` deviation — the QR version is pinned to 3.** The handbook's sketch lets the encoder choose.
  A `socks5://<ip>:<port>` payload is mostly digits, so it is encoded in numeric mode and the encoder
  picks the smallest version that fits: 25 modules for a short address, 29 for a long one. The modal's
  own sentence says the code "needs 37×19", so with the encoder choosing it would be false exactly when
  the terminal is too small for the size it names. Pinning makes the reserved geometry the drawn
  geometry for every address. Recorded in `ADR-0145` and asserted by the guard.
- **A second deviation, in the verifier rather than the product.** `production()` cuts at the first
  test-gated **module**, not the first `#[cfg(test)]` token. Five files here carry inline
  `#[cfg(test)] fn`/`const`/`impl` helpers; cutting at the token discards every line after one of them
  and turns the guard off for the rest of that file with nothing going red.
- **A third: the layer guard's mutator list now follows one delegation hop.** `set_lan` and `toggle_lan`
  are one-line wrappers over `lan_move`, and requiring the literal `ensure_runtime_free` in every public
  body would have duplicated the check into two wrappers — the kind of duplication that gets dropped
  from one of them later. The helper set is **derived** (any function in the file whose body takes the
  gate), not listed.

---

## 6. Check log

| ID | Command | Result |
| --- | --- | --- |
| E-3 | `cargo fmt --all -- --check` | **clean** (one `cargo fmt --all` pass was needed first) |
| E-4 | `cargo check --workspace --all-targets --locked` | **clean**, 0 warnings |
| E-5 | `cargo check --workspace --all-targets --all-features --locked` | **clean**, 0 warnings |
| E-6 | `cargo test --workspace --locked --no-fail-fast` | **1466 passed / 6 failed / 6 ignored**; the 6 are `ps failed: Operation not permitted` |
| E-7 | `cargo clippy --workspace --all-targets --locked` + attribution | **0 findings on added lines** (390 pre-existing sites); 14 were found on pass 1 and all fixed |
| E-8 | `python3 scripts/verify-static.py` | **217 passed / 0 failed / 1 warned** (baseline 205 / 0 / 1; +12) |

**Baseline for comparison:** iteration 52's **§11** figure, `1411 / 6 / 6` — not its §4 figure of 1406,
which its own late section made stale without retro-editing. Delta **+55**, reconciled exactly as 54 new
test functions plus 1 new doctest (`share_uri`'s `# Examples`).

---

## 7. The maintainer's two follow-ups (same iteration)

### 7.1 The share URI carries a generated server name (`ADR-0146`)

**Report:** a client refused the QR — "happ не принимает qr код, пишет ошибка … нужно чуть по-иному
дописать". Wanted: `socks5://IP:port#Имя`, name = `neko-<последний октет>-<порт>`. Clarified: the
scheme stays **`socks5://`**.

- `share_name(ip, port)` in `neko-domain/src/lan.rs`; `share_uri` appends `#name`. Generated, never
  stored — no column, no migration. `R-07` (one assembler) untouched.
- **The QR version had to move 3 → 4.** v3-M holds 42 bytes; the URI now reaches 45. Proven: at 3,
  `the_longest_uri_a_lan_address_can_produce_still_encodes` fails. Geometry 37×19 → **41×21**, and the
  `§9.6` sentence with it; a test parses the sentence's numbers against `qr::QR_COLUMNS`/`QR_ROWS`.
- **A real defect fell out of the bump:** the blank spacer before the hint was pushed unconditionally,
  so at 80×30 — where the address, the code and the keys fill the modal exactly — it took the last row
  and `pin_keys` could not pad. QR with no visible way out. The hint is now dropped whole when none of
  it fits. Proven by restoring the spacer.
- `255.255.255.255` for the widest-address test trips clippy's `ip_constant`; `192.168.255.255` prints
  the same 15 characters and is an address an interface can actually hold.

### 7.2 The `Warp` button goes purple when a node is connected (`ADR-0147`)

**Request:** blue while the group is shown (as now), **purple** when at least one node of the WARP group
is connected, chain or not.

- `WarpControl` gains `Active`, painted `theme::PURPLE` — the same constant `z` and `C` use, because a
  colour has to mean one thing across the header.
- **`Active` is decided before `Hidden`**: `w` hides a group, it disconnects nothing.
- "Connected" = an applied connection filtered by `effective_connection` (applied `Running` **and**
  observed ready) whose group is the labelled one. `desired` is not consulted.
- **The trap:** `UiCatalog` holds one group's rows, so `catalog.row(id)` is `None` the moment the user
  switches groups. `server_group` falls back to `seen_labels[id].group_id`. Protocol (`Wgx`/`Mu`) was
  rejected as the predicate: it is not group membership.

### 7.3 Check log (this section)

| ID | Command | Result |
| --- | --- | --- |
| E-9 | `cargo fmt --all -- --check` | **clean** |
| E-10 | `cargo check --workspace --all-targets --locked` | **clean**, 0 warnings |
| E-11 | `cargo check --workspace --all-targets --all-features --locked` | **clean**, 0 warnings |
| E-12 | `cargo test --workspace --locked --no-fail-fast` | **1480 / 6 / 6**; the 6 are the known environmental `ps` failures |
| E-13 | `cargo clippy --workspace --all-targets --locked` + attribution | **0 on added lines** (390 pre-existing sites); 3 found on pass 1, all fixed (2 `ip_constant`, 1 `unnecessary_get_then_check`) |
| E-14 | `python3 scripts/verify-static.py` | **217 / 0 / 1** (the `D-10` pin now expects version 4) |
| E-15 | `python3 /tmp/it53-probe/probe.py` | **14 of 14 mutations detected** |

**Delta +14**, reconciled exactly: 1520 → 1534 `#[test]` attributes over the same file set — 3
(`neko-domain::lan`) + 1 (`qr`) + 1 (`modal::share`) + 1 (`modal`) + 7 (`state`) + 1 (`render`).

**Mutations run against the new code (each restored):** `QR_VERSION` → 3 (fails the widest-URI test);
the unconditional hint spacer (fails the key-line test); `warp_control` → two states (fails 3 warp
tests); `WarpControl::Active` → `BLUE` (fails the purple test).

### 7.4 Follow-up: the prefix is centralized and the URI carries empty userinfo

**Report:** the `socks5://…#neko-2-2081` form from §7.1 was *still* refused. Wanted exactly:
`socks://@192.168.3.2:2081#neko-2-2081` — "забыли @ в начале … логин и пароль должны быть но у нас
пусто" and "централизованно обозначь какой префикс — сокс или сокс5".

- The scheme is now the `SHARE_SCHEME` constant (`"socks"`), and `share_uri` builds
  `{SHARE_SCHEME}://@…`. The verifier fails the build if a socks scheme is assembled anywhere else, so
  flipping the prefix is a one-line change.
- The `@` is the empty userinfo: a LAN SOCKS share has no login/password, and clients that parse
  `user:pass@host` read a bare `@` as "no credentials".
- The `@` is length-neutral against the dropped `5` (`socks5://` → `socks://@` is the same length, 9
  bytes), so the byte counts and the pinned version-4 geometry do not move — only the spelling and the
  literal strings in the tests/modal/state changed.

### 7.5 Check log (this follow-up)

| ID | Command | Result |
| --- | --- | --- |
| E-16 | `cargo fmt --all -- --check` | **clean** |
| E-17 | `cargo check -p neko-domain -p neko-tui --all-targets --locked` | **clean**, 0 warnings |
| E-18 | `cargo test -p neko-domain -p neko-tui --locked --no-fail-fast` | all affected tests pass |
| E-19 | `python3 scripts/verify-static.py` | **218 / 0 / 1** (the new centralization assertion is the +1 over §7.3's 217) |

**Reconcile:** the URI tests in `neko-domain::lan` (1 renamed + 3 literals), `qr` (5 literals + the
widest-URI count unchanged at 45), `state` (1 literal) and `modal` (2 literals) all carry the new
`socks://@…#neko-…` string; the doctest in `lan.rs` asserts it too. The `warp`-purple numbers from
§7.3 are unchanged by this follow-up.

---

## 8. The log clock's timezone (a fix asked for after the follow-ups)

**Report:** "в логах (нижняя панель живая) видим время по gmt без коррекции на часовой поиск машины."

**Where it was:** `render.rs::format_log_clock` printed the time of day of `PublicLogEntry::at_ms`
itself — an epoch instant, so that *is* `UTC`. Every reader outside `UTC` did the subtraction
themselves, on every line.

**Reworked after the maintainer's steer: least complexity, one or two people must own it, and this is
not a critical feature.** The first pass hand-wrote a `TZif` parser (~180 lines + 6 tests, Unix-only);
that is exactly the bloat to avoid, so it was deleted for `chrono`.

- **One offset, read once — not a table of changes.** A zone is a table of changes, but the log is a
  **live tail**: every line is seconds or minutes old, so one offset is right for all of them. Asking
  per line puts a platform lookup on the draw path for a difference nobody could see. The one case this
  simplifies is a session left running across a DST change — resolves on the next start.
- **`chrono`, and it is what covers Windows.** `std` has no local clock and `unsafe_code` is `forbid`
  (cannot be re-allowed locally), so `localtime_r` / the Windows timezone APIs cannot be called from
  here. Two hand-written per-platform readers would be more code to own than one standard crate — the
  same reasoning `if-addrs` was added on. 4 new lockfile entries, all MIT/Apache; no `libc`, no
  `windows` crate.
- **Read once at start-up** (`local_time::warm()` in `app::run`) so no frame is first to touch the
  platform (`R-05`); per line it is one `OnceLock` load — no lock, no I/O, cannot hang.
- **Never guess:** if the platform will not name an offset, `chrono` answers `UTC` = `0` — exactly the
  clock the panel printed before.

### 8.1 Check log (this section)

| ID | Command | Result |
| --- | --- | --- |
| E-20 | `cargo fmt --all -- --check` | **clean** |
| E-21 | `cargo check --workspace --all-targets --all-features --locked` | **clean** |
| E-22 | `cargo test -p neko-tui --locked --no-fail-fast` | **303 / 0 / 0** (299 before, +4 = 2 `local_time` + 2 clock) |
| E-23 | `cargo clippy -p neko-tui --all-targets` + attribution | **0 regressions** — no finding at all in the new file |
| E-24 | `python3 scripts/verify-static.py` | **218 / 0 / 1** |
| E-25 | real-machine probe (removed after) | `date +%z` `+0300`, resolved **+10800 s** |
| E-26 | `git diff Cargo.lock` new crates | `chrono`, `iana-time-zone`, `iana-time-zone-haiku`, `android_system_properties` |
