//! Whether the resolver's published port actually exists on **this host** (ADR-0070, ADR-0071).
//!
//! # The question a canary cannot answer
//!
//! The canary sends a real DNS query to the resolver's endpoint and, when nothing comes back, can
//! only say *that* nothing came back. On a machine where the container runtime never created the
//! published mapping, that sentence is true and useless: the resolver is healthy, its container is
//! up, and the reason for the silence is one layer below both of them.
//!
//! So the engine asks this module a second, cheaper question before it blames the resolver: *does
//! anything on this host accept a connection on that port?* A refusal is proof that the mapping is
//! absent, which is a different repair from "the resolver is up and its upstreams are being forged".
//!
//! # Why the check is over TCP, and what that does not prove
//!
//! A TCP connect is the only honest probe available: it either completes, is refused, or says
//! nothing. UDP has no such handshake — a datagram to a closed port is indistinguishable from one
//! to a silent listener until an ICMP error arrives, and on loopback that error is not reliable. So
//! [`HostPortState::Listening`] means "the port exists on the host", **not** "the resolver answers":
//! the query that failed was still sent over UDP, and a runtime that forwards TCP and drops UDP
//! reads exactly like this. The engine's message says so in as many words.
//!
//! # And what `Listening` does not prove either: that the listener is *ours*
//!
//! Measured on macOS 26: `mDNSResponder` holds a wildcard listener on port 53, so a connection to
//! `127.0.0.1:53` is accepted and then closed with no data while nothing of ours is listening there
//! at all. `Listening` is therefore "the port is occupied", which is a reason **not** to say "the
//! container is reachable" — and the reason the endpoint is a discovered address rather than the
//! loopback constant (ADR-0071): on a machine whose runtime is a virtual machine, the address that
//! matters is that machine's own, and it is not occupied by anything.

use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// What this host's side of the resolver's published port looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostPortState {
    /// A connection was accepted, so something is listening on the port.
    ///
    /// Not a statement about DNS: see the module docs. A runtime that forwards TCP and not UDP
    /// produces this state while every UDP query still times out.
    Listening,
    /// The connection was **refused**, which is proof that nothing is listening.
    ///
    /// Refused rather than timed out on purpose — only an active refusal is evidence. A timeout is
    /// [`Self::Unknown`], because a firewall that drops packets looks the same as a port that is
    /// not there, and guessing between them would put a wrong sentence in front of the user.
    Absent,
    /// The attempt produced no answer, or failed in a way that names nothing.
    Unknown,
}

/// Ask this host whether `addr` has a listener, without sending any DNS traffic.
///
/// # Why a refused connection is the answer worth having
///
/// The three outcomes are three different repairs, and the state is the whole point of the module:
/// [`HostPortState::Absent`] means the container's published mapping never reached the host,
/// [`HostPortState::Listening`] means it did and the resolver is the thing to look at, and
/// [`HostPortState::Unknown`] means this check has nothing to say.
#[must_use]
pub fn host_port_state(addr: SocketAddr, timeout: Duration) -> HostPortState {
    match TcpStream::connect_timeout(&addr, timeout) {
        Ok(_) => HostPortState::Listening,
        Err(error) => match error.kind() {
            std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted => HostPortState::Absent,
            _ => HostPortState::Unknown,
        },
    }
}

/// What to tell a user whose host has no listener on the resolver's port.
///
/// Platform-specific because the reason is: on Linux and Windows the container runtime binds the
/// port itself and its absence means the container is not running or something else holds 53, while
/// on macOS the address that matters is the runtime's own and its absence means the runtime this
/// build asked is not the one running.
///
/// Named after ADR-0070 and ADR-0071, which record the measurements behind each sentence.
#[must_use]
pub const fn absent_hint() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "on macOS the resolver is published on the container runtime's own address — a Colima VM, \
         which this machine reaches directly over the runtime's host-only network — and never on \
         loopback, where the runtime's unprivileged port forwarder cannot bind a privileged port and \
         macOS's own mDNSResponder holds a wildcard listener besides. An address that accepts no \
         connection means the runtime this build asked is not the one running: check `colima status` \
         (ADR-0070, ADR-0071)"
    }
    #[cfg(target_os = "linux")]
    {
        "check that the container is running and that nothing else holds port 53 \
         (ss -lntup); the docker daemon binds the published port itself (ADR-0070)"
    }
    #[cfg(windows)]
    {
        "check that the container is running and that port 53 is not reserved or held by \
         another service (netsh interface ipv4 show excludedportrange protocol=tcp) (ADR-0070)"
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        "this platform has no recorded mechanism for publishing the resolver's port (ADR-0070)"
    }
}

