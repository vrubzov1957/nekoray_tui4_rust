// Tests extracted from `crates/neko-tui/src/app.rs` (lines 11971-12365) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::state::test_state;
use crossterm::event::{KeyEvent, KeyModifiers};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn client() -> Client {
    Client::Remote(
        neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "t".to_owned())
            .expect("a remote client to a closed port"),
    )
}

fn router(name: &str) -> neko_domain::Profile {
    neko_domain::Profile {
        id: neko_domain::ProfileId::new(),
        name: name.into(),
        selected_group_id: None,
        selected_server_id: None,
        ports: vec![2080],
        active: false,
    }
}

fn rule(profile_id: neko_domain::ProfileId, target_port: u16) -> neko_domain::SplitRule {
    neko_domain::SplitRule {
        id: neko_domain::RuleId::new(),
        profile_id,
        value: "yandex.ru".into(),
        negate: false,
        enabled: true,
        sort_order: 0,
        target_port,
    }
}

/// `ADR-0247`: a refused router switch is a sentence in the window, not the end of the process.
/// The client points at a closed port, so the backend call fails for a real reason.
#[test]
fn a_refused_router_switch_stays_in_the_window() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let rt = runtime.handle().clone();
    let client = client();
    let mut state = test_state();
    state.profiles = vec![router("office")];
    state.modal = Some(ModalState::ProfileManager {
        index: 1,
        scroll: 0,
        error: None,
    });
    let mut pending = PendingWork::default();
    let handled = handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Enter))
        .expect("a backend refusal is not an event-loop error");
    assert!(handled);
    let Some(ModalState::ProfileManager { error, .. }) = state.modal.as_ref() else {
        panic!("the window stays open");
    };
    assert!(
        error.as_deref().is_some_and(|text| !text.is_empty()),
        "the refusal is said beside the list"
    );
}

/// A refused rule write rebuilds the screen from the store's copy (`ADR-0247`): a toggle the
/// backend rejected must not stay drawn as applied.
#[test]
fn a_refused_rule_toggle_reopens_the_stored_copy() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let rt = runtime.handle().clone();
    let client = client();
    let mut state = test_state();
    let profile = router("office");
    let profile_id = profile.id;
    state.profiles = vec![profile];
    state
        .profile_rules
        .insert(profile_id, vec![rule(profile_id, 2081)]);
    state.modal = Some(ModalState::ProfileEdit {
        profile_id: Some(profile_id),
        name: "office".into(),
        candidates: vec![2080, 2081],
        served: vec![2080],
        ports_index: 0,
        rules: state
            .profile_rules
            .get(&profile_id)
            .cloned()
            .unwrap_or_default(),
        rules_index: 0,
        section: 2,
        field: 2,
        scroll: 0,
        error: None,
    });
    let mut pending = PendingWork::default();
    let handled = handle_modal_key(
        &client,
        &rt,
        &mut state,
        &mut pending,
        key(KeyCode::Char(' ')),
    )
    .expect("a backend refusal is not an event-loop error");
    assert!(handled);
    let Some(ModalState::ProfileEdit { rules, error, .. }) = state.modal.as_ref() else {
        panic!("the settings screen is rebuilt, not closed");
    };
    assert!(
        error.as_deref().is_some_and(|text| !text.is_empty()),
        "the refusal is said in the screen it refused in"
    );
    assert_eq!(
        rules.len(),
        1,
        "the rule list is the store's copy, not the refused toggle"
    );
    assert!(
        rules[0].enabled,
        "the refused toggle is not drawn as applied"
    );
}

