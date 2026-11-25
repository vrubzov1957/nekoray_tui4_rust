// Tests extracted from `crates/neko-platform/src/net.rs` (lines 534-1002) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

fn candidate(name: &str, address: &str, prefix_len: u8) -> LanInterface {
    LanInterface {
        name: name.to_owned(),
        address: address.parse().expect("a test address is a literal"),
        prefix_len,
    }
}

/// An enumerated interface, built by hand — the shape [`if_addrs`] hands the resolver.
///
/// The point of `resolve_lan` taking `std::io::Result<Vec<Interface>>` is that the "enumeration
/// failed" case is a value rather than an environment, so the tests can construct both halves.
fn interface(name: &str, address: &str, prefix_len: u8) -> if_addrs::Interface {
    // Windows reports a second, permanent name for an adapter, and that field only exists in the
    // crate's Windows build. The fake has one name, so both spellings carry it.
    #[cfg(windows)]
    let adapter_name = name.to_owned();
    if_addrs::Interface {
        name: name.to_owned(),
        addr: IfAddr::V4(if_addrs::Ifv4Addr {
            ip: address.parse().expect("a test address is a literal"),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
            prefixlen: prefix_len,
            broadcast: None,
        }),
        index: None,
        oper_status: if_addrs::IfOperStatus::Up,
        is_p2p: false,
        #[cfg(windows)]
        adapter_name,
    }
}

/// The probe answers the kernel's own question: a port something is listening on is busy, and
/// the same port is free once that listener is gone.
///
/// The second half is a real probe of the same port rather than a different one, which is what
/// makes it a test of the probe rather than of "two ports are usually free": it holds a listener,
/// proves the probe says busy, drops the listener, and proves the probe says free. A listener
/// that never accepted a connection leaves no `TIME_WAIT`, so the answer flips immediately.
#[test]
fn a_port_somebody_listens_on_is_busy_and_becomes_free_when_they_stop() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral port");
    let addr = listener.local_addr().expect("local address");
    assert!(
        !port_is_free(addr),
        "a listener is on {addr}, so the probe must say busy"
    );
    drop(listener);
    assert!(
        port_is_free(addr),
        "the listener is gone, so {addr} must be free"
    );
}

/// The measurement this module was rewritten for, as a test.
///
/// The machine that reported the defect had `utun4` holding the `/1` split default route for the
/// product's TUN plane, `en0` on the physical LAN and `bridge100` on the container runtime's
/// virtual network. The UDP-connect trick named `utun4`; the answer is `en0`.
#[test]
fn the_physical_lan_wins_over_the_tunnel_and_the_virtual_machine_bridge() {
    let candidates = vec![
        candidate("lo0", "127.0.0.1", 8),
        candidate("utun4", "172.19.0.1", 30),
        candidate("bridge100", "192.168.64.1", 24),
        candidate("en0", "192.168.3.2", 24),
    ];
    let chosen = choose_lan(&candidates, Some("172.19.0.1".parse().unwrap()));
    assert_eq!(
        chosen.map(|interface| interface.address),
        Some("192.168.3.2".parse().unwrap()),
        "the tunnel's address is where the default route points, not where the LAN is"
    );
}

/// A machine whose only routable address is a tunnel has no LAN address, and must say so.
///
/// `None` is the honest answer: it makes the caller print the loopback endpoint, which is
/// dialable, instead of a tunnel address, which is not dialable from anywhere but this machine.
#[test]
fn a_tunnel_alone_is_not_a_lan() {
    let candidates = vec![
        candidate("lo0", "127.0.0.1", 8),
        candidate("utun4", "172.19.0.1", 30),
    ];
    assert_eq!(
        choose_lan(&candidates, Some("172.19.0.1".parse().unwrap())),
        None
    );
}

/// The default route breaks a tie between two real interfaces, which is what it is for.
#[test]
fn the_route_hint_picks_between_two_physical_interfaces() {
    let candidates = vec![
        candidate("en0", "192.168.3.2", 24),
        candidate("en7", "192.168.9.7", 24),
    ];
    let chosen = choose_lan(&candidates, Some("192.168.9.7".parse().unwrap()));
    assert_eq!(
        chosen.map(|interface| interface.name),
        Some("en7".to_owned())
    );
}

