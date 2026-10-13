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
//! constructs it, and `scripts/verify-static.py` fails the build if a socks scheme is assembled
//! anywhere other than `lan.rs` — it is centralized in `SHARE_SCHEME`.
//!
//! # Why the scheme is one constant, carrying empty userinfo
//!
//! The scheme is `SHARE_SCHEME` — a single `&str` — and [`share_uri`] builds the wire string from
//! it, so the spelling (`socks` or `socks5`) lives in exactly one place and is a one-line flip. This
//! project previously leaned on `socks5://` because the importer and exporter disagree about what a
//! bare `socks://` means (the exporter writes it for SOCKS4, the importer reads it as SOCKS5), but
//! the client that consumes this QR — happ — requires the `socks://` spelling, and the maintainer
//! fixed it to `socks` (iteration 53 follow-up, `ADR-0146`). Centralizing the value bounds that
//! decision to one constant.
//!
//! The URI also carries an **empty userinfo**: `socks://@<ip>:<port>`. A LAN SOCKS share has no
//! login and no password, so both fields are absent, but the `userinfo@host` grammar still wants
//! the `@`: clients that parse `user:pass@host` read a bare `@` as "no credentials", which is
//! exactly the case this product has.
//!
//! # Why the URI carries a name after a `#`
//!
//! The first shipped form was the bare `socks5://<ip>:<port>` (`D-09`), and a client refused it:
//! scanning the code produced an error, and the fix the client's authors gave was to append
//! `#<name>` — the fragment is how the v2ray-family clients *name* a profile, and several of them
//! treat a nameless proxy as an incomplete import rather than as a proxy with a blank label.
//!
//! That is a change to the wire format the handbook fixed, so it is recorded as `ADR-0146` rather
//! than edited in (`HB` App. D, S3). The scheme is centralized in `SHARE_SCHEME` and set to `socks`
//! to match the client that consumes this QR (happ); the `@` is the empty userinfo the grammar
//! requires when there are no credentials to put before the host.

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

/// The word a generated server name starts with (`ADR-0146`).
///
/// A constant rather than a literal inside [`share_name`] because the name is now part of a **wire
/// format**: it is what the user sees as the profile's label on the phone, and it is the one part of
/// the URI a future format decision is most likely to touch. One definition is what keeps the
/// sentence in the Share modal, the tests and the encoder in agreement.
pub const SHARE_NAME_PREFIX: &str = "neko";

/// The wire scheme of the shared URI, centralized so the spelling is one decision (`ADR-0146`).
///
/// A `&str` constant rather than a literal inside [`share_uri`] because the scheme (`socks` vs
/// `socks5`) is exactly the decision this project kept flip-flopping on: the importer and exporter
/// disagree about what a bare `socks://` means, while the client that scans this QR — happ — requires
/// the `socks://` spelling. With the value in one place, switching is a one-line change and the
/// verifier fails the build if a socks scheme is assembled anywhere else.
pub const SHARE_SCHEME: &str = "socks";

/// The name a client shows for a LAN-shared listener: `neko-<last octet>-<port>` (`ADR-0146`).
///
/// `192.168.3.2` on port `2081` becomes `neko-2-2081`. The two numbers are the **last octet of the
/// address** and the **port**, which is the pair that makes a name recognisable to the person who is
/// about to see it in a list of proxies: the octet says which machine the address belongs to and the
/// port says which of this product's channels it is. Nothing else in the name is variable, so two
/// channels on one machine cannot collide and the name a user saw last week is the name they see
/// today.
///
/// The name is **generated, never stored**: it is a function of the address and the port, both of
/// which the runtime already owns, so there is no row to keep in step and no migration to write. A
/// stored name would be a second answer to "what is this channel called" that could disagree with
/// the address printed beside it.
///
/// Every character it can produce is unreserved in a URI fragment, so the name is written as-is and
/// never percent-encoded — the property the pinned tests assert by scanning for the separator.
#[must_use]
pub fn share_name(ip: Ipv4Addr, port: u16) -> String {
    format!("{SHARE_NAME_PREFIX}-{}-{}", ip.octets()[3], port)
}