/// `Enter` saves the rule dialog from the pattern field, not only from the target row.
#[test]
fn enter_saves_the_rule_dialog_from_the_pattern_field() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let rt = runtime.handle().clone();
    let client = client();
    let mut state = test_state();
    let profile = router("office");
    let profile_id = profile.id;
    state.profiles = vec![profile];
    state.modal = Some(ModalState::SplitRuleEdit {
        profile_id,
        rule_id: None,
        value: "yandex.ru".into(),
        negate: false,
        target_port: 2081,
        enabled: true,
        allowed: vec![2081],
        field: 0,
    });
    let mut pending = PendingWork::default();
    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Enter))
        .expect("a backend refusal is not an event-loop error");
    let Some(ModalState::ProfileEdit { error, field, .. }) = state.modal.as_ref() else {
        panic!("the save was attempted and the settings screen came back");
    };
    assert_eq!(*field, 2, "the rules row is where the refusal is said");
    assert!(
        error.as_deref().is_some_and(|text| !text.is_empty()),
        "the refusal is carried back to the settings screen"
    );
}

/// A dialog with no valid target does not reach the backend at all: it says what is missing and
/// keeps the typed pattern. This is the local half of the loop guard (`ADR-0247`).
#[test]
fn a_rule_without_a_target_does_not_leave_the_dialog() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let rt = runtime.handle().clone();
    let client = client();
    let mut state = test_state();
    let profile = router("office");
    let profile_id = profile.id;
    state.profiles = vec![profile];
    state.modal = Some(ModalState::SplitRuleEdit {
        profile_id,
        rule_id: None,
        value: "yandex.ru".into(),
        negate: false,
        target_port: 0,
        enabled: true,
        allowed: Vec::new(),
        field: 1,
    });
    let mut pending = PendingWork::default();
    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Enter))
        .expect("a local refusal");
    let Some(ModalState::SplitRuleEdit {
        value, target_port, ..
    }) = state.modal.as_ref()
    else {
        panic!("the dialog stays open with the pattern");
    };
    assert_eq!(value, "yandex.ru");
    assert_eq!(*target_port, 0);
}

/// `Esc` walks up one window at a time, never the whole stack (`ADR-0247`).
#[test]
fn esc_walks_up_one_window_at_a_time() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let rt = runtime.handle().clone();
    let client = client();
    let mut state = test_state();
    let profile = router("office");
    let profile_id = profile.id;
    state.profiles = vec![profile];
    let rule = rule(profile_id, 2081);
    let rule_id = rule.id;
    state.profile_rules.insert(profile_id, vec![rule]);
    state.modal = Some(ModalState::SplitRuleEdit {
        profile_id,
        rule_id: Some(rule_id),
        value: "yandex.ru".into(),
        negate: false,
        target_port: 2081,
        enabled: true,
        allowed: vec![2081],
        field: 0,
    });
    let mut pending = PendingWork::default();
    // Four levels, four presses: the dialog, the table half of the settings screen, the settings
    // form, the list. A child window never closes the list (`ADR-0247`).
    for expected in ["rules", "form", "list", "closed"] {
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Esc))
            .expect("a local key");
        match (expected, state.modal.as_ref()) {
            (
                "rules",
                Some(ModalState::ProfileEdit {
                    section,
                    field,
                    rules_index,
                    ..
                }),
            ) => {
                assert_eq!(*section, 2, "the rules table stays focused");
                assert_eq!(
                    *field, 2,
                    "the `Shuffle rules` row is the one `Esc` returns to"
                );
                assert_eq!(*rules_index, 0, "the cursor is on the edited rule");
            }
            ("form", Some(ModalState::ProfileEdit { section, field, .. })) => {
                assert_eq!(*section, 0, "the form is the settings screen's own level");
                assert_eq!(*field, 2, "the cursor is still on the `Shuffle rules` row");
            }
            ("list", Some(ModalState::ProfileManager { index, .. })) => {
                assert_eq!(*index, 1, "the cursor is on the edited router, past `Off`");
            }
            ("closed", None) => {}
            (_, other) => panic!("expected {expected}, got {other:?}"),
        }
    }
}

