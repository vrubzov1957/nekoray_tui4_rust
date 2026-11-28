// Tests extracted from `crates/neko-domain/src/server.rs` (lines 1590-1975) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::{
    AnyTlsSpec, AwgSpec, Endpoint, Hysteria2Spec, ImportFormat, MasqueWarpSpec, NaiveSpec,
    ProtocolKind, RequiredBackend, SecretString, ServerSpec, ShadowsocksSpec, SocksSpec,
    SocksVersion, SourceKind, SourceMeta, TlsMode, TlsOptions, Transport, TrojanSpec, TuicSpec,
    VlessSpec, VmessSpec, WgWarpSpec,
};
use crate::WarpDecoy;
use crate::awg::{AwgObfuscation, WgRange};
use crate::warp_node::{MasqueAccount, WgAccount};

fn source() -> SourceMeta {
    SourceMeta {
        source_kind: SourceKind::Manual,
        source_name: None,
        imported_at_ms: 0,
        original_format: ImportFormat::Uri,
    }
}

fn tunnel() -> Endpoint {
    Endpoint {
        host: "162.159.192.8".into(),
        port: 2408,
    }
}

/// The secrets are inside the spec; no field names a profile or a file.
fn wg_node() -> WgWarpSpec {
    WgWarpSpec {
        tunnel: tunnel(),
        account: WgAccount {
            private_key: super::SecretString::new("c2VjcmV0LXdnLWtleQ=="),
            address_v4: "172.16.0.2".into(),
            address_v6: String::new(),
            peer_public_key: "cGVlcC1rZXk=".into(),
            mtu: 1280,
            reserved: Some(vec![1, 2, 3]),
            pre_shared_key: None,
            keepalive: None,
            device_id: "01J8Z0DEVICE".into(),
            access_token: super::SecretString::new("dG9rZW4="),
            endpoint_ports: vec![2408],
            created_at_ms: 0,
        },
        decoy: WarpDecoy::default_quic(),
        source: source(),
    }
}

fn awg_node() -> AwgSpec {
    AwgSpec {
        tunnel: tunnel(),
        account: WgAccount {
            private_key: super::SecretString::new("c2VjcmV0LWF3Zy1rZXk="),
            address_v4: "10.8.1.7".into(),
            address_v6: String::new(),
            peer_public_key: "cGVlci1rZXk=".into(),
            mtu: 1420,
            reserved: None,
            pre_shared_key: None,
            keepalive: Some(25),
            device_id: String::new(),
            access_token: super::SecretString::new(""),
            endpoint_ports: Vec::new(),
            created_at_ms: 0,
        },
        keepalive: Some(WgRange::parse("25-35").expect("range")),
        allowed_ips: vec!["0.0.0.0/0".into()],
        obfuscation: AwgObfuscation {
            jc: Some(4),
            ..AwgObfuscation::default()
        },
        source: source(),
    }
}

fn masque_node() -> MasqueWarpSpec {
    MasqueWarpSpec {
        tunnel: tunnel(),
        account: MasqueAccount {
            private_key: super::SecretString::new("c2VjcmV0LW1hc3F1ZS1rZXk="),
            device_id: "01J8Z0DEVICE".into(),
            access_token: super::SecretString::new("dG9rZW4="),
            endpoint_pub_key: "cGVlbS1rZXk=".into(),
            endpoint_v4: "162.159.192.8".into(),
            endpoint_v6: String::new(),
            endpoint_h2_v4: "162.159.198.2".into(),
            endpoint_h2_v6: String::new(),
            ipv4: "172.16.0.2".into(),
            ipv6: String::new(),
            created_at_ms: 0,
        },
        decoy: WarpDecoy::none(),
        masque_sni: None,
        source: source(),
    }
}

#[test]
fn the_two_warp_protocol_labels_are_wg_and_masque() {
    assert_eq!(ServerSpec::Wg(wg_node()).protocol().to_string(), "WG");
    assert_eq!(
        ServerSpec::Masque(masque_node()).protocol().to_string(),
        "MASQUE"
    );
    // …and they are kinds, not one kind with a flag: the badge is the name, and a match on the
    // protocol has to be able to tell them apart. `MASQUE` is the protocol; `x` is the engine
    // suffix the badge composes (`ADR-0236`).
    assert_ne!(ProtocolKind::Wg, ProtocolKind::Masque);
}

/// The node describes itself as the tunnel, and **no accessor hands out a sidecar address or a
/// profile id**: the dial address is a start-time decision over the ordinary AUX pool.
#[test]
fn the_node_describes_itself_as_the_tunnel_and_carries_its_own_secrets() {
    for spec in [ServerSpec::Wg(wg_node()), ServerSpec::Masque(masque_node())] {
        assert_eq!(&*spec.endpoint().host, "162.159.192.8");
        assert_eq!(spec.endpoint().port, 2408);
        // The Debug of either spec is redacted by the account types' own impls: a struct dump
        // must never carry a key.
        let dump = format!("{spec:?}");
        assert!(!dump.contains("c2VjcmV0"), "{dump}");
        assert!(!dump.contains("dG9rZW4="), "{dump}");
    }
}

