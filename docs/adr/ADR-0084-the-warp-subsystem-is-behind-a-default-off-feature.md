# ADR-0084 — the WARP subsystem is behind a default-off `warp` feature

**Status:** Accepted
**Date:** 2026-10-06

> **Superseded by [`ADR-0135`](ADR-0135-warp-is-an-ordinary-group-a-config-modal-and-a-visibility-toggle.md) (consolidation, iteration 46).** The "subsystem behind a build feature" framing is the one the product abandoned: WARP is an ordinary group, not a subsystem, and needs no build-time switch. The `warp` Cargo feature still exists in eight manifests as a leftover (`ADR-0135`, "Остатки"); its removal is a code pass, not this record. The file is kept as dated history.

**Amends:** nothing in the handbook's §22 list; it is the ADR §22.23 requires for a new architectural
axis (a build-time switch). It **defers to** §22.19 (the WARP port is computed, not configured) and
§22.11 (the secrets rule) rather than relaxing either.
**Introduced by:** iteration 28, from the live measurement recorded in
`docs/architecture/warp-w0-findings.md` §10–11.
**Rules invoked:** §22.23 (a new architectural axis needs this ADR), §22.19 (the port is computed),
§22.11 (secrets), §22.15 (the one WARP line in `coordinator.rs`), §22.24 (a step ends with its pass
criterion), §22.26 (the unverified stays marked).

> **Amended by `ADR-0105` (iteration 36).** The default decided below is **flipped**: `warp` is now on
> by default in all eight manifests that carry it. The authorisation is this ADR's own **removal
> criterion 1** — a transport that passes on the measured network now exists (WireGuard through Xray,
> `ADR-0102`) — so this is that criterion being discharged rather than the decision being reversed.
> The boundary described here, the three pieces of unconditional plumbing, and the `dep:p256` form all
> stand unchanged. `ADR-0105` also records the finding that forced it: no build path ever passed
> `--features warp`, so the flag was not protecting the product from a half-build, it was guaranteeing
> a build with no WARP in it at all.

---

## Context

`W-0`…`W-4` built the subsystem: the account file, the registration protocol, the sidecar, the probe,
the `warp_state` row, the eight API routes, the `nekotui warp` CLI and the TUI's `w`/`W`. `W-5` — the
three-platform acceptance — is still not run.

The live measurement that `ADR-0083` was written from produced a second, unwelcome result. Measured
from the target network with the pinned engine: registration through `api.devices.cloudflare.com`
**succeeds**, the sidecar starts and listens, `h2` reaches `Connected to MASQUE server`, and then the
MASQUE stream is dropped (`read tcp …->162.159.198.2:443: read: operation timed out`); `h3` never
connects; a sweep of the upstream connect ports (`2408`, `500`, `1701`, `4500`, `8443` × h3/h2) gave
`warp=on` nowhere.

That is the shape of the problem, and it is not a bug: **WARP is a tunnel to Cloudflare, and
Cloudflare's WARP endpoint is itself blocked on the network where the emergency channel would be
needed.** The channel cannot carry traffic out of a network whose egress is blocked, because the
tunnel's own egress is the thing that is blocked. No work on this side changes it — `h2` reaching
`Connected` is evidence that the client half is correct, and the failure is one hop past the point
where the product has any influence.

So the subsystem is finished, tested, and — on the network it was measured on — unable to do the one
job it was built for. Shipping it unconditionally means every build carries a `w` key, a header
indicator, a modal, eight routes and a `warp_state` row that, on that network, can only ever answer
`WarpUnreachable`.

## The decision

**The subsystem is behind a Cargo feature, `warp`, which is off by default in every crate and binary
that carries it.**

The boundary has two halves, and the second is the one that is easy to get wrong.

### What the feature gates — the subsystem

* **`neko-domain`** — `pub mod warp` and its re-export, the four `ErrorCode::Warp*` variants
  (`WarpNotRegistered`, `WarpTosRequired`, `WarpEngineUnavailable`, `WarpUnreachable`), the
  `Event::WarpStateChanged` variant, and the three `OperationKind::Warp*` variants (`WarpSetup`,
  `WarpApply`, `WarpTest`).
* **`neko-store`** — the `warp` module, its five `DbMsg` variants and the five `DbHandle` methods that
  carry them (`load_warp_state`, `save_warp_state`, `clear_warp_state`, `warp_row_survives`,
  `warp_ensure_row`).
* **`neko-runtime`** — `pub mod warp`, the one WARP line in `coordinator.rs` (§22.15) and
  `RuntimeManager::spawn`'s `warp` parameter.
* **`neko-control`** — `pub mod warp` and its re-exports, the `WarpEngineHandle` field of `Inner`, the
  actor spawn in `AppService::new`, `spawn_warp_event_bridge`, the eight `warp_*` methods and the
  `impl PrimarySwitch for AppService`.
* **`neko-api`** — the eight `/v1/warp*` route constants, the two request types, the router's eight
  registrations, the eight handlers and the eight client methods.
* **`neko-tui`** — `Action::WarpToggle`/`WarpWindow`, the two registry rows, the `w`/`W`/`ц`/`Ц`
  mapping, the `W` modal arm, the header indicator, `UiState::warp` and its three methods, the
  `warp_notice`/`warp_window_body` helpers, the two `Action` arms, the `Event::WarpStateChanged` arm.
* **`bins/*`** — the `nekotui warp` subcommand and its module, and both binaries' `usque` resolution.

### What it does not gate — the plumbing the unconditional code is written against

Three things, each for its own reason.

* **`neko_platform::AppPaths`' WARP helpers** (`warp_data_dir`, `warp_account_file`, `warp_runtime_dir`,
  `warp_sidecar_config_file`, `warp_run_pid_file`, `warp_sidecar_log_file`). Path arithmetic on a root
  the crate already computes. Gating them would make `AppPaths` a type whose *fields* depend on a
  feature, for no gain.
