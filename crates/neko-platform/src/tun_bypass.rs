//! How this platform keeps the container router's traffic out of the TUN capture.
//!
//! # The loop
//!
//! A zapret exit is a container whose traffic leaves through the container runtime's network: a bridge
//! on the host on Linux, a virtual machine whose NAT puts the packet back onto the host's routing
//! table on macOS. Either way the **host** performs a route lookup for it, and a TUN plane with
//! `auto_route` holds a `/1` split default route that matches everything routable. The exit's traffic
//! enters the tunnel, the tunnel terminates its TCP, and the strategy's desync — which `nfqws` applied
//! to packets of a connection it is not the end of — never reaches the network. The exit reads as
//! running and steers nothing (`ADR-0037`, `ADR-0044`, `ADR-0052`).
//!
//! The container is a Linux container on every host; the *loop* is a property of the host's routing,
//! so the fix is one per host platform and this module is the one place that says which.
//!
//! # One contract, three mechanisms
//!
//! | host | mechanism | who applies it |
//! | --- | --- | --- |
//! | Linux | `sing-box`'s `exclude_interface`: traffic arriving on the container bridge is not routed into the TUN | the TUN's own configuration, so no privilege beyond the TUN's |
//! | macOS | a packet-filter `route-to` rule: the container router's traffic is sent to the physical interface **before** the TUN's routes are consulted | the host's firewall, which needs root |
//! | Windows | none this product installs | — |
//!
//! Linux's is *declarative* and belongs to the TUN, macOS's is *imperative* and belongs to the host's
//! lifetime — so the two cannot share an implementation, only a contract. That is what
//! [`BypassMechanism`] is, and [`crate::net`] supplies the facts each one is built from.
//!
//! # The macOS finding: an anchor outside `com.apple` is loaded and never evaluated
//!
//! The `route-to` form was tried before and measured to have no effect (`ADR-0054`, Decision 3). It
//! has one now, and the difference is the anchor's **name**:
//!
//! * `/etc/pf.conf` references exactly two anchors — `anchor "com.apple/*"` and
//!   `anchor "com.apple.internet-sharing"`. Every other anchor in the kernel is a place rules can be
//!   written and never a place they are read.
//! * `pfctl -a nekotui-test -f -` therefore loads rules into an anchor that is **not** in the
//!   evaluation path. `pfctl -a nekotui-test -s rules` prints them back, which is what "verified
//!   loaded" meant, and it is not the same as "verified evaluated".
//! * Measured on the machine this was written on: the same rule under
//!   `com.apple/nekotui-tunbypass` changes the exit's egress from the tunnel's `95.164.91.98` to the
//!   physical `178.234.254.192`, and `pfctl -a com.apple/nekotui-tunbypass -F all` changes it back.
//!
//! So [`ANCHOR`] is a name under `com.apple`, which is also how third-party tools have always
//! injected rules on macOS without editing the system's own file.
//!
//! # The rule, and why it excludes anything
//!
//! ```text
//! pass in quick on bridge100 route-to (en0 192.168.3.1) inet from 192.168.64.1/24 \
//!     to !{ 192.168.64.1/24, 192.168.3.2/24, 172.19.0.1/30 } no state
//! ```
//!
//! Three details are load-bearing and each was measured:
//!
//! * **`in`, not `out`.** The container router's packets are *forwarded*, and a forwarded packet is
//!   matched on its way in — before the route lookup that would send it to the TUN. The `out` form was
//!   measured to break the exit's connectivity outright, because by the time it matches, the packet is
//!   already leaving by the tunnel and the rule's own `on` interface is the wrong one.
//! * **`to !{ … }`.** A rule with `to any` also redirects the container router's traffic to the
//!   **host itself**, and the host is where that network's resolver lives: the machine measured lost
//!   its DNS with the bare form while the exit still worked, because a SOCKS client that resolves
//!   names itself never noticed. The excluded set is every network this machine holds an address on
//!   ([`crate::net::host_networks`]) — the destinations that need no router.
//! * **`no state`.** The rule makes a routing decision and keeps nothing: a state entry would make the
//!   rule's own removal leave established connections pinned to the physical interface, which is the
//!   "a rule outlives the process that wrote it" failure `ADR-0029` records for the retired
//!   host-engine track.
//!
//! # What a stale rule costs, which is why there is no guard
//!
//! The retired host-engine steering rule carried a `route-to` at a `utun` that dies with its daemon,
//! so a hard kill black-holed the traffic in the strategy's port window and a `launchd` guard existed
//! to bound that window. This rule is the opposite shape: while it is in force the container router's
//! traffic leaves by the physical interface, which is what the exit wants anyway, and the one way it
//! can go wrong is a machine that changes networks while the rule is installed — the excluded set and
//! the gateway are then the old ones. That is why the rule is installed on every TUN start (flushed
//! first, so a stale one never survives a start) and flushed on every TUN stop, and why it is not
//! worth a guard process: a machine that lost its rule has a tunnel-captured exit, which is the
//! behaviour this product had before any of this.