/// Only a node that **is** a tunnel reports a tunnel (`ADR-0120`).
///
/// The negative half is the whole point of the accessor and is why it is not just
/// [`ServerSpec::endpoint`]: an ordinary node carries an endpoint too, and it is routinely the
/// *same* address in a test like this one. Asking `endpoint()` would put every ordinary node's
/// remote server into the TUN's `route_exclude_address` — which would silently un-route exactly
/// the traffic the user turned the TUN on to capture.
#[test]
fn only_a_warp_node_reports_a_tunnel_of_its_own() {
    for spec in [ServerSpec::Wg(wg_node()), ServerSpec::Masque(masque_node())] {
        assert_eq!(spec.warp_tunnel(), Some(&tunnel()));
    }
    // Same address, same port — and still `None`, because this node is a *client* of that
    // address rather than the endpoint of a tunnel it carries itself.
    let ordinary = ServerSpec::Socks(SocksSpec {
        endpoint: tunnel(),
        version: SocksVersion::V5,
        username: None,
        password: None,
        source: source(),
    });
    assert_eq!(ordinary.endpoint(), &tunnel());
    assert_eq!(ordinary.warp_tunnel(), None);
}

/// The plan's outbound for a WARP node is a plain SOCKS dial, so the required backend is
/// sing-box — and `protocol_badge` adds the engine suffix by name, which is what keeps `WGx` and
/// `MASQUEx` from reading as a stored backend the row does not have.
#[test]
fn a_warp_node_runs_on_sing_box_and_its_label_is_complete() {
    for spec in [ServerSpec::Wg(wg_node()), ServerSpec::Masque(masque_node())] {
        assert_eq!(spec.required_backend(), RequiredBackend::SingBox);
    }
}