/// A virtual interface is never the answer, even when it holds the only private address.
///
/// This is the case a "prefer RFC1918" rule alone gets wrong: `docker0` is `172.17.0.1/16`, wider
/// and private, and the physical interface next to it may be on a public subnet.
#[test]
fn a_container_bridge_never_outranks_a_physical_interface() {
    let candidates = vec![
        candidate("docker0", "172.17.0.1", 16),
        candidate("eth0", "93.184.216.34", 24),
    ];
    let chosen = choose_lan(&candidates, Some("172.17.0.1".parse().unwrap()));
    assert_eq!(
        chosen.map(|interface| interface.name),
        Some("eth0".to_owned())
    );
}

/// Every name the filter exists for, so a future edit that shortens the list fails here.
#[test]
fn the_virtual_names_of_all_three_platforms_are_filtered() {
    for name in [
        "utun4",
        "tun0",
        "wg0",
        "bridge100",
        "vEthernet (WSL)",
        "vEthernet (Default Switch)",
        "docker0",
        "br-1a2b3c4d5e6f",
        "virbr0",
        "veth9c1",
        "lo0",
        "awdl0",
    ] {
        assert!(is_virtual(name), "{name} must not be a LAN interface");
    }
    for name in [
        "en0",
        "en7",
        "eth0",
        "wlan0",
        "Wi-Fi",
        "Ethernet",
        "Ethernet 2",
    ] {
        assert!(!is_virtual(name), "{name} must stay a LAN interface");
    }
}

/// Link-local and loopback addresses are filtered by address, not only by name.
#[test]
fn link_local_and_loopback_addresses_are_not_lan_addresses() {
    let candidates = vec![
        candidate("en0", "169.254.11.4", 16),
        candidate("en1", "127.0.0.1", 8),
    ];
    assert_eq!(choose_lan(&candidates, None), None);
}

/// No candidates is `None`, not a panic: this runs on the render path of the `m` window.
#[test]
fn nothing_to_choose_is_none() {
    assert_eq!(choose_lan(&[], None), None);
}

/// An enumeration that found only a tunnel has no LAN address — the C8 defect, as a test.
///
/// The route hint names the tunnel, and before the fix that was enough for it to become the
/// answer: the fallback ran whenever *choosing* returned `None`, which on this machine it
/// correctly did. The hint is present here on purpose, so the assertion is "the hint is available
/// and is still not used".
#[test]
fn a_successful_enumeration_with_only_a_tunnel_does_not_fall_back_to_the_route_hint() {
    let enumerated = Ok(vec![interface("utun4", "172.19.0.1", 30)]);
    assert_eq!(
        resolve_lan(enumerated, || Some("172.19.0.1".parse().unwrap())),
        None,
        "the tunnel holds the default route, but no device on the LAN can dial it"
    );
}

/// The physical interface wins when it is enumerated beside the tunnel.
#[test]
fn the_physical_interface_wins_beside_a_tunnel() {
    let enumerated = Ok(vec![
        interface("en0", "192.168.3.2", 24),
        interface("utun4", "172.19.0.1", 30),
    ]);
    let chosen = resolve_lan(enumerated, || Some("172.19.0.1".parse().unwrap()));
    assert_eq!(
        chosen.map(|interface| interface.name),
        Some("en0".to_owned())
    );
}

/// A failed enumeration is the one case the route hint answers, and the fallback is named.
#[test]
fn a_failed_enumeration_falls_back_to_the_named_route_hint() {
    let chosen = resolve_lan(Err(std::io::Error::other("no enumeration")), || {
        Some("10.0.0.5".parse().unwrap())
    });
    assert_eq!(
        chosen,
        Some(LanInterface {
            name: "the default route".to_owned(),
            address: "10.0.0.5".parse().unwrap(),
            prefix_len: 0,
        })
    );
}

/// A failed enumeration with no route has no answer either.
#[test]
fn a_failed_enumeration_without_a_route_is_none() {
    assert_eq!(resolve_lan(Err(std::io::Error::other("x")), || None), None);
}

/// An empty enumeration is a **success**, not a failure: the hint must not answer it.
///
/// This is the distinction the old signature could not express, and the one that matters — a
/// machine that enumerated fine and holds no LAN address must not be handed the address its
/// default route points at.
#[test]
fn an_empty_enumeration_is_not_a_failed_one() {
    assert_eq!(
        resolve_lan(Ok(Vec::new()), || Some("10.0.0.5".parse().unwrap())),
        None,
        "the machine enumerated fine and holds no LAN address"
    );
}

