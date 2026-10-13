# nekotui-rs — iteration 53 report (the LAN share modal, and the three defects underneath it)

**Status: COMPLETE for everything that can be done without a stand.** All twelve items are implemented,
tested and gated. The one thing this iteration could not do is run the **manual matrix** (`HB` §12.4,
`M1`–`M12`): it needs three phones, a second desktop and two operating systems, and this machine is a
macOS arm64 sandbox. §10 carries the matrix as it must be run, with the two cells that gate the release
marked, and §6 names the four specification tests that need a running engine. Nothing was left
half-applied.

**The three defects are the substance of this iteration, not the modal.** The modal was the request;
`C1` (a retry after a refused enable turned sharing **off**), `C8` (`lan_interface()` handed back the
**tunnel's** address on a machine whose enumeration succeeded) and `C6` (four public runtime moves did a
read-modify-write with no shared gate, so one of two concurrent user actions vanished) are what the
feature walked into. Each is fixed and each has a test that fails when the fix is reverted — §4 and §7
carry the probes.

**§9 is a late section and it is the most useful thing here.** The new guard caught **its own author**
spelling the capability name a second time, which is exactly the class of mistake it exists for.

**§11 and §12 are later still, and they are the maintainer's two follow-ups.** §11 — the share URI
gained a generated server name because a real client refused the bare form, and the QR version, the
geometry and a lost key line came out of that one change. §12 — the header's `Warp` button gained the
purple state `z` and `C` already had. §4's figures are the ones from the end of the first pass; **§11
and §12 carry the final ones** (1480 tests, 217 checks, attribution empty).

Base: `HEAD` = `1e66cdc` (iteration 52 merged, tree clean).
Specification: `docs/architecture/nekotui-lan-share-implementation-handbook-v1.md` (the constitution,
`HB` below) and `docs/architecture/nekotui-lan-share-supplement-research-v2.md` (motivation). Both were
delivered at the repository root and are moved into `docs/architecture/` by this iteration.
Working doc: `docs/working/nekotui-rs-iteration-53-working.md` — reconnaissance, the code map,
hypotheses `H-1`…`H-8` with the result of checking each, and the evidence log.
Decision: `ADR-0145`.

Environment: macOS arm64, Rust 1.99.0, `export PATH="/opt/homebrew/bin:$PATH"`.
No engine is installed for the tests, **on purpose** — see §1.3.

---

## 1. What was done

### 1.1 The modal, and the one sentence that decides its shape

`n` opens `ModalState::Share` from the main screen and from the `m` window. Three stages — Pick,
Enabling, Ready — driven by one pure function:

```rust
pub fn share_stage(share: &ShareState, applied: &AppliedRuntime, pending: Option<&ConnectOrigin>) -> ShareStage
```

`pending` is asked **first**, which is the whole of the design: the stage is a function of the
snapshot, so the draw path never advances a state machine and the modal cannot disagree with the
runtime. The screen shows the connections, the LAN address and interface, a canonical
`socks5://<ipv4>:<port>` URI, a QR code, and the restart cost in words.

