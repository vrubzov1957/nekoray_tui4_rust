//! Whether the zapret edge container's traffic is allowed into the TUN capture.
//!
//! # The loop, measured
//!
//! A container exit is started by the control layer and published as SOCKS on `127.0.0.1:<port>`.
//! `ADR-0048` concluded from that placement that the host's TUN "is not on that path". It is on the
//! other half of it. The **inbound** leg really does bypass the tunnel — a client dials the published
//! loopback port, and the TCP connection terminates inside the container's own namespace. The
//! **outbound** leg is the container's own socket, and it leaves through the container runtime's
//! network: a bridge on the host on Linux, a virtual machine whose NAT puts the packet back onto the
//! host's routing table on macOS. Either way the host performs a route lookup for it, and a TUN plane
//! with `auto_route` holds a `/1` split default route that matches everything routable.
//!
//! Measured on the machine this was written on (macOS, Colima, `utun4` = `172.19.0.1/30`):
//!
//! | what was measured | egress address |
//! | --- | --- |
//! | the host, through the TUN | `95.164.91.98` (the tunnel's exit) |
//! | the host, bound to the physical `en0` | `178.234.254.192` |
//! | an HTTPS request through the exit's published SOCKS port | `95.164.91.98` |
//!
//! The third row is the defect: the exit's traffic left through the tunnel rather than through the
//! physical interface. The container's own `sing-box` runs a plain `direct` outbound, so the capture
//! is entirely the host's — there is nothing on the container side to fix.
//!
//! # Why that is worse than one extra hop
//!
//! A TUN terminates a TCP connection and opens a new one. The container's `nfqws` desynchronises the
//! packets of a connection it is not the end of: the ClientHello it splits is carried to the
//! destination by the container's own socket. Once the host's TUN terminates that connection, the
//! desynchronised packets stop at the tunnel and a clean ClientHello leaves from the host's stack
//! instead. The strategy is then steering nothing — the DPI never sees the desync, and the request is
//! carried by the tunnel. An exit that reads as running while that is true is the "enabled but
//! nothing happens" state the container track exists to remove (`ADR-0037`, `ADR-0052`).
//!
//! # The flag
//!
//! [`ZAPRET_EDGE_BYPASSES_TUN`] is the one switch, and it is a code-level constant rather than a
//! setting on purpose: it describes an invariant of the datapath, not a user preference. `true` — the
//! default — means the edge container's traffic must not enter the TUN capture. `false` allows the
//! loop, which is a legitimate choice for a machine whose exit is meant to be reached through the
//! tunnel, and is the behaviour this product had before the question was asked.
//!
//! Where the bypass is **expressible** is a platform fact, not a preference:
//!
//! * **Linux** — `sing-box`'s `exclude_interface` adds interface rules, so traffic arriving on the
//!   named interfaces is not routed into the TUN. This is the placement `ADR-0041` ships, so this is
//!   where the flag does its work.
//! * **macOS and Windows** — there is no equivalent. `sing-box` documents interface rules as
//!   Linux-only, and offers no source-address filter at all; its route exclusions are by
//!   *destination*, which cannot name the traffic of a process that dials arbitrary addresses. A `pf`
//!   `route-to` anchor for the runtime's own subnet was installed and measured to have no effect on
//!   the exit's egress, which is consistent with a virtual machine's NAT not being on the host's
//!   forwarding path.
//!
//! [`edge_bypass_is_effective`] is therefore not the flag — it is the flag *and* the platform. The UI
//! asks it, so a machine where the answer is `false` can say that the exit is captured by the tunnel
//! instead of showing a running strategy that is steering nothing.

/// Whether the zapret edge container's traffic is kept out of the TUN capture.
///
/// Flip to `false` to allow the loop: the container's traffic then takes the host's TUN, which is
/// what this product did before the loop was measured. See the module documentation for what that
/// costs — an exit whose traffic enters a TUN is carried by the tunnel, and its strategy's desync
/// does not reach the network.
pub const ZAPRET_EDGE_BYPASSES_TUN: bool = true;

/// Whether this platform can express the bypass at all.
///
/// A compile-time constant rather than a runtime probe, because it is a property of the platform's
/// network stack: only Linux gives `sing-box` interface rules to exclude traffic by the interface it
/// arrived on.
#[must_use]
pub const fn edge_bypass_is_expressible() -> bool {
    cfg!(target_os = "linux")
}

/// Whether the bypass is in force: the flag is on **and** the platform can honour it.
///
/// The two are separate on purpose. [`ZAPRET_EDGE_BYPASSES_TUN`] states the intent, and this states
/// whether the intent is being carried out, so a caller that wants to *report* the state cannot
/// accidentally report the intent as though it were the fact.
#[must_use]
pub const fn edge_bypass_is_effective() -> bool {
    ZAPRET_EDGE_BYPASSES_TUN && edge_bypass_is_expressible()
}

/// The interfaces the TUN must not capture, for the compiler to put in `exclude_interface`.
///
/// Empty when the bypass is not in force — either the flag is off, or the platform cannot express it,
/// and an empty list is how the compiler is told "nothing to exclude" without it having to know why.
/// The enumeration itself belongs to `neko_platform::net`, which is also the module that decides
/// which interface names are a container runtime's, so the two rules cannot drift apart.
#[must_use]
pub fn tun_exclude_interfaces() -> Vec<String> {
    if !edge_bypass_is_effective() {
        return Vec::new();
    }
    neko_platform::net::container_router_interfaces()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default is the whole point of the flag, so it is pinned rather than assumed.
    ///
    /// A future edit that flips it would silently restore the loop on every machine, and the only
    /// other place that would notice is a live measurement against a running TUN.
    #[test]
    fn the_default_keeps_the_edge_container_out_of_the_tun() {
        assert!(
            ZAPRET_EDGE_BYPASSES_TUN,
            "the edge container must bypass the TUN by default"
        );
    }

    /// Where the platform cannot express the exclusion, the flag must not be reported as effective.
    ///
    /// This is the macOS case, and the reason the pair exists: the intent is on and the fact is not,
    /// and a UI that read the flag directly would claim a datapath this platform cannot build.
    #[test]
    fn an_inexpressible_bypass_is_not_effective_and_excludes_nothing() {
        if edge_bypass_is_expressible() {
            return;
        }
        assert!(!edge_bypass_is_effective());
        assert!(tun_exclude_interfaces().is_empty());
    }

    /// Where it is expressible, the exclusions are exactly the platform's container routers.
    ///
    /// Asserted as an equality rather than a `contains`, so a future edit that appends a tunnel to
    /// the list fails here instead of making the TUN plane exclude its own capture.
    #[test]
    fn the_exclusions_are_the_container_routers_and_nothing_else() {
        if !edge_bypass_is_effective() {
            return;
        }
        assert_eq!(
            tun_exclude_interfaces(),
            neko_platform::net::container_router_interfaces()
        );
    }
}
