// Tests extracted from `crates/neko-domain/src/chain.rs` (lines 345-635) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::server::{
    Endpoint, ImportFormat, RequiredBackend, SourceKind, SourceMeta, TlsMode, TlsOptions,
    Transport, VlessSpec,
};

fn source() -> SourceMeta {
    SourceMeta {
        source_kind: SourceKind::Manual,
        source_name: None,
        imported_at_ms: 0,
        original_format: ImportFormat::Uri,
    }
}

fn vless(flow: Option<&str>) -> ServerSpec {
    ServerSpec::Vless(VlessSpec {
        endpoint: Endpoint {
            host: "example.com".into(),
            port: 443,
        },
        uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
        flow: flow.map(str::to_owned),
        encryption: None,
        transport: Transport::Tcp,
        tls: TlsOptions {
            mode: TlsMode::Reality,
            ..TlsOptions::default()
        },
        packet_encoding: None,
        source: source(),
    })
}

/// The default is "allowed": an ordinary VLESS node needs nothing from Xray and is usable.
#[test]
fn an_ordinary_node_is_supported_through_a_chain() {
    let aux = vless(Some("xtls-rprx-vision"));
    assert_eq!(aux.required_backend(), RequiredBackend::SingBox);
    assert_eq!(chain_support(&aux, None), ChainSupport::Supported);
    assert_eq!(
        chain_support(&aux, Some(&vless(None))),
        ChainSupport::Supported
    );
}

/// An Xray-requiring node is **no longer** refused (`ADR-0210`): it runs as an Xray sidecar with
/// its own `chain-hop` outbound. The `XrayRequired` block is kept as vocabulary only.
///
/// Here it is driven by the real vision-udp443 flow, which is still Xray-only (§H8).
#[test]
fn a_node_that_needs_xray_is_supported_through_a_chain() {
    let aux = vless(Some("xtls-rprx-vision-udp443"));
    assert_eq!(aux.required_backend(), RequiredBackend::Xray);
    assert_eq!(chain_support(&aux, None), ChainSupport::Supported);
    assert!(chain_support(&aux, None).is_usable());
    assert_eq!(
        chain_support(&aux, Some(&vless(None))),
        ChainSupport::Supported
    );
}

/// Row by row, over the facts the table reads. The rows below are the table in §4.5.
#[test]
fn each_row_of_the_table_gives_its_answer() {
    use ProtocolKind as P;

    // Supported rows.
    for kind in [
        P::Vless,
        P::Vmess,
        P::Trojan,
        P::Shadowsocks,
        P::Socks,
        P::Wg,
        P::Awg,
        P::Masque,
    ] {
        assert_eq!(
            chain_support_for(kind, None),
            ChainSupport::Supported,
            "{kind}"
        );
    }

    // QUIC: a warning, and a stronger one over a QUIC Primary.
    for kind in [P::Hysteria2, P::Tuic] {
        assert_eq!(
            chain_support_for(kind, Some(P::Vless)),
            ChainSupport::Warned(ChainWarning::QuicInChain),
            "{kind} over TCP primary"
        );
        assert_eq!(
            chain_support_for(kind, Some(P::Hysteria2)),
            ChainSupport::Warned(ChainWarning::QuicOverQuic),
            "{kind} over QUIC primary"
        );
    }
}

/// A QUIC primary warns only QUIC auxiliaries. A TCP auxiliary over a QUIC primary is not the
/// case the warning describes, so it is `Supported`.
#[test]
fn a_quic_primary_does_not_warn_a_tcp_auxiliary() {
    assert_eq!(
        chain_support_for(ProtocolKind::Vless, Some(ProtocolKind::Hysteria2)),
        ChainSupport::Supported
    );
}

/// The sidecar hop is the route plus the `epoch`, and its secret must not print (`CD-09`,
/// `R11`).
#[test]
fn a_chain_hop_carries_the_route_and_the_epoch_without_printing_the_secret() {
    let route = ChainRoute {
        port: 20_417,
        password: SecretString::new("session-secret"),
    };
    let hop = ChainHop::from_route(&route, 4);
    assert_eq!(hop.port, 20_417);
    assert_eq!(hop.password.expose(), "session-secret");
    assert_eq!(hop.epoch, 4);
    let rendered = format!("{hop:?}");
    assert!(rendered.contains("<redacted>"));
    assert!(!rendered.contains("session-secret"));
}

/// The compiler's route is the session's two facts and nothing else, and the password stays a
/// [`SecretString`] so `CompileInput`'s derived `Debug` redacts it (`R11`).
#[test]
fn a_chain_route_carries_the_sessions_port_and_secret() {
    let session = ChainSession {
        port: 20_417,
        password: SecretString::new("session-secret"),
        generation: 3,
    };
    let route = ChainRoute::from_session(&session);
    assert_eq!(route.port, session.port);
    assert_eq!(route.password.expose(), "session-secret");
    let rendered = format!("{route:?}");
    assert!(rendered.contains("<redacted>"));
    assert!(!rendered.contains("session-secret"));
}

