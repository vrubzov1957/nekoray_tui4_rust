//! The machine's own address on the local network.
//!
//! One question only: *which `IPv4` address would another device on this LAN reach this machine on.*
//! The `m` window needs it to print an address a user can paste into a client on another machine,
//! because the runtime binds a LAN-shared SOCKS listener on `0.0.0.0` and `0.0.0.0` is not something
//! anyone can dial.
//!
//! # Why the interface list and not the default route
//!
//! The obvious answer is the UDP-connect trick: connect a datagram socket to a public address, send
//! nothing, and read back the local address the kernel picked. One syscall, no dependency — and it
//! was this module's whole implementation until a machine with the TUN plane up reported
//! **`172.19.0.1`**, the tunnel's own address, as "This machine on the LAN".
//!
//! The trick answers *which interface holds the route to a destination*, and on a machine running
//! this product's TUN plane that interface is the tunnel. `auto_route` installs a `/1` split default
//! route on `utunN`, so every routable destination — including the `8.8.8.8` the trick dials — is
//! matched there first. The address it returns is real, dialable from this machine, and wrong for
//! the question: no device on the LAN can reach this machine at its tunnel address.
//!
//! The question is about an **interface**, so it is answered by looking at interfaces. The default
//! route still contributes, but as a **tie-breaker between candidates that survived the interface
//! filter** rather than as the answer: when the tunnel holds the default route its address matches no
//! candidate, the hint is discarded, and the ranking decides. That keeps the trick's one genuinely
//! useful property — it names the interface the machine actually leaves through — without letting it
//! name an interface that cannot answer.

use if_addrs::IfAddr;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

/// An interface that could carry the machine's LAN address, as interface enumeration found it.
///
/// The name is carried because the address alone is not auditable: `192.168.3.2` on `en0` is the
/// answer, the same address on `bridge100` would be a virtual machine's network, and a user reading
/// the `m` window has no way to tell them apart. Printing the name is what makes the choice
/// checkable against `ifconfig`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanInterface {
    /// The interface's name, as the operating system spells it (`en0`, `eth0`, `Wi-Fi`).
    pub name: String,
    /// The interface's `IPv4` address.
    pub address: Ipv4Addr,
    /// The length of the interface's prefix — `/24` on a typical LAN, `/30` on a point-to-point
    /// tunnel. Only used to rank two otherwise-equal candidates.
    pub prefix_len: u8,
}

/// The interface another device on this LAN would reach this machine on, if there is one.
///
/// `None` when no interface qualifies: a machine that is offline, IPv6-only, or whose only addresses
/// are loopback, link-local or virtual. Callers treat that as "say nothing" — they print the
/// loopback endpoint, which is always dialable from this machine, rather than the unusable wildcard.
#[must_use]
pub fn lan_interface() -> Option<LanInterface> {
    resolve_lan(if_addrs::get_if_addrs(), route_hint)
}

/// The one place the address is decided, as a pure function of what enumeration said (`R-06`).
///
/// # The fallback is on `Err`, and that is the whole point
///
/// `ADR-0053` decision 1 makes the UDP-connect trick a fallback **only for a failed enumeration**, and
/// this signature is what makes that rule checkable: the enumeration's `Result` is passed in whole, so
/// the `Ok` arm cannot reach the hint as an answer. The version before this one could — it built its
/// candidate list from `get_if_addrs().unwrap_or_default()`, which erases the `Err` and leaves an
/// empty list, and then ran `.or_else(|| hint.map(without_name))` on the *result of choosing from that
/// list*. On a machine whose only routable address is its own TUN — the exact machine the module was
/// rewritten for — choosing from the real list correctly returned `None` and the `or_else` immediately
/// substituted the tunnel address the default route pointed at. The comment described the fallback as
/// "only when enumeration found nothing" while the code applied it whenever enumeration found nothing
/// *usable*, which is a different and much larger set.
///
/// Taking `std::io::Result` rather than `&[Interface]` is therefore not a style choice: it is the only
/// shape in which "enumeration failed" and "enumeration succeeded and found no LAN address" are
/// distinguishable at the call site, and it is what makes the regression a unit test
/// (`a_failed_enumeration_falls_back_and_a_successful_one_does_not`) rather than a comment.
///
/// `hint` is a closure rather than a value so that the UDP socket is not opened at all when the
/// enumeration succeeded — the common case, and the one on the `m` window's refresh path.
#[must_use]
pub fn resolve_lan(
    enumerated: std::io::Result<Vec<if_addrs::Interface>>,
    hint: impl FnOnce() -> Option<Ipv4Addr>,
) -> Option<LanInterface> {
    match enumerated {
        Ok(list) => choose_lan(&candidates(&list), hint()),
        Err(_) => hint().map(without_name),
    }
}