/// A container bridge is enumerated and still not an answer.
#[test]
fn a_container_bridge_alone_is_not_a_lan_address() {
    let enumerated = Ok(vec![interface("docker0", "172.17.0.1", 16)]);
    assert_eq!(resolve_lan(enumerated, || None), None);
}

/// `Tab` walks only what the resolver would accept, and its head is the chosen answer.
///
/// The two halves are one assertion on purpose: a candidate list whose head disagreed with
/// `lan_interface` would let a user `Tab` away from the address the `m` window shows.
#[test]
fn the_candidate_list_holds_only_the_usable_interfaces_and_starts_with_the_answer() {
    let enumerated = Ok(vec![
        interface("en0", "192.168.3.2", 24),
        interface("utun4", "172.19.0.1", 30),
        interface("docker0", "172.17.0.1", 16),
    ]);
    let candidates = lan_candidates(enumerated, || Some("172.19.0.1".parse().unwrap()));
    assert_eq!(
        candidates
            .iter()
            .map(|interface| interface.name.as_str())
            .collect::<Vec<_>>(),
        ["en0"],
        "a tunnel and a container bridge are not addresses a device can dial"
    );
}

/// A failed enumeration offers the hint as one candidate, so `Tab` still has something to show.
#[test]
fn a_failed_enumeration_offers_the_route_hint_as_one_candidate() {
    let candidates = lan_candidates(Err(std::io::Error::other("x")), || {
        Some("10.0.0.5".parse().unwrap())
    });
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].name, "the default route");
}

/// Two physical interfaces rank by the route hint first, and `lan_candidates` keeps both.
#[test]
fn the_candidate_list_keeps_both_physical_interfaces_in_ranked_order() {
    let enumerated = Ok(vec![
        interface("en0", "192.168.3.2", 24),
        interface("en7", "192.168.9.7", 24),
    ]);
    let candidates = lan_candidates(enumerated, || Some("192.168.9.7".parse().unwrap()));
    assert_eq!(
        candidates
            .iter()
            .map(|interface| interface.name.as_str())
            .collect::<Vec<_>>(),
        ["en7", "en0"],
        "the interface the default route leaves through comes first"
    );
}

/// The answer is a real interface of this machine, and never a tunnel or a bridge.
///
/// The invariant the module exists for, asserted against whatever machine the suite runs on:
/// enumeration and the ranking can disagree about *which* address, but they must never produce
/// one whose interface name is a tunnel, a container bridge or a virtual-machine network.
#[test]
fn the_answer_is_never_a_virtual_interface() {
    let Some(interface) = lan_interface() else {
        return;
    };
    assert!(
        !is_virtual(&interface.name),
        "{} is a virtual interface",
        interface.name
    );
    assert!(!interface.address.is_loopback());
    assert!(!interface.address.is_link_local());
}

/// The helper must never panic, on any machine, with or without a route — it runs on the render
/// path of the `m` window.
#[test]
fn asking_for_the_lan_address_is_infallible() {
    let address = local_ipv4();
    if let Some(ip) = address {
        assert!(!ip.is_unspecified(), "a returnable address is a real one");
        assert!(
            !ip.is_loopback(),
            "a returnable address is reachable from the LAN"
        );
    }
}

/// The container list and the LAN list are different questions and must not answer each other.
///
/// A tunnel is not a container router, and a container bridge is not a LAN address. The pair of
/// assertions is the whole reason there are two lists: collapsing them would make the TUN plane
/// exclude `utun4` from its own capture, or make the `m` window print a container bridge.
#[test]
fn a_container_router_is_not_a_tunnel_and_a_tunnel_is_not_a_container_router() {
    for name in [
        "docker0",
        "br-1a2b3c4d5e6f",
        "podman0",
        "cni0",
        "virbr0",
        "veth9c1",
        "bridge100",
        "vmnet8",
    ] {
        assert!(is_container_router(name), "{name} is a container router");
    }
    for name in ["utun4", "tun0", "wg0", "tailscale0", "en0", "eth0", "Wi-Fi"] {
        assert!(
            !is_container_router(name),
            "{name} is not a container router"
        );
    }
}

