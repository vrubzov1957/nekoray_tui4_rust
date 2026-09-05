# ADR-0012: Runtime startup truth and interactive recovery

- Status: Accepted
- Date: 2026-09-05

## Context

The runtime model intentionally separates **Desired**, **Applied**, and **Observed** state. The
interactive TUI also separates the persisted selected server (`+`) from a live Primary connection
(`*`). Those distinctions were partially lost at startup: embedded mode performed stale-process
cleanup and then immediately re-applied the previously persisted Desired runtime. The result was a
fresh sing-box connection that looked like remembered UI state, so opening the application could
show connected markers and a green header without a new connect action in that interactive
session.

Presentation also treated `AppliedRuntime.connections` / `AppliedRuntime.slots` as sufficient proof
of liveness. During process transitions or failures this can temporarily disagree with the
supervisor's Observed process/readiness state.

## Decision

1. **Embedded interactive startup is stopped-by-default.** After crash/stale-process cleanup it does
   not re-apply persisted Desired runtime. If a stale desired record exists it is cleared while the
   profile's persisted selected server remains unchanged.
2. **Daemon startup keeps continuity semantics.** When runtime recovery is enabled, the daemon may
   re-apply a valid persisted Desired runtime after stale-process cleanup, because the daemon is the
   long-lived service owner.
3. **Visible active state requires Applied + Observed readiness.** A Primary/AUX/TUN plane is
   presented as active only when its applied slot is `Running` and the matching observed slot is
   present with `ready=true`.
4. **System proxy has an OS-observed leg.** A journal saying `enabled_by_us` is not sufficient for
   active presentation. Status re-reads the native proxy state and requires it to equal the exact
   applied snapshot. A mismatch drops ownership as externally modified. The blue header also
   requires an observed-ready Primary.
5. The system proxy may only be enabled against an observed-ready Primary. If the Primary stops
   being observed ready, the existing ownership journal rollback path restores the proxy.
6. Persisted selection remains a separate UI fact and may be shown while runtime is off.

## Consequences

- Opening embedded NekoTUI no longer silently converts remembered Desired runtime into a new live
  connection.
- `+` means selected, while `*`/`-` and header colors describe currently observed runtime.
- A stale system-proxy journal can no longer keep the UI blue after the OS proxy was changed.
- Daemon deployments retain restart continuity.
- A short transition can intentionally render as not-active even while Applied still says Running;
  this is safer than claiming connectivity without an observed ready process.
- Future live-process adoption (identity-verified handoff instead of stale cleanup) can extend this
  ADR, but must populate Observed truth before any active presentation.
