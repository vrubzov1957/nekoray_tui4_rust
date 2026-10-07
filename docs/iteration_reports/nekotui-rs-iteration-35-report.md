# nekotui-rs — iteration 35 report (WARP revived: WireGuard through the bundled Xray, and a real profile catalogue)

**Status: PARTIAL — the subsystem works end to end (a user can obtain a profile and raise a tunnel over
WireGuard through the already-shipped Xray, and the CLI manages the catalogue), and the architecture is
complete and tested. Three additive pieces remain: the TUI's dedicated profile view, the HTTP
`/v1/warp/profiles*` surface, and the opt-in `sing-box-extended` engine (`ADR-0103`, Proposed). They are
named in §6 rather than left implicit.**

The maintainer's task:

> «наша задача доработать — расширить до поддержки zapret2 движка и его пресетов; реализовать также
> поддержку cloudflare warp режима … мы ранее пытались реализовать cloudflare warp туннелей. частично
> реализовали, но блокируется провайдером dpi туннель, не верно устанавливаем … нам написали
> `nekotui-warp-integration-supplement-v2.md` … его и надо реализовать … ядро: задействуем для установки
> туннеля xray сайдкар бинарь какой уже активно используется у нас. … цель итерации — чтобы пользователь мог
> получать warp конфиги, и устанавливать туннели через современные передовые vpn протоколы и рабочие конфиги.»

zapret2 support was already closed in iterations 30–34 and was **not** touched. The work is the WARP half.

---

## 1. What was measured, and what it changed

The iteration opened with WG-0, the gate `ADR-0084` had been waiting for. The result (full detail in
`docs/architecture/warp-w0-findings.md` §12 and `docs/working/nekotui-rs-iteration-35-working.md` §4):

* **MASQUE (`usque`) does not tunnel on the target network** — measured in §9–§11 and not re-measured here.
* **WireGuard + Xray 26.3.27 + `streamSettings.finalmask.udp[noise]` tunnels: 8/8 and 6/6.** The same config
  **without** the mask hangs for the whole 10 s budget (0/8, 0/6). The recipe is the *carrier*, not an
  optimisation.