use crate::net;
use std::net::Ipv4Addr;

/// The packet-filter anchor the macOS rule is installed into.
///
/// Under `com.apple` because that is the only namespace `/etc/pf.conf` evaluates; see the module
/// documentation. The name is stable across runs so that a rule left by a killed process is found and
/// replaced by the next one rather than accumulating.
pub const ANCHOR: &str = "com.apple/nekotui-tunbypass";

/// Which mechanism keeps the container router's traffic out of the TUN capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BypassMechanism {
    /// The TUN's own configuration: `sing-box`'s `exclude_interface` rules, which Linux alone
    /// implements. Declarative, and needs no privilege beyond the TUN's own.
    TunInterfaceRules,
    /// The host's packet filter: a `route-to` rule that sends the container router's traffic to the
    /// physical interface before the TUN's routes are consulted. Imperative, and needs root.
    PacketFilterRoute,
    /// Nothing this product can install. The exit's traffic enters the tunnel, and the interface says
    /// so rather than showing a running strategy that is steering nothing.
    Unsupported,
}

/// Which mechanism this host platform offers.
///
/// A compile-time constant rather than a runtime probe, because it is a property of the platform's
/// network stack: Linux gives `sing-box` interface rules, macOS has a packet filter that routes by
/// source, and Windows has neither in a form this product installs.
#[must_use]
pub const fn mechanism() -> BypassMechanism {
    if cfg!(target_os = "linux") {
        BypassMechanism::TunInterfaceRules
    } else if cfg!(target_os = "macos") {
        BypassMechanism::PacketFilterRoute
    } else {
        BypassMechanism::Unsupported
    }
}

/// Whether the mechanism in force is one that keeps the exit's traffic out of the tunnel.
///
/// The question the interface asks. It is `mechanism() != Unsupported` today, and it is a separate
/// function because the two are not the same statement: this one is about the *datapath*, and a future
/// mechanism that is expressible but not yet installed would have to answer `false` here while
/// answering its own name to `mechanism()`.
#[must_use]
pub const fn is_effective() -> bool {
    !matches!(mechanism(), BypassMechanism::Unsupported)
}

/// One `route-to` rule: the container router's traffic, sent to the physical interface.
///
/// A value rather than a string so that the rule can be built, compared and tested without a firewall:
/// the rendering ([`Self::line`]) is the last step and the only one that knows packet-filter syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteToRule {
    /// The host-side interface the container router's packets arrive on (`bridge100`, `docker0`).
    pub ingress: String,
    /// The container router's network, as the host is numbered on it (`192.168.64.1/24`).
    pub source: String,
    /// The interface the traffic must leave by — the machine's physical one (`en0`).
    pub egress: String,
    /// That interface's next hop (`192.168.3.1`).
    pub gateway: Ipv4Addr,
    /// Destinations that must not be redirected: the networks this machine is already on.
    pub keep_direct: Vec<String>,
}

impl RouteToRule {
    /// The rule as `pf.conf` text.
    ///
    /// The excluded set is rendered inline rather than as a `table`, because a table would be a second
    /// object with its own lifetime inside an anchor whose lifetime is already the hard part; the list
    /// is a handful of networks and it is rewritten on every TUN start.
    #[must_use]
    pub fn line(&self) -> String {
        format!(
            "pass in quick on {} route-to ({} {}) inet from {} to !{{ {} }} no state",
            self.ingress,
            self.egress,
            self.gateway,
            self.source,
            self.keep_direct.join(", ")
        )
    }
}

/// The rules that keep this machine's container router out of the TUN, if it can be expressed.
///
/// `None` — not an empty list — when the rule cannot be built, because the two mean different things
/// to a caller: an empty list is "there is nothing to keep out", and `None` is "this machine's
/// container router could not be named, so do not touch the firewall". The second is the one that must
/// not be silently treated as success.
///
/// The inputs are all facts about this machine, and every one of them can be absent:
///
/// * no container router interface (no runtime running) — nothing to redirect;
/// * no physical interface or no default gateway — nowhere to redirect it to.
///
/// One rule per container router rather than one rule with a list of interfaces, because `on` takes a
/// single interface and the rule's `from` has to be that interface's own network: a rule that matched
/// one bridge's packets and named another bridge's subnet would redirect the wrong traffic.
#[must_use]
pub fn rule_set() -> Option<Vec<RouteToRule>> {
    if mechanism() != BypassMechanism::PacketFilterRoute {
        return None;
    }
    let egress = net::lan_interface()?.name;
    let gateway = net::default_gateway_v4()?;
    let keep_direct = net::host_networks();
    let routers = net::container_router_networks();
    if routers.is_empty() {
        return None;
    }
    Some(
        routers
            .into_iter()
            .map(|router| {
                let source = router.network();
                RouteToRule {
                    ingress: router.interface,
                    source,
                    egress: egress.clone(),
                    gateway,
                    keep_direct: keep_direct.clone(),
                }
            })
            .collect(),
    )
}

