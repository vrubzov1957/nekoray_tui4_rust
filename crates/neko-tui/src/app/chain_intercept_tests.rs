// Tests extracted from `crates/neko-tui/src/app.rs` (lines 9473-9850) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::{aux_intercept, primary_switch_intercept, server_name_or, show_error};
use crate::chain_view::ChainIntercept;
use crate::state::{ServerSort, test_state};
use neko_domain::{
    ChainSnapshot, ErrorCode, GroupId, ProtocolKind, PublicError, RequiredBackend, ServerId,
    ServerSummary, TestStatus,
};
use std::sync::Arc;

/// A row for the catalogue, so the intercepts can name it.
fn row(id: ServerId, group: GroupId, name: &str, protocol: ProtocolKind) -> ServerSummary {
    ServerSummary {
        id,
        group_id: group,
        protocol,
        required_backend: RequiredBackend::SingBox,
        address: Arc::from("edge.example.com"),
        port: 443,
        name: Arc::from(name),
        geo_country_code: None,
        geo_city: None,
        test_status: TestStatus::Unknown,
        latency_ms: None,
        speed_down_mbps: None,
        speed_up_mbps: None,
        traffic_up_total: 0,
        traffic_down_total: 0,
        sort_order: 0,
        search_key: Arc::from("key"),
        update_rev: 1,
        measured_via_chain: false,
        unencrypted: false,
        test_degree: None,
        colo: None,
    }
}

/// A state whose catalogue holds `rows` and whose chain is `chain`.
///
/// The chain snapshot is the whole fixture: M-4 reads who carries the chain from
/// `ChainSnapshot::primary`, which is set exactly when the chain is applied, so there is no
/// second fact to keep in step.
fn state_with(
    rows: &[(ServerId, &str, ProtocolKind)],
    chain: ChainSnapshot,
) -> crate::state::UiState {
    let group = GroupId::new();
    let mut state = test_state();
    state.catalog.replace(
        1,
        rows.iter()
            .map(|(id, name, protocol)| row(*id, group, name, *protocol))
            .collect(),
        ServerSort::Original,
        None,
    );
    state.runtime.chain = chain;
    state
}

/// A plan whose connections are `(id, holds_the_primary_role)` pairs.
///
/// The conditional QUIC line reads the **plan** rather than the chain's applied members, so a test
/// for it has to hold one.
fn plan(connections: &[(ServerId, bool)]) -> neko_domain::DesiredRuntime {
    neko_domain::DesiredRuntime {
        generation: 2,
        profile_id: neko_domain::ProfileId::new(),
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections: connections
            .iter()
            .map(|(server_id, primary)| neko_domain::RuntimeConnection {
                group_id: GroupId::new(),
                server_id: *server_id,
                profile_id: neko_domain::ProfileId::new(),
                socks_port: None,
                primary: *primary,
                share_lan: false,
                parent_port: None,
            })
            .collect(),
        chain: None,
    }
}

/// M-4 fires only while the chain is **applied**, names both ends, and does not fire for the row
/// that already holds the role.
#[test]
fn the_switch_prompt_fires_only_on_a_real_switch() {
    let current = ServerId::new();
    let other = ServerId::new();
    let rows = vec![
        (current, "Tokyo", ProtocolKind::Vless),
        (other, "Oslo", ProtocolKind::Vless),
    ];
    let applied = ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(current),
        members: Vec::new(),
        mega: Vec::new(),
    };

    let state = state_with(&rows, applied.clone());
    assert!(
        primary_switch_intercept(&state, current).is_none(),
        "the row that already holds the role is not a switch"
    );
    match primary_switch_intercept(&state, other) {
        Some(ChainIntercept::SwitchPrimary { id, from, to, .. }) => {
            assert_eq!(id, other);
            assert_eq!(from, "Tokyo");
            assert_eq!(to, "Oslo");
        }
        other => panic!("expected a switch prompt, got {other:?}"),
    }

    // The intent alone is not enough: with nothing applied there is no chain to re-point.
    let planned = state_with(
        &rows,
        ChainSnapshot {
            intent: true,
            ..ChainSnapshot::default()
        },
    );
    assert!(primary_switch_intercept(&planned, other).is_none());
}

