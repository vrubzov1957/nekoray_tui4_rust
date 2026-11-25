// Tests extracted from `crates/neko-runtime/src/sidecar/awg.rs` (lines 251-457) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::{
    AwgObfuscation, Endpoint, ImportFormat, SecretString, ServerSpec, SourceKind, WgAccount,
    WgRange,
};

fn spec() -> AwgSpec {
    AwgSpec {
        tunnel: Endpoint {
            host: "198.51.100.9".into(),
            port: 37330,
        },
        account: WgAccount {
            private_key: SecretString::new("placeholder-private-key"),
            address_v4: "10.8.1.7".into(),
            address_v6: String::new(),
            peer_public_key: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into(),
            mtu: 1420,
            reserved: None,
            pre_shared_key: Some(SecretString::new("placeholder-preshared")),
            keepalive: Some(25),
            device_id: String::new(),
            access_token: SecretString::new(""),
            endpoint_ports: Vec::new(),
            created_at_ms: 0,
        },
        keepalive: Some(WgRange::parse("25-35").expect("range")),
        allowed_ips: vec!["0.0.0.0/0".into(), "::/0".into()],
        obfuscation: AwgObfuscation {
            jc: Some(6),
            jmin: Some(10),
            jmax: Some(50),
            s1: Some(105),
            s2: Some(23),
            s3: Some(40),
            s4: Some(12),
            h1: Some(WgRange::parse("1").expect("h1")),
            h2: Some(WgRange::parse("2").expect("h2")),
            h3: Some(WgRange::parse("3").expect("h3")),
            h4: Some(WgRange::parse("4").expect("h4")),
            i1: Some("<b 0xc0ffee00>".into()),
            i2: None,
            i3: None,
            i4: None,
            i5: None,
            header_protection_key: Some(SecretString::new("placeholder-header-key")),
            content_padding_addition: Some(WgRange::parse("10-100").expect("range")),
            rekey_after_time: Some(WgRange::parse("100-120").expect("range")),
            rekey_timeout: Some(WgRange::parse("3-7").expect("range")),
            reject_after_time: Some(WgRange::parse("150-180").expect("range")),
            keepalive_timeout: Some(WgRange::parse("5-15").expect("range")),
            max_handshake_attempts: Some(WgRange::parse("15-20").expect("range")),
            random_trailers: Some(true),
            disable_cookies: Some(true),
        },
        source: neko_domain::SourceMeta {
            source_kind: SourceKind::File,
            source_name: Some("awg.conf".into()),
            imported_at_ms: 0,
            original_format: ImportFormat::AmneziaWg,
        },
    }
}

fn parsed(launch: &SidecarLaunch) -> Value {
    serde_json::from_str(&launch.config_json).expect("the config is JSON")
}

/// The golden shape: every AWG field on the endpoint, the peer under it, and the route rule that
/// makes the endpoint reachable at all.
#[test]
fn the_endpoint_carries_every_awg_field() {
    let launch = render(
        &spec(),
        2096,
        std::path::Path::new("/run/awg/config.json"),
        None,
    )
    .expect("render");
    assert_eq!(launch.engine, SidecarEngineKind::SingBoxLx);
    assert_eq!(launch.label, "awg:198.51.100.9:37330");
    assert_eq!(launch.argv, ["run", "-c", "/run/awg/config.json"]);

    let config = parsed(&launch);
    let endpoint = &config["endpoints"][0];
    assert_eq!(endpoint["type"], "wireguard");
    assert_eq!(endpoint["system"], false);
    assert_eq!(endpoint["mtu"], 1420);
    assert_eq!(endpoint["address"][0], "10.8.1.7/32");
    assert_eq!(endpoint["private_key"], "placeholder-private-key");
    assert_eq!(endpoint["jc"], 6);
    assert_eq!(endpoint["s4"], 12);
    assert_eq!(endpoint["h1"], "1");
    assert_eq!(endpoint["i1"], "<b 0xc0ffee00>");
    assert_eq!(endpoint["header_protection_key"], "placeholder-header-key");
    assert_eq!(endpoint["content_padding_addition"], "10-100");
    assert_eq!(endpoint["max_handshake_attempts"], "15-20");
    assert_eq!(endpoint["random_trailers"], true);

    let peer = &endpoint["peers"][0];
    assert_eq!(peer["address"], "198.51.100.9");
    assert_eq!(peer["port"], 37330);
    assert_eq!(peer["pre_shared_key"], "placeholder-preshared");
    assert_eq!(peer["allowed_ips"][1], "::/0");
    assert_eq!(peer["persistent_keepalive_interval"], "25-35");

    assert_eq!(config["inbounds"][0]["listen_port"], 2096);
    assert_eq!(config["route"]["rules"][0]["outbound"], "awg");
    assert_eq!(config["route"]["final"], "direct");
    assert!(
        config["outbounds"]
            .as_array()
            .expect("outbounds")
            .iter()
            .any(|outbound| outbound["type"] == "direct"),
        "lx refuses a config whose `final` names a missing outbound"
    );
}

