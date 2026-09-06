# ADR-0014: Session-stable TUN authorization without elevating Primary/AUX

Status: Accepted  
Date: 2026-09-06

## Context

The foundation handbook requires NekoTUI itself, Primary and AUX to remain unprivileged, with only
TUN crossing the privilege boundary. The existing Rust bootstrap also required both the resolved
sing-box executable path and generated TUN config path to be absolute. In field use two problems
showed up together:

- a relative `NEKOTUI_HOME`/XDG-style root could produce a relative owned config path and fail with
  `TUN executable/config paths must be absolute` before authorization was even attempted;
- repeated TUN restarts/settings changes could repeatedly cross an interactive authorization path.

The Go reference has two useful mature patterns: Linux prefers a one-time `setcap
cap_net_admin,cap_net_raw=ep`, and macOS keeps a validated sudo ticket alive across TUN restarts.
Directly putting Linux file capabilities on the ordinary resolved sing-box executable, however,
would also give those capabilities to Primary/AUX launches and would violate the Rust handbook's
runtime-plane privilege separation.

## Decision

1. All application roots used to derive owned runtime/config paths are normalized to absolute paths
   before child paths are constructed. A relative `NEKOTUI_HOME` or XDG/Windows root is resolved
   against the process current directory; generated TUN config paths therefore remain absolute.
   Linux temporary fallback and the macOS `$TMPDIR/NekoTUI-<uid>` root use a stable per-user UID,
   not a process ID, so daemon and interactive clients do not diverge across processes.
2. Linux creates a private, executable **TUN-only copy** of the already resolved/canonical sing-box
   binary below the owned TUN runtime directory. Only that copy is eligible for
   `cap_net_admin,cap_net_raw=ep` via fixed-argv `pkexec setcap`.
3. The TUN-only copy is reused while its source-path/size/mtime stamp still matches. Config changes
   therefore do not re-authorize. Replacing/updating the real sing-box binary refreshes the copy and
   naturally requires authorization again.
4. Primary/AUX continue to execute the original resolved sing-box binary, which receives no file
   capabilities from NekoTUI.
5. If Linux file capabilities cannot be persisted, retain the narrow legacy fallback: fixed-argv
   `pkexec <sing-box> run -c <owned-config>` or already-authorized `sudo -n -- ...`. Cancellation and
   authorization-launch failures remain visible and are not silently treated as capability-storage
   failures.
6. macOS authorization is controller-session scoped rather than child scoped. The first TUN start
   checks `sudo -n -v`, otherwise performs the existing private askpass `sudo -A -v`, then refreshes
   with `sudo -n -v` every 60 seconds for the life of the NekoTUI process. TUN restarts do not stop
   the lease; process exit ends it. NekoTUI never calls `sudo -k`.
7. No shell interpolation is introduced. TUN executable/config must still be absolute and the config
   must still be below the owned runtime directory.
8. On macOS the generated sing-box TUN inbound does **not** force `interface_name = "nekotui0"` or a
   Linux-style stack. Both the Go reference and Throne leave the interface name empty on Darwin so
   sing-box can allocate a valid `utun*` device. Linux/other supported paths retain the explicit
   `nekotui0`/`system` fields where applicable.

## Consequences

The common Linux path pays for one authorization per TUN sing-box binary copy rather than per TUN
restart, while Primary/AUX preserve the handbook's unprivileged execution invariant. The macOS path
likewise avoids a new password prompt after each ordinary TUN reconfiguration in one application
session.

Linux systems without `getcap`/`setcap`/`pkexec`, filesystems that cannot retain file capabilities,
or policy configurations that reject the grant fall back to the existing per-launch privileged
path. Native privileged smoke tests remain required because this behavior cannot be proven in an
unprivileged artifact container.