/// Every LAN address the machine holds, best first, for the modal's `Tab` to walk (`D-08`).
///
/// The ranking is [`choose_lan`]'s own, so the first element **is** what [`lan_interface`] returns —
/// a list whose head disagreed with the chosen answer would let a user `Tab` away from the address the
/// `m` window shows and back into an inconsistency nobody could explain.
///
/// The virtual interfaces are filtered out here too, not only in [`choose_lan`]: `Tab` walks this
/// list, and a tunnel or a container bridge reachable by `Tab` would be an address the interface
/// offers a user that no device on the LAN can dial — the one claim `HB` §9.7 forbids outright.
///
/// On a failed enumeration the list is the single route-hint entry, or empty when there is no hint.
/// The hint is *not* offered as a `Tab` candidate when enumeration succeeded: it names no interface
/// (`"the default route"`) and would rank against real ones on a rule about interfaces.
#[must_use]
pub fn lan_candidates(
    enumerated: std::io::Result<Vec<if_addrs::Interface>>,
    hint: impl FnOnce() -> Option<Ipv4Addr>,
) -> Vec<LanInterface> {
    match enumerated {
        Ok(list) => ranked(&candidates(&list), hint()),
        Err(_) => hint().map(without_name).into_iter().collect(),
    }
}

/// Every LAN address this machine holds, best first — the sampling entry point (`D-08`, `R-05`).
///
/// The impure twin of [`lan_candidates`], in the same relation [`lan_interface`] has to
/// [`resolve_lan`]: it supplies the two arguments the pure function takes. It exists because the
/// caller that needs the whole list — the Share modal's `Tab` — is the TUI, which depends on this
/// crate and **not** on `if-addrs`, so it has no way to enumerate for itself. Calling this instead of
/// adding a second dependency edge is the cheaper of the two, and it keeps the "which interfaces are
/// LAN candidates" policy in the one module that documents it.
///
/// Sampling is a syscall plus a UDP socket, so callers must call it on a keystroke and never on a draw
/// path (`R-05`).
#[must_use]
pub fn lan_addresses() -> Vec<LanInterface> {
    lan_candidates(if_addrs::get_if_addrs(), route_hint)
}

/// The machine's own `IPv4` address on the local network, if there is one.
///
/// The address half of [`lan_interface`], for the callers that only print it.
#[must_use]
pub fn local_ipv4() -> Option<Ipv4Addr> {
    lan_interface().map(|interface| interface.address)
}

/// Whether `addr` can be bound right now — a `bind` probe and an immediate close (snapshot handbook
/// §12.3).
///
/// # Why a probe and not a table
///
/// The caller is a restore deciding whether a pinned AUX port is still available, and the only
/// authority on that is the kernel: a port a foreign process holds, a port a container published, a
/// port left in `TIME_WAIT` by something else — all of them are "no" and none of them is written
/// down anywhere this process can read. `TcpListener::bind` asks the kernel directly, and the
/// listener is dropped on the same line, so the probe does not hold the port it just proved free.
///
/// # The address is the caller's decision
///
/// `addr` carries the interface as well as the port, and the caller chooses it: `0.0.0.0` for a
/// LAN-shared channel (which is how the runtime binds it), `127.0.0.1` otherwise. A probe on
/// loopback would call a port free that a `0.0.0.0` listener already holds, so the two must not be
/// conflated.
///
/// A port our **own** runtime already holds must be excluded by the caller before it gets here:
/// this probe would truthfully report it as busy, and the busy process would be us.
#[must_use]
pub fn port_is_free(addr: SocketAddr) -> bool {
    std::net::TcpListener::bind(addr).is_ok()
}

/// An address found by the UDP-connect trick, named after the interface it was found on.
///
/// A last resort, and documented as one: [`resolve_lan`] reaches it only when enumeration **failed**,
/// which is the case where the trick's answer is the only address-shaped thing available. It is *not*
/// used to choose among enumerated candidates — there it is only the tie-breaker [`preference_key`]
/// documents, and an address that matches no candidate is simply discarded.
fn without_name(address: Ipv4Addr) -> LanInterface {
    LanInterface {
        name: "the default route".to_owned(),
        address,
        prefix_len: 0,
    }
}

