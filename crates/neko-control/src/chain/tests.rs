// Tests extracted from `crates/neko-control/src/chain.rs` (lines 285-666) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::{
    AppliedChain, AppliedRuntime, ChainSession, DesiredRuntime, Endpoint, ImportFormat, ProfileId,
    RuntimeConnection, SecretString, SourceKind, SourceMeta, TlsMode, TlsOptions, Transport,
    VlessSpec,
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

/// An ordinary node is admitted, so the enable is not refused by a table that does not know it.
#[test]
fn an_ordinary_member_passes_the_preflight() {
    let members = [vless(None)];
    assert!(check_members(&members, None).is_ok());
    assert_eq!(strongest_warning(&members, None), None);
}

/// A node that needs the Xray backend **passes** the pre-flight (`ADR-0210`): it runs as an Xray
/// sidecar with its own `chain-hop`, so the backend stopped being a reason to refuse.
#[test]
fn an_xray_only_member_passes_the_preflight() {
    let members = [vless(Some("xtls-rprx-vision-udp443"))];
    assert!(check_members(&members, None).is_ok());
    assert_eq!(strongest_warning(&members, None), None);
}

fn hysteria2() -> ServerSpec {
    ServerSpec::Hysteria2(neko_domain::Hysteria2Spec {
        endpoint: Endpoint {
            host: "hy.example".into(),
            port: 443,
        },
        password: SecretString::new("secret"),
        tls: TlsOptions {
            mode: TlsMode::Tls,
            server_name: Some("hy.example".into()),
            ..TlsOptions::default()
        },
        obfs: None,
        obfs_password: None,
        up_mbps: None,
        down_mbps: None,
        server_ports: Vec::new(),
        hop_interval: None,
        source: source(),
    })
}

/// M-10's input: a QUIC member warns, and a QUIC Primary makes the warning the stronger one. The
/// table itself is exhaustively tested in `neko-domain`; this is the aggregation over a plan.
#[test]
fn a_quic_member_warns_and_a_quic_primary_escalates_it() {
    let quic = hysteria2();
    assert_eq!(
        strongest_warning([&quic], Some(&vless(None))),
        Some(ChainWarning::QuicInChain)
    );
    assert_eq!(
        strongest_warning([&quic], Some(&hysteria2())),
        Some(ChainWarning::QuicOverQuic)
    );
}

// ── the measurement's route (`S-I`, `S-I′`) ──────────────────────────────────────────────────

/// A snapshot with a chain **applied** through `primary`, and the session that carries it.
fn applied_snapshot(primary: ServerId) -> RuntimeSnapshot {
    RuntimeSnapshot {
        desired: Some(DesiredRuntime {
            generation: 3,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![RuntimeConnection {
                group_id: neko_domain::GroupId::new(),
                server_id: primary,
                profile_id: ProfileId::new(),
                socks_port: Some(2080),
                primary: true,
                share_lan: false,
                parent_port: None,
            }],
            chain: Some(ChainSession {
                port: 20_417,
                password: SecretString::new("session-secret"),
                generation: 3,
            }),
        }),
        applied: AppliedRuntime {
            chain: Some(AppliedChain {
                session_generation: 3,
                epoch: 1,
                primary,
            }),
            ..AppliedRuntime::default()
        },
        ..RuntimeSnapshot::default()
    }
}

/// Intent on, nothing applied (`S-A`): there is no `chain-in` to measure through, so the answer
/// is "direct" — and the *operation* refusal (`S-I′`) is the guard's, not this function's.
#[test]
fn with_no_applied_chain_a_measurement_is_direct() {
    let snapshot = RuntimeSnapshot {
        desired: applied_snapshot(ServerId::new()).desired,
        ..RuntimeSnapshot::default()
    };
    assert_eq!(
        measurement_route(&snapshot, ServerId::new(), &vless(None), None),
        Ok(None)
    );
}

/// The Primary's own dial is the chain's entry, not a hop through it (`CD-15`), so measuring it
/// is an ordinary measurement and its result is not marked as chained.
#[test]
fn the_primary_is_measured_directly() {
    let primary = ServerId::new();
    let snapshot = applied_snapshot(primary);
    assert_eq!(
        measurement_route(&snapshot, primary, &vless(None), Some(&vless(None))),
        Ok(None)
    );
}

/// A non-Primary member is measured through the chain, and the route carries the session's own
/// port and password — the same pair the AUX hop and the `WGx` sidecar use.
#[test]
fn a_member_is_measured_through_the_chain() {
    let primary = ServerId::new();
    let node = ServerId::new();
    let snapshot = applied_snapshot(primary);
    let route = measurement_route(&snapshot, node, &vless(None), Some(&vless(None)))
        .expect("a chained measurement")
        .expect("a route");
    assert_eq!(route.port, 20_417);
    assert_eq!(route.password.expose(), "session-secret");
}

