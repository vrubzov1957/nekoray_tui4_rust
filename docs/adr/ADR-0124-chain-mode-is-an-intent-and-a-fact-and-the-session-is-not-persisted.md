# ADR-0124 — chain mode is an intent and a fact, and its session is not persisted

**Status:** Accepted (implemented in iteration 45)
**Date:** 2026-10-10
**Numbering:** the chain handbook reserves ADR-0124…0133 for chain decisions; this is the ADR-0124
the handbook names for `CD-01`, `CD-02`, `CD-05` and `CD-21`.
**Introduced by:** the chain implementation handbook §4.1, §4.2, §5.2 and `CD-01`–`CD-05`.

---

## Context

Chain mode is a **plan**: the user asks for it, and the runtime either manages to build it or does
not. Two facts have to be kept apart — what the user asked for, and what is actually running — or the
UI will claim a chain that no process carries (`ADR-0037`). At the same time, the plan carries two
secrets of its own: the loopback `chain-in` port and a per-session password. Both must not leak, and
neither may survive a restart:

* `CD-01` says intent is not persisted, so a restart starts with chain off (`S-K`);
* `R11` says a secret never reaches a snapshot, an API response, a `Debug` or a log.

The complication is concrete: `AppService::apply_runtime` persists the whole `DesiredRuntime` to
`runtime_state.desired_json` (`neko-store::save_runtime_desired`) before every apply. A field added
to that struct with a password in it is a field written to disk unless it is explicitly excluded.

## Decision

1. **Intent and fact are separate fields.** `DesiredRuntime.chain: Option<ChainSession>`,
   `AppliedRuntime.chain: Option<AppliedChain>`, and a secret-free `RuntimeSnapshot.chain:
   ChainSnapshot` for the UI and the API. `applied.chain.is_some()` implies `desired.chain.is_some()`
   and a live Primary; the converse does not hold (`S-A`, `S-G`).
2. **The session is materialised by the control layer, not the actor.** The handbook's §5.2 step 2
   puts the port choice in the actor. It is put in `AppService::set_chain` instead, because control
   is already the only writer of `DesiredRuntime` (`CD-16`), already owns the pre-flight (§5.1), and
   already knows the connection ports the window must avoid. The actor treats `desired.chain` as
   read-only input. The observable behaviour is unchanged: intent still lives only in
   `DesiredRuntime`, nothing is written to disk, and the port is fixed for the session's life.
3. **`DesiredRuntime.chain` is `#[serde(skip)]`.** It exists in memory for the session's life and
   never reaches the store or the snapshot. On load it is `None`, which is exactly `S-K`.
4. **The password is a `SecretString` end to end.** `ChainSession` holds it, and `ChainRoute` — the
   compiler's twin of the session — holds a clone of it rather than a `String`, so `CompileInput`'s
   derived `Debug` prints `<redacted>` and no `tracing` call can leak it by accident. `neko-runtime`
   generates 32 bytes from the OS-seeded CSPRNG, standard base64.
5. **The port and password are fixed for the life of the intent** (`CD-05`): every later apply
   carries the same `ChainSession` rather than rebuilding one. A chain-off apply drops it.

## Consequences

- A restart starts with chain off, with no migration and no cleanup path — the field was never
  written anywhere. The cost is that the session cannot be restored, which is the point.
- Two fields plus a snapshot instead of one, which is the price of not lying about what is running.
- Because the session is generated in control, the runtime crate owns the CSPRNG and the port probe,
  and control owns the decision. A test of the pre-flight needs no process; a test of the compiler
  needs no session.
- The `epoch` is produced by the actor (it is a property of the Primary slot's starts) but is not yet
  consumed; the `WGx` sidecar seam is its consumer (`CD-09`).

## Alternatives rejected

- **Persist the session so a restart keeps the chain.** Contradicts `CD-01` and re-introduces the
  stale-plan problem the handbook's first decision exists to avoid. A restart is a user action; the
  user can ask for the chain again in one keystroke.
- **Keep the port and password in the actor's own state rather than in `DesiredRuntime`.** Then the
  actor, not the plan, owns the intent, and `CD-16`'s "all chain changes go through `apply`" is a
  statement about a field nothing sets. The plan is the one place both the UI and the compiler read.
- **`String` for the compiler's copy of the password.** It compiles, and it is exactly how a password
  reaches a `Debug` print the day somebody logs a `CompileInput`. The `SecretString` costs one
  `.expose()` at the two places that must write the value.
- **Let the actor choose the port and answer the session back.** That is an extra round trip through
  the command channel for information control already has, and it splits the pre-flight across two
  layers (`ADR-0130` keeps fail-closed at both layers on purpose, but the *port* is not a policy).
