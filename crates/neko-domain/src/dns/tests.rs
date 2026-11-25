// Tests extracted from `crates/neko-domain/src/dns.rs` (lines 461-718) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

#[test]
fn an_encrypted_ip_literal_upstream_is_accepted() {
    for value in [
        "tls://1.1.1.1",
        "tls://9.9.9.9:853",
        "https://1.1.1.1/dns-query",
        "tls://[2606:4700:4700::1111]",
        "https://[2606:4700:4700::1111]/dns-query",
    ] {
        let upstream = DnsUpstream::parse(value).unwrap_or_else(|e| panic!("{value}: {e}"));
        assert_eq!(upstream.as_str(), value);
    }
}

#[test]
fn a_plain_or_named_upstream_is_refused() {
    // The three refusals §D2 names, each with the rule it broke.
    assert_eq!(
        DnsUpstream::parse("udp://1.1.1.1"),
        Err("only encrypted upstreams are allowed (tls://, https://)")
    );
    assert_eq!(
        DnsUpstream::parse("1.1.1.1"),
        Err("an upstream must name a scheme (tls:// or https://)")
    );
    assert_eq!(
        DnsUpstream::parse("tls://dns.google"),
        Err("an upstream host must be an IP literal, never a name")
    );
    assert_eq!(
        DnsUpstream::parse("https://1.1.1.1"),
        Err("an https upstream must carry a path (…/dns-query)")
    );
    assert_eq!(
        DnsUpstream::parse("quic://1.1.1.1"),
        Err("only encrypted upstreams are allowed (tls://, https://)")
    );
}

#[test]
fn the_scheme_of_an_accepted_upstream_is_never_plain() {
    let tls = DnsUpstream::parse("tls://1.1.1.1").expect("valid");
    assert_eq!(tls.scheme(), "tls");
    let https = DnsUpstream::parse("https://9.9.9.9/dns-query").expect("valid");
    assert_eq!(https.scheme(), "https");
}

#[test]
fn only_on_and_degraded_count_as_engaged() {
    assert!(DnsState::On.is_engaged());
    assert!(DnsState::Degraded.is_engaged());
    assert!(!DnsState::Off.is_engaged());
    assert!(!DnsState::Ready.is_engaged());
    assert!(!DnsState::Busy.is_engaged());
}

#[test]
fn the_snapshot_defaults_to_off_and_points_at_nobody() {
    let snapshot = DnsSnapshot::default();
    assert_eq!(snapshot.state, DnsState::Off);
    assert!(!snapshot.is_pointed_at(loopback_endpoint()));
    assert!(!snapshot.backend.is_supported());
    assert!(snapshot.upstreams.is_empty());
}

#[test]
fn a_snapshot_is_pointed_at_the_endpoint_it_was_given() {
    // Not "at loopback": where the resolver is reachable belongs to the container runtime
    // (ADR-0071), so the comparison is against the endpoint the caller asked about. A method that
    // answered against a constant would report "not us" on a machine that is pointed at us.
    let pointed = DnsSnapshot {
        endpoint: Some(loopback_endpoint()),
        ..DnsSnapshot::default()
    };
    assert!(pointed.is_pointed_at(loopback_endpoint()));
    // A runtime that publishes on its own address is the case that made this an argument.
    let runtime_address: IpAddr = "192.168.64.2".parse().expect("addr");
    let elsewhere = DnsSnapshot {
        endpoint: Some(endpoint_at(runtime_address)),
        ..DnsSnapshot::default()
    };
    assert!(elsewhere.is_pointed_at(endpoint_at(runtime_address)));
    assert!(
        !elsewhere.is_pointed_at(loopback_endpoint()),
        "the two endpoints are different machines' answers and must not compare equal"
    );
    let at_another_port = DnsSnapshot {
        endpoint: Some("127.0.0.1:5353".parse().expect("addr")),
        ..DnsSnapshot::default()
    };
    assert!(!at_another_port.is_pointed_at(loopback_endpoint()));
}

#[test]
fn only_a_specific_address_may_carry_the_resolver() {
    // The policy behind `is_publishable_endpoint`, as the two halves that matter: a wildcard is
    // the open resolver, and a specific address — loopback or a runtime's own — is not.
    for wildcard in ["0.0.0.0", "::", "224.0.0.1", "255.255.255.255", "ff02::1"] {
        let addr: IpAddr = wildcard.parse().expect("addr");
        assert!(
            !is_publishable_endpoint(addr),
            "{wildcard} would make this machine an open resolver"
        );
    }
    for specific in ["127.0.0.1", "::1", "192.168.64.2", "10.0.0.5"] {
        let addr: IpAddr = specific.parse().expect("addr");
        assert!(
            is_publishable_endpoint(addr),
            "{specific} is a specific address a resolver can be reached at"
        );
    }
}

#[test]
fn the_endpoint_is_always_on_the_dns_port() {
    // The port is the protocol's, never a choice: macOS and Windows name an address and nothing
    // else, so an endpoint on another port would be unexpressible on two of three platforms.
    let addr: IpAddr = "192.168.64.2".parse().expect("addr");
    assert_eq!(endpoint_at(addr), SocketAddr::new(addr, DNS_PORT));
    assert_eq!(endpoint_at(DNS_LOOPBACK), loopback_endpoint());
    assert_eq!(loopback_endpoint().port(), DNS_PORT);
}

