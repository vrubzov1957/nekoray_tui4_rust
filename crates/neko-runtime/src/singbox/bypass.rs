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
//! | the same request, with the packet-filter rule of §"the macOS finding" installed | `178.234.254.192` |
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
//! # One contract, three mechanisms
//!
//! Which mechanism keeps the container router's traffic out of the capture is a property of the host
//! platform, and [`neko_platform::tun_bypass`] is the module that says so — the loop, the mechanism
//! table, the rule's exact shape and the reason each of its three details is load-bearing all live
//! there, next to the code that builds the rule. This module is the *runtime* half of that contract:
//! it turns the platform's answer into the two things the rest of the product needs.
//!
//! * **The Linux half is declarative and belongs to the TUN's configuration.**
//!   [`tun_exclude_interfaces`] is what the compiler puts in `exclude_interface`, and the TUN plane
//!   therefore cannot start without it. Nothing installs it and nothing removes it.
//! * **The macOS half is imperative and belongs to the TUN's lifetime.**
//!   [`packet_filter_document`] is the rule file, and the slot that starts the privileged TUN is what
//!   loads it; see [`set_packet_filter_installed`].
//! * **Windows has no mechanism this product installs**, and [`is_in_force`] says so rather than
//!   showing a running exit that is steering nothing.
//!
//! # The macOS finding, which corrects `ADR-0054`
//!
//! `ADR-0054`, Decision 3, records that a `pf` `route-to` anchor "was installed and verified loaded
//! (`pfctl -a nekotui-test -s rules`), and the exit's egress was measured unchanged", and concluded
//! from that that a virtual machine's NAT is not on the host's forwarding path. The measurement was
//! right and the conclusion was wrong: **`/etc/pf.conf` evaluates only `com.apple/*`**, so
//! `nekotui-test` was a place rules could be written and never a place they were read. `-s rules`
//! printed them back, which is not the same as `pfctl -sr` showing them in the evaluation path.
//!
//! The rule under [`ANCHOR`] — a name *inside* `com.apple` — changes the exit's egress from the
//! tunnel's `95.164.91.98` to the physical `178.234.254.192`, and `pfctl -a <anchor> -F all` changes
//! it back. That is the fourth row of the table above, and it is why this platform is no longer the
//! "cannot express the bypass" case. `ADR-0055` carries the decision; `neko_platform::tun_bypass`
//! carries the mechanism.
//!
//! # What is in force, and when
//!
//! [`is_in_force`] is the question the interface asks before it reports an exit as a strategy path,
//! and it is deliberately not the same statement as [`mechanism`]. Two of the three mechanisms are
//! facts about the platform; the packet filter is a fact about **this run**, because the rule is
//! installed by the TUN slot and dies with it. So a machine that could not load the rule answers
//! `false` here and the `m` window keeps saying `· through TUN` — which is the truth about that
//! datapath — instead of claiming a mechanism that is not there.
//!
//! The flag that used to live here (`ZAPRET_EDGE_BYPASSES_TUN`) is gone. Its only effect was to
//! restore a measured defect, and with a mechanism per platform there is no machine on which the loop
//! is the right answer.

pub use neko_platform::tun_bypass::{ANCHOR, BypassMechanism, mechanism};
use neko_platform::tun_bypass::{rule_document, rule_set};
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether the packet-filter rules are installed in this run.
///
/// A process-wide cell rather than a field on the coordinator, because the fact is process-wide: the
/// anchor is one host-wide object, one TUN slot can be up at a time, and the reader is the interface
/// rather than the slot. Relaxed ordering is enough — the value is a single boolean that no other
/// value's publication depends on, and a reader that sees the previous value sees the previous
/// *truth*, not a torn one.
static PACKET_FILTER_INSTALLED: AtomicBool = AtomicBool::new(false);

/// The interfaces the TUN must not capture, for the compiler to put in `exclude_interface`.
///
/// Empty when this platform's mechanism is not the TUN's own configuration — an empty list is how the
/// compiler is told "nothing to exclude" without it having to know why. The enumeration itself belongs
/// to `neko_platform::net`, which is also the module that decides which interface names are a
/// container runtime's, so the two rules cannot drift apart.
///
/// Only Linux ever gets a non-empty answer: `sing-box` documents interface rules as Linux-only and
/// refuses a configuration that uses them elsewhere.
#[must_use]
pub fn tun_exclude_interfaces() -> Vec<String> {
    if mechanism() != BypassMechanism::TunInterfaceRules {
        return Vec::new();
    }
    neko_platform::net::container_router_interfaces()
}

/// The packet-filter rules the TUN's lifetime must install, if this platform needs any.
///
/// `None` covers two different situations on purpose, because the caller's action is the same in both
/// and neither is an error:
///
/// * this platform's mechanism is not the packet filter, so there is nothing to install;
/// * this machine has no container router right now — no runtime running, so no bridge to name — and
///   therefore nothing to keep out of the capture either.
///
/// The second is why the caller must be able to call this more than once: a TUN started before the
/// container runtime exists gets `None` here, and the runtime appearing later is exactly the case the
/// next call covers.
#[must_use]
pub fn packet_filter_document() -> Option<String> {
    if mechanism() != BypassMechanism::PacketFilterRoute {
        return None;
    }
    Some(rule_document(&rule_set()?))
}