/// Measured **through** the chain, not direct (`R2`, `CD-13`): since `ADR-0210` the Xray-required
/// node has a sidecar that carries the hop, so refusing it would deny a measurement the product
/// can produce.
#[test]
fn an_xray_only_node_is_measured_through_the_chain() {
    let primary = ServerId::new();
    let node = ServerId::new();
    let snapshot = applied_snapshot(primary);
    let xray_only = vless(Some("xtls-rprx-vision-udp443"));
    let route = measurement_route(&snapshot, node, &xray_only, Some(&vless(None)))
        .expect("an Xray-only node may be measured through a chain");
    let route = route.expect("a route through the applied chain");
    assert_eq!(route.port, 20_417);
    assert_eq!(route.password.expose(), "session-secret");
}

/// The refusal is about the **role**, not about the node: the same Xray-only spec is measured
/// normally when it is the Primary, because the Primary is never chained (`CD-15`). A check that
/// looked at the spec alone would refuse the one node the user most needs a number for.
#[test]
fn the_primary_is_never_refused_for_needing_a_backend() {
    let primary = ServerId::new();
    let snapshot = applied_snapshot(primary);
    let xray_only = vless(Some("xtls-rprx-vision-udp443"));
    assert_eq!(
        measurement_route(&snapshot, primary, &xray_only, Some(&xray_only)),
        Ok(None)
    );
}

/// A **warned** member is measured, not refused (`M-10`, `Q-08`). This is the line between the
/// table's two negative answers and it is the one a user is most likely to misread: `Warned` is
/// advice about performance, so the measurement must run and the row must be able to earn a real
/// number — a refusal here would turn "this may be slower" into a red `error` for a node that
/// works, which is the outcome the policy table exists to avoid. `QUIC in a chain` is the case
/// this is written for: the modal asks the user to proceed, and once they have, the probe is the
/// ordinary chained probe.
#[test]
fn a_warned_member_is_measured_through_the_chain_rather_than_refused() {
    let primary = ServerId::new();
    let node = ServerId::new();
    let snapshot = applied_snapshot(primary);
    let quic = hysteria2();
    assert_eq!(
        chain_support(&quic, Some(&vless(None))),
        ChainSupport::Warned(ChainWarning::QuicInChain),
        "the table warns about this member; it does not block it"
    );
    let route = measurement_route(&snapshot, node, &quic, Some(&vless(None)))
        .expect("a warned member is not refused")
        .expect("and it is measured through the chain");
    assert_eq!(route.port, 20_417);
}

// ── the two roles (§7.5 M-9) ────────────────────────────────────────────────────────────────

/// With chain mode on, the reason a server cannot hold both roles is the one M-9 gives: a chain of
/// one server buys nothing. The sentence is the daemon's, so the modal that presents it cannot
/// drift from the refusal that produced it (`R12`).
#[test]
fn the_chain_reason_names_the_chain_of_one() {
    let text = aux_matches_primary_text(true);
    assert!(text.contains("chain of one"), "{text}");
    assert!(text.contains("disconnect the primary first"), "{text}");
}

/// With chain mode **off** the same refusal has a different, truthful reason: there is no chain to
/// be of one, and telling a user about a chain they did not turn on would be the wrong sentence in
/// front of the right refusal.
#[test]
fn the_no_chain_reason_does_not_mention_a_chain_of_one() {
    let text = aux_matches_primary_text(false);
    assert!(!text.contains("chain of one"), "{text}");
    assert!(text.contains("primary or an AUX channel"), "{text}");
    assert!(text.contains("disconnect the primary first"), "{text}");
}

/// `R15`: neither sentence names any machinery. They are on screen in the middle of a flow, where
/// a leaked implementation term would read as an instruction.
#[test]
fn neither_reason_names_an_implementation_term() {
    for chain_intent in [true, false] {
        let text = aux_matches_primary_text(chain_intent);
        for term in ["chain-in", "chain-hop", "detour", "dialerProxy", "sockopt"] {
            assert!(!text.contains(term), "{term} reached the interface: {text}");
        }
    }
}

// ── turning chain mode off (RELEASE_AUX_ON_CHAIN_OFF) ───────────────────────────────────────

fn connection(server: neko_domain::ServerId, primary: bool) -> neko_domain::RuntimeConnection {
    neko_domain::RuntimeConnection {
        group_id: neko_domain::GroupId::new(),
        server_id: server,
        profile_id: neko_domain::ProfileId::new(),
        socks_port: Some(if primary { 2080 } else { 2081 }),
        primary,
        share_lan: false,
        parent_port: None,
    }
}

