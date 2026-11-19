//! The endpoint pool and the WARP-profile entry points.
//!
//! # What moved, and why
//!
//! The `wg-quick`/`AmneziaWG` grammar itself — `PrivateKey`, `Address`, `MTU`, the `S`/`H`/`J`/`I`
//! parameters and the WARP-only classification — lives in [`neko_domain::wgconf`] since iteration 75.
//! The smart importer must read the same files as the acquisition path and must not depend on the
//! runtime, so the one grammar moved to the crate both already use. This module re-exports it under
//! the path every call site already names and keeps the half that is genuinely this subsystem's: the
//! endpoint pool the WARP attempts draw from.
//!
//! # The pool has a provenance
//!
//! The prefixes and ports are data from the generator this subsystem was measured against, not a
//! guess; the doc comments on [`ENDPOINT_PREFIXES`] and [`ENDPOINT_PORTS`] carry the source.

pub use neko_domain::wgconf::{UNDIALLABLE_ENDPOINT_HOSTS, WgImport, parse};
pub use neko_domain::{WARP_PEER_PUBLIC_KEY, WgAccount};

/// The WARP endpoint address prefixes the generator draws from (MIT,
/// `warp-config-generator-vercel/lib/endpoint-pool.ts`; attribution in `THIRD_PARTY_NOTICES`).
///
/// A `/24` prefix whose fourth octet is chosen at random, exactly as upstream does. The list is data
/// with a provenance, not a guess: every address this subsystem has been measured against came from
/// it, and the user does not edit it (supplement D6).
pub const ENDPOINT_PREFIXES: &[&str] = &[
    "162.159.192",
    "162.159.195",
    "8.6.112",
    "8.34.70",
    "8.34.146",
    "8.35.211",
    "8.39.125",
    "8.39.204",
    "8.39.214",
    "8.47.69",
    "188.114.96",
    "188.114.97",
    "188.114.98",
];

/// The ports the generator draws from, in its own order.
pub const ENDPOINT_PORTS: &[u16] = &[
    500, 854, 859, 864, 878, 880, 890, 891, 894, 903, 908, 928, 934, 939, 942, 943, 945, 946, 955,
    968, 987, 988, 1002, 1010, 1014, 1018, 1070, 1074, 1180, 1387, 1701, 1843, 2371, 2408, 2506,
    3138, 3476, 3581, 3854, 4177, 4198, 4233, 4500, 5279, 5956, 7103, 7152, 7156, 7281, 7559, 8742,
    8854, 8886,
];

/// A random address from the generator's pool: a prefix and a random fourth octet.
///
/// Used when an imported profile named an endpoint that is a host name rather than an address, and
/// for every pool draw in a `WireGuard` attempt table (`ADR-0108`). The fourth octet is randomised the
/// way the generator does it (its own pool has one address per prefix), and the first and last octets
/// are excluded because they are network and broadcast addresses.
#[must_use]
pub fn pool_endpoint() -> String {
    use rand::Rng as _;
    let mut rng = rand::rng();
    let prefix = ENDPOINT_PREFIXES[rng.random_range(0..ENDPOINT_PREFIXES.len())];
    let octet: u8 = rng.random_range(1..=254);
    format!("{prefix}.{octet}")
}

/// A random port from the generator's pool, the way the generator picks one.
///
/// The sibling of [`pool_endpoint`] and drawn from the same upstream list, because the reference
/// implementation randomises **both** halves of the endpoint and draws them independently
/// (`warp-config-generator-vercel/lib/endpoint-pool.ts`, `generateRandomWireGuardEndpoint`). Ours
/// followed it for the address only, which is why a sweep could end up with fifty attempts on one
/// address and one port (`ADR-0108`).
#[must_use]
pub fn pool_endpoint_port() -> u16 {
    use rand::Rng as _;
    ENDPOINT_PORTS[rand::rng().random_range(0..ENDPOINT_PORTS.len())]
}

/// The port a `WireGuard` sweep tries **first** on the profile's own address.
///
/// `2408` when the registration advertises it, and the registration's own first port otherwise. Not a
/// constant, and not the registration's first port either: the registration's ports have a per-device
/// provenance that [`ENDPOINT_PORTS`] does not, so discarding them for a fixed number would be the
/// same mistake in the other direction. What `2408` has is a *measurement* — every `WireGuard` attempt
/// that produced `warp=on` on this network used it, while the two other ports tried on a profile's own
/// address (`500`, `854`) produced 0 of 1 each (`ADR-0108`, measurement M2).
#[must_use]
pub fn own_endpoint_port(registered: &[u16]) -> u16 {
    if registered.contains(&OWN_ENDPOINT_PORT) {
        OWN_ENDPOINT_PORT
    } else {
        registered.first().copied().unwrap_or(OWN_ENDPOINT_PORT)
    }
}

/// The port [`own_endpoint_port`] prefers: the one the measurements came from.
pub const OWN_ENDPOINT_PORT: u16 = 2408;

/// The ports Cloudflare's registration advertises for a `WireGuard` device.
///
/// A subset of [`ENDPOINT_PORTS`] and *the* list to prefer for a generated profile: it is what the
/// API answered for this specific device, so it is the only port set with a per-device provenance.
pub const REGISTERED_ENDPOINT_PORTS: &[u16] = &[2408, 500, 1701, 4500];

/// What a registration produced: the account, plus the endpoint address to dial (`ADR-0101`).
///
/// The address is beside the account rather than on it because it is not a fact the API stores: the
/// answer advertises an address and a port pool, and the *choice* of port (and the pinning of the
/// address into a profile) happens later. The address here is taken from the answer's `endpoint.v4`,
/// never from `endpoint.host` — the name Cloudflare's own client dials is the one measured blocked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgRegistration {
    pub account: WgAccount,
    /// The literal `IPv4` address to dial, without a port. Never a host name.
    pub endpoint: String,
    /// Observations that are not failures. Empty for an answer that needed no comment.
    pub notes: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pool is data with a provenance: the prefixes are `/24`s and the ports are numbers, and the
    /// registration's own port list is a subset of the generator's.
    #[test]
    fn the_endpoint_pool_is_well_formed_and_the_registered_ports_are_a_subset() {
        for prefix in ENDPOINT_PREFIXES {
            assert_eq!(
                prefix.split('.').count(),
                3,
                "{prefix} is a /24 prefix, not an address"
            );
            assert!(
                format!("{prefix}.1").parse::<std::net::Ipv4Addr>().is_ok(),
                "{prefix} does not form an address"
            );
        }
        assert!(ENDPOINT_PORTS.windows(2).all(|pair| pair[0] < pair[1]));
        for port in REGISTERED_ENDPOINT_PORTS {
            assert!(
                ENDPOINT_PORTS.contains(port),
                "{port} is not in the generator's pool"
            );
        }
        assert!(UNDIALLABLE_ENDPOINT_HOSTS.contains(&"engage.cloudflareclient.com"));
    }
}
