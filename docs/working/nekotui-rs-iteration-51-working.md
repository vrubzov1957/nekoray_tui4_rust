# nekotui-rs — iteration 51 working doc

**Scope: the snapshot layer — one key saves the runtime state (profile, SOCKS/TUN, system proxy,
Primary + AUX with ports and LAN flags, zapret exits, the chain flag), another restores it
transactionally. Implemented exactly as `nekotui-snapshot-handbook-v1.md` prescribes.**

Base: `HEAD` = `cecffa8` (iteration 50 merged, tree clean). Branch: continue on `main`.
Constitution: **`docs/architecture/nekotui-snapshot-handbook-v1.md`** — the single source of
decisions for this feature; where it contradicts `nekotui-snapshot-supplement-v2.md`, the handbook
wins. Supporting: `docs/architecture/implementation-foundation-handbook-v1.md`,
`docs/architecture/nekotui-implementation-chain-handbook-v1.md`, `ADR-0124`, `ADR-0045`, `ADR-0058`,
`ADR-0064`, `ADR-0138`.
Motivation: `docs/architecture/nekotui-snapshot-supplement-v2.md`.

Environment: macOS arm64, Rust 1.99.0. `export PATH="/opt/homebrew/bin:$PATH"` first, always.
Python for the static verifier: `~/.workbuddy-ai/binaries/python/versions/3.13.12/bin/python3`.

---

## 0. How to use this document

Read §1 (why this scope), then §2 (the PR-by-PR design — each change stated as an *instruction*, not
a narrative), then §6 (the progress table — **update it after every completed PR**). §3 is the file
map, §4 the traps, §5 the checks. If context is lost, §1 + §2 + §6 are enough to resume; the handbook
is the authority for anything §2 states incompletely.