/// The rules as the file a packet filter is given.
///
/// A trailing newline, and no comment header: the file is written under a `0700` runtime directory and
/// read by root, so a comment would be text nobody reads, and the reason the rules exist is in this
/// module's documentation rather than in a file that lives for one TUN start.
#[must_use]
pub fn rule_document(rules: &[RouteToRule]) -> String {
    let mut document = rules
        .iter()
        .map(RouteToRule::line)
        .collect::<Vec<_>>()
        .join("\n");
    document.push('\n');
    document
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule() -> RouteToRule {
        RouteToRule {
            ingress: "bridge100".to_owned(),
            source: "192.168.64.1/24".to_owned(),
            egress: "en0".to_owned(),
            gateway: "192.168.3.1".parse().unwrap(),
            keep_direct: vec!["192.168.64.1/24".to_owned(), "192.168.3.2/24".to_owned()],
        }
    }

    /// The three details that were measured, pinned as text.
    ///
    /// `in` rather than `out`, `to !{ … }` rather than `to any`, and `no state`: each of the three was
    /// the difference between a rule that works and one that does not, and none of them is visible in
    /// a passing egress measurement.
    #[test]
    fn the_rule_is_the_shape_that_was_measured() {
        assert_eq!(
            rule().line(),
            "pass in quick on bridge100 route-to (en0 192.168.3.1) inet from 192.168.64.1/24 \
             to !{ 192.168.64.1/24, 192.168.3.2/24 } no state"
        );
    }

    /// The anchor must be inside the one namespace `/etc/pf.conf` evaluates.
    ///
    /// This is the whole finding: the same rule under any other name is loaded, listable, and never
    /// read. Asserted as a prefix rather than an equality so that renaming the leaf is still allowed.
    #[test]
    fn the_anchor_is_inside_the_namespace_the_main_ruleset_references() {
        assert!(
            ANCHOR.starts_with("com.apple/"),
            "{ANCHOR} is outside the only anchor namespace /etc/pf.conf evaluates"
        );
    }

    /// A machine with no container router gets no rules, and a platform that cannot express the rule
    /// gets `None` — the two are different answers and the caller treats them differently.
    ///
    /// The machine half is asked of the same facts [`rule_set`] reads, and not of "another mechanism":
    /// a macOS host with Colima stopped has no container router to redirect, so it answers `None`
    /// while the mechanism is still the packet filter. Asserting `None ⇒ another mechanism` made this
    /// test depend on the host having a runtime up — it failed after a reboot with Colima stopped
    /// (iteration 66), which is the ordinary state of the machine, not a platform defect.
    #[test]
    fn the_rule_set_answers_the_platform_and_the_machine_separately() {
        if mechanism() != BypassMechanism::PacketFilterRoute {
            assert_eq!(
                rule_set(),
                None,
                "a platform without the packet filter builds no rules"
            );
            return;
        }
        match rule_set() {
            None => assert!(
                net::lan_interface().is_none()
                    || net::default_gateway_v4().is_none()
                    || net::container_router_networks().is_empty(),
                "`None` names a missing machine fact, never silence about the mechanism"
            ),
            Some(rules) => {
                assert_eq!(mechanism(), BypassMechanism::PacketFilterRoute);
                assert!(!rules.is_empty());
                for rule in &rules {
                    assert!(!rule.ingress.is_empty());
                    assert!(!rule.egress.is_empty());
                    assert!(!rule.keep_direct.is_empty());
                }
            }
        }
    }

    /// Exactly one mechanism per platform, and the effective question follows it.
    #[test]
    fn the_platform_decides_the_mechanism() {
        let expected = if cfg!(target_os = "linux") {
            BypassMechanism::TunInterfaceRules
        } else if cfg!(target_os = "macos") {
            BypassMechanism::PacketFilterRoute
        } else {
            BypassMechanism::Unsupported
        };
        assert_eq!(mechanism(), expected);
        assert_eq!(is_effective(), expected != BypassMechanism::Unsupported);
    }

    /// A document is one line per rule and ends in a newline, which is what a rule file is.
    #[test]
    fn the_document_is_one_rule_per_line() {
        let document = rule_document(&[rule(), rule()]);
        assert_eq!(document.lines().count(), 2);
        assert!(document.ends_with('\n'));
        assert!(
            document
                .lines()
                .all(|line| line.starts_with("pass in quick"))
        );
    }
}