/// The inbound list is **entered** from the `Inbound ports` row, toggled there, and left with
/// `Esc` back to the same row (`ADR-0247`).
#[test]
fn the_ports_row_opens_the_port_list_and_esc_returns_to_it() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let rt = runtime.handle().clone();
    let client = client();
    let mut state = test_state();
    let profile = router("office");
    let profile_id = profile.id;
    state.profiles = vec![profile];
    state.modal = Some(ModalState::ProfileEdit {
        profile_id: Some(profile_id),
        name: "office".into(),
        candidates: vec![2080, 2081],
        served: vec![2080],
        ports_index: 0,
        rules: Vec::new(),
        rules_index: 0,
        section: 0,
        field: 1,
        scroll: 0,
        error: None,
    });
    let mut pending = PendingWork::default();
    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Enter))
        .expect("a local key");
    let Some(ModalState::ProfileEdit { section, field, .. }) = state.modal.as_ref() else {
        panic!("the settings screen stays open");
    };
    assert_eq!(*section, 1, "Enter on the row enters the list");
    assert_eq!(*field, 1, "the form remembers the row it left");

    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Down))
        .expect("a local key");
    handle_modal_key(
        &client,
        &rt,
        &mut state,
        &mut pending,
        key(KeyCode::Char(' ')),
    )
    .expect("a local key");
    let Some(ModalState::ProfileEdit {
        served,
        ports_index,
        ..
    }) = state.modal.as_ref()
    else {
        panic!("the settings screen stays open");
    };
    assert_eq!(*ports_index, 1);
    assert_eq!(*served, vec![2080, 2081], "Space toggles the row under it");

    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Esc))
        .expect("a local key");
    let Some(ModalState::ProfileEdit {
        section,
        field,
        served,
        ..
    }) = state.modal.as_ref()
    else {
        panic!("Esc leaves the list, not the screen");
    };
    assert_eq!(*section, 0);
    assert_eq!(*field, 1);
    assert_eq!(*served, vec![2080, 2081]);
}

/// The dialog's three choices are local: `has`/`not`, the target channel and enabled. Nothing
/// here calls the backend, so the gestures are cheap to verify.
#[test]
fn the_rule_dialog_toggles_the_condition_and_cycles_the_target() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let rt = runtime.handle().clone();
    let client = client();
    let mut state = test_state();
    let profile = router("office");
    let profile_id = profile.id;
    state.profiles = vec![profile];
    state.modal = Some(ModalState::SplitRuleEdit {
        profile_id,
        rule_id: None,
        value: "yandex.ru".into(),
        negate: false,
        target_port: 2081,
        enabled: true,
        allowed: vec![2081, 2082],
        field: 0,
    });
    let mut pending = PendingWork::default();
    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Right))
        .expect("a local key");
    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Down))
        .expect("a local key");
    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Down))
        .expect("a local key");
    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Left))
        .expect("a local key");
    let Some(ModalState::SplitRuleEdit {
        negate,
        target_port,
        ..
    }) = state.modal.as_ref()
    else {
        panic!("the dialog stays open");
    };
    assert!(*negate, "Left/Right on the condition flips has/not");
    assert_eq!(*target_port, 2082, "the target wraps to the last channel");
}

/// The cursor wraps at both ends, the way the `G` window's does (`ADR-0247`).
#[test]
fn the_router_list_cursor_wraps_at_both_ends() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let rt = runtime.handle().clone();
    let client = client();
    let mut state = test_state();
    state.profiles = vec![router("one"), router("two"), router("three")];
    state.modal = Some(ModalState::ProfileManager {
        index: 0,
        scroll: 0,
        error: None,
    });
    let mut pending = PendingWork::default();
    handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Up))
        .expect("a local key");
    let Some(ModalState::ProfileManager { index, .. }) = state.modal.as_ref() else {
        panic!("the window stays open");
    };
    assert_eq!(*index, 3, "up from the first row is the last row");

    for expected in [0, 1, 2, 3] {
        handle_modal_key(&client, &rt, &mut state, &mut pending, key(KeyCode::Down))
            .expect("a local key");
        let Some(ModalState::ProfileManager { index, .. }) = state.modal.as_ref() else {
            panic!("the window stays open");
        };
        assert_eq!(*index, expected, "down from the last row is the first");
    }
}
