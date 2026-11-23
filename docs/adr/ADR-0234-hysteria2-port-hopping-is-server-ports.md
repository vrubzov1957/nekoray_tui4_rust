# ADR-0234 — Hysteria port hopping is `server_ports`, in the engine's `start:end` form

**Status:** Accepted (iteration 88).
**Date:** 2026-11-23
**Related:** `ADR-0230` (stock sing-box first),
`crates/neko-import/src/protocols/uri.rs::parse_server_ports`,
`crates/neko-import/src/normalize.rs::normalize_server_ports`.

---

## Context

Hysteria and Hysteria2 share links carry port hopping as `mport=20000-40000,46160` (sometimes
`mport=20000:40000`), with `hopinterval=30s`. Stock sing-box implements the feature but spells it
differently: `server_ports` is an array of `start:end` strings (`20000:40000`, and a single port is
a one-port range such as `46160:46160`), beside a duration string `hop_interval`.

The importer had no field for either value, so a hopping node dialled only the single
`server_port` it also carried. The connection worked on that port and lost the feature that makes a
blocked port survivable — the very reason the server published a range.

## Decision

**1. The model keeps the engine's shape.** `server_ports: Vec<String>` and
`hop_interval: Option<String>` on `Hysteria2Spec` and `HysteriaSpec`. The link's `a-b` range is
translated to `a:b` at parse time; a bare port becomes `a:a`; `:` input is accepted. Brackets and
parentheses around an entry are trimmed.

**2. The normalizer validates rather than guesses.** Zero, reversed ranges and non-numeric entries
are refused with a message naming the entry. A hop interval that is only digits gains the `s` suffix;
an unparseable one is dropped with `warn_hysteria_hop_interval` so the engine default applies. A
range enumerating more than 8,192 ports is accepted and warned about
(`warn_hysteria_wide_port_range`): it is valid, and the cost is memory per outbound.

**3. Stock sing-box renders both fields.** The outbound writes `server_ports` when non-empty and
`hop_interval` when present, for Hysteria v1 and Hysteria2. Xray has no equivalent in its typed
Hysteria outbound, so a hopping Hysteria2 node stays on sing-box wherever the rest of the node
allows it (`ADR-0230`).

## Consequences

- A hopping node keeps every port the server published instead of silently using one.
- The canonical URI and the dedupe key include the range in the engine's form, so two ranges are no
  longer one row.
- An over-wide range is the user's choice, visible in the details pane and the import warning,
  rather than a refusal of a link the engine accepts.
- The range syntax is validated once at import; the renderers do not re-parse it.

## Alternatives considered

- **Keep `mport` as an opaque string.** The engines would need a parser at start time, and the
  canonical URI would carry a provider spelling rather than the model's.
- **Expand every range into individual ports.** A 20,000-port range becomes 20,000 array entries and
  the engine allocates per entry; the range form exists for this reason.
- **Refuse ranges above the warning threshold.** A long range is valid and may be the only working
  port block on a censored network; a warning preserves the choice.
- **Render `server_ports` for Xray too.** Xray's Hysteria outbound has no such field, and writing an
  unknown key is a config the engine rejects.