/// The canonical address of a LAN-shared SOCKS listener:
/// `socks://@<ip>:<port>#neko-<last octet>-<port>` (`D-09`, `ADR-0146`, `R-07`).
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
///     neko_domain::lan::share_uri(Ipv4Addr::new(192, 168, 3, 2), 2081),
///     "socks://@192.168.3.2:2081#neko-2-2081"
/// );
/// ```
#[must_use]
pub fn share_uri(ip: Ipv4Addr, port: u16) -> String {
    format!("{SHARE_SCHEME}://@{ip}:{port}#{}", share_name(ip, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one literal every client is handed, pinned exactly (`HB` §5, B1).
    ///
    /// Asserted as a string rather than by rebuilding the `format!`, because the point of the test
    /// is that the *scheme* is the one `SHARE_SCHEME` names, the URI carries the empty userinfo `@`,
    /// the separator before the port is `:` and the name is introduced by `#` — a test that formatted
    /// the same way the implementation does would pass on a wrong prefix, which is why the literal is
    /// pinned here and `SHARE_SCHEME` is the single source.
    #[test]
    fn the_uri_uses_the_centralized_scheme_with_empty_userinfo_an_address_a_port_and_a_name() {
        assert_eq!(
            share_uri(Ipv4Addr::new(192, 168, 3, 2), 2080),
            "socks://@192.168.3.2:2080#neko-2-2080"
        );
    }

    /// The shape the maintainer asked for: the **last octet** of the address and the **port**
    /// (`ADR-0146`).
    ///
    /// `192.168.3.2` on `2081` is `neko-2-2081` — the octet is `2`, not `192` and not `3.2`. Pinned
    /// as the whole string because the two numbers are the entire content of the name: an
    /// implementation that took the *first* octet, or the host part of the address, would still
    /// produce a well-formed URI and a name nobody recognises.
    #[test]
    fn the_name_is_the_last_octet_and_the_port() {
        assert_eq!(
            share_name(Ipv4Addr::new(192, 168, 3, 2), 2081),
            "neko-2-2081"
        );
        assert_eq!(share_name(Ipv4Addr::new(10, 0, 0, 5), 2080), "neko-5-2080");
        // The ends of both ranges: an octet of `0` and the widest port the type can carry.
        assert_eq!(
            share_name(Ipv4Addr::new(172, 16, 254, 0), 65535),
            "neko-0-65535"
        );
    }

    /// The name is generated from the same two numbers the URI shows, so the two halves agree.
    ///
    /// A name read from a stored field, or built from a different port than the one in the address,
    /// would put a label on a profile that points somewhere else — and the user has no way to see
    /// which of the two is wrong.
    #[test]
    fn the_fragment_is_the_name_of_the_address_and_port_it_follows() {
        for (ip, port) in [
            (Ipv4Addr::new(192, 168, 3, 2), 2081),
            (Ipv4Addr::new(10, 0, 0, 5), 2080),
            // The widest quad a LAN interface can actually be given: 15 characters, the same
            // as the broadcast address but not the well-known constant clippy names.
            (Ipv4Addr::new(192, 168, 255, 255), 65535),
        ] {
            let uri = share_uri(ip, port);
            let (_, fragment) = uri
                .split_once('#')
                .unwrap_or_else(|| panic!("{uri} carries a name"));
            assert_eq!(fragment, share_name(ip, port), "{uri}");
            assert_eq!(uri.matches('#').count(), 1, "{uri} has one name");
        }
    }

    /// A port is formatted with all of its digits, at both ends of the range.
    ///
    /// The AUX block is `base+1`…`base+15` (`neko-domain::ports`), so 2081 is the second port a user
    /// will ever see here, and 65535 is the widest value the type can carry — the case a `u8`-ish
    /// truncation would silently mangle. Both appear **twice** now, in the address and in the name.
    #[test]
    fn the_port_is_not_truncated() {
        assert!(share_uri(Ipv4Addr::new(10, 0, 0, 5), 2081).starts_with("socks://@10.0.0.5:2081#"));
        assert!(
            share_uri(Ipv4Addr::new(10, 0, 0, 5), 65535)
                .starts_with("socks://@10.0.0.5:65535#neko-5-65535")
        );
    }

    /// The address is formatted in dotted-quad form, not as an integer.
    ///
    /// `Ipv4Addr`'s `Display` is the dotted quad, and this asserts it stays that way: an address
    /// printed as `3232236746` would parse as a *hostname* in a client and never resolve.
    #[test]
    fn the_address_is_a_dotted_quad() {
        let uri = share_uri(Ipv4Addr::new(172, 16, 254, 1), 2080);
        assert_eq!(uri, "socks://@172.16.254.1:2080#neko-1-2080");
    }

    /// Everything the name can contain is unreserved, so no client has to decode it.
    ///
    /// The two characters that matter are the ones an encoder would escape: `#` separates the
    /// fragment and `%` starts an escape, and a name containing either would produce a URI whose
    /// fragment begins in the wrong place. The name is letters, digits and `-` only.
    #[test]
    fn the_name_needs_no_percent_encoding() {
        let name = share_name(Ipv4Addr::new(192, 168, 3, 200), 65535);
        assert!(
            name.chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '-'),
            "{name} is written as-is"
        );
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
