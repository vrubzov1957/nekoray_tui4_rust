# ADR-0207 — One WARP engine, and it is the Xray the bundle already ships

**Status:** Accepted (iteration 76).
**Date:** 2026-11-19
**Related:** `ADR-0203` (MASQUE rides the Xray sidecar, and `usque` becomes a one-release rollback),
`ADR-0099` (a transport chooses the engine), `ADR-0078` (the measured account contract),
`ADR-0117` (the profile catalogue is retired after the one-shot fold), `ADR-0015` (a released
product does not search `PATH` for a binary whose digest it did not pin), `ADR-0083` (the variant
table), `ADR-0084` (the subsystem behind a default-on feature).

---

## Context

`ADR-0203` moved MASQUE to the Xray sidecar and kept the previous engine for **exactly one release**
as a rollback. That release shipped as `0.1.74`, and iteration 75 followed it. The rollback was a
configuration switch, not stored state:

- `WarpEngineKind::Usque`, a renderer that wrote `config.json` for a different binary, and a resolver
  that searched for it (`UsqueResolver`, `NEKOTUI_USQUE`);
- `AppConfig::usque_path` and `AppConfig::warp_masque_engine`, both `#[deprecated]`;
- a control-layer dispatch that picked a binary per transport and a coordinator slot that kept the
  second engine out of the TUN rule;
- `xtask usque`, `upstream/usque.toml`, `just usque`, and a `bin/usque` that four packaging scripts
  fetched, required, installed and exported;
- a migration (`0023`) whose CHECK accepted `engine IN ('xray', 'usque')` for the transitional flag.

Every one of those existed to make a downgrade possible. The product has since run entirely on Xray:
`ADR-0203` measured both transports through it, the chain support table no longer produces
`ChainBlock::Mu`, and the one engine is already in the release archive because WireGuard needs it.
Keeping the second engine now costs a second resolver, a second binary path, a second set of failure
messages and a packaging requirement — for a renderer no build selects unless a user wrote a setting
that only this release understands.

The deadline the rollback was given has passed. The maintainer asked for `usque` to leave the product
completely: code, acquisition, packaging, scripts and notices.

## Decision

**1. `WarpEngineKind` keeps one variant, `Xray`.** The type stays rather than being deleted with the
variant: `"xray"` is the stored spelling in `warp_profiles.engine`, in incident records and in DTOs,
and the type is where that spelling lives. `Usque` and `requires_transport_flag` are removed. The
value `"xray"` is what every row says after migration `0024`.

**2. The renderer, the binary and every way of finding it are gone.** `warp::spec` keeps the type
both renderers returned and the dispatch between `xray_wg` and `xray_masque`; `render_for` loses its
engine argument, because the answer is no longer a parameter. `UsqueResolver`, `UsqueInfo`,
`BinaryInfo`, `NEKOTUI_USQUE`, `xtask usque`, `upstream/usque.toml` and the `just usque` recipe are
deleted. `AppConfig::usque_path` and `AppConfig::warp_masque_engine` are removed from the struct
without `deny_unknown_fields`, so a configuration file written by `0.1.74` **still loads**; the two
keys are silently ignored. That is deliberate: refusing to start over a key that describes a removed
rollback would punish exactly the users who tried it.

**3. `AccountStore` and the ten-field wire shape stay — as legacy input.** `account.json` is read by
the one-shot fold that turns a pre-iteration-39 installation into ordinary rows, and `MasqueAccount`
is what `xray_masque::render` renders. Nothing writes the file for an engine to read any more. The
module docs and the field comments say that, because "the file `usque` reads" became false the moment
the engine did.

**4. Migration `0024` converts the stored engine instead of deleting the row.** A
`warp_profiles.engine = 'usque'` row's secrets are an ordinary MASQUE account — the same ten fields
the Xray `masque` outbound renders — so the engine that consumed them changed, not the registration.
`0024` rebuilds the table (SQLite cannot alter a CHECK) with `engine = 'xray'` only and copies
`'usque'` as `'xray'`; every column and all four indexes survive. Like `0023`, it runs **only when the
table exists**: a machine that has already folded has no catalogue, which is the finished state, and
the version is recorded either way. Migration `0023` and its test data keep the old spelling, because
they describe the schema at v23; `0024` supersedes them and history is not rewritten.

**5. Packaging requires one engine fewer, and the emergency-channel argument still holds.** The
release bundle already carried Xray for WireGuard; it is now also the MASQUE engine, so `bin/usque`
is removed from `xtask package`, `archive-release.py`, `verify-release-bundle.py`, both installers,
both run scripts, the launchers and the bundle smokes. `just upstreams` is `sing-box xray`. No
replacement download is added: WARP remains an emergency channel that needs no network at the moment
it is needed, because the binary was already there for another transport.

**6. The absence is asserted, not assumed.** `scripts/verify-static.py` fails if `upstream/usque.toml`
exists, if `usque` appears in the fetch, archive, install or run scripts, or if the coordinator names
a WARP engine of its own. A leftover reference is what a rename hides: a binary would still be fetched
and required by a build with nothing able to start it.

## Consequences

- A `0.1.74` or `0.1.75` installation upgrades in place: the schema step converts `usque` rows, and
  a `config-v1.json` carrying the two removed settings loads unchanged.
- A machine that deliberately set `warp_masque_engine = "usque"` now runs MASQUE on Xray. That is a
  behaviour change, and it is the point of the iteration: the rollback was announced for one release.
- The product carries one WARP engine, one resolver and one set of "engine unavailable" messages.
  `doctor` and `warp status` report Xray for both transports; `masque_engine_kind` stays in the DTO
  as `"xray"` so an older reader keeps reading a shape it knows.
- The variant table is unchanged: `h3` and `h2` are still two attempts of a MASQUE profile, because
  a transport is a property of the rendering and both are rendered by Xray.
- `docs/architecture/` notes and iteration reports that describe the old engine remain as history.
  The ADRs that made it a contract are marked superseded below.

## What this supersedes

- **`ADR-0078`** — its account contract remains true (ten measured fields, our own registration), but
  the part that said the file exists so `usque` can read it is superseded: the file is legacy fold
  input and Xray renders the account. Marked superseded where the engine contract is concerned.
- **`ADR-0099`** — "a transport chooses the engine" was true while there were two binaries. Both
  transports now choose Xray, and the engine is no longer a per-profile property. Superseded by
  `ADR-0203` (the move) and this record (the removal).
- **`ADR-0203` decision 5** — the one-release rollback it defined is completed by this record.