/// Whether the packet-filter rules are installed right now.
///
/// Read by [`is_in_force`]; written by the TUN slot, which is the only thing that installs them.
#[must_use]
pub fn packet_filter_installed() -> bool {
    PACKET_FILTER_INSTALLED.load(Ordering::Relaxed)
}

/// Record that the packet-filter rules were installed or flushed.
///
/// Called by the TUN slot's own start and stop, after the `pfctl` it performed has actually
/// succeeded — never before, because this is what the interface reads to decide whether to report an
/// exit as a strategy path, and reporting a rule that failed to load would be the exact lie the
/// mechanism exists to prevent.
pub fn set_packet_filter_installed(installed: bool) {
    PACKET_FILTER_INSTALLED.store(installed, Ordering::Relaxed);
}

/// Whether the mechanism in force keeps the container router's traffic out of the TUN capture.
///
/// The question the interface asks. See the module documentation for why the packet filter's answer
/// is a fact about this run rather than about the platform.
#[must_use]
pub fn is_in_force() -> bool {
    in_force_for(mechanism(), packet_filter_installed())
}

/// The three-way answer, as a pure function of the two inputs it actually depends on.
///
/// Split out so the mapping can be tested on all three mechanisms on any one machine: the public
/// answer reads a process-wide cell and a compile-time constant, and a test that had to set the cell
/// would race every other test in the binary.
#[must_use]
fn in_force_for(mechanism: BypassMechanism, packet_filter_installed: bool) -> bool {
    match mechanism {
        BypassMechanism::TunInterfaceRules => true,
        BypassMechanism::PacketFilterRoute => packet_filter_installed,
        BypassMechanism::Unsupported => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every mechanism, mapped, on every platform.
    ///
    /// The packet filter's answer is the one that is not a constant: it is true only while this run
    /// has the rule installed, which is what makes a failed install visible in the interface instead
    /// of being reported as a working bypass.
    #[test]
    fn the_three_mechanisms_answer_the_question_differently() {
        assert!(in_force_for(BypassMechanism::TunInterfaceRules, false));
        assert!(in_force_for(BypassMechanism::TunInterfaceRules, true));
        assert!(!in_force_for(BypassMechanism::PacketFilterRoute, false));
        assert!(in_force_for(BypassMechanism::PacketFilterRoute, true));
        assert!(!in_force_for(BypassMechanism::Unsupported, false));
        assert!(!in_force_for(BypassMechanism::Unsupported, true));
    }

    /// A platform with no mechanism is never in force, whatever the cell says.
    ///
    /// This is the answer that keeps the `m` window honest on a platform where nothing can be done:
    /// the exits are reported as going through the tunnel, because they are.
    #[test]
    fn an_unsupported_platform_is_never_in_force() {
        if mechanism() != BypassMechanism::Unsupported {
            return;
        }
        assert!(!is_in_force());
        assert!(tun_exclude_interfaces().is_empty());
        assert!(packet_filter_document().is_none());
    }

    /// The exclusions are exactly the platform's container routers, and only where they are read.
    ///
    /// Asserted as an equality rather than a `contains`, so a future edit that appends a tunnel to the
    /// list fails here instead of making the TUN plane exclude its own capture.
    #[test]
    fn the_exclusions_are_the_container_routers_and_nothing_else() {
        if mechanism() != BypassMechanism::TunInterfaceRules {
            assert!(
                tun_exclude_interfaces().is_empty(),
                "only the TUN's own configuration may carry exclusions"
            );
            return;
        }
        assert_eq!(
            tun_exclude_interfaces(),
            neko_platform::net::container_router_interfaces()
        );
    }

    /// The rule document is offered exactly where the packet filter is the mechanism.
    ///
    /// `None` here is not a failure to report: it is what a machine with no container runtime running
    /// answers, and it is why the caller re-asks whenever the runtime appears.
    #[test]
    fn the_rule_document_is_offered_only_where_it_is_the_mechanism() {
        let document = packet_filter_document();
        if mechanism() != BypassMechanism::PacketFilterRoute {
            assert!(document.is_none());
            return;
        }
        if let Some(document) = document {
            assert!(document.ends_with('\n'));
            assert!(
                document
                    .lines()
                    .all(|line| line.starts_with("pass in quick on ")),
                "every line of the rule file must be a route-to rule:\n{document}"
            );
        }
    }

    /// The public answer is the pure answer, applied to this machine's two inputs.
    ///
    /// The cell is deliberately not written here: it is process-wide and the tests in this binary run
    /// concurrently, so a test that flipped it would decide another test's result.
    #[test]
    fn the_public_answer_is_the_pure_answer_on_this_machine() {
        assert_eq!(
            is_in_force(),
            in_force_for(mechanism(), packet_filter_installed())
        );
    }
}
