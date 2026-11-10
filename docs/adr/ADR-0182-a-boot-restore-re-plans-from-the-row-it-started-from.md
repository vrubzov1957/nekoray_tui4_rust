# ADR-0182 — a boot restore re-plans from the row it started from

**Status:** Accepted (iteration 68).
**Date:** 2026-11-10
**Related:** `ADR-0163` (the auto snapshot), `ADR-0165` (the product starts the carrier, reads do
not), `docs/working/nekotui-rs-iteration-68-working.md`.

---

## Context

**The report.** With `NEKOTUI_RESTORE=full` installed as a service, the daemon in daemon mode and the
proxies connected, a Windows reboot brought nothing back. The console showed, a minute after
`backend ready (Daemon)`:

```
X the composition changed; try again
```

**Why it happened.** `run_restore`'s `T1` re-derives the plan and compares it with the one `T0`
confirmed. It re-read **`load_runtime_layer`** — the *manual* row a user saves with `f` — while the
startup restore is planned from **`load_auto_layer`**, the row the daemon's own observation loop
writes. Two different rows, two different compositions: `T0` planned one snapshot's exits and `T1`
compared them with the other's, so the comparison could only agree when both rows happened to be
identical. The message is exactly what `T1` says when the composition really changed, which is why
the failure read as a race rather than as a bug.

**Why re-reading is wrong for the auto row anyway.** The auto row is a *moving observation*: the
loop rewrites it as the runtime changes. Re-reading it during a boot restore compares "what was
running when the daemon started" with a half-observed live runtime, which is the same refusal for a
different reason.

## Decision

**`run_restore` takes the row it was planned from, and `T1` re-plans from that row for an automatic
restore.**

For the manual restore (`f`) nothing changes: the row is re-read deliberately, because a server
deleted behind the confirmation modal is the race `T1` exists to catch, and that row is the user's
own statement rather than a loop's output.

The flag is carried explicitly (`auto = expected_generation.is_none()`, the same discriminator
`begin_restore` already receives), not inferred from the operation kind at the far end.

## Consequences

* A reboot with `NEKOTUI_RESTORE=full` restores the composition the daemon observed instead of
  refusing it as changed.
* The manual path keeps its protection; the auto path still re-reads the **facts** (the servers, the
  profile, the ports), so a composition that genuinely cannot be restored is refused by the plan,
  not by a stale-row comparison.
* A regression test for the auto path needs the in-crate transaction, because `restore_auto_layer`
  is crate-private and the integration suite only reaches the public `restore_layer`.
  `auto_restore_re_plans_from_the_auto_snapshot` (`layer.rs`) therefore drives the real service and
  compares an auto row with a deliberately different manual row; with the old `T1` it fails with
  `StaleRevision: the snapshot's composition changed after the confirmation`, which is the reported
  symptom.