/// The hop is the endpoint's own `detour` plus one SOCKS outbound, and the password is the
/// session's (`CD-04`). Without a hop neither appears (`R3`).
#[test]
fn a_chain_hop_lands_on_the_endpoint_detour() {
    let hop = ChainHop {
        port: 20_417,
        password: SecretString::new("session-secret"),
        epoch: 4,
    };
    let launch = render(
        &spec(),
        2096,
        std::path::Path::new("/run/awg/config.json"),
        Some(&hop),
    )
    .expect("render");
    let config = parsed(&launch);
    assert_eq!(config["endpoints"][0]["detour"], "chain-hop");
    let hop_outbound = config["outbounds"]
        .as_array()
        .expect("outbounds")
        .iter()
        .find(|outbound| outbound["tag"] == "chain-hop")
        .expect("the hop outbound exists");
    assert_eq!(hop_outbound["server"], "127.0.0.1");
    assert_eq!(hop_outbound["server_port"], 20_417);
    assert_eq!(hop_outbound["username"], "chain");
    assert_eq!(hop_outbound["password"], "session-secret");
}

/// A name is refused rather than resolved outside the tunnel.
#[test]
fn a_named_peer_is_refused_by_name() {
    let mut named = spec();
    named.tunnel.host = "awg.example.com".into();
    let error = render(
        &named,
        2096,
        std::path::Path::new("/run/awg/config.json"),
        None,
    )
    .expect_err("not an address");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
    assert!(error.message.contains("IP address"), "{}", error.message);
}

/// An empty `AllowedIPs` is the usual client route, not "no routes".
#[test]
fn an_empty_allowed_ips_is_the_full_tunnel() {
    let mut bare = spec();
    bare.allowed_ips.clear();
    bare.keepalive = None;
    let launch = render(
        &bare,
        2096,
        std::path::Path::new("/run/awg/config.json"),
        None,
    )
    .expect("render");
    let config = parsed(&launch);
    let peer = &config["endpoints"][0]["peers"][0];
    assert_eq!(peer["allowed_ips"][0], "0.0.0.0/0");
    assert_eq!(peer["allowed_ips"][1], "::/0");
    assert!(peer.get("persistent_keepalive_interval").is_none());
}

/// The spec this renders is the node the importer writes back out as a `.conf`, so the two
/// projections describe one object (`ADR-0206`).
#[test]
fn the_rendered_config_and_the_exported_conf_agree_on_the_peer() {
    let spec = spec();
    let launch = render(
        &spec,
        2096,
        std::path::Path::new("/run/awg/config.json"),
        None,
    )
    .expect("render");
    let config = parsed(&launch);
    let conf = spec.to_awg_conf();
    assert_eq!(config["endpoints"][0]["peers"][0]["port"], spec.tunnel.port);
    assert!(conf.contains("Endpoint = 198.51.100.9:37330"), "{conf}");
    assert!(conf.contains("S1 = 105"), "{conf}");
    let _ = ServerSpec::Awg(Box::new(spec));
}