/// The table's `!` mark answers one question — is there any encryption at all — and it must not
/// mistake authentication, a protocol's AEAD or a tunnel's Noise handshake for a TLS layer
/// (`ADR-0214`).
#[test]
fn only_a_node_with_no_encryption_is_marked() {
    let vless = |mode: TlsMode| {
        ServerSpec::Vless(VlessSpec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
            flow: None,
            encryption: None,
            transport: Transport::Tcp,
            tls: TlsOptions {
                mode,
                ..TlsOptions::default()
            },
            packet_encoding: None,
            source: source(),
        })
    };
    assert!(!vless(TlsMode::Disabled).is_encrypted(), "plain VLESS");
    assert!(vless(TlsMode::Tls).is_encrypted());
    assert!(vless(TlsMode::Reality).is_encrypted());

    let vmess_node = |security: Option<&str>, mode: TlsMode| {
        ServerSpec::Vmess(VmessSpec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            uuid: SecretString::new("00000000-0000-0000-0000-000000000002"),
            alter_id: 0,
            security: security.map(str::to_owned),
            transport: Transport::Tcp,
            tls: TlsOptions {
                mode,
                ..TlsOptions::default()
            },
            source: source(),
        })
    };
    assert!(
        vmess_node(None, TlsMode::Disabled).is_encrypted(),
        "VMess auto"
    );
    assert!(!vmess_node(Some("none"), TlsMode::Disabled).is_encrypted());
    assert!(vmess_node(Some("none"), TlsMode::Tls).is_encrypted());

    let ss = |method: &str, plugin: Option<&str>, plugin_opts: Option<&str>| {
        ServerSpec::Shadowsocks(ShadowsocksSpec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 8388,
            },
            method: method.into(),
            password: SecretString::new("secret"),
            plugin: plugin.map(str::to_owned),
            plugin_opts: plugin_opts.map(str::to_owned),
            source: source(),
        })
    };
    assert!(ss("chacha20-poly1305", None, None).is_encrypted());
    assert!(!ss("none", None, None).is_encrypted());
    // `v2ray-plugin;tls` is a real TLS layer, so an otherwise-plain Shadowsocks node is
    // protected on the wire and must not wear the `!`. The flag can be bare or explicit.
    for opts in [
        "tls",
        "tls;host=example.com",
        "mode=websocket;tls",
        "tls=true",
        "tls=1",
    ] {
        assert!(
            ss("none", Some("v2ray-plugin"), Some(opts)).is_encrypted(),
            "{opts}"
        );
    }
    // Obfuscation is not encryption, and an explicit `tls=false` claims nothing.
    assert!(!ss("none", Some("obfs-local"), Some("obfs=http")).is_encrypted());
    assert!(!ss("none", Some("v2ray-plugin"), Some("tls=false")).is_encrypted());
    // A plugin can never subtract the cipher: a normal method stays encrypted.
    assert!(ss("aes-256-gcm", Some("obfs-local"), Some("obfs=http")).is_encrypted());

    // None of these five has a second cipher, so disabling TLS leaves the payload bare. TLS and
    // REALITY both protect it. The importer repairs some of these, but the predicate must not
    // assume it did: a stored row is what the table renders.
    let troop = |mode: TlsMode| {
        let tls = TlsOptions {
            mode,
            ..TlsOptions::default()
        };
        let endpoint = Endpoint {
            host: "example.com".into(),
            port: 443,
        };
        let password = SecretString::new("secret");
        [
            ServerSpec::Trojan(TrojanSpec {
                endpoint: endpoint.clone(),
                password: password.clone(),
                transport: Transport::Tcp,
                tls: tls.clone(),
                source: source(),
            }),
            ServerSpec::Hysteria2(Hysteria2Spec {
                endpoint: endpoint.clone(),
                password: password.clone(),
                tls: tls.clone(),
                obfs: Some("salamander".into()),
                obfs_password: Some(password.clone()),
                up_mbps: None,
                down_mbps: None,
                server_ports: Vec::new(),
                hop_interval: None,
                source: source(),
            }),
            ServerSpec::Tuic(TuicSpec {
                endpoint: endpoint.clone(),
                uuid: SecretString::new("00000000-0000-0000-0000-000000000003"),
                password: password.clone(),
                tls: tls.clone(),
                congestion_control: None,
                udp_relay_mode: None,
                udp_over_stream: false,
                source: source(),
            }),
            ServerSpec::Naive(NaiveSpec {
                endpoint: endpoint.clone(),
                username: Some(SecretString::new("user")),
                password: Some(password.clone()),
                quic: false,
                tls: tls.clone(),
                source: source(),
            }),
            ServerSpec::AnyTls(AnyTlsSpec {
                endpoint,
                password,
                tls,
                idle_session_check_interval: None,
                idle_session_timeout: None,
                min_idle_session: None,
                source: source(),
            }),
        ]
    };
    for spec in troop(TlsMode::Disabled) {
        assert!(
            !spec.is_encrypted(),
            "{:?} without TLS is unencrypted",
            spec.protocol()
        );
    }
    for mode in [TlsMode::Tls, TlsMode::Reality] {
        for spec in troop(mode) {
            assert!(
                spec.is_encrypted(),
                "{:?} with {mode:?} is encrypted",
                spec.protocol()
            );
        }
    }

    let socks = ServerSpec::Socks(SocksSpec {
        endpoint: Endpoint {
            host: "127.0.0.1".into(),
            port: 1080,
        },
        version: SocksVersion::V5,
        username: Some(SecretString::new("user")),
        password: Some(SecretString::new("pass")),
        source: source(),
    });
    assert!(!socks.is_encrypted(), "SOCKS auth is not encryption");

    // A tunnel's own handshake is the encryption; it never carries the mark.
    for spec in [
        ServerSpec::Wg(wg_node()),
        ServerSpec::Awg(Box::new(awg_node())),
        ServerSpec::Masque(masque_node()),
    ] {
        assert!(spec.is_encrypted(), "{:?}", spec.protocol());
    }
}

/// The old `mx`/`mu` spellings are read forever: a saved row or a backup written by an older
/// build must load as the one MASQUE kind, never be rejected (`ADR-0236`).
#[test]
fn a_legacy_mx_or_mu_spec_still_reads_as_masque() {
    let spec = serde_json::to_value(masque_node()).expect("a MASQUE spec serializes");
    for tag in ["mx", "mu"] {
        let json = serde_json::json!({"protocol": tag, "spec": spec});
        let back: ServerSpec = serde_json::from_value(json).expect("a legacy tag reads");
        assert!(matches!(back, ServerSpec::Masque(_)), "{tag}");
    }
}

///
/// Internally-tagged serde flattens **struct** variants only, so a new variant is worth a real
/// serialization rather than a `matches!`: a variant that failed to serialize would compile,
/// pass an in-process test and fail on the first write to the database.
#[test]
fn the_node_round_trips_through_its_wire_form() {
    for (spec, tag) in [
        (ServerSpec::Wg(wg_node()), "wg"),
        (ServerSpec::Masque(masque_node()), "masque"),
    ] {
        let json = serde_json::to_string(&spec).expect("a WARP node serializes");
        assert!(json.contains(&format!("\"protocol\":\"{tag}\"")), "{json}");
        let back: ServerSpec = serde_json::from_str(&json).expect("and reads back");
        assert_eq!(back.protocol(), spec.protocol());
        assert_eq!(back.endpoint(), spec.endpoint());
        // The secrets survive: the round-tripped node is launchable without anything else.
        assert!(
            match &back {
                ServerSpec::Wg(v) => v.account.is_usable(),
                ServerSpec::Masque(v) => v.account.is_usable(),
                _ => false,
            },
            "the round-tripped node carries a usable account: {json}"
        );
    }
}
