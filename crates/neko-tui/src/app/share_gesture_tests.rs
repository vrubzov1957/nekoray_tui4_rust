// Tests extracted from `crates/neko-tui/src/app.rs` (lines 10540-10886) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::state::{ModalState, ShareState, test_state};
use crossterm::event::{KeyEvent, KeyModifiers};
use neko_domain::{AppliedConnection, RuntimeStatus, ServerId};

/// A client whose remote end refuses everything, so no test here waits on a backend.
fn client() -> Client {
    Client::Remote(
        neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "t".to_owned())
            .expect("a remote client to a closed port"),
    )
}

/// A state that offers the feature, with one applied, ready, unshared connection.
fn shareable() -> (UiState, ServerId) {
    let id = ServerId::new();
    let mut state = test_state();
    state
        .status
        .info
        .capabilities
        .push(neko_domain::CAP_LAN_SHARE.to_owned());
    state.runtime.applied.slots.primary = RuntimeStatus::Running;
    state
        .runtime
        .observed
        .slots
        .push(neko_domain::ObservedSlot {
            slot: neko_domain::RuntimeSlot::Primary,
            pid: Some(1),
            ready: true,
        });
    state.runtime.applied.connections = vec![AppliedConnection {
        server_id: id,
        socks_addr: "0.0.0.0:2080".parse().expect("a literal address"),
        primary: true,
        share_lan: false,
    }];
    state.modal = Some(ModalState::Share(ShareState {
        addresses: vec![neko_platform::net::LanInterface {
            name: "en0".to_owned(),
            address: "192.168.3.2".parse().expect("a literal address"),
            prefix_len: 24,
        }],
        ..ShareState::default()
    }));
    (state, id)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// `n` opens the modal on the main screen and from the `m` window, and is refused without the
/// capability (`D-01`, `D-17`, `HB` §10.2).
///
/// The three facts are one test because they are one gate: the key exists, it works on both
/// surfaces, and a daemon that does not announce `lan_share` gets a sentence instead of a window
/// whose keys would do nothing.
#[tokio::test]
async fn n_opens_share_from_both_screens_and_needs_the_capability() {
    let rt = tokio::runtime::Handle::current();
    let client = client();

    // No capability: a notice, and no modal.
    let mut state = test_state();
    let mut pending = PendingWork::default();
    perform_action(&client, &rt, &mut state, &mut pending, Action::Share).expect("handled");
    assert!(state.modal.is_none(), "the modal is not opened at all");
    assert_eq!(
        state.flash.as_deref(),
        Some("LAN sharing needs an updated daemon.")
    );

    // From the main screen.
    let (mut state, _id) = shareable();
    let mut pending = PendingWork::default();
    perform_action(&client, &rt, &mut state, &mut pending, Action::Share).expect("handled");
    assert!(matches!(state.modal, Some(ModalState::Share(_))));
    let ModalState::Share(share) = state.modal.as_ref().expect("opened") else {
        unreachable!()
    };
    assert!(
        share.return_scroll.is_none(),
        "the main screen has no `m` window to return to"
    );

    // From the `m` window: the key is handled *inside* that modal, which swallows everything.
    let (mut state, _id) = shareable();
    state.modal = Some(ModalState::Connections {
        error: None,
        scroll: 7,
    });
    let mut pending = PendingWork::default();
    let handled = handle_modal_key(
        &client,
        &rt,
        &mut state,
        &mut pending,
        key(KeyCode::Char('n')),
    )
    .expect("handled");
    assert!(handled, "the window consumes the key either way");
    let Some(ModalState::Share(share)) = state.modal.as_ref() else {
        panic!("`n` in the connections window opens Share");
    };
    assert_eq!(
        share.return_scroll,
        Some(7),
        "the window's scroll travels so Esc can come back to it"
    );
}

/// `Esc` never changes sharing, on any stage (`D-12`, `HB` §9.4).
///
/// The three stages are checked together because the failure this prevents is a *branch*: one arm
/// that treated `Esc` as "stop sharing" would be invisible in a test that only pressed it on Pick.
/// The observable claim is that no runtime move was started and nothing was written to `desired`.
#[tokio::test]
async fn esc_never_changes_sharing() {
    let rt = tokio::runtime::Handle::current();
    let client = client();

    for selected in [None, Some(())] {
        let (mut state, id) = shareable();
        if let Some(ModalState::Share(share)) = state.modal.as_mut() {
            share.selected = selected.map(|()| id);
        }
        let mut pending = PendingWork::default();
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Esc))
            .expect("handled");
        assert!(
            !pending.connect_in_flight(),
            "Esc started no move, whatever the stage"
        );
        assert!(
            state.runtime.desired.is_none(),
            "Esc wrote nothing to the plan"
        );
    }

    // Ready → Pick, with the modal still open.
    let (mut state, id) = shareable();
    state.runtime.applied.connections[0].share_lan = true;
    if let Some(ModalState::Share(share)) = state.modal.as_mut() {
        share.selected = Some(id);
    }
    let mut pending = PendingWork::default();
    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Esc)).expect("handled");
    let Some(ModalState::Share(share)) = state.modal.as_ref() else {
        panic!("Esc on Ready goes back to Pick, it does not close");
    };
    assert_eq!(share.selected, None);
    assert!(!pending.connect_in_flight());
}

