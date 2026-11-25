# Iteration 98 report: the fourth engine, and a group that cannot be closed by accident

**Project:** NekoTUI · **Date:** 2026-11-25 · **Working document:**
`docs/working/nekotui-rs-iteration-98-working.md`

## Status

**SUCCESS (bundle not rebuilt on purpose).** Both requested changes are implemented and pinned by
tests: `mieru` is a fourth sidecar engine with import/export, packaging and TUN integration, and
`w`/`z` on a live WARP group or zapret tier now ask before anything is disconnected. The live
`server not found` defect is fixed at the plan boundary. The one step deliberately left out is
rebuilding `dist/darwin-arm64`: the packaged instance the maintainer asked not to disturb is running
from that directory. `xtask mieru` was run and verified the pinned binary; the bundle can be rebuilt
when that instance is stopped.

## What was done

1. **`mieru` is a fourth sidecar engine** — **done.** `crates/neko-domain/src/mieru.rs` owns the
   spec, hosts, bindings, enums, traffic pattern and the protobuf encoder. `RequiredBackend::Mieru`
   and `SidecarEngineKind::Mieru` carry it through the plan. Evidence: the sidecar renderer's six
   golden tests, `sidecar_job_for` classification, and the resolver's `NEKOTUI_MIERU`/bundled path.
2. **The process owner handles environment and stdout** — **done.** `SidecarLaunch` gained `env` and
   `capture_stdout`; `RunningSidecar` clears both `MIERU_*` variables before applying the launch's
   own, drains stdout into `engine.log` and tracing. Evidence:
   `sidecar::process::tests::a_mieru_launch_applies_its_env_and_captures_stdout`.
3. **`mieru` links import without running the client** — **done.** `crates/neko-import/src/protocols/mieru.rs`
   parses `mierus://` natively, decodes the `mieru://` protobuf `ClientConfig` with a local wire
   reader, accepts a JSON `ClientConfig`, and exports `mierus://`. Six import tests cover the
   samples from the brief and sanitisation warnings.
4. **Names are forwarded, not pre-resolved** — **done.** The compiler takes
   `name_forwarding_sidecars` and omits `action:"resolve"` for those members while WARP/AWG keep it.
   Evidence: `singbox::compiler::tests::a_name_forwarding_sidecar_has_no_resolve_rule` asserts both
   halves.
5. **Store and packaging** — **done.** Migration `0036` widens the backend CHECK to `mieru` and
   restates every column added after `0025`; `upstream/mieru.toml` pins 3.40.0; `just mieru` and
   `xtask mieru` fetch and verify it (reported version 3.40.0, SHA-256 checked); the bundle recipe
   copies `bin/mieru`. Evidence:
   `migrations::tests::the_mieru_backend_step_widens_the_check_without_losing_a_column`.
6. **`w`/`z` ask before closing a live target** — **done.** `ModalState::GroupClose` offers close,
   hide only and cancel, with `↑`/`↓`, `1`/`2`/`3`, `Enter` and `Esc`. `w` asks only when the WARP
   group carries a plan connection; `z` asks only when the tier is on. Evidence:
   `app::group_close_tests::w_asks_only_when_the_group_carries_a_connection` and
   `z_asks_before_closing_a_live_tier_and_hides_only_when_chosen`.
7. **Hiding is reversible** — **done.** `zapret_hidden` is the counterpart of `warp_hidden`; `z` on
   a hidden live tier reveals it without toggling, and a tier that leaves the order releases the
   hide. Evidence: `state::armed_tier_tests::hiding_a_live_tier_keeps_it_on_and_leaves_the_walk`.
8. **Close is one backend operation** — **done.** `POST /v1/runtime/group/close` names the group;
   `AppService::close_group` removes its plan entries, walks third-level children by parent port,
   stops the runtime when the Primary went with it, and clears a dead TUN target. Evidence:
   `app::tests::a_closed_group_takes_its_chained_children_with_it`.
9. **The stale plan heals at the apply boundary** — **done.** `apply_runtime` prunes connections
   whose server is gone, rewrites a deleted `profile_id`, and resolves a Primary for a TUN. A
   remembered selection that no longer exists reads as "no selection". Evidence: the live diagnosis
   below plus the layer restore test that guards the empty-target generation.

## The live diagnosis

The persisted `runtime_state.desired_json` on the running instance named four connections and a
deleted profile, and one of the four servers (`01a12ce8-…`, from a subscription re-import) no longer
existed. `load_runtime_specs` asked for every connection's row, answered `ErrorCode::NotFound`
(`server not found`) for that one, and refused **every** TUN move before anything was applied. The
fix is not a TUN special case: `apply_runtime` is the funnel every runtime move passes, so the plan
is pruned there and the next apply converges.

## Changed and new files