/// The listing is a listing: sorted, deduplicated, and never a panic on a machine without a
/// container runtime — which is most of them.
#[test]
fn asking_for_the_container_routers_is_infallible_and_ordered() {
    let interfaces = container_router_interfaces();
    assert!(
        interfaces.windows(2).all(|pair| pair[0] < pair[1]),
        "sorted and deduplicated: {interfaces:?}"
    );
    assert!(interfaces.iter().all(|name| is_container_router(name)));
}

/// The gateway reading, against the table this machine actually printed.
///
/// The `default link#22 …` row is not decoration: it is what a Colima virtual machine's bridge
/// contributes, it comes **first** in the table, and a reader that took the first `default` row
/// without checking that its second column is an address would answer `None` on the machine this
/// rule exists for.
#[test]
fn the_gateway_is_read_past_a_link_scoped_default() {
    let table = "\
Routing tables

Internet:
Destination        Gateway            Flags               Netif Expire
default            192.168.3.1        UGScg                 en0
default            link#22            UCSIg           bridge100      !
1                  172.19.0.1         UGSc                utun4
";
    assert_eq!(
        gateway_from_netstat(table),
        Some("192.168.3.1".parse().unwrap())
    );
}

/// A table with only link-scoped defaults has no gateway, and says so rather than inventing one.
///
/// This is the state a machine is in when its only `default` row belongs to a virtual machine's
/// bridge. `None` is what makes the caller refuse to build the rule, which is the safe half of the
/// pair: a `route-to` naming the wrong next hop sends a machine's container traffic nowhere.
#[test]
fn a_table_of_link_scoped_defaults_has_no_gateway() {
    let table = "\
default            link#22            UCSIg           bridge100      !
default            link#11            UCSIg           bridge0
";
    assert_eq!(gateway_from_netstat(table), None);
    assert_eq!(gateway_from_netstat(""), None);
    assert_eq!(gateway_from_netstat("Destination Gateway Flags\n"), None);
}

/// The Linux reading, including the byte order the kernel writes.
///
/// `0103A8C0` little-endian is `192.168.3.1`. The row order is the kernel's, and the second row
/// carries the `00000000` destination that makes it the default.
#[test]
fn the_gateway_is_read_from_the_linux_route_table() {
    let table = "\
Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
eth0\t00000000\t0103A8C0\t0003\t0\t0\t0\t00000000\t0\t0\t0
eth0\t0003A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0
";
    assert_eq!(
        gateway_from_proc_net_route(table),
        Some("192.168.3.1".parse().unwrap())
    );
}

/// A default route with no next hop is an interface route, not a gateway.
///
/// The kernel writes `00000000` for both the destination and the gateway on a link-scope default,
/// and returning `0.0.0.0` as a next hop would produce a rule that routes to nowhere.
#[test]
fn a_link_scoped_default_is_not_a_gateway_on_linux() {
    let table = "\
Iface\tDestination\tGateway \tFlags
tun0\t00000000\t00000000\t0001
";
    assert_eq!(gateway_from_proc_net_route(table), None);
    assert_eq!(gateway_from_proc_net_route("Iface\tDestination\n"), None);
}

/// The CIDR form keeps the host's own address, because a packet filter normalises it itself.
///
/// Asserted as a literal so that a future edit which masks the address fails here: the interface
/// this rule is built for is `192.168.64.1/24`, and `192.168.64.0/24` would be this module
/// deciding what the interface's network is rather than reporting what it is numbered on.
#[test]
fn the_container_router_network_is_a_host_prefix_pair() {
    let router = ContainerRouter {
        interface: "bridge100".to_owned(),
        address: "192.168.64.1".parse().unwrap(),
        prefix_len: 24,
    };
    assert_eq!(router.network(), "192.168.64.1/24");
}

/// The enumeration is infallible and never reports an unspecified address as a source.
#[test]
fn asking_for_the_container_router_networks_is_infallible() {
    let networks = container_router_networks();
    assert!(
        networks
            .windows(2)
            .all(|pair| pair[0].interface < pair[1].interface)
    );
    assert!(
        networks.iter().all(
            |router| !router.address.is_unspecified() && is_container_router(&router.interface)
        )
    );
}