`n` was chosen because `c`, `h` and `r` are taken (`ADR-0136`, the chain's `Shift+C`); the reasoning is
recorded on `Action::Share` itself, so the next person to want `c` finds out why not without a
`git log`.

### 1.2 `C1` — the absolute intent

`_` inverts `desired`, and `apply_failure` deliberately leaves `desired` holding the **attempt** while
`applied` keeps describing what is really running (`F-3`). So after any refused enable the two
disagree — and a toggling request computed from `desired` read `true`, wrote `false`, and did the
opposite of what the user asked. `set_lan(id, enabled)` states the target instead; `toggle_lan` keeps
`_`'s meaning and resolves the flip **inside** the gate, off a plan no other move is replacing.

The no-op is returned only when **both** halves already hold the target. `desired` alone is not enough,
and that is not a detail: after a failure it holds an intent that was never applied, and answering that
with "nothing to do" would leave the user looking at a modal that says the change happened when it did
not.

### 1.3 The control tests, and why the fixture has no engine

`HB` `B3` lists eleven tests. **Six are written, against the real `AppService` over a temporary root,
with no engine installed** — and the missing engine is the point rather than a compromise: a failed
apply is *exactly* the `desired`-ahead-of-`applied` state that `C1`, `D-02` and `D-20` are about. A
fixture that could only reach agreement between the two could never have caught `C1`, because the whole
defect lives in the gap and the gap is only reachable through a failure.

| Test | What it pins |
|---|---|
| `a_server_outside_the_plan_is_a_runtime_conflict` | the refusal names the state, and it is a conflict rather than a silent success |
| `asking_again_after_a_failed_enable_keeps_asking_for_on` | **`C1`(a)**: the retry must not invert the intent it was asked to set, and it must really apply rather than short-circuit |
| `an_off_request_clears_the_stale_intent_a_failure_left` | **`C1`(b)**: `desired` alone cannot answer "nothing to do" |
| `the_flip_key_reads_the_plan_not_the_fact` | `D-02`, both directions, with no drift |
| `the_generation_climbs_across_a_failed_apply` | `D-20`: strictly increasing across a failure |
| `two_moves_do_not_lose_updates` | **`C6`/`V12`**: two concurrent moves for two connections both survive |

**The four that are not reachable here, named rather than implied.** `set_true_is_idempotent_when_applied`
and `connect_primary_after_failed_share_keeps_applied_flag` both need `applied.share_lan == true`, which
needs a *successful* apply, which needs a running sing-box. `lan_move_waits_for_move_gate_not_error` and
`lan_move_is_refused_during_restore` need a restore slow enough to hold the snapshot gate and be watched
doing it. §6 states what would close each. The lock order that makes the deadlock impossible is asserted
statically instead (§1.6).

### 1.4 `C8` — the resolver

`lan_interface()` built its candidates from `get_if_addrs().unwrap_or_default()`, which **erases the
`Err`**, and then applied the route-hint fallback unconditionally. So the hint won whenever the ranking
found nothing — including when "nothing" was the correct answer. On a TUN machine that is the tunnel's
address, which no phone on the LAN can reach.

It is now `resolve_lan(enumerated, hint)`: on `Ok` the enumerated candidates decide and "no LAN address"
is a real answer; on `Err` the hint is used. `lan_candidates()` shares one `ranked()` with the chosen
answer, so the modal's list and the address it prints cannot disagree about what counts as a LAN
interface. Nine tests, including the tunnel-only machine, the container bridge alone, and an empty
enumeration that is **not** a failure.

### 1.5 `C6` — the move gate, and the scope decision

`ensure_runtime_free` `try_lock`s the snapshot gate and releases it at once, so it is a *check* and not
a lock. Two moves could therefore each read the plan the other was about to replace, and one user action
disappeared.

`HB` `D-05` says the gate covers the LAN and TUN moves and that it closes the `_`-versus-TUN race. A
gate taken only by `lan_move` would not close it, so the gate is taken by **every public move that reads
a plan, edits it and writes it back**: `connect_primary`, `disconnect_primary`, `toggle_aux`,
`set_lan`/`toggle_lan`, `toggle_tun`, `set_system_proxy`, `set_chain`. The one nested caller —
`zapret_enable_at` → `toggle_aux` — reaches a gate-free `toggle_aux_locked`, because taking it twice
would be a deadlock rather than a nested lock. The order is the snapshot gate **before** the move gate;
the reverse would make every move queue behind a running restore instead of being refused.

### 1.6 The guard: twelve assertions, and a probe that proves all twelve fire

`check_lan_share_invariants()` follows `check_chain_invariants()`'s shape — textual, coarse, explicitly a
fuse rather than a proof. It asserts:

| # | Rule | What it stops |
|---|---|---|
| 1 | `share_uri` is called only from the domain and the TUI | a second builder that can disagree about the scheme |
| 2 | nothing else **assembles** a `socks5://` string | the same, in a form a call-site search would miss |
| 3 | `"lan_share"` is one constant | a typo on either side of the wire hiding the whole feature silently |
| 4 | nothing on the Share path calls `block_on` | the draw path freezing on a runtime move |
| 5 | the draw path never enumerates an interface | the `C5` freeze, re-introduced |
| 6 | `route_hint` is read in one module | a caller bypassing "only when enumeration failed" (`R-06`) |
| 7 | `share_lan` has exactly one writer, in `app.rs` | a second write breaking the gate argument silently |
| 8 | that writer is the gated read-modify-write | the write drifting out of `lan_move` |
| 9 | the `m` window's footer names `n` | the second door becoming undiscoverable |
| 10 | the advertised minor version is the daemon's | the version and the capability drifting apart |
| 11 | the QR version is pinned | the modal's own "needs 37×19" sentence becoming false |
| 12 | the snapshot gate is checked before the move gate | the lock-order deadlock (`HB` §8.2) |

**Non-vacuity.** A shadow tree is built in `/tmp` (a copy of every `.rs` file plus the verifier, so
`ROOT` follows `__file__`), and fourteen mutations are applied one at a time — each reintroducing a real
defect, then restored. **All fourteen are detected**, and the shadow returns green. The probe is not
product code and the repository is never written to.

The probe also found a defect **in the guard**: cutting "production code" at the first `#[cfg(test)]`
token would have silently discarded every line after an inline test helper, and five files in this tree
carry them. The boundary is the first test-gated **module**.

### 1.7 The QR code, and the one place this iteration departs from its specification

The modal draws the URI as a QR code in half blocks with explicit RGB colours (never terminal-default,
which is what `C12` was about). Left to itself the encoder picks the **smallest** version a payload fits,
and a `socks5://` URI is mostly digits, so it is encoded in numeric mode: a short address comes out at
version 2 (25 modules) and a long one at version 3 (29). The modal tells the user the code "needs 37×19",
so with the encoder choosing, **that sentence would be false exactly when the terminal is too small for
the size it names**. The version is pinned to 3 so the reserved geometry is the geometry drawn, for every
address the product can produce. This is recorded as a deviation in `ADR-0145` and asserted by the guard.

---

## 2. Changed and new files

### Modified

| File | What changed |
|---|---|
| `crates/neko-domain/src/lib.rs` | `pub mod lan;` + `pub use lan::*;` |
| `crates/neko-platform/src/net.rs` | `resolve_lan`, `lan_candidates`, one shared `ranked`; `lan_interface`'s unconditional fallback removed (**`C8`**); a test-only `interface()` builder; 9 tests |
| `crates/neko-control/src/app.rs` | `Inner.move_gate` + `LanIntent` + `lan_move` + `set_lan` + `toggle_lan`; the gate taken by seven public moves; `toggle_aux_locked`; `api_minor: 3` + the `lan_share` capability; `C1`/`D-20` fixes |
| `crates/neko-control/tests/layer_slice.rs` | `api_minor_is_three_and_declares_both_capabilities` (renamed, re-pinned, and reading the capability from its constant) |
| `crates/neko-api/src/wire.rs` | `LAN_SET_PATH`, `LanSetAction`; 2 tests |
| `crates/neko-api/src/server.rs` | the additive route + handler |
| `crates/neko-api/src/client.rs` | `Client::set_lan` on both arms |
| `crates/neko-tui/src/action.rs` | `Action::Share`, the `n` binding |
| `crates/neko-tui/src/input.rs` | `Char('n') → Share`; `normalized_code`; 2 tests |
| `crates/neko-tui/src/state.rs` | `ShareState`, `ShareStage`, `share_stage`, `ModalState::Share`, `shareable_connections`, `share_uri_for`, `lan_share_capable`; 8 tests |
| `crates/neko-tui/src/app.rs` | `ConnectOrigin`, `PendingConnect.origin`, `ConnectIntent::LanSet`, `try_request_lan`, `open_share_modal`, the error routing, the Share arms; 7 tests |
| `crates/neko-tui/src/modal/mod.rs` | the `(74, 96)` geometry, the Share arm, `n share` in the `m` footer; 7 tests |
| `crates/neko-tui/src/render.rs` | the pending origin threaded to the modal |
| `crates/neko-tui/src/lib.rs` | `pub mod qr;` |
| `crates/neko-tui/Cargo.toml`, `Cargo.toml`, `Cargo.lock` | `qrcode 0.14.1`, `default-features = false` so `image`/`svg` stay out |
| `scripts/verify-static.py` | `check_lan_share_invariants` (12 assertions); the layer guard's version/capability pair; the mutator guard now follows one delegation hop |
| `docs/architecture/implementation-foundation-handbook-v1.md` | §9.5 corrected: a **slot** restarts, not a plane (`R-15`); the modal, the absolute intent and the URI named |
| `docs/architecture/nekotui-implementation-chain-handbook-v1.md` | §7.1's `y`/`n` row corrected |
| `CHANGELOG.md` | the iteration-53 entry, at the top |

### New

| File | What it is |
|---|---|
| `crates/neko-domain/src/lan.rs` | `CAP_LAN_SHARE`, `LAN_SHARE_API_MINOR`, `share_uri`; 4 tests + 1 doctest |
| `crates/neko-tui/src/qr.rs` | `qr_matrix`, `half_block_lines`, the pinned `QR_VERSION`; 6 tests |
| `crates/neko-tui/src/modal/share.rs` | the three screens, with `HB` §9.6's texts verbatim as constants; 3 tests |
| `crates/neko-control/tests/lan_slice.rs` | the six control tests of §1.3 |
| `docs/adr/ADR-0145-lan-share-is-a-modal-over-the-existing-lan-flag.md` | the decision, the deviations, and the alternatives |
| `docs/working/nekotui-rs-iteration-53-working.md` | the working doc |
| `docs/architecture/nekotui-lan-share-implementation-handbook-v1.md` | the specification, moved here from the repository root |
| `docs/architecture/nekotui-lan-share-supplement-research-v2.md` | the research, moved here from the repository root |

**54 new test functions plus 1 new doctest = 55**, over ten files.

---

## 3. Architectural decisions

* **`ADR-0145` — LAN share is a modal over the existing LAN flag.** The flag, the apply and the
  compiler's `0.0.0.0` bind already worked; the change is control, the platform resolver and the
  interface. The intent is absolute (`D-03`); the gate covers every public move (`D-05`); the
  generation takes the maximum (`D-20`); the route hint is a fallback for a **failed** enumeration
  (`C8`, `R-06`); the URI has one builder (`R-07`); open SOCKS without credentials is accepted with the
  risk in the UI; the API change is additive.
* **A capability's version and its name move together, and the guard reads the number rather than
  pinning it.** `LAN_SHARE_API_MINOR` and `neko-control`'s `api_minor` are asserted equal by extracting
  both, so moving them together is a decision and moving one alone is the bug. The *test* pins the
  value, which is the other half: the next additive change fails it until it is accompanied by its own
  decision.
* **`n` is now spoken for, and that was load-bearing elsewhere.** The chain handbook claimed `y`/`n`
  confirm a modal. Neither ever did — `submit` is `Enter`/`Ctrl+S`/`Ctrl+Enter`/`F2` — but `n` being
  free is what made the wording harmless, and the wording is corrected rather than left to rot.
* **A fuse is not a proof, and the difference is stated where the fuse is.** Every guard in this
  repository says so; the twelve here are backed by the tests of `HB` §5 and the matrix of §12.4, and
  the guard's job is to make a later refactor trip a red gate instead of shipping.

---

## 4. Checks

Run after the last edit, in the project's order.

| Check | Command | Result |
|---|---|---|
| formatting | `cargo fmt --all -- --check` | **clean** |
| check, default features | `cargo check --workspace --all-targets --locked` | **clean**, 0 warnings |
| check, all features | `cargo check --workspace --all-targets --all-features --locked` | **clean**, 0 warnings |
| tests | `cargo test --workspace --locked --no-fail-fast` | **1466 passed / 6 failed / 6 ignored** |
| clippy, by attribution | `cargo clippy --workspace --all-targets --locked` | **0 findings on added lines** (390 pre-existing sites) |
| static verifier | `python3 scripts/verify-static.py` | **217 passed / 0 failed / 1 warned** |
| guard non-vacuity | `python3 /tmp/it53-probe/probe.py` | **14 of 14 mutations detected** |
| guard, at `HEAD` | `git stash`-free shadow tree | the 12 new assertions are the only difference |

**Baselines and what moved, exactly.**

| | iteration 52 (its §11, the final figure) | iteration 53 | delta |
|---|---|---|---|
| `cargo test` | 1411 / 6 / 6 | **1466 / 6 / 6** | **+55, 0 regressions** |
| `verify-static.py` | 205 / 0 / 1 | **217 / 0 / 1** | **+12 checks** |

**The +55 reconciles exactly**: 54 new `#[test]`/`#[tokio::test]` functions (counted at `HEAD` and in the
working tree over the same file set: 1466 → 1520 attributes) plus **1 new doctest** — `share_uri`'s
`# Examples` block is the third doctest in `neko-domain` and `cargo test` runs it. Iteration 52's §4
records `1406`, which is **stale**: its own late §11 added five tests and deliberately did not
retro-edit §4. The figure compared against is 1411.

The **6 failures are environmental and identical to the baseline** — every one is
`ps failed: Operation not permitted (os error 1)` in `identity` (2), `owner_lock` (2) and
`warp::engine` (2), which the sandbox refuses. Nothing this iteration wrote is among them.

**Clippy, judged the way this project judges it.** The tree is red at `HEAD`, so pass/fail says nothing;
the check is attribution. Every `--> path:line` in the output was mapped against `git diff -U0`'s added
ranges (plus every line of every untracked file, since those are wholly new), and the added set is
**empty**. The first pass found **fourteen** findings on added lines — six `doc_markdown`, one
`needless_borrow`, three `similar_names` (`stage` is one character from `state`), one `collapsible_if`,
two `field_reassign_with_default` — and **all fourteen were fixed rather than allowed**. The log was
re-generated after the last edit and its mtime checked against the sources'.

---

## 5. Exact commands to build, run and verify

```sh
export PATH="/opt/homebrew/bin:$PATH"

# The gate, in the project's order, after the last edit.
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
cargo clippy --workspace --all-targets --locked     # judge by attribution, not by exit code
python3 scripts/verify-static.py

# This iteration's own pieces.
cargo test -p neko-control --test lan_slice          # the six control tests, no engine needed
cargo test -p neko-tui --lib                          # the Share, QR and render tests
cargo test -p neko-platform --lib net::               # the resolver, incl. the C8 cases
cargo test -p neko-domain --lib lan::                 # the URI, incl. the doctest

# The guard's twelve assertions, and the proof that all twelve fire.
python3 scripts/verify-static.py | grep 'lan share'
python3 /tmp/it53-probe/probe.py                      # 14 mutations, each restored
```

---

## 6. Known limitations

* **The manual matrix (`HB` §12.4) is documented, not run.** §10 carries it. Two cells gate the release
  — `M1`/`M2` (does a phone accept a credential-less `socks5://`?) and `M8` (does a LAN client work
  through a chain whose AUX is shared?). If `M1`/`M2` fail, the URI format is reopened by a separate ADR
  and the release is held; `D-09` does not change on the strength of this document.
* **Four of `HB` `B3`'s eleven tests need a stand**, named in §1.3. Two need `applied.share_lan == true`
  (a successful apply, hence a running sing-box); two need a restore slow enough to hold the snapshot
  gate while a move is refused. The lock order that makes the deadlock impossible is asserted statically.
* **`socks5://` without credentials is accepted, and the risk is real.** Any host on the LAN that can
  reach the port can use the connection. The modal says so in words; credentials are out of scope until
  a separate ADR (`D-14`).
* **The QR code's readability is not measured on any terminal.** Explicit RGB black-on-white is the
  specification's answer to `C12`, and the matrix's `M2` is where a dark terminal theme is checked. The
  inversion the research suggested is **not** implemented (`D-10`).
* **`R-08` is a statement about the compiler, not a new check.** `0.0.0.0` in a listen address is
  legitimate only for a shared inbound; that is the compiler's existing rule and this iteration did not
  touch it.
* **`neko-domain`'s `build_meta::API_MINOR` is `0` and stays `0`.** It is a separate, vestigial constant
  — the live minor version is `InfoSnapshot.api_minor` — and changing it as a side effect of this
  feature would be exactly the kind of unrelated edit this project's rules forbid. Noted so the next
  person does not read it as the same number.
* **`project.json` is stale since iteration 30** and was not touched, as the project's rules require.

---

## 7. What the next iteration should do

1. **Run the manual matrix.** It is the release gate and it is the only thing standing between this
   feature and a verdict. `M1`/`M2` first, because they can invalidate the URI format.
2. **Close the four control gaps** with a stand: the two that need `applied.share_lan == true`, and the
   two that need a held snapshot gate. The stand is a machine with sing-box installed; nothing else.
3. **`chain.*` events are still not implemented** (report 49 §11.3) — a standing first item that this
   iteration did not touch.
4. **`F2` (Reality in chain) is still open** (`docs/architecture/chain-reality-in-chain-findings.md`),
   as are `Шаг 5`'s hardening pass and the two-platform smoke. Together they are the remaining gap to
   `0.2.0`.
5. **The deferred list of `HB` §3.2** — a LAN password, zapret-exit sharing in this modal, live address
   refresh, mDNS, OSC 52, QR inversion, a separate TUN-bridge split, alternative URI formats, Share from
   the Zapret view. Each is deliberately out and each names why.

---

## 8. Overall readiness

### 8.1 By the twelve items of this iteration — **12 of 12 done, ≈ 97 %**

Every item is implemented and gated. The 3 % is the manual matrix, which is a *verification* gap rather
than an implementation one: nothing in the code is waiting on it, and §10 says exactly what it would
take to close.

### 8.2 By the LAN-share feature — **≈ 92 %**

What is done: the modal and its three stages, the absolute intent, the gate, the resolver, the URI, the
QR, the clipboard, the API, the guard, the documentation. What is not: the manual matrix, four
engine-dependent tests, and the accepted open-SOCKS risk.

### 8.3 What is left, in the order it should be taken

1. `M1`/`M2` — the release gate.
2. `M8` — the chain cell.
3. The four control tests, on a stand.
4. `M9` — measure the actual interruption, so the "for a moment" text can be replaced with a number if
   the measurement disagrees with it.

---

## 9. Late section — the guard caught its own author

While updating `layer_slice.rs` for the new `api_minor`, the assertion was written as
`for capability in ["layer", "lan_share"]` — spelling the capability name a second time. The next
`verify-static.py` run failed:

```
FAIL  lan share: the `lan_share` capability is defined once (R-09):
      the literal appears in ['crates/neko-control/tests/layer_slice.rs', 'crates/neko-domain/src/lan.rs']
```

**This is the guard doing precisely what it was written for, one iteration before anyone else could
have made the same mistake.** The name is now read from `neko_domain::CAP_LAN_SHARE`, and the test
comment records the incident so the next person does not "fix" it back.

It is worth stating plainly because it is the answer to the obvious objection against a textual guard:
*"it will only produce false positives"*. This one produced a **true** positive on its first real
adversary — its author — and the class of mistake it caught is exactly the class it was designed for:
two spellings of a wire name that must agree, where a divergence would hide the feature **silently**
rather than error.

### Files (this section)

| File | What changed |
|---|---|
| `crates/neko-control/tests/layer_slice.rs` | the capability read from its constant; the incident recorded in a comment |

### Checks (this section)

Re-run after this edit: `cargo fmt --all -- --check` clean, `cargo test --workspace --locked
--no-fail-fast` **1466 / 6 / 6**, `python3 scripts/verify-static.py` **217 / 0 / 1**, the non-vacuity
probe **14 of 14**. All four are the figures in §4.

---

## 10. The manual matrix, as it must be run

Copied from `HB` §12.4 with the release-gating cells marked, because it is the one deliverable this
iteration could not produce and it should not have to be looked up.

| № | Environment | What to check | Gates the release |
|---|---|---|---|
| **M1** | Android, v2rayNG or NekoBox | import `socks5://IP:PORT#neko-N-PORT` with no login; traffic goes through the proxy; the profile is **named** `neko-N-PORT` | **yes** |
| **M2** | iOS, Shadowrocket | the same, plus scanning the QR on a dark terminal theme | **yes** |
| **M3** | Desktop: Throne and Firefox (manual SOCKS5) | client → NekoTUI → tunnel | **yes** |
| **M4** | Linux Wayland (`wl-copy`) and X11 (`xclip`) | copying; on failure the URI is still visible | no (the text is the fallback) |
| **M5** | SSH without a clipboard | the URI is visible and selectable; nothing hangs | no |
| **M6** | macOS | the first enable, the firewall prompt, a connection from a phone | no, but documented |
| **M7** | Windows, "Public" profile | firewall behaviour, and whether the hint's text matches | no, but documented |
| **M8** | Chain on, AUX shared | a LAN client works through the Primary | **yes** |
| **M9** | TUN on, `_` enabled for the Primary | the actual interruption duration is recorded (`S4`) | **yes**, for the "for a moment" text |
| **M10** | Terminals 80×24 and 80×30 | at 80×24: the size line, and the address visible; at 80×30: the QR visible | **yes** |
| **M11** | Changing the Primary while sharing is on | the port is preserved and the device keeps working | **yes** |
| **M12** | Guest network / client isolation | the hint's text matches, and the modal does not hang | no |

If `M1` or `M2` fail, that is **not** a UI bug: the URI format is reopened by a separate ADR and the
release is held.

---

## 11. Late section — the share URI carries a generated server name (`ADR-0146`)

**The report that started this.** A client refused the QR the iteration had just shipped: scanning it
produced an error rather than an imported proxy. The fix the client's authors gave was to append a name
after a `#`, with the exact shape wanted — `socks5://192.168.3.2:2081#neko-2-2081`, i.e. the **last
octet** of the address and the **port**. The scheme stays `socks5://`: the product serves SOCKS5, and
`socks://` is the spelling this project's own exporter writes for SOCKS4 and its importer reads back as
SOCKS5, so it was never available as a fix.

`HB` App. D `S3` says a wire format the clients reject is re-opened **by an ADR** rather than patched,
so this is `ADR-0146` amending `D-09`.

### 11.1 What changed

| | before | after |
|---|---|---|
| the URI | `socks5://192.168.3.2:2081` | `socks5://192.168.3.2:2081#neko-2-2081` |
| the name | — | `neko_domain::lan::share_name(ip, port)`, generated, never stored |
| QR version (`D-10`) | 3 — 29 modules, 37×19 | **4** — 33 modules, 41×21 |
| the too-small sentence | "needs 37×19" | **"needs 41×21"** |
| the hint at 80×30 | one line visible | **none** — see 11.3 |

The name is a function of the address and the port and nothing else, so there is no column, no
migration and no row that could drift from the address printed beside it. `share_name` is the one
builder and `share_uri` is still the one assembler — **`R-07` holds** and the guard's "no second place
assembles a `socks5://` string" assertion still passes.

### 11.2 Why the version had to move, measured

Version 3 holds **42 bytes** at level M. The old URI was 30 bytes at the very widest; with the name it
reaches **45** (`share_uri(192.168.255.255, 65535)`). A payload that does not fit is not an error this
module can report: `qr_matrix` answers `None`, and the modal draws the address with **no code and no
explanation** — for an address the product itself had just produced.

Proven rather than argued: with `QR_VERSION = 3` restored, `the_longest_uri_a_lan_address_can_produce_
still_encodes` fails. Version 4 holds 62 bytes.

`255.255.255.255` was tried first and dropped: clippy's `ip_constant` names it, and more to the point
it is not an address a LAN interface is ever given. `192.168.255.255` prints the same 15 characters.

### 11.3 The defect the bump exposed: the key line was lost

At 80×30 the code is now 21 rows instead of 19, and the modal's height is fixed at 96 % of the
terminal. The blank line before the hint was pushed **unconditionally**, so in the one case where the
address, the code and the keys filled the modal exactly, the spacer took the last row — and
`pin_keys`, which can only pad while there is room, had nowhere to put the keys. The result was a
screen with a QR code and **no visible way out of it**.

The hint is now dropped whole when none of it fits. That is the order of removal `§9.6` fixes — hint
before code — but it does mean **80×30 shows no hint at all**, which is a measured deviation from the
handbook's screen and is recorded as such.

Proven: with the unconditional spacer restored, `the_key_line_survives_when_the_code_fills_the_modal`
fails at 80×30 — the code is drawn and `y copy address` is not.

### Files (this section)

| File | Change |
|---|---|
| `crates/neko-domain/src/lan.rs` | `share_name`, `SHARE_NAME_PREFIX`, `share_uri` carries `#name`; module header on why the fragment; 3 new tests (7 total) |
| `crates/neko-tui/src/qr.rs` | `QR_VERSION` 3→4, `QR_MODULES`, geometry 41×21; the version↔side tie, the widest-URI test; 1 new test |
| `crates/neko-tui/src/modal/share.rs` | the too-small sentence says 41×21; the hint spacer is conditional; the sentence↔geometry test |
| `crates/neko-tui/src/modal/mod.rs` | literals updated; `the_key_line_survives_when_the_code_fills_the_modal` |
| `crates/neko-tui/src/state.rs` | `share_uri_for` doc; the name-from-the-same-numbers test |
| `scripts/verify-static.py` | the `D-10` pin now expects version 4 |
| `docs/adr/ADR-0146-*.md` | new |

### Checks (this section)

`cargo fmt --all -- --check` clean · `cargo check` (both profiles) clean · `cargo test --workspace
--locked --no-fail-fast` **1480 / 6 / 6** · clippy attribution **empty** · `verify-static.py`
**217 / 0 / 1**. Three clippy findings landed on added lines and all three were fixed rather than
allowed: two `ip_constant` (resolved as above) and one `unnecessary_get_then_check`.

---

## 12. Late section — the `Warp` button goes purple when a node is connected (`ADR-0147`)

**The request.** The header already used colour to tell two facts apart for the other subsystems:
zapret is blue while armed and purple while a strategy is steering; chain is blue for a plan and purple
while it carries traffic. `Warp` had no second state at all — `ADR-0117` had removed it because the
third state used to report a WARP *phase*, and there is no phase any more. The maintainer's ask is the
same distinction, derived from connections:

> если warp группа включена — синяя кнопка как сейчас, но если хотя бы одна нода из warp группы
> подключена, хотя бы в chain или не chain режиме — то делать её сиреневой

### 12.1 The three states

| State | Meaning | Colour |
|---|---|---|
| `Hidden` | the group is out of the walk **and** no node of it is connected | muted |
| `Shown` | the group is in the walk, no node of it connected | blue |
| `Active` | at least one node of the group is connected | `theme::PURPLE` — the same constant `z` and `C` use |

`Active` is decided **first**, so it outranks `Hidden`: `w` takes the group out of the walk, it
disconnects nothing, and muting the control over a live channel would claim "WARP is not in use" —
the claim `ADR-0037` forbids. `is_shown()` stays `!matches!(self, Hidden)`, now documented as "the
control is lit" rather than "the group is on screen".

### 12.2 Where "connected" comes from, and the trap it avoids

`UiState::warp_node_connected` walks `runtime.applied.connections`, filters by `effective_connection`
(slot applied `Running` **and** observed ready — the same predicate `shareable_connections` uses), and
asks whether the server's group is the labelled one. `desired` is not consulted: after a refused apply
it names a connection that never came up.

The AUX channels are applied connections too, so a WARP node going through a Primary **in a chain**
counts exactly as one connected on its own does — "chain or not chain, the colour means the same thing".

**The trap is group membership.** `UiCatalog` holds **one group's rows**, so `catalog.row(id)` is `None`
for a WARP node the moment the user switches to another group — which is precisely the case the header
exists for. `server_group` therefore reads the catalogue first and `seen_labels[id].group_id` second,
the session's memory of every server it has ever had a row for. A server this session has never loaded
resolves to `None`, and the control says "not connected" — the answer it gave before this existed, and
never a fabricated purple.

Protocol (`Wgx`/`Mu`) was the alternative predicate and was **not** used: it is a property of the
protocol, not of the group, so a WARP node moved out of the group would light the button and a
non-WARP node inside it would not.

### Files (this section)

| File | Change |
|---|---|
| `crates/neko-tui/src/state.rs` | `WarpControl::Active`; `warp_control` decides traffic first; `warp_node_connected`, `warp_group_id`, `server_group`; 6 new tests |
| `crates/neko-tui/src/render.rs` | the `Warp` arm paints `Active` purple; `Warp(WarpControl)` and `control_style` docs; 1 new test |
| `docs/adr/ADR-0147-*.md` | new |

### Checks (this section)

Both halves proven non-vacuous by reintroducing the defect:

| Mutation | Fails |
|---|---|
| `warp_control` back to two states | `only_a_node_of_the_warp_group_lights_the_control`, `an_aux_node_of_the_group_lights_the_control`, `a_connected_node_outranks_hiding_the_group` |
| `WarpControl::Active` painted `BLUE` | `a_connected_node_paints_the_button_purple` |

`a_channel_that_is_not_ready_does_not_light_the_control` holds with the slot applied `Running` and no
observation; `a_node_the_session_cannot_name_does_not_light_the_control` holds before
`remember_endpoint` and flips after it — which is the group-switch case end to end.

Full gate after this section: fmt clean · both `cargo check` profiles clean · `cargo test
--workspace --locked --no-fail-fast` **1480 passed / 6 failed / 6 ignored** (the 6 are the known
`ps failed: Operation not permitted` environmental failures) · clippy attribution **empty** of the 390
sites it names · `verify-static.py` **217 / 0 / 1** · the guard probe **14 of 14**.

**The +14 reconciles exactly**: 1520 → 1534 `#[test]` attributes over the same file set, distributed as
3 (`neko-domain::lan`) + 1 (`qr`) + 1 (`modal::share`) + 1 (`modal`) + 7 (`state`: the URI-name test and
the six warp ones) + 1 (`render`).

---

## 13. Late section — the scheme is centralized and the URI carries empty userinfo (`ADR-0146` follow-up)

**The second report on the same string.** §11's `socks5://…#neko-2-2081` form was still refused. The
client's authors gave the exact string this time:

```
socks://@192.168.3.2:2081#neko-2-2081
```

Two things differ from §11. The scheme is **`socks`**, not `socks5`, and the URI carries an **empty
userinfo** — the `@` after `//`. The report says why: the `userinfo@host` grammar wants the `@` even
when there are no credentials, because there are none (a LAN SOCKS share has no login and no password),
and clients that parse `user:pass@host` read a bare `@` as "no credentials". "централизованно
обозначь какой префикс" — centralize which prefix — is the maintainer's instruction to put the scheme
in one place.

> **Superseded by §13 (same iteration):** the scheme did **not** stay `socks5://`. The client required
> `socks://@`, and the prefix is now the single `SHARE_SCHEME` constant. Everything else in §11 — the
> generated name, the version bump, the key-line fix — stands unchanged, and the `@` is length-neutral
> against the dropped `5`, so §11.2's byte counts still hold.

### 13.1 What changed

| | §11 (before) | §13 (after) |
|---|---|---|
| the URI | `socks5://192.168.3.2:2081#neko-2-2081` | `socks://@192.168.3.2:2081#neko-2-2081` |
| the scheme | a literal inside `share_uri` | the `SHARE_SCHEME` constant (`"socks"`) — one place |
| the byte count | 45 at the widest | **45** — the `@` is length-neutral against the dropped `5` |

The prefix is now centralized: `share_uri` builds `{SHARE_SCHEME}://@…`, and the guard fails the build
if a socks scheme is assembled anywhere else. Flipping the prefix back to `socks5` is a one-line change
to the constant — which is the point of "централизованно обозначь какой префикс".

`R-07` is **strengthened, not relaxed**: `share_uri` is still the only assembler, and the guard's
"no second place assembles a `socks://`/`socks5://` string" scan now covers both spellings.

The byte counts and the pinned QR version do not move: `socks5://` (9 bytes) becomes `socks://@` (9
bytes), so the widest URI is still 45 bytes and version 4 (62 bytes at level M) still covers it. Every
literal in the tests, the modal and the TUI state was updated to the new spelling, and the `lan.rs`
doctest asserts it.

### Files (this section)

| File | Change |
|---|---|
| `crates/neko-domain/src/lan.rs` | `SHARE_SCHEME` constant; `share_uri` builds `{SHARE_SCHEME}://@…`; module header, doctest and 3 test literals; the scheme test renamed |
| `crates/neko-tui/src/qr.rs` | doc references and 5 test literals to `socks://@…` |
| `crates/neko-tui/src/state.rs` | the URI-name test literal |
| `crates/neko-tui/src/modal/mod.rs` | two render-test literals |
| `scripts/verify-static.py` | a `SHARE_SCHEME` centralization assertion; the assembler scan broadened to `socks5?://` |
| `docs/adr/ADR-0146-*.md` | the follow-up section |
| `CHANGELOG.md` | the follow-up bullet |

### Checks (this section)

`cargo fmt --all -- --check` clean · `cargo check -p neko-domain -p neko-tui --all-targets --locked`
clean · `cargo test -p neko-domain -p neko-tui --locked --no-fail-fast` — all affected URI tests pass
· clippy attribution **empty** on the added lines · `verify-static.py` **218 / 0 / 1** (the new
centralization assertion is the +1 over §11/§12's 217). The guard's own centralization check is
non-vacuous by construction: reverting `share_uri` to a `socks5://` literal drops `{SHARE_SCHEME}://@`
from `lan.rs` and the assertion fails.

**The byte count is unchanged** because `socks5://` and `socks://@` are both 9 bytes, so §11.2's "45
bytes at the widest" and the version-4 / 41×21 decision carry over without any geometry edit.

---

## 14. Late section — the log clock is the machine's local time, not `UTC`

**The report.** The bottom log panel showed times in `GMT`, with no correction for the machine's
timezone: "в логах (нижняя панель живая) видим время по gmt без коррекции на часовой поиск машины".

A log entry's `at_ms` is an **epoch instant** — the same number in Moscow as in Lisbon — and
`format_log_clock` formatted its time of day directly, which is `UTC` by definition. The clock is now
the instant **plus the offset the machine's own zone puts on it**.

### 14.1 Why one offset, and not a table of changes

A zone is a **table of changes**, and the exact answer for an arbitrary instant is the offset in force
*at that instant*. The log, though, is a **live tail**: every line on it is seconds or minutes old, so
one offset — the machine's, now — is the right one for all of them. Asking per line would put a
platform lookup on the draw path for a difference nobody could see, and a per-instant table is code
this project would have to own and keep correct.

The one case this simplifies is a session left running across a daylight-saving change, which resolves
on the next start. That is the trade the maintainer asked for explicitly: this is not a critical
feature, and a simpler clock that cannot hang is worth more here than a perfect one.

### 14.2 Why `chrono` — and that is what covers Windows

`std` has **no** local clock, and `unsafe_code` is forbidden workspace-wide (`forbid`, so it cannot be
re-allowed locally), which rules out the platform calls themselves: `localtime_r` on Unix and the
timezone APIs on Windows. The alternative is two hand-written per-platform readers — a `TZif` parser
and a registry read — maintained by hand, for a clock.

One standard crate is cheaper for one or two people to own, which is the same reasoning `if-addrs` was
added on (see the note beside it in the workspace manifest), and it is what makes this work on
**Windows**, which a hand-written `/etc/localtime` reader never could. Four new lockfile entries, all
MIT/Apache and so already inside `deny.toml`'s allow list; no `libc` and no `windows` crate enters the
graph.

An earlier pass at this section did hand-write the `TZif` reader; it was about 180 lines plus six
tests, Unix-only, and was replaced.

The offset is read **once**, at start-up (`local_time::warm()` in `app::run`), so no frame is the
first to touch the platform (`R-05`); per line the cost is one `OnceLock` load.

### Files (this section)

| File | Change |
|---|---|
| `crates/neko-tui/src/local_time.rs` | new — `local_offset_seconds` (cached in a `OnceLock`), `warm`; 2 tests |
| `crates/neko-tui/src/render.rs` | `format_log_clock` applies the offset; the arithmetic split into `clock_of_day`; 2 tests |
| `crates/neko-tui/src/app.rs` | `local_time::warm()` before the first frame |
| `crates/neko-tui/src/lib.rs` | `mod local_time` |
| `Cargo.toml` / `crates/neko-tui/Cargo.toml` | `chrono` (`clock` + `std`, no default features) |

### Checks (this section)

`cargo fmt --all -- --check` clean · `cargo check --workspace --all-targets --all-features --locked`
clean · `cargo test -p neko-tui --locked --no-fail-fast` **303 passed / 0 failed** (299 before this
section, +4 = 2 `local_time` + 2 clock) · clippy attribution **0 regressions** — no finding at all in
the new file, and every finding in `render.rs` / `app.rs` is pre-existing · `verify-static.py`
**218 / 0 / 1**.

**Measured on this machine, not argued:** `date +%z` answers `+0300` and `local_offset_seconds()`
resolves **+10800 s**. Windows is covered by `chrono` rather than by a test here — this machine cannot
run it — and its failure mode is `UTC`, i.e. exactly the clock the panel printed before.