/// The snapshot defaults to "off": an AUX-only plan can hold intent with no applied chain, and
/// the snapshot is the secret-free shape the UI reads (`§4.2`).
#[test]
fn a_default_chain_snapshot_is_off() {
    let snapshot = ChainSnapshot::default();
    assert!(!snapshot.intent);
    assert!(!snapshot.applied);
    assert!(snapshot.primary.is_none());
    assert_eq!(snapshot.members, Vec::new());
    assert_eq!(snapshot.mega, Vec::new());
}

/// The second-level member carries the channel it listens on, which is what the `m` window
/// labels a route with and what the user points an application at.
#[test]
fn a_second_level_member_carries_its_channel_port() {
    let member = ChainMember {
        server: ServerId::new(),
        port: 2082,
    };
    let snapshot = ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(ServerId::new()),
        members: vec![member],
        mega: Vec::new(),
    };
    let json = serde_json::to_string(&snapshot).expect("serialise");
    let restored: ChainSnapshot = serde_json::from_str(&json).expect("deserialise");
    assert_eq!(restored, snapshot);
    assert_eq!(restored.members[0].port, 2082);
}

/// The third-level member names both ends and both channels: the AUX it enters through and its
/// own listener. The internal `mega-in` port is not part of this shape.
#[test]
fn a_third_level_member_carries_both_channels() {
    let parent = ServerId::new();
    let exit = ServerId::new();
    let member = ChainMegaMember {
        parent,
        parent_port: 2082,
        server: exit,
        port: 3083,
    };
    let snapshot = ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(ServerId::new()),
        members: vec![ChainMember {
            server: parent,
            port: 2082,
        }],
        mega: vec![member],
    };
    let json = serde_json::to_string(&snapshot).expect("serialise");
    let restored: ChainSnapshot = serde_json::from_str(&json).expect("deserialise");
    assert_eq!(restored, snapshot);
    assert_eq!(restored.mega[0].parent_port, 2082);
    assert_eq!(restored.mega[0].port, 3083);
}

/// A snapshot written before the third level existed has no `mega` key. It must read as "no
/// third level", not as a corrupt snapshot.
#[test]
fn a_snapshot_without_a_third_level_reads_as_none() {
    let json = r#"{"intent":true,"applied":true,"primary":null,"members":[]}"#;
    let snapshot: ChainSnapshot = serde_json::from_str(json).expect("an older snapshot reads");
    assert_eq!(snapshot.mega, Vec::new());
}

/// A Hysteria2 node, for the QUIC rows of the table.
fn hysteria2() -> ServerSpec {
    ServerSpec::Hysteria2(crate::server::Hysteria2Spec {
        endpoint: Endpoint {
            host: "example.com".into(),
            port: 443,
        },
        password: SecretString::new("secret"),
        tls: TlsOptions::default(),
        obfs: None,
        obfs_password: None,
        up_mbps: None,
        down_mbps: None,
        server_ports: Vec::new(),
        hop_interval: None,
        source: source(),
    })
}

/// `M-10` is judged against the **immediate upstream**. A QUIC third level over a QUIC transit
/// AUX is the over-QUIC warning even when the Primary is TCP: the two congestion controllers meet
/// at the AUX, not at the Primary.
#[test]
fn a_third_level_is_judged_against_its_immediate_parent() {
    assert_eq!(
        mega_support(&hysteria2(), &hysteria2()),
        ChainSupport::Warned(ChainWarning::QuicOverQuic)
    );
    assert_eq!(
        mega_support(&hysteria2(), &vless(None)),
        ChainSupport::Warned(ChainWarning::QuicInChain)
    );
    assert_eq!(
        mega_support(&vless(None), &hysteria2()),
        ChainSupport::Supported
    );
}

/// The QUIC predicate is the table's, and the interface reads **this** one (`R12`): a second
/// `matches!` in `neko-tui` would be the protocol policy living in two places, and the two would
/// drift the day a third QUIC protocol appears. Pinned against the table's own escalation, so the
/// predicate and the warning cannot come apart.
#[test]
fn the_quic_predicate_is_the_tables_own() {
    assert!(is_quic_protocol(ProtocolKind::Hysteria2));
    assert!(is_quic_protocol(ProtocolKind::Tuic));
    for protocol in [
        ProtocolKind::Vless,
        ProtocolKind::Vmess,
        ProtocolKind::Trojan,
        ProtocolKind::Shadowsocks,
        ProtocolKind::Socks,
        ProtocolKind::Wg,
        ProtocolKind::Awg,
        ProtocolKind::Masque,
        ProtocolKind::Masque,
    ] {
        assert!(
            !is_quic_protocol(protocol),
            "{protocol} is not a QUIC protocol"
        );
    }
    // The escalation and the predicate agree: a QUIC AUX under a QUIC Primary is the over-QUIC
    // warning, and it is exactly the predicate that decides it.
    assert_eq!(
        chain_support_for(ProtocolKind::Tuic, Some(ProtocolKind::Tuic)),
        ChainSupport::Warned(ChainWarning::QuicOverQuic)
    );
    assert_eq!(
        chain_support_for(ProtocolKind::Tuic, Some(ProtocolKind::Vless)),
        ChainSupport::Warned(ChainWarning::QuicInChain)
    );
}