/// The address the kernel would use to leave the machine for a public destination.
///
/// The kernel performs the route lookup; nothing is sent. This is the UDP-connect trick, kept for
/// the two jobs it is still good for: ranking enumerated candidates, and answering when enumeration
/// itself fails.
fn route_hint() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // A routable address chosen only so the kernel performs the route lookup.
    socket.connect((Ipv4Addr::new(8, 8, 8, 8), 80)).ok()?;
    match socket.local_addr().ok()? {
        SocketAddr::V4(addr)
            if !addr.ip().is_unspecified()
                && !addr.ip().is_loopback()
                && !addr.ip().is_link_local() =>
        {
            Some(*addr.ip())
        }
        _ => None,
    }
}

/// Every `IPv4` address the machine holds, as candidates for the LAN address.
fn candidates(enumerated: &[if_addrs::Interface]) -> Vec<LanInterface> {
    enumerated
        .iter()
        .filter_map(|interface| match &interface.addr {
            IfAddr::V4(v4) => Some(LanInterface {
                name: interface.name.clone(),
                address: v4.ip,
                prefix_len: v4.prefixlen,
            }),
            IfAddr::V6(_) => None,
        })
        .collect()
}

/// Interface-name prefixes that never carry the address another device dials.
///
/// Name-based rather than flag-based, and deliberately so: a tunnel, a bridge, a container bridge and
/// a virtual-machine network are all *up* and all carry a routable private address, so no flag
/// distinguishes them from `en0` — the operating systems' own naming conventions do. The list is the
/// union of the three platforms this product runs on, matched case-insensitively against the start of
/// the name.
///
/// A machine whose physical interface is *also* named from this list would be excluded, which is why
/// the list holds no bare `en`, `eth`, `wlan` or `Wi-Fi`: those are the names the answer usually has.
const VIRTUAL_PREFIXES: &[&str] = &[
    // Tunnels, the reason this list exists: the product's own TUN plane and every VPN a user may run
    // alongside it.
    "utun",
    "tun",
    "tap",
    "wg",
    "ipsec",
    "ppp",
    "gpd",
    "gif",
    "stf",
    "nordlynx",
    "tailscale",
    "zerotier",
    "zt",
    "ham",
    "radmin",
    // Bridges and virtual-machine networks: Colima/Lima's `bridge100`, Docker Desktop's
    // `bridge101`, and the virtual NICs of every hypervisor a developer machine tends to carry.
    "bridge",
    "vmnet",
    "vnic",
    "vethernet",
    "vmware",
    "virtualbox",
    "vbox",
    "hyper-v",
    "wsl",
    // Container bridges, which are host-side and private and would otherwise out-rank a physical
    // interface on prefix length alone.
    "docker",
    "podman",
    "cni",
    "br-",
    "virbr",
    "veth",
    // Loopback and the macOS wireless-side interfaces that hold no dialable address.
    "lo",
    "llw",
    "awdl",
    "anpi",
    "ap",
];

/// Whether a candidate survived the interface filter: a real, routable, non-virtual LAN address.
///
/// Operational status is deliberately **not** part of this: a disconnected `en0` keeps its address and
/// keeps `IFF_UP` on macOS, so filtering on it would reject the answer on a machine whose cable is out
/// while accepting the same address back the moment it is plugged in. The filter is about *what kind*
/// of interface this is, which is what makes the answer stable.
fn is_usable(candidate: &LanInterface) -> bool {
    !candidate.address.is_unspecified()
        && !candidate.address.is_loopback()
        && !candidate.address.is_link_local()
        && !candidate.address.is_multicast()
        && !candidate.address.is_broadcast()
        && !candidate.address.is_documentation()
        && !is_virtual(&candidate.name)
}

/// Whether an interface name is one of the virtual kinds that cannot be the answer.
fn is_virtual(name: &str) -> bool {
    let lowered = name.to_ascii_lowercase();
    VIRTUAL_PREFIXES
        .iter()
        .any(|prefix| lowered.starts_with(prefix))
}

/// Interface-name prefixes that carry a container runtime's traffic.
///
/// A *narrower* list than [`VIRTUAL_PREFIXES`], because it answers a different question. That one
/// asks "could this interface be the LAN address" and therefore has to exclude every tunnel; this one
/// asks "does traffic arriving on this interface come out of a container", which is what the TUN
/// plane has to know before it decides what to capture. A tunnel is not a container router and a
/// container bridge is not a tunnel, and a single list would have to be the union of both — which is
/// how a rule about one question ends up silently answering the other.
///
/// These are the host-side ends: on Linux the bridge the containers are attached to (`docker0`, a
/// Compose network's `br-…`, and the other engines' equivalents), on macOS the virtual machine's
/// `bridgeNNN`, which is the hop the container traffic takes into the host's own routing table.
const CONTAINER_ROUTER_PREFIXES: &[&str] = &[
    "docker", "br-", "podman", "cni", "virbr", "veth", "lxcbr", "bridge", "vmnet",
];

