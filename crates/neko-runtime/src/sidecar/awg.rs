//! Rendering an `AmneziaWG` node as a `sing-box-lx` config (`ADR-0209`).
//!
//! # Why this is not the Xray renderer with more fields
//!
//! Xray's `wireguard` outbound has `finalmask` and nothing else: it can send junk and a fixed decoy
//! chain, which is what WARP needs. `AmneziaWG` changes the *packet format* itself — header types
//! (`H1…H4`), header ciphers (`S1…S4`), 3.x header encryption (`HeaderProtectionKey`) and per-datagram
//! padding — and lx expresses that as a `wireguard` **endpoint** with those fields on it. Rendering the
//! two through one builder would mean a JSON object with two vocabularies in it.
//!
//! # The shape, and why the endpoints/routes pair
//!
//! lx keeps `endpoints` out of `outbounds` (`direct`/`socks`/… are outbounds; a tunnel is an endpoint),
//! so a plan that carries one needs a `route.rules` entry sending the inbound to it. `final` is
//! `direct` because nothing else in this config ever needs a default route: the only inbound is the
//! loopback SOCKS listener the plan dials, and the only destination it may reach is the endpoint.
//!
//! # The chain hop
//!
//! In chain mode the endpoint carries `detour: "chain-hop"` and the config carries a `socks` outbound
//! under that tag pointing at the Primary's `chain-in`. Measured: AWG's UDP traversal works through a
//! SOCKS5 `UDP ASSOCIATE`, so the hop carries the handshake and the data alike (`ADR-0209` §"Chain").
//! Without a hop the key and the outbound are absent, and the config is byte-for-byte the ordinary
//! one (`R3`).

use crate::warp::SidecarLaunch;
use neko_domain::{AwgSpec, ChainHop, ErrorCode, PublicError, SidecarEngineKind};
use serde_json::{Map, Value, json};

/// The tag the loopback listener and the route rule share. Not user-visible: the plan dials the port,
/// never the tag.
pub const INBOUND_TAG: &str = "sidecar-in";
/// The endpoint's tag.
pub const ENDPOINT_TAG: &str = "awg";
/// The chain hop's outbound tag (`CD-04`), the same spelling the WARP renderers use.
pub const HOP_TAG: &str = "chain-hop";

