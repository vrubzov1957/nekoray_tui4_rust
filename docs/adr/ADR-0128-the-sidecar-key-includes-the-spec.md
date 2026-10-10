# ADR-0128 — a running WARP sidecar is reused only for the spec it was started from

**Status:** Accepted (implemented in iteration 43)
**Date:** 2026-10-10
**Amends:** `ADR-0118` (the port is chosen per start) and `ADR-0082` (one sidecar per node). Neither
is reversed: the port still does not enter the identity of a sidecar.
**Introduced by:** iteration 43, the chain handbook's `P0.3` and `CD-24`.
**Rules invoked:** §22.18 (a reused process must be the one the plan describes).

---

## Context

`WarpEngineHandle::up_spec` returned the port of a live sidecar under the same node key without
comparing anything. The key is the node id. So a node whose secrets, decoy or endpoint changed kept
serving through the old process, with the old configuration, until the application restarted.

A changed spec reaches the actor under an unchanged node id whenever the stored row changes, and
the reuse check never looked at that change. The code path that makes such a change is not
exercised by any test in the repository, so this is recorded as a code-level defect, not as a
reproduced user report.

## Decision

1. The identity of a sidecar's spec is the SHA-256 of its serialised `WarpSecrets`: the WireGuard
   or MASQUE account, the decoy recipe and the endpoint.
2. The port is **not** part of the digest. The port is chosen by the operating system on every start
   (`ADR-0118`), so including it would restart every sidecar on every start and would make the
   digest describe the wrong thing.
3. A live process is reused only when its recorded digest equals the wanted one. An empty digest
   matches nothing, so a serialisation failure can only restart a sidecar, never keep a stale one.
4. The digest lives in memory only. It is not logged and not stored. The secrets it summarises
   stay where they already are.
5. This intentionally changes the ordinary WARP path: a changed spec now restarts the sidecar, which
   was the bug.

## Consequences

- A WireGuard node whose decoy is edited is restarted on its next connect, and the restart is logged
  at `info` with the node id only.
- The digest covers `WarpSecrets` as a whole. A field added there joins the digest automatically.
  That is intended and is the reason serialisation is used rather than a hand-written field list.
- Chain mode will extend the spec with the session's `chain-hop` port and password (`CD-09`,
  `CD-24`). That is a later change to the same digest function, not a new mechanism.

## Alternatives rejected

- **Compare the fields one by one.** Would need a second list to keep in step with `WarpSecrets`.
- **Include the port.** Would restart every sidecar on every start, which is what `ADR-0118`
  removed.
- **Restart on any connect.** Would drop a working tunnel on every `Enter`, which `up_spec`'s
  "already up is a no-op" contract forbids.