/// A chain change in flight is one of the moves the plane keys refuse, and the refusal names it
/// rather than saying "busy" without a subject.
#[tokio::test]
async fn a_chain_change_in_flight_refuses_another_move() {
    let rt = tokio::runtime::Handle::current();
    let mut state = crate::state::test_state();
    let pending = PendingWork {
        chain: Some(PendingChain {
            handle: rt.spawn(async { unreachable!("the refusal must not poll this") }),
            enable: false,
        }),
        ..PendingWork::default()
    };
    assert!(refuse_while_switching(&mut state, &pending));
    assert!(
        state
            .flash
            .as_deref()
            .is_some_and(|flash| flash.contains("chain change is already in progress")),
        "{:?}",
        state.flash
    );
}

/// The chain confirmation hands the transaction to the runtime and returns to the keys; it does
/// not await the backend on the event thread. This is the reported freeze, as a test: the slot is
/// filled before anything has answered.
#[tokio::test]
async fn the_chain_confirmation_returns_before_the_backend_answers() {
    let rt = tokio::runtime::Handle::current();
    let client = client();
    let mut state = crate::state::test_state();
    reduce_local(
        &mut state,
        Action::Chain,
        crate::layout::NavigationRows { servers: 5, log: 5 },
    );
    assert!(matches!(state.modal, Some(ModalState::Chain(_))));
    let mut pending = PendingWork::default();
    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Enter))
        .expect("the confirmation is handled");
    assert!(
        pending.chain_in_flight(),
        "the confirmation spawned the move instead of awaiting it"
    );
    assert_eq!(
        state.flash.as_deref(),
        Some("enabling chain mode…"),
        "the notice names what is running before the answer arrives"
    );
}

/// A busy runtime refuses the modal's `Enter` with a sentence, and stays on Pick (`HB` §10.2, C3).
///
/// The refusal is returned rather than set as a notice because the modal has to show it: a footer
/// notice behind a modal is a message the user cannot read, which is the defect `D-07` closes.
#[tokio::test]
async fn a_busy_runtime_refuses_enter_and_the_modal_stays_on_pick() {
    let rt = tokio::runtime::Handle::current();
    let client = client();
    let (mut state, id) = shareable();
    // A move is already in flight — the slot the guard reads.
    let mut pending = PendingWork {
        connect: Some(PendingConnect {
            handle: rt.spawn(async { unreachable!("the refusal must not poll this") }),
            origin: ConnectOrigin::Key,
        }),
        ..PendingWork::default()
    };
    let refusal = try_request_lan(&client, &rt, &mut state, &mut pending, id, true)
        .expect_err("a move is already running");
    assert_eq!(
        refusal,
        "Wait for the current connection change to finish, then try again."
    );
    assert_eq!(
        pending.connect.as_ref().map(|pending| pending.origin),
        Some(ConnectOrigin::Key),
        "the refusal replaced nothing"
    );
}

