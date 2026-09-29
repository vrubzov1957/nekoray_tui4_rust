//! The machine's own address on the local network.
//!
//! One question only: *which IPv4 address would another device on this LAN reach this machine on.*
//! The `m` window needs it to print an address a user can paste into a client on another machine,
//! because the runtime binds a LAN-shared SOCKS listener on `0.0.0.0` and `0.0.0.0` is not something
//! anyone can dial.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

/// An address other devices on this LAN can reach this machine on, if there is one.
///
/// # Why the UDP-connect trick rather than interface enumeration
///
/// The kernel already knows which interface a packet to the wider network would leave through.
/// Binding an ephemeral UDP socket and *connecting* it — which sends nothing — makes the kernel
/// choose that interface and record its local address. Enumerating interfaces instead would mean a
/// dependency (or per-platform code) only to pick among addresses with no route.
///
/// `None` when there is no such route: a machine that is offline, or IPv6-only, or whose only
/// interface is loopback. Callers treat that as "say nothing" — they print the loopback endpoint,
/// which is always dialable from this machine, rather than the unusable wildcard.
#[must_use]
pub fn local_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // A routable address chosen only so the kernel performs the route lookup; nothing is sent.
    socket.connect((Ipv4Addr::new(8, 8, 8, 8), 80)).ok()?;
    match socket.local_addr().ok()? {
        SocketAddr::V4(addr) if !addr.ip().is_unspecified() && !addr.ip().is_loopback() => {
            Some(*addr.ip())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
