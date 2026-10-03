//! The candidate upstreams, as **data** (§D2: "пресет — данные, не константа").
//!
//! # Why this is a table and not four hard-coded servers
//!
//! §1 of the decision document records the fact that makes it a table: `8.8.8.8` stopped answering
//! over TCP for a set of operators on 03.07.2026, and the August 2026 measurements show the
//! interception varying by region and by carrier. A list compiled into the resolver's config would
//! have to be *correct for the machine it runs on*, and nothing in this workspace knows that — so the
//! list is a set of **candidates** and the sweep ([`crate::dns::engine::sweep`]) is what turns
//! candidates into a configuration, by asking each one.
//!
//! # The lint is [`neko_domain::DnsUpstream::parse`], not a second rule
//!
//! "Only encrypted, only IP literals" lives in the domain type, so a preset that broke it could not
//! be built at all — [`candidates`] surfaces that as an error rather than a panic, and
//! [`every_candidate_satisfies_the_upstream_policy`] is the test that proves the table in this file
//! is one the policy accepts. A lint written here as well would be a second copy of the rule, and the
//! copy is the one that would drift.

use neko_domain::{DnsUpstream, DnsUpstreamPreset, ErrorCode, PublicError};

/// The candidate operators, each with the transports it is tried over.
///
/// Two transports per operator on purpose. §D2 requires DoH-by-IP as well as DoT because some
/// networks block 853 outright, and the two are reached on different ports (853 and 443) — so an
/// operator that is reachable over one and not the other is a fact the sweep can discover, and a
/// single-transport preset would hide it.
///
/// Google is `8.8.4.4` rather than `8.8.8.8`: the secondary address is the one that was *not* part of
/// the 03.07.2026 incident, and choosing the address that was reported broken would make the preset
/// carry a known failure.
pub const CANDIDATES: &[(&str, &[&str])] = &[
    (
        "cloudflare",
        &["tls://1.1.1.1", "https://1.1.1.1/dns-query"],
    ),
    ("quad9", &["tls://9.9.9.9", "https://9.9.9.9/dns-query"]),
    ("google", &["tls://8.8.4.4", "https://8.8.4.4/dns-query"]),
];

/// The candidate presets, validated.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] naming the preset and the rule it broke. It is an error rather than
/// a panic because a broken literal here is still a value this product produced, and a library that
/// panics on its own data turns a typo into a crash; the caller is a transaction step that already
/// has somewhere to put a refusal.
pub fn candidates() -> Result<Vec<DnsUpstreamPreset>, PublicError> {
    CANDIDATES
        .iter()
        .map(|(name, upstreams)| {
            DnsUpstreamPreset::new(*name, upstreams).map_err(|rule| {
                PublicError::new(
                    ErrorCode::InvalidArgument,
                    "an upstream preset is not valid",
                )
                .detail(format!(
                    "the '{name}' preset broke the upstream policy: {rule}"
                ))
            })
        })
        .collect()
}

/// Every candidate upstream, in preset order, for the sweep to try.
///
/// Flattened rather than kept per preset, because the sweep's question is "which of these answers"
/// and not "which operator does" — the preset grouping is a way to *read* the table, and the config
/// that comes out of a sweep is a flat list of upstreams.
///
/// # Errors
///
/// As [`candidates`].
pub fn candidate_upstreams() -> Result<Vec<DnsUpstream>, PublicError> {
    Ok(candidates()?
        .into_iter()
        .flat_map(|preset| preset.upstreams)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_candidate_satisfies_the_upstream_policy() {
        // The lint is `DnsUpstream::parse` itself, so this asserts the *table* is one the policy
        // accepts: an encrypted scheme, an IP-literal host, and never `udp://`.
        let presets = candidates().expect("the table in this file must satisfy the policy");
        assert_eq!(presets.len(), CANDIDATES.len());
        assert!(!presets.is_empty());
        for preset in &presets {
            assert!(!preset.upstreams.is_empty(), "{} is empty", preset.name);
            for upstream in &preset.upstreams {
                assert!(
                    matches!(upstream.scheme(), "tls" | "https"),
                    "{} uses {}",
                    preset.name,
                    upstream.scheme()
                );
                assert!(
                    upstream.host().parse::<std::net::IpAddr>().is_ok(),
                    "{} names a host rather than an address",
                    preset.name
                );
                assert!(!upstream.as_str().starts_with("udp://"));
                // The ports have to be the transports' own, or the sweep would probe the wrong one.
                match upstream.scheme() {
                    "tls" => assert_eq!(upstream.port(), 853),
                    _ => assert_eq!(upstream.port(), 443),
                }
            }
        }
    }

    #[test]
    fn each_operator_is_reachable_over_both_transports() {
        // DoT alone is not enough: §1 records networks that block 853 outright, which is why DoH-by-IP
        // is a second transport rather than a nicety. A preset with one transport would hide that.
        for preset in candidates().expect("valid") {
            let schemes: Vec<&str> = preset.upstreams.iter().map(DnsUpstream::scheme).collect();
            assert!(schemes.contains(&"tls"), "{}", preset.name);
            assert!(schemes.contains(&"https"), "{}", preset.name);
        }
    }

    #[test]
    fn google_is_the_address_the_incident_did_not_name() {
        // 8.8.8.8 is the address §1 reports as broken over TCP from 03.07.2026; putting it in the
        // preset would be shipping a known failure as a default.
        let google = candidates()
            .expect("valid")
            .into_iter()
            .find(|preset| preset.name == "google")
            .expect("a google preset");
        assert!(
            google
                .upstreams
                .iter()
                .all(|upstream| upstream.host() == "8.8.4.4")
        );
    }

    #[test]
    fn the_flattened_list_is_every_upstream_in_preset_order() {
        let flat = candidate_upstreams().expect("valid");
        let expected: usize = CANDIDATES.iter().map(|(_, list)| list.len()).sum();
        assert_eq!(flat.len(), expected);
        // Order is the presets' own, so a sweep that stops early stops on the first operator.
        assert_eq!(flat[0].as_str(), "tls://1.1.1.1");
    }
}
