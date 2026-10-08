# nekotui-rs — iteration 39 report (WARP: a label on an ordinary group, self-contained nodes)

**Status: PARTIAL — the data model and runtime are done and verified; the surface trim (B3/B4) and the
group-label phase (C) remain.**

## 1. What was done

1. **Self-contained specs** (`ADR-0117`, superseding `ADR-0112/0113/0115/0116`): the credential
   vocabulary (`MasqueAccount`, `WgAccount`, `WarpDecoy`) moved into `neko-domain/src/warp_node.rs`;
   `ServerSpec::Wgx(WgWarpSpec)` / `Mu(MasqueWarpSpec)` carry tunnel + account + decoy + source inside
   `spec_json`. `profile_id` and the stored sidecar endpoint do not exist.
2. **The writer is one function**: `insert_warp_node` (store) replaces `WarpRowRequest`/`ensure_row_for`/
   `matches_contract`/`repair_row`/`find_row`; a re-acquisition updates the row in place; a compliant
   row is returned without a write.
3. **The `a` modal writes self-contained rows**: `spec_from_secrets` converts the acquired secrets to a
   spec; `insert_node` lands it in the WARP group; `WarpProfileAdded.id` is the node row's id; the
   wrappers reload the group the ordinary way.
4. **The sidecar starts from the spec**: `Command::UpSpec`/`Actor::up_spec` (secrets in the command);
   `ensure_sidecar_for` really starts it and returns the port; `load_runtime_specs` bridges `WGx`/`Mu`
   through `neko_runtime::synthetic_socks_spec` before plan compilation; the compiler **refuses** an
   unbridged node; latency/speed receive the port and measure the tunnel.
5. **The fold** (`fold_profiles` at startup): catalogue profiles become self-contained rows (in-place
   update when a row id exists), `warp_profiles` is dropped, secrets files are deleted. Idempotent -
   the second run reads "no such table" and answers 0. A profile with an unreadable file defers the
   drop to the next start.
6. **verify-static**: the four old-model guards and the `warp_slice` suite guard repointed to the new
   invariants; supersede pointers written into `ADR-0112/0113/0115`; `ADR-0117` added.

## 2. Checks

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | passed |
| `cargo check --workspace --all-targets --locked` / `--all-features` | passed, no errors |
| `cargo test --workspace --locked --no-fail-fast` | **1151 passed / 5 failed / 2 ignored** - all five environmental (sandbox refuses `/bin/ps`: 2 x identity, 3 x warp engine); zero code failures |
| `warp_slice` integration suite | 8/0, including `an_imported_file_becomes_a_self_contained_node_row` |
| `python3 scripts/verify-static.py` | **186 passed / 0 failed** |
| `cargo clippy` | pre-existing RED unchanged (tracked as V9 debt) |

## 3. Known limitations / next iteration

* **B3/B4**: the `WarpService` dictionary (`up/down/toggle/test/profile_use/profile_remove/doctor/forget`),
  `WarpSnapshot`/`Event::WarpStateChanged`, the WARP API paths beyond `/v1/warp`, and the CLI's catalogue
  commands still exist over the now-dead catalogue; they must be deleted or re-pointed.
* **A5**: `WARP_SLOTS`/`warp_port_at` remain (the interim single-sidecar port uses `warp_port(base)`);
  per-node AUX-pool allocation removes them.
* **C**: the group is still identified by the name `WARP`; the `groups.warp_label` column and the
  label-driven `a` scoping are not landed.
* **B1**: the credential types exist twice (runtime originals + domain copies) until the runtime ones
  are deleted; the `secrets_from_spec`/`spec_from_secrets` field bridges collapse with them.
* `just run-package` was not run against the production DB; the fold was verified by construction and
  the idempotence path, not against a live old installation.