* **`neko_domain::ports::warp_port` and `MAX_BASE_PORT`** (§22.19). This is the one that matters.
  `warp_port(base) = base + AUX_SLOTS + 1`, and `MAX_BASE_PORT` is *derived* from it, so the constant
  decides the size of the reserved block above the AUX pool. Gating it would make **the size of a port
  block depend on a build feature**: the same base port would reserve a different AUX range in two
  builds of the same product, and a port reserved by one build would be handed out by the other. The
  reserved slot is a property of the *address space*, not of whether this binary can use it.
* **Migration `0012_warp_state.sql`.** A database's schema must not depend on which features a binary
  was built with. The same `nekotui.db` is opened by an embedded TUI, by a daemon and by a one-shot
  `nekotui zapret` command, and those three are not required to be built the same way. The row is inert
  without the feature — `warp_state` holds no secret (§22.11) and nothing reads it — so an
  unconditional migration costs one empty table and buys a schema that cannot fork.

### One dependency becomes optional

`p256` is used in the workspace by `warp::register` alone, so the feature takes it with `dep:p256`:
the default `neko-runtime` graph loses **16 crates** (measured: `elliptic-curve`, `primeorder`,
`crypto-bigint`, `rfc6979`, `sec1`, `spki`, `ecdsa`, `der`, `pkcs8`, `signature`, `group`, `ff`,
`base16ct`, `const-oid`, `hmac`, `p256`).

`base64` and `url` stay unconditional even though only `warp` uses them *in that crate*: `neko-import`
and `neko-platform` require both unconditionally and every binary links them, so `optional = true`
there would change the feature plumbing without removing a single crate from the build. The `dep:`
form is used rather than an implicit feature name, which also stops `p256` from becoming a feature that
switches the dependency on *without* the subsystem.

## Consequences

* **A default build has no WARP surface at all.** `nekotui --help` has no `warp` subcommand, the footer
  and the help screen have no `w`/`W`, `nekotui doctor` prints no `warp:` line, and the header draws no
  indicator. That is the point: the feature hides the *subsystem*, not merely its effect.
* **`BINDINGS` gains a join point, `bindings()`.** The hotkey registry is an array literal, and an
  attribute on an array element is not something rustc accepts — so the two gated rows live in
  `WARP_BINDINGS` (an empty slice without the feature) and `action::bindings()` chains the two. Every
  reader goes through the function: help, the footer, the modal hint line and the tests that pin them.
  That is what keeps the registry's "single source for input, help and footer" property true in both
  configurations. `BINDINGS` itself stays public and stays the unconditional half.
* **Both configurations are gates.** `just verify-fast` runs `cargo test --workspace --locked` and then
  `cargo test --workspace --locked --features warp`; CI's existing `--all-features` already covers the
  second. `just warp-check` and `just warp-live` gained `--features warp` — without it the name filter
  matches nothing and the recipe would report success after running zero tests, which is the failure
  mode a feature flag introduces into test recipes.
* **The release archive still carries `bin/usque`.** `just upstreams` fetches it regardless of the Rust
  feature, because it is the engine meant to end up inside the bundle (§22.20, `ADR-0078`). A release
  built without `--features warp` therefore ships an engine nothing in the binary can start. Recorded
  as a known limitation rather than fixed here: the packaging decision belongs with the release recipe,
  and the removal criteria below decide which way it goes.
* **`W-5` is still not run.** Nothing in this ADR is evidence that the subsystem works on macOS or
  Windows. §22.26 applies and the step stays open.

## Removal criteria

The flag is not a hiding place, and it is not permanent. It comes off when **either** holds:

1. **There is a network where WARP passes and the channel is wanted.** The subsystem is a feature of
   the product again, the default flips to on, and `warp-check`/`warp-live` lose the flag. The
   measurement that justifies this is the one `just warp-live` takes and `warp-w0-findings.md` records,
   and it has to come from the network the product is meant to serve.

   > **Discharged by `ADR-0105` (iteration 36).** Iteration 35 measured WireGuard through Xray passing
   > on the measured network (`warp-w0-findings.md` §12), and the default was flipped to on. The two
   > recipes **keep** their `--features warp` rather than losing it as this criterion anticipated:
   > with the default on the flag is a no-op, and if the default is ever flipped back it is the
   > difference between testing the subsystem and reporting success after running zero tests.
2. **The subsystem is deleted.** If the channel is judged not worth carrying, the modules, the routes,
   the keys and the migration's *use* go together — which is exactly what the flag makes mechanical,
   and is the second reason it exists.

Until one of those happens the flag is the honest representation of what is known: the subsystem is
complete, and its usefulness on the measured network is not.

## Alternatives considered

* **Ship it unconditionally and document the limitation.** Rejected: it puts a `w` key, a header
  segment and eight routes in front of every user for a channel that cannot carry traffic on the
  network it was built for. A documented non-function is still a non-function.
* **Delete the subsystem.** Rejected for now, and not because of sunk cost: the failure is a property
  of *one network*, and this code is the only thing that lets the question be re-asked cheaply.
  Deleting it would also delete `warp-live`, which is the apparatus that answers whether the network
  changed.
* **Gate at the binary only** (a `warp` feature declared by `bins/*` alone). Rejected: Cargo features
  are additive and per-crate, so a `bins`-only flag still compiles the whole subsystem into the
  libraries and hides the CLI and nothing else.
* **Make the WARP port conditional.** Rejected, see above. This is the alternative that looks tidiest
  and is the most damaging.
* **Gate the migration.** Rejected: a schema that depends on build features is a schema that forks, and
  the three binaries that open one database are not required to be built the same way.
