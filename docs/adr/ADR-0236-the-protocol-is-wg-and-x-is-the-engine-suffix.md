# ADR-0236 — `WG` and `MASQUE` are the protocols, and `x` is the engine suffix

**Status:** Accepted (iteration 88).
**Date:** 2026-11-23
**Related:** `ADR-0113` (a WARP node is the tunnel), `ADR-0117` (the row is self-contained),
`ADR-0203` (MASQUE rides the Xray sidecar), `ADR-0214` (the badge order),
`crates/neko-tui/src/table.rs::protocol_badge`.

---

## Context

The WARP node kinds were spelled `Wgx`, `Mx` and `Mu` in Rust and `wgx`/`mx`/`mu` on the wire. That
mixed three different names:

- `WG` and `MASQUE` are the **protocols** (WireGuard and MASQUE);
- `x` is the **engine suffix** the table appends to every Xray-backed node (`VLESSx`, `TROJANx`);
- `Mu` was the pre-`ADR-0203` spelling of the usque path, but the pinned build has rendered both
  MASQUE labels through Xray since that decision, so the distinction no longer names an engine.

The value therefore encoded the table's rendering, and the table had to special-case the WARP pair
to avoid printing `WGxx`. A reader of `ServerSpec::Wgx` could not tell whether the node was
WireGuard, a rendering of WireGuard, or an Xray-specific flavour.

The badge itself was already right for WG (`WGx`) and the user asked for the same shape for MASQUE:
the variant should be the protocol, and the badge should compose the suffix.

## Decision

**1. The Rust variants are `ProtocolKind::{Wg, Masque}` and
`ServerSpec::{Wg(WgWarpSpec), Masque(MasqueWarpSpec)}`.** The protocol labels are `WG` and `MASQUE`.

**2. `Mx` and `Mu` are one kind now.** Both were MASQUE through the same Xray sidecar; `Mu` only
recorded which older build wrote the row. One `Masque` variant is the truth, and the `Mu`/`Mx` split
is retired as a data distinction.

**3. The engine suffix is composed, not stored.** `protocol_badge` appends `x` for the WARP pair
because its engine is Xray by construction (the plan dials a loopback SOCKS bridge, so the stored
backend is `SingBox`). The badge for a WARP node is `WGx` or `MASQUEx`; a marked MASQUE row is
`MASQUEx!` (8 cells), still inside the 9-cell protocol column whose widest badge is `TROJANlx!`.

**4. Old spellings stay readable, forever.** `#[serde(rename = "wg", alias = "wgx")]` and
`#[serde(rename = "masque", alias = "mx", alias = "mu")]` read an older `spec_json`; `neko-store`
writes `"wg"`/`"masque"` and reads all five spellings. No migration is needed and no stored row is
rejected or lost.

**5. The display is the full name.** `ProtocolKind::Masque` renders `MASQUE`, not `M` or `Mx`. The
badge is `MASQUEx`. The abbreviation would have saved five cells the column already has, at the cost
of a label a user has to decode.

## Consequences

- The variants say what they are: protocols, with the engine chosen by the same classification every
  other node uses.
- A user who registered a MASQUE node before iteration 74 still sees their row. It now reads
  `MASQUEx` instead of `Mu`; that is the intended label change, and the underlying row is untouched.
- The serde aliases and the store's `"masque" | "mx" | "mu"` and `"wg" | "wgx"` arms are the only
  compatibility surface; both are pinned by tests and by `scripts/verify-static.py`.
- `MASQUEx` fits the existing protocol column, so no width, layout or 100k-summary change is needed.
- `ADR-0113`/`ADR-0117` prose that says "a `WGx` node" still describes the badge and stays correct;
  only the value names changed.

## Alternatives considered

- **Keep `Wgx`/`Mx`/`Mu` and document them.** It keeps a rendering artifact in the domain model and
  forces every new reader to learn the special case.
- **Rename only WG and leave `Mx`/`Mu`.** The user's report is about the same defect in the same
  family; leaving two labels for one engine preserves the ambiguity.
- **Use `M` for the protocol.** It is the shortest, but `M` alone is not a protocol name and the
  table has room for `MASQUE`; a five-cell saving is not worth a label nobody can read.
- **Keep `Mx` as the badge while the protocol is `MASQUE`.** It hides the engine suffix the product
  uses everywhere else, and the table would have to special-case WARP again.
- **Add a migration that rewrites the column.** It is unnecessary data motion: all spellings mean
  the same value, and the store reads them all.
