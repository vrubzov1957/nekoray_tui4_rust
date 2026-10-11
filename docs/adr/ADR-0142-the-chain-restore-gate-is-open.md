# ADR-0142 — the chain-restore gate is open

**Status:** Accepted (iteration 51, on the owner's instruction).
**Date:** 2026-10-11
**Supersedes (in part):** `ADR-0140` decision 10, which opened the feature with both capability gates
closed — `chain_restore: false` until the `F2` finding and the `S-R12` spike, `tun_with_chain: false`
until `S-TUN`.

---

## Context

The handbook closed the chain gate for one reason: nothing had verified a chain **restored** against
live nodes. That caution produced the correct first-live-restore behaviour — a chain snapshot restored
its Primary and skipped every AUX with a named reason (`F-01`) — and the owner then asked for the chain
to restore, which is the product decision the handbook's change rule reserves for them.

Since `ADR-0140` was written, the prerequisites the gate was waiting on have stopped being missing and
started being wired and pinned:

* **The session is rebuilt, not trusted.** A `ChainSession` is `{ port, password, generation }`; the
  restore's `T5` creates a fresh one (`new_chain_session` → `create_chain_session`: a port chosen from
  the free window, a new password, the new generation). The layer never carries a secret, so there is
  nothing stale to trust — the restored chain is as good as a freshly enabled one.
* **The members are vetted by the same table chain-enable uses.** `plan_restore`'s open-gate path asks
  `neko_domain::chain_support(spec, primary_spec)` — the same table `chain_preflight` asks. A `Mu` or
  Xray-backend member is **skipped with a named reason** (`Unsupported`), a QUIC-over-QUIC member is
  kept with a warning, and a chain whose AUX set empties turns **off with a warning** (`F-10`), never a
  chain of one pretending to be a chain.
* **The sidecar prerequisite is in the transaction.** `T5½` ensures every planned WARP row's sidecar —
  the Primary un-chained (`CD-04`), an AUX on `chain_hop_for`'s hop — and `reconcile_chain_sidecars`
  re-runs the starts whose epoch the new session moved (`CD-09`, `CD-24`). This is the machinery the
  first live restore's defect (`ADR-0141` deviation 8) put in place.
* **Failure stays a rollback, not a mystery.** A chain restore that fails at `T5`/`T6`/`T7` rolls back
  through the same `RB-1`…`RB-7` path every other failure uses, and the outcome — `RolledBack` or
  `LayerPartial` — is carried by the operation's error, so the interface reports it red (`§13.7`).
* **Both values are already tested.** The domain's §16.1 tests pass the closed capability explicitly
  (`chain_snapshot_without_chain_restore_skips_all_aux`,
  `chain_snapshot_without_chain_restore_keeps_primary_and_zapret_direct`); the slice pins the open one
  (`preview_keeps_the_aux_and_the_chain_for_a_chain_layer`).

## Decision

`RESTORE_CAPS.chain_restore` is **`true`**. A saved chain snapshot restores its chain: the Primary
enters it, the AUX the chain-support table admits ride it, the session is rebuilt from scratch, and
every failure path is the transaction's own rollback.

`RESTORE_CAPS.tun_with_chain` stays **`false`** until the `S-TUN` spike: a chain layer with `tun: true`
restores the chain and skips TUN (`ChainTunDisabled`), exactly as `§8.2a` says.

`scripts/verify-static.py` pins both values, so the next change to either is a failing gate until it
has a decision record of its own.

## Consequences

* **`S-R12` is still owed.** What opened is the *capability*, not the *verification*: the first live
  chain restore on real nodes is the spike, and until it runs, the honest reading is "implemented,
  unit-verified, live-unverified" — the same status the rest of the feature carries.
* **A member the chain cannot carry is a skip, not a refusal.** `Reality`/`Mu` AUX do not lean on this
  gate at all; they were never going through a chain, and the skip names the protocol.
* **The closed-gate behaviour remains one line away** for anyone who wants it back: the domain tests
  pass the closed value explicitly, and `§8.2a`'s fail-closed rule is unchanged policy.
* The interface's partial-restore wording ("a member that dials through it is skipped with it") now
  describes the fallback rather than the norm; it stays, because it is what the user reads whenever a
  chain member is genuinely unservable.