/// Whether an interface name belongs to a container runtime's host-side network.
fn is_container_router(name: &str) -> bool {
    let lowered = name.to_ascii_lowercase();
    CONTAINER_ROUTER_PREFIXES
        .iter()
        .any(|prefix| lowered.starts_with(prefix))
}

/// The host-side interfaces a container runtime's traffic arrives on, sorted and deduplicated.
///
/// Enumeration only reports an interface that holds an address, which is the right filter here: a
/// Linux `veth` pair is the container's end and has none, while the bridge it is enslaved to does.
/// An empty list is a normal answer — a machine with no container runtime, or a runtime whose bridge
/// the caller does not recognise — and callers treat it as "nothing to exclude" rather than as an
/// error, because a TUN that excludes nothing is the behaviour this product had before the question
/// was asked.
#[must_use]
pub fn container_router_interfaces() -> Vec<String> {
    let mut names = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|interface| interface.name)
        .filter(|name| is_container_router(name))
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    names
}

/// A container runtime's host-side network, as the host itself is numbered on it.
///
/// The name is not enough for a packet filter. A rule that keeps the container router's traffic out of
/// a tunnel has to say **whose** traffic, and on the host that is the *virtual machine's* address
/// arriving on this interface — not the container's, which the runtime has already translated away by
/// the time the host sees a packet. So the address and the prefix travel with the name, and
/// [`Self::network`] renders the one form a `from` clause takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerRouter {
    /// The interface's name, as the operating system spells it (`bridge100`, `docker0`).
    pub interface: String,
    /// The host's own `IPv4` address on that network.
    pub address: Ipv4Addr,
    /// The length of the interface's prefix.
    pub prefix_len: u8,
}

impl ContainerRouter {
    /// The network in CIDR form, which is what a packet filter's `from` clause wants.
    ///
    /// The host's own address rather than the masked network address, deliberately: a packet filter
    /// normalises a host/prefix pair itself, and masking here would be this module inventing a second
    /// opinion about what the interface's network is.
    #[must_use]
    pub fn network(&self) -> String {
        format!("{}/{}", self.address, self.prefix_len)
    }
}

