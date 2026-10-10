# ADR-0100 — the WARP catalogue is a virtual group over `warp_profiles`

**Status:** Accepted
**Date:** 2026-10-08

> **Superseded by [`ADR-0135`](ADR-0135-warp-is-an-ordinary-group-a-config-modal-and-a-visibility-toggle.md) (consolidation, iteration 46).** The catalogue (`warp_profiles`), the per-profile secret files and the virtual `GroupRef::Warp` are all gone; a profile is now an ordinary self-contained `servers` row in an ordinary `Manual` group (`ADR-0117`). The current model is in `ADR-0135`; the file is kept as dated history.

**Introduced by:** iteration 35. The user asked for a dedicated virtual group for WARP configs, «по аналогии
с zapret группой», with a modal that adds a profile (choose the protocol) and separates the verdict of the
*config* from the verdict of the *tunnel*.
**Rules invoked:** `ADR-0036` (the zapret virtual group), `ADR-0062` (a storage partition is not a group the
user manages), `ADR-0080` (the WARP sidecar and its one row), §22.11–§22.13 (no WARP secret in SQLite, a
backup, an export, an event or an API response), §22.13 (no `ServerSpec::Warp`, no coordinator slot).

---

## Context

The legacy model had one file (`account.json`) and one SOCKS row in an ordinary group named `WARP`. The
catalogue wants many profiles, each with a verdict, an endpoint and a decoy — none of which fits a `servers`
row, and all of which the user must be able to choose between.

Two proposals were rejected before this decision:

* **Store the profile in `spec_json` as `ServerSpec::Warp`.** That would put the private key in a SQLite
  column and therefore in backups and exports (§22.11).
* **Put the engine in an AUX slot of the coordinator.** The AUX plane is one official sing-box with a fixed
  set of listeners; WARP is a per-profile sidecar (`ADR-0080`).

## Decision

1. **`GroupRef::Warp`** is a virtual group, like `GroupRef::Zapret` (`ADR-0036`): derived in the navigation
   order (`[Zapret, Warp] + groups`), not stored.
   > **Amended by `ADR-0104` decision 2 (iteration 36).** This decision said "present unconditionally". It is
   > not: the group is *revealed* by `w`, and presence is the TUI-local `warp_group_shown`. The reason is the
   > difference between the two groups' predicates — the `Zapret` entry's is derived from the plane's
   > liveness, which the TUI can read, while "the user wants this group in the bar" is not a fact about the
   > machine. The derived order and the absence of a stored row are unchanged.

   > **Superseded by `ADR-0112` (iteration 38).** `GroupRef::Warp` is **deleted**: the group is the ordinary
   > `Manual` group named `WARP` (decision 4 below), holding ordinary `servers` rows, one per profile. The
   > walk has one virtual entry — `Zapret` — and always did. What survives of this decision is the *reason*
   > it gave for preferring a derived entry over a stored row, and the `Zapret` entry is where it is still
   > applied. Decisions 2, 3, 5, 6 and 7 stand unchanged.
2. **`warp_profiles`** holds the non-secret mirror of each profile. `0015_warp_profiles.sql` carries
   `id`, `name`, `source`, `transport`, `engine` (with a `CHECK` binding it to the transport), `endpoint`,
   `decoy` (a *label*), `has_client_id`, `third_party_key`, `created_at_ms`, `last_ok_at_ms`,
   `last_ok_variant`, `verdict`, `is_active`, `updated_at`. Listing is oldest-first with ties broken by
   insertion order.

   > **Extended by `ADR-0112` (iteration 38).** `0016_warp_profile_rows.sql` adds `server_id` (the node the
   > profile publishes as) and `sidecar_slot` (its place in the sixteen-port WARP block), both by
   > `ALTER TABLE … ADD COLUMN`. `is_active` keeps its `UNIQUE` index: it answers "which profile a bare
   > `warp up` starts", which still has exactly one answer.
3. **Secrets are one `0600` file per profile**: `<data_dir>/warp/profiles/<id>.json`. They are never in the
   database, a backup, an export, the journal, an event or an API response. The row's `id` names the file.
4. **One hidden `servers` row per installation** in `GroupKind::Warp` (a partition, `is_user_group() == false`,
   `ADR-0062`) is the loopback SOCKS channel Primary/AUX/TUN use. `GroupKind::Warp` is **not** the catalogue;
   the catalogue is the table.

   > **Superseded by `ADR-0112` (iteration 38).** There is no hidden row and no `GroupKind::Warp` in this
   > path any more. Each profile publishes its **own** ordinary `servers` row — a `ServerSpec::Socks` on
   > `127.0.0.1:<warp_port_at(base, slot)>` — inside the ordinary `Manual` group named `WARP`. The name is
   > still the identity, which is what this decision established and what `ADR-0112` reuses.
5. **The legacy `account.json` materialises into a profile** (id `legacy-masque`, name `WARP (MASQUE)`)
   lazily, by the actor, idempotently by id. Its secrets are not copied: the row dereferences to
   `account.json`, which `usque` reads.
6. **Error codes:** add `WarpProfileNotFound` for an id that is not in the catalogue and
   `WarpProfileImportRejected` for a file that is a config but not a WARP profile.
7. **CLI:** `nekotui warp profile {add, import, list, use, remove, test}`. It runs **locally** even when a
   daemon is present: the catalogue is shared state, and no coordinator is needed to add or choose a profile.

## Consequences

* The interface can render a profile table with per-profile verdicts without any new snapshot vocabulary —
  `WarpSnapshot.profiles` is a `Vec<WarpProfileSummary>` and `active_profile_id` names the one `up` starts.
* `warp forget` still owns `account.json`; removing the legacy profile is refused in favour of `forget`.
* The HTTP surface (`/v1/warp/profiles*`) is **not** implemented in this iteration; the CLI is local. The
  TUI's dedicated profile view is likewise outstanding. Both are additive and are recorded in the iteration
  report.
  > **Discharged by `ADR-0104` (iteration 36).** Both are now implemented: the five profile routes exist, and
  > the TUI reaches them through `Client`/`AppService`. The reason this ADR gives for the CLI being local —
  > the catalogue is shared state and no coordinator is needed to add or choose a profile — still holds and is
  > why the routes are thin: they are a second way in to the same service, not a second implementation.
* `singbox_ext` remains a value the schema can hold (`CHECK(engine IN ('xray','usque'))` deliberately does
  **not** include it until `ADR-0103` lands, so a row cannot name an engine the build cannot run).