/// What to tell a user whose port is occupied but does not carry the resolver's answers.
///
/// A **different** sentence from [`absent_hint`], because it is a different observation and a
/// different repair. Measured on macOS: a TCP connection to the published port is accepted while a
/// UDP query to the same port never reaches the container. The port is therefore *occupied* and the
/// resolver is *unreachable*, and saying "the port is missing" here would send the user to check the
/// container instead of the address.
///
/// The macOS arm carries the loopback-fallback repair specifically, because that is the only way
/// this state is reached there: the runtime's own address is not occupied by anything, so an
/// occupied port on that platform means the endpoint fell back to loopback.
#[must_use]
pub const fn udp_hint() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "something accepts a connection there but the UDP query did not reach the resolver. If the \
         address is 127.0.0.1 then this build fell back to loopback because the runtime's own \
         address could not be discovered — and Colima's default SSH forwarder can publish neither a \
         privileged loopback port nor any UDP at all. `colima status --json` names the address that \
         works (ADR-0070, ADR-0071)"
    }
    #[cfg(target_os = "linux")]
    {
        "the published mapping carries TCP but no UDP; check that the UDP half of the mapping \
         exists (`docker port <name>`) and that no firewall drops UDP to loopback (ADR-0070)"
    }
    #[cfg(windows)]
    {
        "the published mapping carries TCP but no UDP; check the UDP half of the mapping \
         (`docker port <name>`) and whether a VPN or endpoint-protection driver is filtering \
         loopback UDP (ADR-0070)"
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        "this platform has no recorded mechanism for carrying UDP to the resolver (ADR-0070)"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};

    /// A bound listener is seen, and a port that was just released is not.
    ///
    /// The released port is asserted as "not listening" rather than "absent": a connect to a port
    /// nothing holds is refused on every platform this product builds on, but the assertion is
    /// written against the property the caller actually branches on, so a platform that answered
    /// with a timeout instead would fail the test rather than silently take the wrong branch.
    #[test]
    fn a_bound_listener_is_listening_and_a_released_port_is_not() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let bound = listener.local_addr().expect("addr");
        assert_eq!(
            host_port_state(bound, Duration::from_millis(500)),
            HostPortState::Listening
        );

        let released = bound;
        drop(listener);
        assert_ne!(
            host_port_state(released, Duration::from_millis(500)),
            HostPortState::Listening
        );
    }

    /// The hint is a sentence, not an empty string, and it names the decision that explains it.
    ///
    /// Every platform arm must carry it, because the caller puts this string in front of a user with
    /// no other context — a blank detail is the failure mode this test exists to prevent.
    #[test]
    fn the_absent_hint_is_a_sentence_that_names_the_adr() {
        let hint = absent_hint();
        assert!(
            hint.len() > 40,
            "the hint must explain, not label: {hint:?}"
        );
        assert!(hint.contains("ADR-0070"), "the hint must name the record");
    }

    /// The two hints are different sentences about different observations.
    ///
    /// A port that is present and does not carry UDP is not a port that is missing, and the two
    /// repairs are not the same one. Collapsing them would put the user back where they started: a
    /// true sentence pointing at the wrong component.
    #[test]
    fn the_udp_hint_says_something_else_than_the_absent_hint() {
        let udp = udp_hint();
        assert!(udp.len() > 40, "the hint must explain, not label: {udp:?}");
        assert!(udp.contains("ADR-0070"), "the hint must name the record");
        assert_ne!(udp, absent_hint());
    }

    /// The three states are distinct, so a caller cannot collapse "no evidence" into "absent".
    #[test]
    fn the_states_are_distinguishable() {
        assert_ne!(HostPortState::Absent, HostPortState::Unknown);
        assert_ne!(HostPortState::Absent, HostPortState::Listening);
        assert_ne!(HostPortState::Listening, HostPortState::Unknown);
    }

    /// The macOS hints name the repair that exists, not the one that was superseded.
    ///
    /// ADR-0070's recorded repair was a runtime setting (`--port-forwarder grpc`) plus a `pf` anchor.
    /// The measurement in ADR-0071 made both unnecessary on macOS — the resolver is published on the
    /// VM's own address, so no forwarder is involved at all — and a hint that still told a user to
    /// restart Colima would be advice that cannot fix the state it is shown in.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_hints_name_the_runtimes_own_address() {
        for hint in [absent_hint(), udp_hint()] {
            assert!(
                hint.contains("runtime's own"),
                "the repair is the runtime's own address: {hint}"
            );
            assert!(
                !hint.contains("--port-forwarder"),
                "a forwarder setting no longer changes this state: {hint}"
            );
        }
    }
}
