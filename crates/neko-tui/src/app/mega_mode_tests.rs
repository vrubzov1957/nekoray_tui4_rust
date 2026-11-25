// Tests extracted from `crates/neko-tui/src/app.rs` (lines 11681-11970) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::state::{MegaControl, test_state};
use neko_domain::{ChainSession, ChainSnapshot, DesiredRuntime, ProfileId, SecretString, ServerId};

/// A client that would answer if anything called it. Every path these tests reach returns before
/// the backend, and `127.0.0.1:1` is a port nothing listens on, so a call would fail loudly rather
/// than silently pass.
fn unreachable_client() -> Client {
    Client::Remote(
        neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "token".to_owned())
            .expect("a remote client builds without dialling"),
    )
}

fn connection(
    server_id: ServerId,
    primary: bool,
    port: Option<u16>,
    parent: Option<u16>,
) -> neko_domain::RuntimeConnection {
    neko_domain::RuntimeConnection {
        group_id: neko_domain::GroupId::new(),
        server_id,
        profile_id: ProfileId::new(),
        socks_port: port,
        primary,
        share_lan: false,
        parent_port: parent,
    }
}

fn plan(connections: Vec<neko_domain::RuntimeConnection>) -> DesiredRuntime {
    DesiredRuntime {
        generation: 2,
        profile_id: ProfileId::new(),
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections,
        chain: Some(ChainSession {
            port: 20_417,
            password: SecretString::new("session-secret"),
            generation: 2,
        }),
    }
}

fn applied(primary: ServerId) -> ChainSnapshot {
    ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(primary),
        members: Vec::new(),
        mega: Vec::new(),
    }
}

/// Replacing the node on a channel that carries a chain warns, with the count; replacing one
/// that carries nothing does not, and replacing a channel with its own row is not a replacement.
#[test]
fn replacing_a_channel_warns_only_when_a_chain_hangs_off_it() {
    let primary = ServerId::new();
    let parent = ServerId::new();
    let child = ServerId::new();
    let other = ServerId::new();
    let mut state = test_state();
    state.base_port = 2080;
    state.runtime.chain = applied(primary);
    state.runtime.desired = Some(plan(vec![
        connection(primary, true, None, None),
        connection(parent, false, Some(2082), None),
        connection(child, false, Some(3081), Some(2082)),
    ]));

    let Some(ChainIntercept::AuxRebuilds { children, port, .. }) =
        aux_replace_intercept(&state, other, 2082)
    else {
        panic!("a channel with a chain must warn");
    };
    assert_eq!(port, 2082);
    assert_eq!(children, 1);

    assert!(
        aux_replace_intercept(&state, parent, 2082).is_none(),
        "the row already on the channel replaces nothing"
    );
    let mut unoccupied = state.clone();
    if let Some(plan) = unoccupied.runtime.desired.as_mut() {
        plan.connections.retain(|conn| conn.server_id != child);
    }
    assert!(
        aux_replace_intercept(&unoccupied, other, 2082).is_none(),
        "a channel with no chain needs no warning"
    );
    let mut no_intent = state.clone();
    no_intent.runtime.chain.intent = false;
    assert!(aux_replace_intercept(&no_intent, other, 2082).is_none());
}

/// A number that cannot act — no row under the cursor — leaves the mode **armed** and says so
/// (`ADR-0246`). A refusal about one row must not cost the user the arming of the channel.
#[tokio::test]
async fn a_refused_number_keeps_the_mode_armed() {
    let mut state = test_state();
    state.base_port = 2080;
    state.mega_control = Some(MegaControl { parent_port: 2082 });
    state.cursor_id = None;
    let mut pending = PendingWork::default();
    mega_gesture(
        &unreachable_client(),
        &tokio::runtime::Handle::current(),
        &mut state,
        &mut pending,
        2082,
        3,
    );
    assert_eq!(state.mega_control, Some(MegaControl { parent_port: 2082 }));
    assert!(pending.mega.is_none(), "nothing was sent");
    assert!(
        state
            .flash
            .as_deref()
            .is_some_and(|text| text.contains("no server under the cursor")
                && text.contains("still armed on :2082")),
        "{:?}",
        state.flash
    );
}

