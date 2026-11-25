// Tests extracted from `crates/neko-tui/src/state.rs` (lines 6185-6398) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

/// A runtime with one connection, applied and shared or not.
fn applied_with(id: ServerId, share_lan: bool) -> AppliedRuntime {
    AppliedRuntime {
        generation: 3,
        connections: vec![AppliedConnection {
            server_id: id,
            // The wildcard, because that is what the coordinator binds for a LAN-shared listener:
            // the address half of the URI never comes from here (`D-22`).
            socks_addr: "0.0.0.0:2081".parse().expect("a literal address"),
            primary: true,
            share_lan,
        }],
        ..AppliedRuntime::default()
    }
}

/// A selection whose connection is shared in `applied` is Ready.
#[test]
fn a_shared_connection_is_ready() {
    let id = ServerId::new();
    let share = ShareState {
        selected: Some(id),
        ..ShareState::default()
    };
    assert_eq!(
        share_stage(&share, &applied_with(id, true), None),
        ShareStage::Ready
    );
}

/// A selection whose connection is **not** shared stays on Pick, however recently it was made.
///
/// This is `R-01` as a test: the modal may not report a state the runtime is not in, and after a
/// refused enable `applied` is exactly what it was before the keypress (`F-3`).
#[test]
fn a_selected_but_unshared_connection_is_not_ready() {
    let id = ServerId::new();
    let share = ShareState {
        selected: Some(id),
        ..ShareState::default()
    };
    assert_eq!(
        share_stage(&share, &applied_with(id, false), None),
        ShareStage::Pick
    );
}

/// Nothing selected is Pick, and so is a selection the runtime does not hold at all.
#[test]
fn nothing_selected_or_a_vanished_connection_is_pick() {
    let id = ServerId::new();
    let other = ServerId::new();
    assert_eq!(
        share_stage(&ShareState::default(), &applied_with(id, true), None),
        ShareStage::Pick
    );
    let stale = ShareState {
        selected: Some(other),
        ..ShareState::default()
    };
    assert_eq!(
        share_stage(&stale, &applied_with(id, true), None),
        ShareStage::Pick,
        "a connection that has gone is not shared, whatever the modal remembers"
    );
}

/// A pending Share move is Enabling, and it carries the direction the user asked for.
///
/// The direction is what makes the one screen say "Enabling…" or "Disabling…", and it is read from
/// the *request*, not from `applied` — while the move is in flight `applied` is still the old
/// answer, which is exactly why the pending slot is asked first.
#[test]
fn a_pending_share_move_is_enabling_and_names_its_direction() {
    let id = ServerId::new();
    let share = ShareState {
        selected: Some(id),
        ..ShareState::default()
    };
    assert_eq!(
        share_stage(
            &share,
            &applied_with(id, false),
            Some(&ConnectOrigin::Share { enabled: true })
        ),
        ShareStage::Enabling { enabled: true }
    );
    assert_eq!(
        share_stage(
            &share,
            &applied_with(id, true),
            Some(&ConnectOrigin::Share { enabled: false })
        ),
        ShareStage::Enabling { enabled: false },
        "a disable is in flight, so the old `applied` does not make it Ready"
    );
}

/// A move started by a **key** does not put the Share modal into Enabling.
///
/// The origin exists precisely to tell the two apart (`D-07`): a user who pressed `_` on the main
/// screen while the modal happened to be open is not waiting on the modal's behalf.
#[test]
fn a_key_move_does_not_put_the_modal_into_enabling() {
    let id = ServerId::new();
    let share = ShareState {
        selected: Some(id),
        ..ShareState::default()
    };
    assert_eq!(
        share_stage(&share, &applied_with(id, true), Some(&ConnectOrigin::Key)),
        ShareStage::Ready
    );
}

/// The URI is the canonical string, with the port from `applied` and the address from the modal.
///
/// Both halves are asserted at once because that is the whole point of the function: the address
/// can only come from the sampled interface (never `0.0.0.0`, which is what `applied` holds) and
/// the port can only come from `applied` (never a hardcoded 2080, which `NEKOTUI_BASE_PORT` can
/// move — `D-22`).
#[test]
fn the_uri_takes_the_address_from_the_sample_and_the_port_from_applied() {
    let id = ServerId::new();
    let mut state = test_state();
    state.runtime.applied = applied_with(id, true);
    let share = ShareState {
        selected: Some(id),
        addresses: vec![neko_platform::net::LanInterface {
            name: "en0".to_owned(),
            address: "192.168.3.2".parse().expect("a literal address"),
            prefix_len: 24,
        }],
        ..ShareState::default()
    };
    assert_eq!(
        state.share_uri_for(&share).as_deref(),
        Some("socks://@192.168.3.2:2081#neko-2-2081"),
        "the wildcard `applied` binds on must never reach the URI"
    );
}

/// The name in the URI is generated from the address and the port, never stored (`ADR-0146`).
///
/// Asserted here as well as in `neko-domain` because the two halves of the string come from two
/// different objects in this crate: a name built from the *wildcard* `applied` binds on, or from
/// a port that is not the one after the colon, would be a label pointing at another channel.
#[test]
fn the_name_in_the_uri_is_the_one_the_address_and_port_produce() {
    let id = ServerId::new();
    let mut state = test_state();
    state.runtime.applied = applied_with(id, true);
    let share = ShareState {
        selected: Some(id),
        addresses: vec![neko_platform::net::LanInterface {
            name: "en0".to_owned(),
            address: "192.168.3.2".parse().expect("a literal address"),
            prefix_len: 24,
        }],
        ..ShareState::default()
    };
    let uri = state.share_uri_for(&share).expect("a URI is built");
    let (head, name) = uri.split_once('#').expect("the URI carries a name");
    assert_eq!(
        name,
        neko_domain::lan::share_name("192.168.3.2".parse().expect("literal"), 2081)
    );
    assert!(head.ends_with(":2081"), "{head} ends with the applied port");
}

/// `Tab` walks the sampled list, and a URI with no address or no selection is `None`.
#[test]
fn the_uri_is_none_without_an_address_or_a_selection() {
    let id = ServerId::new();
    let mut state = test_state();
    state.runtime.applied = applied_with(id, true);
    let no_address = ShareState {
        selected: Some(id),
        ..ShareState::default()
    };
    assert_eq!(state.share_uri_for(&no_address), None);

    let with_address = ShareState {
        addresses: vec![neko_platform::net::LanInterface {
            name: "en0".to_owned(),
            address: "192.168.3.2".parse().expect("a literal address"),
            prefix_len: 24,
        }],
        ..ShareState::default()
    };
    assert_eq!(state.share_uri_for(&with_address), None, "nothing selected");
    assert_eq!(
        with_address.current_address().map(|i| i.name.as_str()),
        Some("en0")
    );
}

/// The Share modal is offered only when the owner announces the capability (`D-17`).
#[test]
fn the_share_capability_gates_the_feature() {
    let mut state = test_state();
    assert!(!state.lan_share_capable(), "a daemon of the older build");
    state
        .status
        .info
        .capabilities
        .push(neko_domain::CAP_LAN_SHARE.to_owned());
    assert!(state.lan_share_capable());
}