/// The constant is the whole policy, and its two readings are both pinned here so that flipping
/// it cannot silently change which connections survive.
///
/// With `RELEASE_AUX_ON_CHAIN_OFF` true — today's value — chain mode off leaves exactly the
/// Primary: an AUX that existed to run behind the hop must not survive as a direct channel. The
/// Primary is kept in both readings, because chain mode is a statement about the AUX channels and
/// removing the connection the user chose would be a second action.
#[test]
fn chain_off_releases_every_aux_but_keeps_the_primary() {
    let primary = neko_domain::ServerId::new();
    let plan = vec![
        connection(primary, true),
        connection(neko_domain::ServerId::new(), false),
        connection(neko_domain::ServerId::new(), false),
    ];
    let kept = connections_after_chain_off(plan);
    if RELEASE_AUX_ON_CHAIN_OFF {
        assert_eq!(kept.len(), 1, "only the Primary survives: {kept:?}");
        assert!(kept[0].primary);
        assert_eq!(kept[0].server_id, primary);
    } else {
        assert_eq!(
            kept.len(),
            3,
            "the other reading keeps every channel: {kept:?}"
        );
    }
}

/// The boundary the release must not cross: an **AUX-only** plan has no member to keep, and the
/// function must say so rather than inventing one. The caller reads this emptiness as "nothing to
/// show", which is why `socks_enabled` is recomputed from the result.
#[test]
fn chain_off_over_an_aux_only_plan_releases_everything() {
    let plan = vec![
        connection(neko_domain::ServerId::new(), false),
        connection(neko_domain::ServerId::new(), false),
    ];
    let kept = connections_after_chain_off(plan);
    if RELEASE_AUX_ON_CHAIN_OFF {
        assert!(
            kept.is_empty(),
            "an AUX-only plan has no Primary to keep: {kept:?}"
        );
    } else {
        assert_eq!(kept.len(), 2);
    }
}

/// The release reaches the TUN too, through the model's own rule rather than a second copy of it:
/// a TUN that exits through the released AUX has no channel left, so `normalize` takes it down.
/// The composition is asserted here because the call site relies on it without restating it.
#[test]
fn chain_off_takes_down_a_tun_that_exited_through_an_aux() {
    if !RELEASE_AUX_ON_CHAIN_OFF {
        return;
    }
    let mut aux = connection(neko_domain::ServerId::new(), false);
    aux.socks_port = Some(2081);
    let desired = neko_domain::DesiredRuntime {
        generation: 1,
        profile_id: neko_domain::ProfileId::new(),
        socks_enabled: true,
        tun_enabled: true,
        tun_aux_port: Some(2081),
        connections: vec![connection(neko_domain::ServerId::new(), true), aux],
        chain: None,
    };
    let mut next = desired;
    next.connections = connections_after_chain_off(std::mem::take(&mut next.connections));
    let normalized = next.normalize().expect("the Primary is still a connection");
    assert!(
        !normalized.tun_enabled,
        "the TUN's channel was released, so the TUN comes down with it"
    );
    assert_eq!(normalized.tun_aux_port, None);
}

/// The third-level table is read with the **immediate parent**, not the Primary (`ADR-0242`):
/// QUIC over QUIC is `QuicOverQuic` at that hop even when the Primary is TCP.
#[test]
fn a_third_level_is_judged_against_its_parent() {
    assert_eq!(
        mega_warning(&hysteria2(), &vless(None)),
        Some(ChainWarning::QuicInChain)
    );
    assert_eq!(
        mega_warning(&hysteria2(), &hysteria2()),
        Some(ChainWarning::QuicOverQuic)
    );
    assert_eq!(mega_warning(&vless(None), &hysteria2()), None);
    assert!(check_mega_members([&vless(None)], &hysteria2()).is_ok());
}

/// Turning the chain off releases the third level with it: a child has no entry of its own, so
/// keeping it would be the direct listener the mode exists to prevent (`R2`).
#[test]
fn chain_off_releases_the_third_level() {
    if !RELEASE_AUX_ON_CHAIN_OFF {
        return;
    }
    let mut child = connection(neko_domain::ServerId::new(), false);
    child.parent_port = Some(2081);
    child.socks_port = Some(3081);
    let plan = vec![connection(neko_domain::ServerId::new(), true), child];
    let kept = connections_after_chain_off(plan);
    assert_eq!(kept.len(), 1);
    assert!(kept[0].primary);
}