| Path | Change |
|---|---|
| `crates/neko-domain/src/mieru.rs` | new: spec, protobuf, traffic pattern, TUN helpers |
| `crates/neko-import/src/protocols/mieru.rs` | new: `mierus://`, `mieru://`, JSON import/export |
| `crates/neko-runtime/src/sidecar/mieru.rs` | new: JSON renderer, env, six tests |
| `crates/neko-store/migrations/0036_mieru_backend.sql` | new: widened backend CHECK |
| `crates/neko-control/src/app.rs` | plan pruning, resilient `ensure_primary`, `close_group`, pure reduction helper |
| `crates/neko-api/src/{wire,server,client}.rs` | `GROUP_CLOSE_PATH`, handler, client method |
| `crates/neko-tui/src/state.rs` | `ModalState::GroupClose`, `zapret_hidden`, reveal semantics |
| `crates/neko-tui/src/app.rs` | `w`/`z` routing, modal keys, three-answer execution, two tests |
| `crates/neko-tui/src/modal/mod.rs` | the numbered question |
| `crates/neko-runtime/src/singbox/compiler.rs` | `name_forwarding_sidecars` and its test |
| `crates/neko-runtime/src/sidecar/process.rs` | env/stdout test |
| `upstream/mieru.toml`, `justfile`, `tools/xtask/src/main.rs` | pin, recipe, fetch/package |
| `LICENSES/mieru.txt`, `THIRD_PARTY_NOTICES` | licence and notice |
| `scripts/{package,run-package,install}.{sh,ps1}`, `verify-release-bundle.py` | stage, check and install `bin/mieru` |
| `docs/upstream-pinning.md` | the mieru inventory row and bump procedure |
| `docs/adr/ADR-0251-*.md`, `docs/adr/ADR-0252-*.md` | the two decisions |
| `Cargo.toml`, `Cargo.lock` | `0.1.98` |

## Key decisions

- **`mieru` is a sidecar, not a protocol implementation** (`ADR-0251`). The upstream client owns the
  transport, cipher and padding; the product owns the process.
- **Links are decoded locally.** `mieru explain` would put a password in `ps`.
- **The compiler's `resolve` rule has a named exception.** A `mieru` bridge forwards the name to
  `mita`; pre-resolving loses the remote resolver and adds a DoH round trip.
- **Closing is a backend operation; hiding is a session flag** (`ADR-0252`). Port-based dependencies
  are plan knowledge, and only the plan has them.
- **The plan heals at `apply_runtime`.** One funnel, so no key can forget it.

## Verification

- `cargo fmt --all` — clean.
- `cargo test --workspace` — all tests pass except the four pre-existing environmental
  `zapret::lan_relay` failures (`127.0.0.2`, `os error 49`), which reproduce on the untouched tree.
- `cargo clippy --workspace --all-targets` — exit 0; the only warnings are the pre-existing ones in
  the touched crates. Two warnings introduced by this iteration were removed (a collapsible `if` and
  a duplicate match arm).
- `cargo run -p xtask -- mieru` — downloaded 3.40.0, verified the pin, ran `mieru version` →
  `3.40.0`.
- Targeted re-run after the last refactor: `neko-control` 207 passed, `neko-tui` 480 passed,
  `neko-store` 70 passed, `neko-import` 278 passed; all with zero failures.
- New tests this iteration: compiler name-forwarding, process env/stdout, migration 0036, control
  group reduction, fallback-Primary promotion, two TUI group-close tests, one state hide test, plus
  the six `mieru` import tests from the earlier work.

## Commands

```sh
cargo fmt --all
cargo test --workspace
cargo clippy --workspace --all-targets
cargo run -p xtask -- mieru
# when the live instance is stopped:
just package-macos
```

## Not done and limitations

- **The bundle was not rebuilt.** `dist/darwin-arm64` is the directory the running packaged instance
  was started from, and the maintainer asked not to disturb it. The packaging code and pin are in
  place; `just package-macos` will copy `target/nekotui-tools/bin/mieru` into `bin/mieru`.
- **No live `mieru` tunnel was started.** A test server (`mita`) would be needed, and the iteration's
  contract is the renderer, the plan and the import path; a live handshake is the next verification
  step with a real profile.
- **The four zapret LAN-relay tests remain environment failures.** They need `127.0.0.2` to bind,
  which this machine refuses.

## Notes for the next iteration

- Rebuild `dist/darwin-arm64` once the running instance is stopped, then confirm `bin/mieru` and a
  `mieru` node's details panel against a real profile.
- The three-answer modal is generic enough for other destructive questions; reuse it rather than
  growing a second numbered list.
- The `close_group` dependency walk is port-based by design. If a future topology names parents by
  id, extend the pure reduction helper and its test, not the TUI.