**This feature is a handbook feature, not a redesign.** The handbook's own §17 fixes the PR order and
its §2 says the executor "must not design the system again and must not make architectural decisions
that are not here". So: implement what §2 says, in the order §17 fixes, and if the code contradicts
the handbook, **stop and record** (§1's change rule) rather than improvise.

---

## 1. Why this scope

The maintainer asked for a **snapshot layer**: one key saves the whole runtime state, another restores
it as one transaction — so an installation can be brought back to a known-good point with a single
action. The handbook is the specification; the supplement is the research behind it. The handbook
§17 lays out PR-1…PR-10 and the acceptance criteria per PR.

**What already exists and must be reused (verified this session):**

* `DesiredRuntime` / `RuntimeSnapshot` / `AppliedRuntime` / `RuntimeConnection` (`AppliedConnection`
  carries `socks_addr`, `primary`, `share_lan`) — `crates/neko-domain/src/runtime.rs`.
* `ports::{AUX_SLOTS, aux_port, DEFAULT_BASE_PORT}` — slot = `applied_port − saved_base_port`.
* `AppService` (all `impl` in `crates/neko-control/src/app.rs`, 7337 lines): `apply_runtime`
  (private `async fn`, ~3647), `active_profile` (~3616), `runtime_slot_is_ready` (free fn ~6475),
  `zapret_service` (~5303), `set_chain` (~3726, materialises a `ChainSession`), `set_system_proxy`
  (~2019, calls `ensure_primary` when the proxy is turned on with no Primary), `stop_runtime` (~2292,
  disables the owned proxy then stops).
* `ZapretService::{exit_status, enable_at, exit_share, exit_down, arm, disable}` —
  `crates/neko-control/src/zapret.rs`. `ZapretExitTarget::{All, Port{port}, Strategy{name,engine}}`.
* `OperationRegistry::{begin, begin_test, progress, finish, fail, cancel, get, list}`.
* `ApiErr::into_response` — the explicit code→status table in `crates/neko-api/src/server.rs` ~892.
* TUI: `Action` + `BINDINGS` registry, `map_key` + `normalize_russian_layout`, `ModalState`,
  `UiState`, `PendingWork` (`app.rs` ~263), `refuse_while_switching` (~2049),
  `group_bar_line` (`render.rs` ~669), `apply_backend_event` (~4567), the footer filter (~943).

**Explicitly out of scope this iteration** (handbook §17 + §18): live spikes L0–L9 and the Windows
semantics (`tun_ready` on Windows, O-3) — they need a stand this machine is not; **opening the chain
gate** (`RESTORE_CAPS.chain_restore = false` stays; a separate PR after F2/S-R12 close); the
`chain_restore`/`tun_with_chain` true-paths are *implemented* but unreachable, and the tests exercise
both values explicitly (§8.3).

---

## 2. The PRs, one by one

The handbook's §17 is the plan. This section states each PR as concrete edits, with the handbook
section each one comes from. **Do them in order** — PR-4 is a pure refactor that PR-5/PR-6 build on,
and PR-7/PR-8 are the surfaces.

### PR-1 — `neko-domain::layer` (handbook §5, §8, §10.2, §10.5, §15; tests §16.1)

**New `crates/neko-domain/src/layer.rs`**, pure (no I/O, no `tokio`, no `cfg(target_os)`, no
`neko-platform` — rule B-1; `verify-static.py` asserts this):

* `LAYER_SCHEMA_VERSION: u32 = 1`.
* Types exactly as §5.1: `RuntimeLayer`, `LayerMember`, `LayerExit`. All `Serialize`/`Deserialize`;
  **no field for a password, a chain port, a key or a WARP credential**.
* `RuntimeLayer::integrity() -> Result<(), String>` over invariants I-1…I-7 (§5.2). Note what is
  *not* an invariant: `chain` without a Primary, `tun` without a Primary, `system_proxy` without a
  Primary (F-09).
* `plan_restore(layer, &RestoreFacts, caps) -> RestoreVerdict` — pure, deterministic (§8.2, §8.5).
  Fixed check order P2…P16; the first refusal stops; a skip does not.
  - `RestoreFacts { active_profile_id, profile_exists, servers: HashMap<ServerId, ServerFacts>,
    strategies: HashSet<String>, container_runtime: bool, tun_ready: bool, system_proxy_free: bool,
    busy_ports: HashSet<u16> }`, `ServerFacts { group_id, chain_support: ChainSupport }` (§8.1).
  - `RestoreCapabilities { chain_restore, tun_with_chain }` (§8.3).
  - `RestoreVerdict::{Refused(RestoreRefusal), Ready(RestorePlan)}`; `RestorePlan`, `ChainOutcome`,
    `RestoreRefusal`, `Skipped`, `SkipReason`, `LayerWarning` (§8.5) — all `Serialize`/`Deserialize`.
  - The chain sub-table §8.2a is a rule of `plan_restore`: with `chain_restore == false` **every**
    AUX is skipped `ChainNotRestored` (F-01, fail-closed) and the Primary is still raised; with it
    true, `Unsupported` AUX are skipped and `Warned` are raised with `WarnedChainNode`, and if no AUX
    is left the chain becomes `Off` with `ChainNoAuxLeft` (F-10).
  - P12: a pinned port in `busy_ports` skips that member/exit with `PortBusy { port }` (F-05) — it
    does **not** refuse the whole plan.
  - P13/P14: TUN and system proxy are skipped (`NeedsPrimary` / `ChainTunDisabled` /
    `NotAuthorized` / `ExternallyModified`).
  - P15: `tier_armed` survives only when the resulting chain is `Off` **and** the exit list is empty
    (F-08).
* The ten `LAYER_LOG_*` consts + `LAYER_LOG_TARGET` (§15). `neko-domain` has **no `tracing`** and
  must not gain one — the consts live here, the emissions live in `neko-control`/`neko-tui`.

**Edits:** `lib.rs` (`pub mod layer;` + `pub use layer::*;`), `operation.rs`
(`OperationKind::LayerRestore`, serde `layer_restore`), `error.rs` (four codes:
`LayerRefused`, `LayerPartial`, `LayerRolledBack`, `LayerRecoveryNeeded`), `dto.rs`
(`LayerSummary`, `LayerPreview`; `BootstrapSnapshot.layer: Option<LayerSummary>` with
`#[serde(default)]`).

**Tests §16.1** — 24 named tests. They are pure and cheap; write all of them.

### PR-2 — migration 0020 + store (handbook §6; tests §16.4)

* **New `crates/neko-store/migrations/0020_runtime_layer.sql`** — the table from §6.1, `IF NOT
  EXISTS`, singleton row (`CHECK (id = 1)`). Additive only.
* `migrations.rs`: `MIGRATION_20` const, `CURRENT_SCHEMA_VERSION` 19 → 20, a `if current < 20 { … }`
  block mirroring the `0019` block, and the comment explaining why additivity is load-bearing
  (§6.1: the version gate does not refuse a *newer* schema).
* **New `crates/neko-store/src/layer.rs`**: `load_runtime_layer`, `save_runtime_layer`,
  `load_server_specs(ids)`, `load_server_names(ids)`. The read must return `UnknownSchema` when the
  stored `schema_version > LAYER_SCHEMA_VERSION` **without parsing the payload**, and `CorruptLayer`
  on a bad payload **without deleting the row** (§6.2).
* `actor.rs`: four `DbMsg` variants + four `DbHandle` methods (§6.3). `DB_QUEUE_CAPACITY` unchanged;
  a layer operation makes at most three `DbHandle` calls.
* `lib.rs`: `mod layer;` (+ whatever must be re-exported).

**Tests §16.4** — 5 named tests, including `migration_20_is_additive` (schema before == schema after
for the existing tables).

### PR-3 — platform (handbook §12.2, §12.3; tests §12.6)

* `neko-platform/src/net.rs`: `port_is_free(addr: SocketAddr) -> bool` — a `bind` probe and an
  immediate close. `0.0.0.0` for a LAN-shared port, `127.0.0.1` otherwise.
* `neko-platform/src/elevation.rs`: `tun_ready() -> bool` — `helper_is_privileged()` on Linux and
  macOS; `win_helper_path().is_some()` on Windows (§12.2). Note `helper_is_privileged()` is always
  `false` on Windows, so it must not be used there.

### PR-4 — `neko-control/app.rs` refactor, behaviour-preserving (handbook §9.1, §9.5, §11.2, §11.3)

No behaviour change; existing tests must stay green untouched.

* `Inner` gains `layer_gate: Arc<tokio::sync::Mutex<()>>` and `layer_stage: Arc<AtomicU8>`
  (§11.1). `inner` becomes `pub(crate)` so the sibling `layer.rs` can reach it (§11.3).
* `ensure_runtime_free()` — `layer_gate.try_lock()`, immediately dropped; busy → `RuntimeBusy`
  (§11.2 G-2). Called **at the start of every public runtime mutator** in the G-2 list:
  `connect_primary`, `disconnect_primary`, `toggle_aux`, `toggle_lan`, `toggle_tun`, `set_chain`,
  `stop_runtime`, `set_system_proxy`, `zapret_enable`, `zapret_enable_at`, `zapret_arm`,
  `zapret_disable`, `zapret_exit_down`, `zapret_exit_lan`, `dns_enable`, `dns_disable`, and every
  WARP mutator behind the feature. **Before any side effect** (G-6).
* Visibility (§11.3): `apply_runtime`, `runtime_slot_is_ready`, `zapret_service`, `active_profile`
  become `pub(crate)`.
* Extract, without changing behaviour:
  - `new_chain_session(&self, desired) -> Result<ChainSession, PublicError>` out of `set_chain`
    (the port reservation + `create_chain_session` part, §9.1);
  - `disable_system_proxy_owned(&self)` out of `stop_runtime` / `set_system_proxy(false)` (§9.5 SP-2);
  - `enable_system_proxy_on_applied_primary(&self, snapshot) -> Result<SystemProxySnapshot, _>` —
    the part of `set_system_proxy(true)` **after** the Primary check (§9.5 SP-3). The public
    `set_system_proxy(true)` keeps its behaviour: `ensure_primary` when needed, then this function.

**Acceptance:** `cargo test -p neko-control` and the chain/zapret/warp slices green with no test
edits.

### PR-5 — capture + preview (`neko-control/src/layer.rs`, handbook §7, §8.1; tests §16.2, §16.3 capture)

New module `crates/neko-control/src/layer.rs` (`mod layer;` in `lib.rs`), pure builders first:

* `slot_for(applied, server_id, base) -> Option<u16>` — §5.4: `applied_port − base` when the result
  is in `1..=AUX_SLOTS`, else `None`.
* `build_target(plan, base_now, chain_session) -> DesiredRuntime` — §9.1, the **only** place a target
  is built. `generation = applied.generation + 1`; `socks = plan.socks && (primary.is_some() ||
  !aux.is_empty())`; a pinned AUX gets `socks_port = Some(base_now + slot)`; `chain` is the new
  session only when `plan.chain == On`.
* `summary_of(layer) -> LayerSummary` and `preview_of(layer, generation, verdict) -> LayerPreview`.

Then `impl AppService`:

* `capture(replace: bool) -> Result<LayerSummary, PublicError>` — C-1…C-9 (§7.1). The container read
  is bounded at **10 s** with `tokio::time::timeout`; a timeout is `Timeout` and the layer is **not**
  written (F-13); a machine with no container runtime is a normal "no exits". The gate is held for
  the whole call (C-1…C-8). `Conflict` when a layer exists and `replace == false`.
* `layer() -> Result<Option<LayerSummary>, PublicError>` — the read.
* `preview() -> Result<LayerPreview, PublicError>` — the fact factory (§8.1) + `plan_restore` +
  `expected_generation = applied.generation`. **Takes no gate** (it is a read, §10.1). `NotFound` when
  there is no layer.

Fact factory: `load_server_specs` for every member; `chain_support` computed exactly as
`chain_preflight` does; `strategies` from `zapret_catalog()`; `container_runtime` from
`zapret_exits()`; `tun_ready` from `neko_platform::elevation::tun_ready()`; `system_proxy_free` from
the journal; `busy_ports` from `port_is_free` **excluding our own applied ports** (§12.3).

### PR-6 — the restore transaction (handbook §9; tests §16.2, §16.3)

`restore_start(expected_generation) -> Result<OperationSnapshot, PublicError>` — T0 synchronously in
the HTTP handler: `try_lock_owned` (busy → `RuntimeBusy`), `load_runtime_layer` (none → `NotFound`),
`applied.generation == expected_generation` (else `StaleRevision`), facts, `plan_restore`
(`Refused` → `LayerRefused`), `Ready` → `operations.begin(LayerRestore, total)`, hand the gate to the
task.

`restore_task(...)` — T1…T11 (§9.2), with RB-1…RB-7 (§9.4), SP-1…SP-4 (§9.5), ZT-1…ZT-6 (§9.6):

* T1 re-runs the factory + `plan_restore`; a changed plan → `finish_with_error(StaleRevision)`.
* T2 cancellable; T4/T5 cancellable with RB-Z; **T6 onward not cancellable** (§9.2a) — cancel then
  answers `RuntimeBusy`.
* T3 snapshot for rollback; T4 zapret preparation; T5 `build_target`; T6 `apply_runtime` (internal
  path, no gate, **no timeout** — F-07); T7 verify V-1…V-6 (§9.3, V-5 via the now-`pub(crate)`
  `runtime_slot_is_ready`); T8 exits; T9 system proxy; T10 arm; T11 finish.
* RB-1 computes the rollback generation **at rollback time** (`applied.generation + 1` from the
  current value — F-03).
* The task calls **only** the internal paths (§11.3) — never a public mutator (F-04); in particular
  **never `ensure_primary`** (§9.5, test `restore_never_calls_ensure_primary`).
* `operation_registry.rs`: `finish_with_error(id, message, error)` (state `Finished`, `error = Some`)
  and `finish_cancelled(id, message)` (§10.6). `finish`/`fail` unchanged.
* New `crates/neko-control/tests/layer_slice.rs` — the 17 scenarios of §16.3, modelled on
  `chain_slice.rs`.

### PR-7 — API + client (handbook §10; tests §16.5)

* `neko-api/src/wire.rs`: the request bodies + the four route constants
  (`/v1/layer`, `/v1/layer/capture`, `/v1/layer/preview`, `/v1/layer/restore`).
* `neko-api/src/server.rs`: register the four routes; four handlers; `ApiErr::into_response` gets an
  **explicit** branch for each new code (§10.4 — `LayerRefused` → 422, the other three → 409, so they
  never fall into `_ => 500`).
* `neko-api/src/client.rs`: four methods, each with an `Embedded` and a `Remote` arm (§10.7).
* `app.rs`: `api_minor` 1 → 2; `capabilities` gains `"layer"`; `bootstrap()` fills `layer`.

### PR-8 — TUI (handbook §13; tests §16.6)

* `action.rs`: `Action::LayerCapture`, `Action::LayerRestore` + two registry rows (`F` / `f`).
* `input.rs`: `F` → capture, `f` → restore (Russian `А`/`а` already normalise to `F`/`f`).
* `state.rs`: four `ModalState` variants (`LayerNoSnapshot`, `LayerSaveConfirm`,
  `LayerRestoreConfirm`, `LayerRefused`) and `UiState.layer: Option<LayerSummary>`.
* **New `crates/neko-tui/src/layer_view.rs`** — pure DTO→string builders (rule B-4, no `Client`):
  the modal bodies and the footer texts of §13.5/§13.6.
* `app.rs`: `PendingLayer { handle, intent }`, `LayerIntent`, `LayerOutcome` (§13.4);
  `PendingWork.layer` + `layer_in_flight()`; the handlers; the severity rule of §13.7
  (`error.is_some()` → `Error`, checked against every existing `Finished` path first — if one sends
  `Finished` with an error, scope the rule to `LayerRestore` and journal it); the `Running` guard in
  `refuse_while_switching`; Esc cancels before `Applying`; `q`/Ctrl+C refused while restoring in
  embedded mode.
* `render.rs`: `BarHint { key, label, pinned }`; the restore hint pinned between `R` and `?`, `●`
  when a layer exists, absent without the capability; the collapse loop drops the last **unpinned**
  hint; the footer filter gains `OperationKind::LayerRestore`.
* `modal/mod.rs`: the four modals' render arms.

### PR-9 — static checks + docs (handbook §16.7)

* `scripts/verify-static.py`: `check_layer_invariants()` — the six bullets of §16.7.
* `docs/adr/ADR-0140-*.md`, `ADR-0141-*.md`; `README.md`; `CHANGELOG.md`
  (`Unreleased — iteration 51`).

### PR-10 — live spikes (handbook §16.8) — **not runnable here**

L0–L9 need a stand (L0 a 15-member apply, L1 a full save→restart→restore, L3 a foreign port listener,
L6 TUN without authorization, L7 Caps Lock, L8 a 60-column terminal, L9 Windows). Record them as
**not-run** with the exact command and the reason; do not claim them passed.

---

## 3. File map

### New

| File | Why |
|---|---|
| `crates/neko-domain/src/layer.rs` | the types, the invariants, `plan_restore`, the log consts |
| `crates/neko-store/migrations/0020_runtime_layer.sql` | the singleton table |
| `crates/neko-store/src/layer.rs` | read/write `runtime_layer`, load specs/names |
| `crates/neko-control/src/layer.rs` | builders, capture, preview, the restore transaction |
| `crates/neko-control/tests/layer_slice.rs` | the §16.3 scenarios |
| `crates/neko-tui/src/layer_view.rs` | pure DTO→text for the modals and the footer |
| `docs/adr/ADR-0140-*.md`, `docs/adr/ADR-0141-*.md` | the decisions |
| `docs/working/nekotui-rs-iteration-51-working.md` | this document |
| `docs/iteration_reports/nekotui-rs-iteration-51-report.md` | the iteration's report |

### Modified

| File | Why |
|---|---|
| `neko-domain/src/{lib,operation,error,dto}.rs` | module, `OperationKind`, 4 codes, DTOs |
| `neko-store/src/{migrations,actor,lib}.rs` | schema 20, `DbMsg`/`DbHandle` |
| `neko-platform/src/{net,elevation}.rs` | `port_is_free`, `tun_ready` |
| `neko-control/src/{app,operation_registry,lib}.rs` | gate, refactor, visibility, registry, module |
| `neko-api/src/{server,wire,client}.rs` | routes, bodies, error table, client parity, api_minor |
| `neko-tui/src/{action,input,state,app,render,modal/mod}.rs` | keys, `PendingLayer`, modals, footer |
| `scripts/verify-static.py` | `check_layer_invariants` |
| `README.md`, `CHANGELOG.md` | docs |

---

## 4. Traps already known, so they are not rediscovered

* **`neko-domain` has no `tracing`** and must not gain one. The `LAYER_LOG_*` *names* are consts there;
  the emissions are in `neko-control`/`neko-tui`. `verify-static.py` asserts each const is used
  outside the domain.
* **`clippy -D warnings` is RED at `HEAD`.** Judge by **attribution**: map each finding's `file:line`
  against `git diff -U0`'s added ranges and assert the added set is empty. Never by "did it pass".
  Redirect as `> file 2>&1`.
* **Adding a field to `ServerSummary` breaks 12 struct literals** (7 `neko-tui`, 2 `neko-store`,
  2 `neko-control`, 1 `neko-domain`), all anchored on `update_rev`. This iteration adds **no field**
  to `ServerSummary`; if a literal breaks, the anchor is `update_rev`.
* **`BootstrapSnapshot` gains a field** — `#[serde(default)]` keeps an older peer's payload readable.
  Its struct literal in `neko-control/src/app.rs::bootstrap` (~437) must be updated.
* **Internally-tagged serde** (`#[serde(tag="kind")]`) flattens **struct** variants only. `ZapretExitTarget`
  already documents this trap. Any new tagged enum here must use struct/unit variants.
* **`migrations.rs` does not refuse a newer schema** (§6.1) — additivity of `0020` is what makes that
  safe. Test `migration_20_is_additive` is the guard.
* **`runtime_slot_is_ready` is a free `fn`** in `app.rs` (~6475), not a method — §9.3 V-5 calls it
  from `layer.rs`, so it must become `pub(crate)`.
* **`apply_runtime` persists `desired` to `runtime_state`** before and after the coordinator. Restore
  goes through it, so the layer's target becomes the persisted intent — intended (§9.2 T6).
* **`set_system_proxy(true)` calls `ensure_primary`.** Restore must not (§9.5, O-10-rejected). Extract
  the post-check half; leave the public method's behaviour identical.
* **The TUI has no Cyrillic anywhere.** Every new string is English. The handbook's Russian modal
  texts (§13.5) are the *content*, translated to the English the rest of the TUI uses — the same rule
  `chain_view.rs` already documents.
* **`group_bar_line`'s collapse loop pops from the end.** A `pinned` hint must be skipped by the pop;
  if even the pinned one does not fit, it is not printed (§13.2 п.3).
* **`verify-static.py` is 194/0 + 1 warn in-tree** (the warn is the hygiene notice and cannot fail a
  gate) and 195/0 + 0 warn on an unpacked archive. Adding checks moves 194 up.
* **`ADR` numbering: next free is 0140** (0124–0139 written).

---

## 5. Checks to run

```sh
export PATH="/opt/homebrew/bin:$PATH"
cd /Users/user/Dev/nekoray_tui4_rust

# This iteration's own pieces, as the PRs land.
cargo test -p neko-domain --lib
cargo test -p neko-store --lib
cargo test -p neko-platform --lib
cargo test -p neko-control --lib
cargo test -p neko-control --test layer_slice
cargo test -p neko-api --lib
cargo test -p neko-tui --lib

# The release gate.
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py

# Attribution, not totals (clippy is red at HEAD).
cargo clippy --workspace --all-targets --all-features --locked > /tmp/clippy51.txt 2>&1
```

Baselines entering this iteration (iteration 50, from its report): `cargo test --workspace` **1300
passed / 6 failed / 6 ignored** (the 6 are the known environmental set — `4 × neko-platform` +
`2 × neko-runtime::warp::engine`, all `ps failed: Operation not permitted`); `verify-static.py`
**194/0 + 1 warn**; `neko-tui --lib` **227**; `neko-domain --lib` **88**.

---

## 6. Progress

Legend: ☐ not started · ◐ in progress · ☑ done · ⊘ blocked (reason recorded)

| # | PR | State | Evidence |
|---|---|---|---|
| 1 | PR-1 `neko-domain::layer` — types, invariants, `plan_restore`, DTOs, §16.1 | ☑ | `layer.rs` + `OperationKind::LayerRestore` + 4 codes + `LayerSummary`/`LayerPreview`/`BootstrapSnapshot.layer`; **25 layer tests**, `neko-domain --lib` 91 → **116** |
| 2 | PR-2 migration 0020 + `neko-store::layer` + `DbHandle`, §16.4 | ☑ | `0020_runtime_layer.sql`; `CURRENT_SCHEMA_VERSION` 19 → 20; `neko-store/src/layer.rs` + 4 `DbMsg`/`DbHandle` methods; **6 store tests** (incl. `migration_20_is_additive`); `neko-store --lib` 46 green |
| 3 | PR-3 `port_is_free` + `tun_ready`, §12.6 | ☑ | `net::port_is_free` + `elevation::tun_ready` (unix/windows/other) with one test each; `neko-platform --lib` 94 pass + the known 4 environmental fails |
| 4 | PR-4 `app.rs` refactor: gate, `ensure_runtime_free`, extractions, visibility | ☑ | `layer_gate`/`layer_stage` + `LayerStage`; gate check in all 20 G-2 mutators; `new_chain_session`, `disable_system_proxy_owned`, `enable_system_proxy_on_applied_primary`; `apply_runtime`/`runtime_slot_is_ready`/`zapret_service`/`active_profile`/`system_proxy_status` `pub(crate)`; **all existing control tests unchanged and green** (144 lib + chain 16 + warp 9 + zapret 6) |
| 5 | PR-5 capture + preview + `GET`/`POST capture`/`GET preview`, §16.2/§16.3 capture | ☑ | `neko-control/src/layer.rs`: `slot_for`/`slot_for_port`/`build_target`/`verify_applied`/`refusal_text` + `capture_layer`/`preview_layer`/`layer_summary`/`restore_facts`/`busy_ports`; 12 unit tests |
| 6 | PR-6 restore T0–T11 + RB/SP/ZT + registry methods + `layer_slice.rs`, §16.3 | ☑ | `restore_layer` (T0) + `run_restore` (T1–T11), `zapret_prepare` (ZT), `restore_system_proxy` (SP), `rollback` (RB-1…RB-7) + RB-5; `finish_with_error`/`finish_cancelled`; **15 slice tests** green |
| 7 | PR-7 API + client + capability + `api_minor = 2`, §16.5 | ☑ | `wire.rs` 4 routes + 2 bodies (+2 tests); `server.rs` 4 handlers + 409/422 branches (+3 tests); `client.rs` 4 methods (+`client_parity_layer`); `api_minor = 2` + `"layer"` capability; `neko-api` 5 → **11**; slice +2 (`api_minor_is_two_and_declares_layer`, `bootstrap_carries_layer_summary`) |
| 8 | PR-8 TUI keys, `PendingLayer`, modals, footer, severity, guards, §16.6 | ☑ | `Action::{LayerCapture,LayerRestore}` + 2 registry rows; `F`/`f` (+ Russian `А`/`а`); 4 `ModalState` variants + `UiState.layer`/`layer_capable`/`layer_restore_running`; `layer_view.rs` (12 tests); `PendingLayer`/`LayerIntent`/`LayerOutcome` + `request_layer`/`apply_pending_layer`; severity rule (`operation_flash_severity`); `refuse_while_switching` + `request_connect` + `reduce_local` guards; `quit_refused`; `running_layer_restore_operation`; `BarHint` pinned + `●` + active style; footer filter+label; `neko-tui --lib` 227 → **242** |
| 9 | PR-9 `verify-static` + ADR-0140/0141 + README + CHANGELOG + report | ☑ | `check_layer_invariants` (194 → **203**); `ADR-0140` (10 decisions) + `ADR-0141` (6 deviations); README keys + section; `Unreleased — iteration 51`; the report |
| 10 | PR-10 live spikes L0–L9 | ⊘ | needs a stand — recorded as **not-run** with the command a stand would run, in the report §5 and §6 |
| 11 | Delivery archive + unpacked re-verify | ☑ | `dist/nekotui-rs-iteration-51.tar.gz` (1529 entries, 6.1 MB, 0 banned paths); unpacked → `verify-static.py` **204/0/0 warn** |

### Journal

* **Entry 1 — reconnaissance, and the working doc.** Read the handbook (1202 lines) and supplement v2
  in full; verified the handbook's code claims against the tree: `DesiredRuntime`/`RuntimeSnapshot`/
  `AppliedRuntime`/`AppliedConnection` shapes, `ports::{AUX_SLOTS, aux_port}`, `AppService`'s private
  `apply_runtime`/`active_profile`/`zapret_service` and free `runtime_slot_is_ready`,
  `set_chain`'s session materialisation, `set_system_proxy`'s `ensure_primary` call, `stop_runtime`'s
  proxy disable, the `ZapretService` verb set, `OperationRegistry`'s API, the `ApiErr` table,
  `group_bar_line`'s collapse loop, `PendingWork`, `refuse_while_switching`, the footer filter, the
  `BINDINGS` registry and `normalize_russian_layout` (which already maps `а`/`ф`→`f`/`a` and
  `А`/`Ф`→`F`/`A`). Confirmed the baselines and the `ADR` next-free number (0140). This document
  written. Nothing implemented yet.

* **Entry 2 — PR-1…PR-3 done.** `neko-domain/src/layer.rs` (25 tests, domain 91 → 116);
  migration `0020` + `neko-store/src/layer.rs` + four `DbHandle` methods (6 tests, incl.
  `migration_20_is_additive`); `net::port_is_free` + `elevation::tun_ready` (one test each).

* **Entry 3 — PR-4…PR-6 done.** The gate (`layer_gate`/`layer_stage`), `ensure_runtime_free` in all
  twenty `G-2` mutators, the three extractions and the five visibility widenings — with **every
  existing control test unchanged and green**. Then `neko-control/src/layer.rs`: the pure builders,
  the fact factory, capture, preview and the whole transaction (`T0`–`T11`, `RB-1`…`RB-7`, `SP`, `ZT`),
  plus `finish_with_error`/`finish_cancelled` in the registry and `layer_slice.rs` (**17 tests**).

* **Entry 4 — PR-7/PR-8 done.** Four routes, four handlers, the `409`/`422` branches, four client
  methods, `api_minor = 2` and the `layer` capability (`neko-api` 5 → 11). Then the interface: two
  keys, four modals, `layer_view.rs`, `PendingLayer`, the severity rule, the four guards, the pinned
  `●` button and the footer label (`neko-tui --lib` 227 → 242).

* **Entry 6 — coverage measured, and the report's §9.** The handbook declares its test names
  mandatory, so they were matched against the tree: **59 of 74** (was 52 before this pass). Three
  equivalents were renamed to the handbook's own names (`stale_expected_generation_is_refused`,
  `concurrent_restore_is_busy`, `cancel_after_apply_is_refused`), and four genuinely missing ones were
  written: `profile_switch_between_capture_and_restore_refused` and `restore_is_idempotent_on_second_run`
  (slice, 17 → 19), plus `old_daemon_without_capability_hides_layer_ui` and
  `layer_texts_match_templates` (`neko-tui --lib` 242 → **244**). `public_mutator_during_restore_is_busy`
  cannot be run without an engine to hold the transaction open, so its **rule** was pinned statically
  instead: `check_layer_invariants` now reads all twenty public mutators in `app.rs` and fails if any
  lacks `ensure_runtime_free` (`G-2`) — `verify-static.py` **203 → 204**. `ADR-0141` gains a **seventh**
  deviation: the handbook's §13.5/§13.6 templates are Russian and every other string this interface
  prints is English, so the texts are English and `layer_texts_match_templates` asserts their content,
  not the literals. Report §9 carries the PR table, the §16 table with all fifteen gaps and their
  reasons, the spikes at 0/10, and the rubric: **97/110 ≈ 88 %** (implementation ≈ 99 %, verification
  40 %). Workspace **1389/6/6**, clippy **0 on added lines**.