/// Move + rebuild is one confirmation. The row is a child of another channel, the target is held
/// by a second row, and the modal names both facts before anything moves.
#[tokio::test]
async fn a_move_onto_an_occupied_port_asks_once_and_names_both_chains() {
    let primary = ServerId::new();
    let old_parent = ServerId::new();
    let new_parent = ServerId::new();
    let row = ServerId::new();
    let occupant = ServerId::new();
    let mut state = test_state();
    state.base_port = 2080;
    state.runtime.chain = applied(primary);
    state.runtime.desired = Some(plan(vec![
        connection(primary, true, None, None),
        connection(old_parent, false, Some(2081), None),
        connection(new_parent, false, Some(2082), None),
        connection(row, false, Some(3085), Some(2081)),
        connection(occupant, false, Some(3081), Some(2082)),
    ]));
    state.cursor_id = Some(row);
    state.mega_control = Some(MegaControl { parent_port: 2082 });
    let mut pending = PendingWork::default();

    mega_gesture(
        &unreachable_client(),
        &tokio::runtime::Handle::current(),
        &mut state,
        &mut pending,
        2082,
        1,
    );

    assert_eq!(
        state.mega_control,
        Some(MegaControl { parent_port: 2082 }),
        "the confirmation does not disarm the channel it acts on"
    );
    assert!(pending.mega.is_none(), "nothing is sent before the confirm");
    match &state.modal {
        Some(ModalState::MegaConfirm {
            server_id,
            parent_port,
            target_port,
            body,
            ..
        }) => {
            assert_eq!(*server_id, row);
            assert_eq!(*parent_port, 2082);
            assert_eq!(*target_port, 3081);
            assert!(body.contains("replaced and rebuilt"), "{body}");
            assert!(
                body.contains("already a third-level exit elsewhere"),
                "{body}"
            );
        }
        other => panic!("expected the mega confirmation, got {other:?}"),
    }
}

/// `Esc` leaves the mode before it can mean anything else, and says so.
#[tokio::test]
async fn esc_leaves_the_mode() {
    let mut state = test_state();
    state.mega_control = Some(MegaControl { parent_port: 2082 });
    let mut pending = PendingWork::default();
    perform_action(
        &unreachable_client(),
        &tokio::runtime::Handle::current(),
        &mut state,
        &mut pending,
        Action::Cancel,
    )
    .expect("leaving a mode is not a backend call");
    assert_eq!(state.mega_control, None);
    assert!(
        state
            .flash
            .as_deref()
            .is_some_and(|text| text.contains("shift+m to arm it again")),
        "{:?}",
        state.flash
    );
}

/// `Enter` on a third-level row is refused, because promoting it to the Primary would dismantle
/// the chain it belongs to — and the confirmation it would raise describes an AUX switch.
#[tokio::test]
async fn enter_on_a_third_level_row_names_the_mode_instead_of_promoting_it() {
    let primary = ServerId::new();
    let parent = ServerId::new();
    let exit = ServerId::new();
    let mut state = test_state();
    state.base_port = 2080;
    state.runtime.chain = applied(primary);
    state.runtime.desired = Some(plan(vec![
        connection(primary, true, None, None),
        connection(parent, false, Some(2081), None),
        connection(exit, false, Some(3081), Some(2081)),
    ]));
    state.cursor_id = Some(exit);
    let mut pending = PendingWork::default();

    perform_action(
        &unreachable_client(),
        &tokio::runtime::Handle::current(),
        &mut state,
        &mut pending,
        Action::SelectConnect,
    )
    .expect("a notice is not an error");

    assert!(state.modal.is_none(), "no confirmation is raised");
    assert!(pending.connect.is_none(), "nothing is sent");
    let notice = state.flash.clone().expect("a notice");
    assert!(notice.contains("third-level exit"), "{notice}");
    assert!(notice.contains("shift+m"), "{notice}");
}

/// Attaching a fresh row on a free port needs no confirmation: the gesture is the confirmation,
/// as it is for an AUX channel.
#[tokio::test]
async fn an_attach_on_a_free_port_goes_straight_to_the_backend() {
    let primary = ServerId::new();
    let parent = ServerId::new();
    let row = ServerId::new();
    let mut state = test_state();
    state.base_port = 2080;
    state.runtime.chain = applied(primary);
    state.runtime.desired = Some(plan(vec![
        connection(primary, true, None, None),
        connection(parent, false, Some(2082), None),
    ]));
    state.cursor_id = Some(row);
    state.mega_control = Some(MegaControl { parent_port: 2082 });
    let mut pending = PendingWork::default();

    mega_gesture(
        &unreachable_client(),
        &tokio::runtime::Handle::current(),
        &mut state,
        &mut pending,
        2082,
        3,
    );

    assert!(state.modal.is_none(), "no confirmation for a free port");
    assert_eq!(
        state.mega_control,
        Some(MegaControl { parent_port: 2082 }),
        "the mode stays armed for the next number"
    );
    assert!(
        pending.mega.is_some(),
        "the call was issued; the flash lands when it answers"
    );
}