/// Render `spec` into a launch the lx binary can start.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] when the peer endpoint is not a literal address — the sidecar dials
/// the peer **before** a tunnel exists, so a name would be resolved outside it, and the tunnel would
/// then be built from whatever that resolution returned. The importer refuses the same case; this
/// check is for a stored row that was edited.
pub fn render(
    spec: &AwgSpec,
    port: u16,
    config_path: &std::path::Path,
    hop: Option<&ChainHop>,
) -> Result<SidecarLaunch, PublicError> {
    let peer_address = literal_address(&spec.tunnel.host)?;

    let mut endpoint = Map::new();
    endpoint.insert("type".into(), json!("wireguard"));
    endpoint.insert("tag".into(), json!(ENDPOINT_TAG));
    // `system: false` is not the default everywhere: it tells lx to stay a userspace device rather
    // than asking the host for a WireGuard interface, which is the whole point of a sidecar.
    endpoint.insert("system".into(), json!(false));
    endpoint.insert("mtu".into(), json!(spec.account.mtu));
    endpoint.insert("address".into(), json!(interface_addresses(&spec.account)));
    endpoint.insert(
        "private_key".into(),
        json!(spec.account.private_key.expose()),
    );

    let o = &spec.obfuscation;
    insert_number(&mut endpoint, "jc", o.jc);
    insert_number(&mut endpoint, "jmin", o.jmin);
    insert_number(&mut endpoint, "jmax", o.jmax);
    insert_number(&mut endpoint, "s1", o.s1);
    insert_number(&mut endpoint, "s2", o.s2);
    insert_number(&mut endpoint, "s3", o.s3);
    insert_number(&mut endpoint, "s4", o.s4);
    insert_range(&mut endpoint, "h1", o.h1.as_ref());
    insert_range(&mut endpoint, "h2", o.h2.as_ref());
    insert_range(&mut endpoint, "h3", o.h3.as_ref());
    insert_range(&mut endpoint, "h4", o.h4.as_ref());
    insert_text(&mut endpoint, "i1", o.i1.as_deref());
    insert_text(&mut endpoint, "i2", o.i2.as_deref());
    insert_text(&mut endpoint, "i3", o.i3.as_deref());
    insert_text(&mut endpoint, "i4", o.i4.as_deref());
    insert_text(&mut endpoint, "i5", o.i5.as_deref());
    if let Some(key) = &o.header_protection_key {
        endpoint.insert("header_protection_key".into(), json!(key.expose()));
    }
    insert_range(
        &mut endpoint,
        "content_padding_addition",
        o.content_padding_addition.as_ref(),
    );
    insert_range(
        &mut endpoint,
        "rekey_after_time",
        o.rekey_after_time.as_ref(),
    );
    insert_range(&mut endpoint, "rekey_timeout", o.rekey_timeout.as_ref());
    insert_range(
        &mut endpoint,
        "reject_after_time",
        o.reject_after_time.as_ref(),
    );
    insert_range(
        &mut endpoint,
        "keepalive_timeout",
        o.keepalive_timeout.as_ref(),
    );
    insert_range(
        &mut endpoint,
        "max_handshake_attempts",
        o.max_handshake_attempts.as_ref(),
    );
    if let Some(flag) = o.random_trailers {
        endpoint.insert("random_trailers".into(), json!(flag));
    }
    if let Some(flag) = o.disable_cookies {
        endpoint.insert("disable_cookies".into(), json!(flag));
    }
    if hop.is_some() {
        endpoint.insert("detour".into(), json!(HOP_TAG));
    }

    let mut peer = Map::new();
    peer.insert("address".into(), json!(peer_address));
    peer.insert("port".into(), json!(spec.tunnel.port));
    peer.insert(
        "public_key".into(),
        json!(spec.account.peer_public_key.trim()),
    );
    if let Some(psk) = &spec.account.pre_shared_key
        && !psk.expose().is_empty()
    {
        peer.insert("pre_shared_key".into(), json!(psk.expose()));
    }
    let allowed = if spec.allowed_ips.is_empty() {
        vec!["0.0.0.0/0".to_owned(), "::/0".to_owned()]
    } else {
        spec.allowed_ips.clone()
    };
    peer.insert("allowed_ips".into(), json!(allowed));
    // 3.x writes this as a range; lx takes the same "number or range" spelling. `WgRange` is stored
    // verbatim for exactly this reason — truncating `25-35` to `25` would be invisible until the
    // session goes cold.
    if let Some(keepalive) = &spec.keepalive {
        peer.insert(
            "persistent_keepalive_interval".into(),
            json!(keepalive.as_str()),
        );
    }
    endpoint.insert("peers".into(), Value::Array(vec![Value::Object(peer)]));

    let mut outbounds = vec![json!({"type": "direct", "tag": "direct"})];
    if let Some(hop) = hop {
        outbounds.push(json!({
            "type": "socks",
            "tag": HOP_TAG,
            "server": "127.0.0.1",
            "server_port": hop.port,
            "version": "5",
            "username": neko_domain::CHAIN_USER,
            "password": hop.password.expose(),
        }));
    }

    let config = json!({
        "log": {"level": "warn"},
        "inbounds": [{
            "type": "socks",
            "tag": INBOUND_TAG,
            "listen": "127.0.0.1",
            "listen_port": port,
        }],
        "endpoints": [Value::Object(endpoint)],
        "outbounds": outbounds,
        "route": {
            "rules": [{"inbound": [INBOUND_TAG], "outbound": ENDPOINT_TAG}],
            "final": "direct",
        },
    });
    let config_json = serde_json::to_string_pretty(&config).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "cannot serialise the AmneziaWG sidecar config",
        )
        .detail(error.to_string())
    })?;

    Ok(SidecarLaunch {
        config_json,
        argv: vec![
            "run".to_owned(),
            "-c".to_owned(),
            config_path.display().to_string(),
        ],
        label: format!("awg:{}:{}", spec.tunnel.host, spec.tunnel.port),
        env: Vec::new(),
        capture_stdout: false,
        engine: SidecarEngineKind::SingBoxLx,
    })
}

/// The tunnel's interface addresses, with the prefixes lx requires.
fn interface_addresses(account: &neko_domain::WgAccount) -> Vec<String> {
    let mut addresses = Vec::new();
    if !account.address_v4.trim().is_empty() {
        addresses.push(format!("{}/32", account.address_v4.trim()));
    }
    if !account.address_v6.trim().is_empty() {
        addresses.push(format!("{}/128", account.address_v6.trim()));
    }
    addresses
}

/// The peer address, or the refusal that names why a name will not do.
fn literal_address(host: &str) -> Result<String, PublicError> {
    host.trim()
        .trim_matches(|c| c == '[' || c == ']')
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.to_string())
        .map_err(|_| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "the AmneziaWG peer endpoint is not an IP address",
            )
            .detail(format!(
                "the endpoint is {host:?}. The sidecar dials the peer before a tunnel exists, so a \
                 name would be resolved outside the tunnel — write the peer's IP address, as \
                 Amnezia's own export does"
            ))
        })
}

fn insert_number(map: &mut Map<String, Value>, key: &str, value: Option<u16>) {
    if let Some(value) = value {
        map.insert(key.into(), json!(value));
    }
}

fn insert_range(map: &mut Map<String, Value>, key: &str, value: Option<&neko_domain::WgRange>) {
    if let Some(value) = value {
        map.insert(key.into(), json!(value.as_str()));
    }
}

fn insert_text(map: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
        map.insert(key.into(), json!(value));
    }
}

#[cfg(test)]
mod tests {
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
}