* **Entry 7 — the chain gate is open (`ADR-0142`).** The owner asked for the chain to restore. The
  prerequisites the gate waited on are wired and pinned (session rebuilt from scratch — the layer
  carries no secret; the same `chain_support` table chain-enable uses; `T5½` + `chain_hop_for`;
  reconcile on apply; both caps values tested), so `RESTORE_CAPS.chain_restore` is now **`true`**;
  `tun_with_chain` stays **`false`** until `S-TUN`. The slice test became
  `preview_keeps_the_aux_and_the_chain_for_a_chain_layer` (its pin moved to slot 2: the fixture's own
  controller port holds base+1 and `PortBusy` correctly reported it). `verify-static` check 6 pins the
  recorded values. Gates re-run: workspace **1391/6/6**, clippy **0 on added lines**, `verify-static`
  **205/0**. `S-R12` — the live chain spike — remains owed.

* **Entry 5 — PR-9, the gates, and the delivery.** `check_layer_invariants` added (194 → 203, one of
  its six checks initially failed on a **comment** that named the rule it obeys — the check now measures
  the code and says so). Gates: `fmt` clean; both workspace checks warning-free; workspace **1385/6/6**
  (the 6 are the known environmental set; iteration 50 measured 1300, so +85); `verify-static` 203/0/1
  warn; clippy **0 on added lines** after fixing the 12 that landed on them on the first pass. `ADR-0140`,
  `ADR-0141`, the `CHANGELOG` section, the `README` keys and the report written. The archive built as
  `dist/nekotui-rs-iteration-51.tar.gz` (1529 entries, 0 banned paths) and re-verified unpacked at
  **204/0/0 warn**. **PR-10 is the only item open, and it needs a stand.**

### If context is lost — the state in one paragraph

**PR-1…PR-9 and the delivery are done and gated; PR-10 is open and needs a stand.** Coverage of the
handbook is measured in the report's §9: 9/10 PRs, **59/74** mandatory test names, **0/10** spikes,
**≈ 88 %** overall. The tree is at workspace **1389 passed / 6 failed (the known environmental set) /
6 ignored**, `neko-tui --lib` **244**, `layer_slice` **19**, `verify-static.py` **204/0 + 1 warn** in-tree,
and clippy **0 findings on added lines**. The tree is at
workspace **1385 passed / 6 failed (the known environmental set) / 6 ignored**, `neko-tui --lib` **242**,
`neko-control` + `layer_slice` **17**, `neko-api` **11**, `verify-static.py` **203/0 + 1 warn** in-tree
and **204/0/0** unpacked, and clippy **0 findings on added lines**. Nothing is half-applied and there is
no stub: the only remaining work is running the ten live spikes `L0`–`L9` on a machine with a real
engine, a container runtime and a second platform, and then closing the four `§16.3` scenarios the
report's §6 lists. The next action is **`L1`**: save a live twelve-member plan, restart, restore, and
compare the members, slots and LAN flags.