/// M-10 fires on a QUIC row, once per session, and only when the row is being **added** — the
/// same key removes a member, and a warning about a removal is a warning about nothing.
#[test]
fn the_quic_warning_fires_once_and_only_when_adding() {
    let id = ServerId::new();
    let rows = vec![(id, "Hy2", ProtocolKind::Hysteria2)];
    let intent = ChainSnapshot {
        intent: true,
        ..ChainSnapshot::default()
    };

    let state = state_with(&rows, intent.clone());
    assert_eq!(
        aux_intercept(&state, id, None),
        Some(ChainIntercept::QuicInChain { id, port: None }),
        "the first QUIC connect of the session warns"
    );

    // Answered — either way — the question is not asked again this session.
    let mut answered = state.clone();
    answered.chain_quic_warned.insert(id);
    assert_eq!(aux_intercept(&answered, id, None), None);

    // A row that is already a member is being **removed** by this key, not added.
    let mut member = state;
    member.runtime.desired = Some(neko_domain::DesiredRuntime {
        generation: 2,
        profile_id: neko_domain::ProfileId::new(),
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections: vec![neko_domain::RuntimeConnection {
            group_id: GroupId::new(),
            server_id: id,
            profile_id: neko_domain::ProfileId::new(),
            socks_port: Some(2081),
            primary: false,
            share_lan: false,
            parent_port: None,
        }],
        chain: None,
    });
    assert_eq!(aux_intercept(&member, id, None), None);
}

/// An ordinary node is not warned about: the modal is about QUIC, and a warning on every connect
/// is a warning nobody reads.
#[test]
fn an_ordinary_node_is_not_intercepted() {
    let id = ServerId::new();
    let state = state_with(
        &[(id, "VLESS", ProtocolKind::Vless)],
        ChainSnapshot {
            intent: true,
            ..ChainSnapshot::default()
        },
    );
    assert_eq!(aux_intercept(&state, id, Some(2081)), None);
}

/// With no chain intent at all, nothing is intercepted: chain's rules are chain's.
#[test]
fn without_an_intent_no_intercept_fires() {
    let id = ServerId::new();
    let state = state_with(
        &[(id, "Hy2", ProtocolKind::Hysteria2)],
        ChainSnapshot::default(),
    );
    assert_eq!(aux_intercept(&state, id, None), None);
    assert!(primary_switch_intercept(&state, id).is_none());
}

/// A name the catalogue does not hold falls back to a phrase rather than to an empty string: the
/// catalogue lists the **current group**, so a Primary in another group is a real state.
#[test]
fn an_unnamed_row_falls_back_to_a_phrase() {
    let state = state_with(&[], ChainSnapshot::default());
    assert_eq!(
        server_name_or(&state, ServerId::new(), "the primary"),
        "the primary"
    );
}

/// A row that holds the **Primary** role is not an add, so M-10 does not fire for it.
///
/// The daemon refuses that connect with M-9, and warning about the QUIC pairing first would be two
/// modals for one press. The predicate is the plan model's own (`aux_key_intent`), which is the
/// one the daemon asks (`R12`) — a hand-written `plan.aux().any(…)` would answer `false` here for
/// the wrong reason and go on answering `false` when the two disagreed.
#[test]
fn a_row_holding_the_primary_role_is_not_warned_about_as_an_add() {
    let id = ServerId::new();
    let mut state = state_with(
        &[(id, "Hy2", ProtocolKind::Hysteria2)],
        ChainSnapshot {
            intent: true,
            ..ChainSnapshot::default()
        },
    );
    state.runtime.desired = Some(plan(&[(id, true)]));
    assert_eq!(
        aux_intercept(&state, id, None),
        None,
        "the daemon refuses this connect, so there is nothing to warn about first"
    );
}