/// The host-side container-runtime networks, each with the host's own address on it.
///
/// The address-carrying counterpart of [`container_router_interfaces`], and the same enumeration and
/// the same name rule — a second list here would be a second answer to "which interfaces are a
/// container runtime's", and the two would drift. An interface with no `IPv4` address is skipped
/// rather than reported with a placeholder: a rule naming `0.0.0.0/0` as a *source* would redirect
/// the whole internet.
#[must_use]
pub fn container_router_networks() -> Vec<ContainerRouter> {
    let mut networks = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match &interface.addr {
            IfAddr::V4(v4) if is_container_router(&interface.name) && !v4.ip.is_unspecified() => {
                Some(ContainerRouter {
                    interface: interface.name.clone(),
                    address: v4.ip,
                    prefix_len: v4.prefixlen,
                })
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    networks.sort_by(|left, right| left.interface.cmp(&right.interface));
    networks.dedup_by(|left, right| left.interface == right.interface);
    networks
}

/// Every network this machine holds an `IPv4` address on, in CIDR form, sorted and deduplicated.
///
/// The destinations reachable without a router — and therefore the ones a rule that redirects traffic
/// to a *gateway* has to leave alone. It is the whole interface list rather than a selection on
/// purpose: the question is "is this destination already on a network this machine is on", and any
/// selection would be a second opinion about that. A rule that answered it wrongly would send a
/// machine's traffic for its own local networks out to its router and back, or worse, into a tunnel.
#[must_use]
pub fn host_networks() -> Vec<String> {
    let mut networks = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match &interface.addr {
            IfAddr::V4(v4) if !v4.ip.is_unspecified() => {
                Some(format!("{}/{}", v4.ip, v4.prefixlen))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    networks.sort_unstable();
    networks.dedup();
    networks
}

/// The next hop of the machine's `IPv4` default route, if the platform will say.
///
/// `None` is a normal answer and callers must treat it as one: a machine with no default route has no
/// gateway, and a platform this module has no reader for has no answer. It is deliberately not an
/// error — the caller decides whether the mechanism it is building can do without the value.
///
/// # Why the platform's own table rather than a socket
///
/// There is no socket option that returns a gateway: a connected datagram socket reports the local
/// *address* the kernel would use, not the next hop it would use to get there. So the answer is read
/// from the routing table, and the reading is a pure function of its text — [`gateway_from_netstat`]
/// and [`gateway_from_proc_net_route`] — so the parsing is a test rather than a comment.
#[must_use]
pub fn default_gateway_v4() -> Option<Ipv4Addr> {
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("/usr/sbin/netstat")
            .args(["-rn", "-f", "inet"])
            .output()
            .ok()?;
        gateway_from_netstat(&String::from_utf8_lossy(&output.stdout))
    }
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/net/route").ok()?;
        gateway_from_proc_net_route(&text)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        // Windows: the next hop lives in the routing table behind `Get-NetRoute`, and the product has
        // no reader for it. Said as `None` rather than guessed, because a wrong gateway in a
        // `route-to` rule sends a machine's container traffic to a host that is not its router.
        None
    }
}

/// The `IPv4` default route's gateway, read out of `netstat -rn -f inet` (macOS).
///
/// The first `default` row whose second column is an address. The second column is *not* always one:
/// a virtual machine's bridge contributes `default link#22 …`, and a `link#` spelling is a route
/// bound to an interface rather than a next hop, so it is skipped rather than parsed into a wrong
/// answer.
#[must_use]
pub fn gateway_from_netstat(output: &str) -> Option<Ipv4Addr> {
    output.lines().find_map(|line| {
        let mut columns = line.split_whitespace();
        if columns.next() != Some("default") {
            return None;
        }
        columns.next()?.parse().ok()
    })
}

/// The `IPv4` default route's gateway, read out of `/proc/net/route` (Linux).
///
/// The kernel writes the gateway in hexadecimal, little-endian, so `0103A8C0` is `192.168.3.1`. A row
/// whose destination is `00000000` is the default route. A gateway of `00000000` is a link-scope
/// route with no next hop — an interface route, not a gateway — and is skipped for the same reason
/// macOS's `link#` rows are.
#[must_use]
pub fn gateway_from_proc_net_route(text: &str) -> Option<Ipv4Addr> {
    text.lines().skip(1).find_map(|line| {
        let mut columns = line.split_whitespace();
        let _interface = columns.next()?;
        if columns.next()? != "00000000" {
            return None;
        }
        let raw = u32::from_str_radix(columns.next()?, 16).ok()?;
        let address = Ipv4Addr::from(raw.to_le_bytes());
        (address != Ipv4Addr::UNSPECIFIED).then_some(address)
    })
}

/// The ranking key, smallest wins. Documented as a tuple because the order *is* the policy.
///
/// 1. The interface the default route leaves through, when that interface survived the filter — the
///    one signal that distinguishes two physical interfaces on two real networks.
/// 2. A private address, because a LAN is usually one; a machine on a public subnet still wins by
///    elimination when it is the only candidate.
/// 3. The wider prefix, because a `/24` LAN outranks a `/30` point-to-point link.
/// 4. The name, so the answer is stable across calls and machines with equal candidates.
fn preference_key(candidate: &LanInterface, hint: Option<Ipv4Addr>) -> (u8, u8, u8, &str) {
    (
        u8::from(Some(candidate.address) != hint),
        u8::from(!candidate.address.is_private()),
        candidate.prefix_len,
        candidate.name.as_str(),
    )
}

/// Pick the LAN address from the candidates, or `None` when none of them qualifies.
///
/// A pure function over a list, which is what makes the policy testable without a machine: the
/// regression that produced this module — a TUN and a virtual-machine bridge alongside `en0` — is a
/// test case rather than a comment.
fn choose_lan(candidates: &[LanInterface], hint: Option<Ipv4Addr>) -> Option<LanInterface> {
    ranked(candidates, hint).into_iter().next()
}

/// The candidates that survived the filter, best first — the shared ranking behind
/// [`choose_lan`] and [`lan_candidates`].
///
/// One function rather than the same `filter`/`sort` pair written twice, because the two callers must
/// agree: `lan_candidates(...)[0]` has to be `lan_interface()`, and two copies of a ranking policy
/// are two policies the moment either is edited.
fn ranked(candidates: &[LanInterface], hint: Option<Ipv4Addr>) -> Vec<LanInterface> {
    let mut usable = candidates
        .iter()
        .filter(|candidate| is_usable(candidate))
        .cloned()
        .collect::<Vec<_>>();
    usable.sort_by(|left, right| preference_key(left, hint).cmp(&preference_key(right, hint)));
    usable
}

#[cfg(test)]
mod tests {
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
        assert!(networks.iter().all(
            |router| !router.address.is_unspecified() && is_container_router(&router.interface)
        ));
    }
}
