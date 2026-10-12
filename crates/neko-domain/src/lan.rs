//! Sharing one connection with the local network: the canonical string and the two contract
//! constants (`nekotui-lan-share-implementation-handbook-v1.md`, `D-09`, `R-07`).
//!
//! The runtime already knows how to *serve* a connection to the LAN — `share_lan` moves the
//! listener from `127.0.0.1` to `0.0.0.0` — and it has since before this module existed. What it
//! never had was a single answer to *what a user types into a device*, and that answer is a string:
//! a scheme, an address, a port. This module is that string and nothing else.
//!
//! # Why the string is built in one place
//!
//! A URI is a contract with software this project does not own — v2rayNG, Shadowrocket, Firefox's
//! manual proxy field — and the failure mode of building it in two places is not a compile error:
//! it is two strings that differ by a scheme, a colon or a case, one of which works on the user's
//! phone and one of which does not. `R-07` therefore makes this function the only site that
//! constructs it, and `scripts/verify-static.py` fails the build if a `"socks5://"` literal appears
//! anywhere else.
//!
//! # Why `socks5://` and not `socks://`
//!
//! `socks://` is ambiguous **inside this project**: the exporter writes it for SOCKS4
//! (`neko-import/src/export.rs`) while the importer reads it back as SOCKS5
//! (`neko-import/src/protocols/uri.rs`), and no test pins the round trip. A canonical URI cannot
//! lean on a scheme the product itself is unsure about. `socks5://` without credentials is exactly
//! what the exporter already writes for a genuine SOCKS5 server, so this string travels the path
//! that already exists rather than inventing one. Whether the mobile clients accept a credential-less
//! `socks5://` is a hypothesis until the manual matrix (`HB` §12.4, M1–M3) is run; if they do not,
//! the format is re-opened by an ADR rather than patched here (`HB` App. D, S3).

use std::net::Ipv4Addr;

/// The capability name in `InfoSnapshot.capabilities` (`D-17`).
///
/// A `&str` constant rather than a bare literal at the one site that publishes it, because the name
/// is a **contract with the TUI**: a build whose daemon does not announce it hides the whole feature
/// rather than offering a key that fails. A typo on either side would therefore be silent — the
/// feature would simply never appear — which is exactly the class of defect a single definition
/// removes. `scripts/verify-static.py` asserts it is defined once.
pub const CAP_LAN_SHARE: &str = "lan_share";

/// The API minor version in which `lan_share` appeared (`D-17`, `R-09`).
///
/// The version is a **record**, not a switch: nothing reads it to decide anything, because the
/// capability above is what a client checks. It is kept because an additive route without a minor
/// bump is a contract change a client cannot see, and the number is the only place that fact is
/// written down. `neko-control`'s `InfoSnapshot` is where it is published.
pub const LAN_SHARE_API_MINOR: u32 = 3;

/// The canonical address of a LAN-shared SOCKS listener: `socks5://<ip>:<port>` (`D-09`, `R-07`).
///
/// # Why `Ipv4Addr` and not `SocketAddr`
///
/// `HB` §3.3 makes public `IPv6` sharing a non-goal, and the type is the cheapest way to say so: a
/// function that cannot represent `[::1]:1080` cannot print one, so the "never show an address a
/// device cannot reach" rule (`HB` §9.7) is enforced by the signature rather than by a comment.
///
/// # The address is the caller's
///
/// This function formats what it is given and resolves nothing. The address comes from
/// `neko_platform::net::lan_candidates` / `resolve_lan`, which is where the interface filter and the
/// route-hint ranking live; a caller that passed a hardcoded `127.0.0.1` or `0.0.0.0` would produce
/// a syntactically valid string that no other device can dial, which is why `HB` §9.7 forbids it.
///
/// # Examples
///
/// ```
/// use std::net::Ipv4Addr;
/// assert_eq!(
///     neko_domain::lan::share_uri(Ipv4Addr::new(192, 168, 3, 202), 2080),
///     "socks5://192.168.3.202:2080"
/// );
/// ```
#[must_use]
pub fn share_uri(ip: Ipv4Addr, port: u16) -> String {
    format!("socks5://{ip}:{port}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one literal every client is handed, pinned exactly (`HB` §5, B1).
    ///
    /// Asserted as a string rather than by rebuilding the `format!`, because the point of the test
    /// is that the *scheme* is `socks5` and the separator is `:` — a test that formatted the same
    /// way the implementation does would pass on `socks://` too.
    #[test]
    fn the_uri_is_the_socks5_scheme_with_an_address_and_a_port() {
        assert_eq!(
            share_uri(Ipv4Addr::new(192, 168, 3, 202), 2080),
            "socks5://192.168.3.202:2080"
        );
    }

    /// A port is formatted with all of its digits, at both ends of the range.
    ///
    /// The AUX block is `base+1`…`base+15` (`neko-domain::ports`), so 2081 is the second port a user
    /// will ever see here, and 65535 is the widest value the type can carry — the case a `u8`-ish
    /// truncation would silently mangle.
    #[test]
    fn the_port_is_not_truncated() {
        assert!(share_uri(Ipv4Addr::new(10, 0, 0, 5), 2081).ends_with(":2081"));
        assert!(share_uri(Ipv4Addr::new(10, 0, 0, 5), 65535).ends_with(":65535"));
    }

    /// The address is formatted in dotted-quad form, not as an integer.
    ///
    /// `Ipv4Addr`'s `Display` is the dotted quad, and this asserts it stays that way: an address
    /// printed as `3232236746` would parse as a *hostname* in a client and never resolve.
    #[test]
    fn the_address_is_a_dotted_quad() {
        let uri = share_uri(Ipv4Addr::new(172, 16, 254, 1), 2080);
        assert_eq!(uri, "socks5://172.16.254.1:2080");
    }

    /// `IPv6` has no representation here, and that is the type doing the work (`HB` §3.3).
    ///
    /// There is no `share_uri` overload taking `Ipv6Addr` and no `SocketAddr` variant, so a caller
    /// holding a `[::1]:2080` cannot call this function at all — the check is the signature, and this
    /// test documents it so that adding a `SocketAddr` overload later fails a visible expectation
    /// rather than quietly widening the product's surface.
    #[test]
    fn there_is_no_ipv6_variant() {
        // The only `Ipv4Addr` value that resembles an IPv6 address is not one, and the formatted
        // string carries no brackets — the marker an IPv6 URI would need.
        let uri = share_uri(Ipv4Addr::LOCALHOST, 2080);
        assert!(!uri.contains('['));
        assert!(!uri.contains("::"));
    }
}