/// A plane switch refuses the modal's `Enter` too, and says which kind of busy it is (`HB` §10.2).
#[tokio::test]
async fn a_plane_switch_refuses_enter_with_its_own_sentence() {
    let rt = tokio::runtime::Handle::current();
    let client = client();
    let (mut state, id) = shareable();
    let mut pending = PendingWork {
        plane: Some(PendingPlane {
            handle: rt.spawn(async { unreachable!("the refusal must not poll this") }),
        }),
        ..PendingWork::default()
    };
    let refusal = try_request_lan(&client, &rt, &mut state, &mut pending, id, true)
        .expect_err("a plane switch is running");
    assert_eq!(
        refusal,
        "A plane switch is in progress. Try again when it finishes."
    );
    assert!(!pending.connect_in_flight());
}

/// The stop key sends an **absolute** `false`, not a flip (`D-03`).
///
/// The intent is what is asserted, because that is the whole of the decision: the same keypress
/// after a refused enable must still mean "stop", and a toggling request would mean "start" —
/// which is the defect the absolute intent exists to close.
#[tokio::test]
async fn the_stop_key_sends_an_absolute_intent() {
    let rt = tokio::runtime::Handle::current();
    let client = client();
    let (mut state, id) = shareable();
    state.runtime.applied.connections[0].share_lan = true;
    if let Some(ModalState::Share(share)) = state.modal.as_mut() {
        share.selected = Some(id);
    }
    let mut pending = PendingWork::default();
    handle_modal_key(
        &client,
        &rt,
        &mut state,
        &mut pending,
        key(KeyCode::Char('_')),
    )
    .expect("handled");
    assert_eq!(
        pending.connect.as_ref().map(|pending| pending.origin),
        Some(ConnectOrigin::Share { enabled: false }),
        "`_` in Ready states `false` rather than asking for a flip"
    );
}

/// A Share failure stays inside the modal; a key failure replaces the screen (`D-07`, C4).
///
/// The two halves are asserted together because the defect was one behaviour leaking into the
/// other: before `ConnectOrigin`, every failure went through `show_error`, which closes whatever is
/// open — including the modal the user was working in.
#[tokio::test]
async fn a_share_failure_stays_in_the_modal_and_a_key_failure_does_not() {
    let error = || neko_domain::PublicError::new(ErrorCode::PortBusy, "port is busy");

    let (mut state, _id) = shareable();
    apply_pending_connect(
        &mut state,
        Ok(Err(error())),
        ConnectOrigin::Share { enabled: true },
    );
    let Some(ModalState::Share(share)) = state.modal.as_ref() else {
        panic!("the modal is still open");
    };
    assert!(
        share
            .error
            .as_deref()
            .is_some_and(|text| text.contains("port is busy")),
        "the reason is inside the modal: {:?}",
        share.error
    );

    let (mut state, _id) = shareable();
    apply_pending_connect(&mut state, Ok(Err(error())), ConnectOrigin::Key);
    assert!(
        matches!(state.modal, Some(ModalState::Error { .. })),
        "a key's failure is the error modal, as it always was"
    );
}

/// A Share failure with the modal already closed falls back to the error modal (`HB` §9.4).
///
/// `Esc` during Enabling closes the modal while the operation keeps running, so a failure can
/// arrive with nowhere to put it. Dropping it silently would be the one outcome the user cannot act
/// on — the operation genuinely failed and they need to know.
#[tokio::test]
async fn a_share_failure_with_the_modal_closed_is_still_reported() {
    let (mut state, _id) = shareable();
    state.modal = None;
    apply_pending_connect(
        &mut state,
        Ok(Err(neko_domain::PublicError::new(
            ErrorCode::PortBusy,
            "port is busy",
        ))),
        ConnectOrigin::Share { enabled: true },
    );
    assert!(matches!(state.modal, Some(ModalState::Error { .. })));
}