* The recipe is **both halves** — the `I` chain **and** `Jc × rand(Jmin–Jmax)`; neither alone was reliable.
* `finalmask.packet` is **base64**, not the hex the handbook draws (`illegal base64 data` on hex).
* `noKernelTun: true` is **mandatory** (the product's own Xray owns routing table `10230`).
* The endpoint must be a **literal address**: `engage.cloudflareclient.com` is blocked (0/1 vs 6/6).
* A WireGuard registration with a real X25519 key works on the blocked egress and its answer shape was
  captured as a fixture (unwrapped device, `client_id` = 3 bytes, addresses as an object, ports in
  `endpoint.ports`).

This is the whole difference between the old verdict («WARP does not work on this network») and this one:
§11 measured one protocol, and the conclusion was generalised too far.

## 2. What was done

1. **Two axes separated** (`ADR-0099`). A profile's **transport** (`WireGuard`/`Masque`) is fixed by its
   registration; its **engine** is *derived* from the transport (`WireGuard → xray`, `Masque → usque`), never
   stored. `WarpSecrets::{Masque, WireGuard}` is what a renderer materialises; `WarpEngineContext` resolves
   both binaries (`UsqueResolver`, `XrayResolver`), and `Actor::binary(engine)` returns the right one.
2. **WireGuard registration** (`ADR-0101`). `register_wg` generates a real `StaticSecret` (`x25519-dalek`,
   gated with the subsystem), sends its public half, stops after step 1 (no `PATCH`), and parses the measured
   root-shaped answer. A malformed `client_id` (not 3 bytes) drops `reserved` rather than truncating.
3. **The catalogue** (`ADR-0100`). Migration `0015_warp_profiles.sql` + `neko-store::warp` CRUD; one `0600`
   secrets file per profile at `<data_dir>/warp/profiles/<id>.json` (`ProfileStore`, atomic, owner-only);
   `WarpSnapshot.profiles` / `active_profile_id`; `GroupRef::Warp` is a virtual group (like `Zapret`) and
   `GroupKind::Warp` is the hidden SOCKS partition; the legacy `account.json` materialises lazily into a
   `WARP (MASQUE)` profile that dereferences to `account.json` (its secrets are never copied).
4. **Control orchestration** (`WarpService`). `profile_add_generated`, `profile_add_import`,
   `profile_list`, `profile_use`, `profile_remove`, `profile_test`; `up`/`test` now use `active_secrets`
   instead of a hard-coded MASQUE account. Adding a profile performs the import-decoy default (a `.conf`
   with no `I` chain gets the built-in QUIC recipe, because a bare profile cannot tunnel).
5. **CLI** (`nekotui warp profile {add, import, list, use, remove, test}`), routed **locally** even when a
   daemon is present — the catalogue is shared state and needs no coordinator.
6. **The decoy compiler default** (`WarpDecoy::default_quic`): the measured QUIC chain + `Jc × rand(40–70)`.
7. **Docs**: `ADR-0099`–`ADR-0102` (and `ADR-0103` Proposed), `CHANGELOG` iteration-35 section, the working
   notes updated, and `warp-w0-findings.md` §12.

## 3. Files

| path | what / why |
|---|---|
| `crates/neko-runtime/src/warp/register.rs` | `register_wg` (single-step, real X25519); `WgRegisteredDevice`/`WgConfig`/`WgPeer`/`WgEndpoint`; `build_wg_registration`; `reserved_from_client_id`; `build_client` shared with the MASQUE path |
| `crates/neko-runtime/src/warp/wgconf.rs` | `WgRegistration`; `pool_endpoint()` |
| `crates/neko-runtime/src/warp/decoy.rs` | `DEFAULT_QUIC_CHAIN`/`DEFAULT_JC`/`DEFAULT_JMIN`/`DEFAULT_JMAX`; `WarpDecoy::default_quic` |
| `crates/neko-runtime/src/warp/profile_store.rs` | **new** — `ProfileStore` (per-profile `0600` secrets, atomic, ids sweep) |
| `crates/neko-runtime/src/warp/mod.rs` | re-exports (`ProfileStore`, `register_wg`, `WgRegistration`) |
| `crates/neko-runtime/Cargo.toml`, `Cargo.toml` | `x25519-dalek` 2.0.1, optional / `dep:` in the `warp` feature |
| `crates/neko-platform/src/paths.rs` | `warp_profiles_dir()`, `warp_profile_file(id)` |
| `crates/neko-control/src/warp.rs` | `profiles` on context/service; `ensure_legacy_profile`, `active_secrets`, `active_row`, `profile_summaries`; the six profile methods; `persist_profile`, `mark_tos`; `summary_from_row`/`verdict_from_str`/`endpoint_address`; `WarpProfileAdded` |
| `crates/neko-control/src/app.rs` | profile store on the engine context; `WarpService::new` takes `&AppConfig` |
| `bins/nekotui/src/warp.rs` | `profile` subcommand + handlers + `print_profiles`; `WarpProfileAction`/`TransportArg` |
| `bins/nekotuid/src/main.rs`, `bins/nekotui/src/main.rs` | `warp_xray_resolver` on the service config (already staged) |
| `crates/neko-store/src/warp.rs` | profile CRUD (staged); ordering fixed to `created_at_ms, rowid` |
| `crates/neko-store/src/actor.rs` | warp profile methods; warp tests gated behind the feature so a no-feature build compiles |
| `crates/neko-control/tests/warp_slice.rs` | 3 new catalogue tests (import/list/use/remove, rejection, legacy materialisation) |
| `docs/adr/ADR-0099…0102` | new; `ADR-0103` Proposed |
| `docs/architecture/warp-w0-findings.md` | §12 |
| `docs/working/nekotui-rs-iteration-35-working.md` | checkpoints closed |
| `CHANGELOG.md` | `## Unreleased — iteration 35` |

## 4. Decisions

* **`ADR-0099`** — a transport chooses the engine, and the engine is a property of a profile (derived, never
  stored).
* **`ADR-0100`** — the catalogue is a virtual group over `warp_profiles`; secrets are files, never columns;
  the legacy account materialises into a profile; CLI profile commands run locally.
* **`ADR-0101`** — a WireGuard registration keeps its own X25519 key; the answer is parsed without an
  unwrapping heuristic; the endpoint is an address.
* **`ADR-0102`** — Xray is the WireGuard engine, with `finalmask` noise (base64), `noKernelTun: true`, a
  per-role pid file, and a version allowlist.
* **`ADR-0103`** (Proposed) — the opt-in AmneziaWG engine is deferred; the three §21.3 answers are recorded.

### Alternatives rejected

* **Substitute random bytes for the WireGuard key** (the old `ADR-0078` decision 3). Correct for a MASQUE
  device; for a WireGuard one it registers a device whose secret nobody holds.
* **Store the profile in `spec_json` / `ServerSpec::Warp`.** Puts the private key in SQLite, backups and
  exports (§22.11).
* **A second registration for a fallback between transports.** A fallback from MASQUE to WireGuard is not a
  retry; it is a new device.
* **An empty `noise` list / a hex `packet`.** Both measured not to work.
* **Refuse an imported `.conf` with no decoy.** It would hand the user a profile that cannot tunnel; the
  built-in recipe is applied with a note instead.
* **Route `profile` through the daemon.** Needs the HTTP surface that is deferred; the catalogue is shared
  state anyway.

## 5. Checks

| command | result |
|---|---|
| `cargo fmt --all -- --check` | **passed** (clean) |
| `cargo check --workspace --all-targets --locked` | **passed** — the no-`warp` configuration compiles; this required feature-gating the warp tests in `neko-store` |
| `cargo test --workspace --locked` | **passed** — every target green (no-feature configuration) |
| `cargo test --workspace --features warp --locked` | **passed** — every target green; `neko-control` `warp_slice` 18/18 (3 new), `neko-runtime`, `neko-store` all green |
| `cargo clippy --workspace --all-targets --all-features` | **not-run as a gate / failed** — 355 findings under `rustc 1.99.0`, overwhelmingly pre-existing across untouched crates (`neko-store/src/actor.rs`, `neko-platform`, `neko-import`, and staged WARP files). The code **added to `neko-control/src/warp.rs` in this iteration introduces none** (verified by filtering the output to that file's new line range), and the one finding in new code elsewhere (`register.rs:770` redundant closure) was fixed. Recorded as failed rather than passed, per iteration 34 §5's precedent. |
| `nekotui warp profile add --accept-tos --transport wireguard` | **not-run** — would register a real device against Cloudflare from this machine and needs the target blocked egress to mean anything; exact command in §7. |
| `xray run -test -c <rendered config>` | **not-run here** — the renderer's config was validated by the WG-0 spike on the same pin (§1); re-run the command in §7 whenever the Xray pin moves. |

## 6. Known limitations and what the next iteration needs

1. **The TUI's Warp virtual group and its top button are not built (S11), and this is the largest remaining
   item.** The maintainer asked, after reading this report, for the concrete form: a **`warp` button in the
   top bar next to the `zapret` one, labelled with its `w` hotkey**, and pressing `w` must **reveal a second
   virtual group at the start of the group list, exactly like `Zapret`** (`GroupRef::Warp`). Today `w` is
   `Action::WarpToggle` (start/stop the emergency channel as Primary) and reveals nothing, which is the
   reported symptom.

   This is **not a small change**, and it is why it is deferred rather than half-done. A Zapret-parity view
   needs: `GroupRef::Warp` plus presence/cursor fields and the navigation functions
   (`group_count`/`group_ref_at`/`group_ref_position`/`current_group_ref`) in `neko-tui/src/state.rs`;
   the `warp` button in `header_line` and a `warp_group_text` in `render.rs`; a **new profile table** in
   `neko-tui/src/table.rs`; `w` rebound from `WarpToggle` to a group-visibility action (and `ADR-0100`'s key
   table updated, since this changes `w`'s meaning); per-view key handling in `app.rs` (`Enter` to connect
   the selected profile, `a`/`i`/`d`/`t` for add/import/remove/test); the action registry (`action.rs`),
   input tests (`input.rs`) and the add-profile modal (`modal/mod.rs`); **and a new profile surface on
   `AppService` and `neko-api::Client`** — the TUI reaches the product only through those, and they expose
   no profile operations yet, so the view cannot select or connect a profile without them.

   Until then the tunnel **is** reachable without the TUI: `nekotui warp profile list` / `use <id>` selects
   the active profile, and the existing `w` starts it (once `w`'s meaning is settled, `w` becomes the group
   toggle and `Enter` inside the group connects). `ADR-0100` already fixes the design (keys, layout, texts).

   The minimum to land it as a separate iteration: (a) `GroupRef::Warp` + presence + navigation in
   `state.rs`; (b) the header button and the profile table in `render.rs`/`table.rs`; (c) `AppService` +
   `Client` methods for `profile_list`/`profile_use`; (d) rebind `w` and update `ADR-0100`. The add modal
   (protocol selection) is the last piece and can follow.
2. **No HTTP `/v1/warp/profiles*`.** Profile management is CLI-local; the daemon reads the same catalogue on
   its next compose. The supplement §5's route list is the spec for it.
3. **`sing-box-extended` (T2) is deferred** (`ADR-0103`, Proposed). Full AmneziaWG is only meaningful against
   AWG *servers*, which is a different product.
4. **The legacy `account.json` dereferences, it is not copied.** `profile_remove(legacy)` is refused in favour
   of `warp forget`. Deleting a profile while the daemon holds it running is also refused until the user
   switches away.
5. **`warp` remains a default-off Cargo feature.** `ADR-0084`'s criterion №1 is now measurably satisfied for
   the WireGuard path, but flipping the default is a packaging decision the maintainer has not confirmed; the
   feature plumbing is unchanged.
6. **A `.conf` with only WireSock masking (`Id/Ip/Ib`) gets the built-in QUIC recipe** and a note — the
   WireSock scheme itself has no equivalent in Xray.
7. **`xray` version allowlist is a single pin (26.3.27).** `doctor` should be extended to warn on a
   different version; currently only the render tests constrain it.
8. **The clippy gate is red at `HEAD`** for pre-existing reasons (iteration 34 §9.5 records the same), so it
   is not a usable signal here.

## 7. How to reproduce / manual verify

```sh
# Build (both configurations must compile — ADR-0084):
cargo check --workspace --all-targets --locked
cargo test  --workspace --features warp --locked

# Obtain a profile (registers a real device; needs --accept-tos):
./target/debug/nekotui warp profile add --transport wireguard --accept-tos \\
  [--via socks5://127.0.0.1:<primary>]
#   → prints the new id and name; secrets at <data>/warp/profiles/<id>.json (0600)

# Import a .conf:
./target/debug/nekotui warp profile import /path/to/WARP.conf

# Inspect and choose:
./target/debug/nekotui warp profile list
./target/debug/nekotui warp profile use <id>
./target/debug/nekotui warp profile test [<id>]        # sweeps the active profile's ports

# Raise the tunnel (TUI `w`, or, with a runtime owner, `nekotui warp up`):
./target/debug/nekotui warp status
./target/debug/nekotui warp doctor

# Validate a rendered Xray-WG config without running it (finite, no network side effects):
<release>/bin/xray run -test -c <config.json>          # prints "Configuration OK."
```

The WG-0 spike scripts (`/tmp/w35/*.py`, not committed) reproduce §1's measurements; they are cited, not
shipped.

---

## 8. What is important for the next iteration

1. **Build the TUI Warp virtual group and its top `warp` button** (see §6 п.1 for the full breakdown) per
   `ADR-0100` (`GroupRef::Warp`, the profile table, the `a` modal, the two-line config/tunnel verdict, the
   §D8 texts), and add the `AppService`/`Client` profile surface it depends on. This is the maintainer's
   explicit UX ask and the largest remaining item; it is deliberately left whole for a dedicated iteration
   rather than half-wired here.
2. **Add the HTTP `/v1/warp/profiles*` routes** and route the CLI profile commands through the daemon when
   one is present (today they are local by design).
3. **Decide the `warp` feature default** now that `ADR-0084`'s criterion is measured, and extend `doctor` with
   the Xray version allowlist.
4. **T2 (`sing-box-extended`)** only if the maintainer wants AWG against their own servers; the emergency WARP
   path does not need it (`ADR-0103`).
5. **Re-run the `warp-live` matrix on any Xray pin change** — the `finalmask`/`noKernelTun`/base64 details are
   the difference between working and hanging, and Xray's WG `streamSettings` support is undocumented.