/// M-4's conditional line: the pairing is the **new** primary and the AUX members the chain will
/// carry, so the verdict follows the row under the cursor rather than the row being replaced.
#[test]
fn the_switch_prompt_carries_the_quic_verdict_for_the_new_primary() {
    let current = ServerId::new();
    let other = ServerId::new();
    let aux = ServerId::new();
    let rows = vec![
        (current, "Tokyo", ProtocolKind::Vless),
        (other, "Oslo", ProtocolKind::Hysteria2),
        (aux, "Lima", ProtocolKind::Tuic),
    ];
    let applied = ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(current),
        members: vec![neko_domain::ChainMember {
            server: aux,
            port: 2081,
        }],
        mega: Vec::new(),
    };
    let mut state = state_with(&rows, applied);
    state.runtime.desired = Some(plan(&[(current, true), (aux, false)]));

    match primary_switch_intercept(&state, other) {
        Some(ChainIntercept::SwitchPrimary { quic_over_quic, .. }) => assert!(
            quic_over_quic,
            "a Hysteria2 primary over a TUIC AUX is the pairing"
        ),
        other => panic!("expected a switch prompt, got {other:?}"),
    }

    // A QUIC row with no AUX behind it is not the pairing, so the line stays away — the same
    // verdict M-2 would reach for the same plan.
    let mut state = state_with(&rows, applied_for(current, Vec::new()));
    state.runtime.desired = Some(plan(&[(current, true)]));
    match primary_switch_intercept(&state, other) {
        Some(ChainIntercept::SwitchPrimary { quic_over_quic, .. }) => assert!(
            !quic_over_quic,
            "a QUIC primary with no AUX is not QUIC over QUIC"
        ),
        other => panic!("expected a switch prompt, got {other:?}"),
    }
}

/// An applied chain snapshot carried by `primary`.
fn applied_for(primary: ServerId, members: Vec<ServerId>) -> ChainSnapshot {
    ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(primary),
        members: members
            .into_iter()
            .enumerate()
            .map(|(index, server)| neko_domain::ChainMember {
                server,
                port: 2081 + u16::try_from(index).expect("a test has fewer than 16 members"),
            })
            .collect(),
        mega: Vec::new(),
    }
}

/// The daemon's two chain refusals become the two modals the handbook names, and every other
/// error keeps the ordinary error modal (`R8`: the daemon decides, the interface presents).
#[test]
fn the_daemons_chain_refusals_become_their_modals() {
    let mut state = test_state();
    show_error(
        &mut state,
        PublicError::new(ErrorCode::ChainRequiresPrimary, "connect the primary first"),
    );
    assert!(
        matches!(
            state.modal,
            Some(crate::state::ModalState::ChainIntercept(
                ChainIntercept::AuxNeedsPrimary
            ))
        ),
        "the fail-closed refusal becomes M-5: {:?}",
        state.modal
    );

    let mut state = test_state();
    show_error(
        &mut state,
        PublicError::new(
            ErrorCode::ChainUnsupportedProtocol,
            "VLESS cannot be used through a chain",
        )
        .detail("this node needs a backend the chain does not carry"),
    );
    match state.modal {
        Some(crate::state::ModalState::ChainIntercept(ChainIntercept::Unsupported { reason })) => {
            assert_eq!(
                reason, "this node needs a backend the chain does not carry",
                "the block's own sentence travels into the modal"
            );
        }
        other => panic!("expected M-7, got {other:?}"),
    }

    // `M-9`: the third refusal the daemon owns, and the same rule — its sentence is the body.
    let mut state = test_state();
    show_error(
        &mut state,
        PublicError::new(
            ErrorCode::AuxMatchesPrimary,
            "this server is the primary connection",
        )
        .detail("A chain of one server gives no benefit."),
    );
    match state.modal {
        Some(crate::state::ModalState::ChainIntercept(ChainIntercept::AuxIsPrimary { reason })) => {
            assert_eq!(
                reason, "A chain of one server gives no benefit.",
                "the daemon's own sentence travels into the modal"
            );
        }
        other => panic!("expected M-9, got {other:?}"),
    }

    // Anything else is still an ordinary error, with the detail appended.
    let mut state = test_state();
    show_error(
        &mut state,
        PublicError::new(ErrorCode::PortBusy, "port 2081 is busy").detail("held by a container"),
    );
    match state.modal {
        Some(crate::state::ModalState::Error { message }) => {
            assert!(message.contains("port 2081 is busy"), "{message}");
            assert!(message.contains("held by a container"), "{message}");
        }
        other => panic!("expected an ordinary error modal, got {other:?}"),
    }
}