#[test]
fn a_preset_validates_every_member() {
    let preset = DnsUpstreamPreset::new(
        "cloudflare",
        &["tls://1.1.1.1", "https://1.1.1.1/dns-query"],
    )
    .expect("valid preset");
    assert_eq!(preset.upstreams.len(), 2);
    assert!(DnsUpstreamPreset::new("bad", &["tls://1.1.1.1", "udp://9.9.9.9"]).is_err());
}

#[test]
fn coverage_is_complete_only_when_nothing_was_missed() {
    assert!(
        DnsCoverage {
            applied: 2,
            total: 2
        }
        .is_complete()
    );
    assert!(
        !DnsCoverage {
            applied: 1,
            total: 2
        }
        .is_complete()
    );
}

#[test]
fn states_backends_and_reasons_round_trip_through_serde() {
    for state in [
        DnsState::Off,
        DnsState::Busy,
        DnsState::Ready,
        DnsState::On,
        DnsState::Degraded,
    ] {
        let json = serde_json::to_string(&state).expect("serialize");
        assert_eq!(
            serde_json::from_str::<DnsState>(&json).expect("round"),
            state
        );
        assert_eq!(json, format!("\"{}\"", state.as_str()));
    }
    for backend in [
        DnsBackendKind::MacOsNetworksetup,
        DnsBackendKind::SystemdResolved,
        DnsBackendKind::WindowsDnsClient,
        DnsBackendKind::Unsupported,
    ] {
        let json = serde_json::to_string(&backend).expect("serialize");
        assert_eq!(
            serde_json::from_str::<DnsBackendKind>(&json).expect("round"),
            backend
        );
        assert_eq!(json, format!("\"{}\"", backend.as_str()));
    }
    for reason in [
        DnsIncidentReason::DockerDown,
        DnsIncidentReason::EngineDown,
        DnsIncidentReason::CanaryFailed,
        DnsIncidentReason::UpstreamBlocked,
        DnsIncidentReason::PortLost,
        DnsIncidentReason::SystemDrift,
        DnsIncidentReason::ApplyFailed,
        DnsIncidentReason::JournalFailed,
        DnsIncidentReason::NotSupported,
    ] {
        let json = serde_json::to_string(&reason).expect("serialize");
        assert_eq!(
            serde_json::from_str::<DnsIncidentReason>(&json).expect("round"),
            reason
        );
    }
}

#[test]
fn an_upstream_serializes_as_the_bare_string() {
    let upstream = DnsUpstream::parse("tls://1.1.1.1").expect("valid");
    assert_eq!(
        serde_json::to_string(&upstream).expect("serialize"),
        "\"tls://1.1.1.1\""
    );
}

#[test]
fn the_host_is_unbracketed_and_the_port_is_the_written_one_or_the_scheme_default() {
    // The host is what a caller parses as an `IpAddr` and passes to `SocketAddr::new`, so an
    // IPv6 literal has to come back without its brackets — splicing `host:port` back together
    // would produce a string only an IPv4 address can be parsed from.
    let tls = DnsUpstream::parse("tls://1.1.1.1").expect("valid");
    assert_eq!(tls.host(), "1.1.1.1");
    assert_eq!(
        tls.host().parse::<IpAddr>().expect("an address"),
        "1.1.1.1".parse::<IpAddr>().expect("an address")
    );
    // No port written means the transport's registered port, not "none".
    assert_eq!(tls.port(), 853);

    let explicit = DnsUpstream::parse("tls://9.9.9.9:8853").expect("valid");
    assert_eq!(explicit.host(), "9.9.9.9");
    assert_eq!(explicit.port(), 8853);

    // DoH defaults to 443 and carries a path, which must not be mistaken for a port.
    let https = DnsUpstream::parse("https://1.1.1.1/dns-query").expect("valid");
    assert_eq!(https.host(), "1.1.1.1");
    assert_eq!(https.port(), 443);

    let https_port = DnsUpstream::parse("https://1.1.1.1:8443/dns-query").expect("valid");
    assert_eq!(https_port.port(), 8443);

    let v6 = DnsUpstream::parse("tls://[2606:4700:4700::1111]").expect("valid");
    assert_eq!(v6.host(), "2606:4700:4700::1111");
    assert!(v6.host().parse::<IpAddr>().is_ok());
    assert_eq!(v6.port(), 853);
}

#[test]
fn the_path_is_the_one_written_or_the_registered_doh_path() {
    // A DoH request to a URL with no path would be a request for the server's home page, so the
    // default is the registered one rather than an empty string.
    let https = DnsUpstream::parse("https://1.1.1.1/dns-query").expect("valid");
    assert_eq!(https.path(), "/dns-query");
    let tls = DnsUpstream::parse("tls://1.1.1.1").expect("valid");
    assert_eq!(tls.path(), "/dns-query");
    let custom = DnsUpstream::parse("https://9.9.9.9:8443/resolve").expect("valid");
    assert_eq!(custom.path(), "/resolve");
    assert_eq!(custom.port(), 8443);
}
