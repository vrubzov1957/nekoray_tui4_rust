// Tests extracted from `crates/neko-tui/src/app.rs` (lines 9853-10190) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::state::{ZapretControl, test_state};

fn running_restore() -> neko_domain::OperationSnapshot {
    neko_domain::OperationSnapshot {
        id: neko_domain::OperationId::new(),
        kind: OperationKind::LayerRestore,
        state: OperationState::Running,
        scope: None,
        completed: 1,
        total: Some(6),
        message: None,
        error: None,
        test_progress: None,
    }
}

/// §13.7: `Finished` **with** an error is red; without one it is green. A partial restore is the
/// first shape, and reading the state alone would paint it green.
#[test]
fn finished_with_error_is_error_severity() {
    let mut operation = running_restore();
    operation.state = OperationState::Finished;
    assert_eq!(operation_flash_severity(&operation), FlashSeverity::Success);
    operation.error = Some(neko_domain::PublicError::new(
        neko_domain::ErrorCode::LayerPartial,
        "restored in part",
    ));
    assert_eq!(operation_flash_severity(&operation), FlashSeverity::Error);

    let mut failed = running_restore();
    failed.state = OperationState::Failed;
    assert_eq!(operation_flash_severity(&failed), FlashSeverity::Error);
    let mut cancelled = running_restore();
    cancelled.state = OperationState::Cancelled;
    assert_eq!(operation_flash_severity(&cancelled), FlashSeverity::Neutral);
}

/// `UI-1`: while a restore runs the mutating keys are refused, and the refusal is announced.
#[test]
fn refuse_while_restore_running_for_all_mutating_keys() {
    let mut state = test_state();
    let pending = PendingWork::default();
    assert!(
        !refuse_while_switching(&mut state, &pending),
        "an idle machine refuses nothing"
    );
    state.status.operations.push(running_restore());
    assert!(state.layer_restore_running());
    assert!(refuse_while_switching(&mut state, &pending));
    assert!(
        state
            .flash
            .as_deref()
            .is_some_and(|notice| notice.contains("restore")),
        "the refusal is said out loud: {:?}",
        state.flash
    );
}

/// `UI-2`/`F-17`: quitting is refused in embedded mode while a restore runs, and allowed in
/// daemon mode — where the daemon finishes the transaction without the interface.
#[test]
fn quit_refused_in_embedded_while_restore_running() {
    let mut state = test_state();
    state.status.operations.push(running_restore());
    state.mode = neko_domain::BackendMode::Embedded;
    assert!(quit_refused(&state));
    state.mode = neko_domain::BackendMode::Daemon;
    assert!(
        !quit_refused(&state),
        "a daemon carries the restore to its end without us"
    );
    state.mode = neko_domain::BackendMode::Embedded;
    state.status.operations.clear();
    assert!(!quit_refused(&state), "nothing is running");
}

/// `§13.1`/`F-16`: `Esc` finds the running restore and nothing else. Whether it may still be
/// cancelled is the daemon's answer, which arrives as the refusal of the cancel call.
#[test]
fn esc_cancels_restore_only_before_applying() {
    let mut state = test_state();
    assert_eq!(running_layer_restore_operation(&state), None);
    let operation = running_restore();
    let id = operation.id;
    state.status.operations.push(operation);
    assert_eq!(running_layer_restore_operation(&state), Some(id));
    // A terminal operation is not a candidate: there is nothing left to cancel.
    state.status.operations[0].state = OperationState::Finished;
    assert_eq!(running_layer_restore_operation(&state), None);
    // And an operation of another kind is never a candidate.
    state.status.operations[0].state = OperationState::Running;
    state.status.operations[0].kind = OperationKind::LatencyTest;
    assert_eq!(running_layer_restore_operation(&state), None);
}

/// `UI-4`: the first confirmation closes the modal, so a second `Enter` has nothing to confirm.
///
/// The remote client is pointed at a closed port on purpose: the call is **spawned**, not awaited,
/// so the assertion is about the modal and the slot — which is exactly the state the double press
/// has to find.
#[tokio::test]
async fn double_confirm_is_ignored() {
    let client = neko_api::Client::Remote(
        neko_api::RemoteClient::new("http://127.0.0.1:1".to_owned(), "t".to_owned())
            .expect("a client is buildable"),
    );
    let rt = tokio::runtime::Handle::current();
    let mut state = test_state();
    state.modal = Some(ModalState::LayerSaveConfirm {
        body: "replace?".to_owned(),
    });
    let mut pending = PendingWork::default();
    let key = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        handle_modal_key(&client, &rt, &mut state, &mut pending, key).expect("handled"),
        "the modal took the key"
    );
    assert!(
        state.modal.is_none(),
        "the modal closed on the first confirm"
    );
    assert!(
        pending.layer.is_some(),
        "the capture was handed to the runtime"
    );
    assert!(
        !handle_modal_key(&client, &rt, &mut state, &mut pending, key).expect("declined"),
        "the second Enter finds no modal"
    );
}

/// `§16.5`/`§13.3 UI-5`: a daemon that does not declare the capability hides the feature, so the
/// keys are not advertised and cannot appear to do nothing.
///
/// An older daemon says nothing at all — it simply answers without the key — which is why the
/// capability, rather than the minor version, is what the interface reads.
#[test]
fn old_daemon_without_capability_hides_layer_ui() {
    let mut state = test_state();
    state.status.info.capabilities.push("layer".to_owned());
    assert!(state.layer_capable(), "a current daemon declares it");
    state
        .status
        .info
        .capabilities
        .retain(|capability| capability != "layer");
    assert!(
        !state.layer_capable(),
        "an older daemon's silence must hide the button and the keys"
    );
}

/// `§16.6`/`§13.5`, `§13.6`: the four modal texts carry what their templates require.
///
/// The handbook's templates are written in Russian; every other string this interface prints is
/// English, so the texts are English too (`ADR-0141`, deviation 7). What is therefore asserted is
/// the **content** each template demands:
///
/// * "no snapshot" names the key that saves;
/// * "replace?" prints *both* states, the saved one and the one that would replace it;
/// * the restore confirmation asks `Continue?` when nothing is skipped, and — when something is —
///   names every skipped element **and its reason** before asking to restore the rest;
/// * a refusal is one sentence that names what the user can do about it.
#[test]
fn layer_texts_match_templates() {
    let none = crate::layer_view::no_snapshot_body();
    assert!(
        none.contains("Shift+F"),
        "the template's one instruction: {none}"
    );
    assert!(none.to_lowercase().contains("no snapshot"), "{none}");

    let state = test_state();
    let saved = neko_domain::LayerSummary {
        saved_at_ms: 1_700_000_000_000,
        profile_name_hint: "Default".to_owned(),
        primary_name_hint: Some("edge".to_owned()),
        aux_count: 2,
        zapret_count: 1,
        chain: true,
        socks: true,
        tun: false,
        system_proxy: false,
        saved_running: 3,
        saved_planned: 3,
    };
    let confirm = crate::layer_view::save_confirm_body(&saved, &state.runtime);
    assert!(
        confirm.starts_with("SAVING: STATE > DB\n\n"),
        "the header says which way the write goes: {confirm}"
    );
    assert!(
        confirm.contains(&crate::layer_view::summary_line(&saved)),
        "the replace prompt prints what was saved: {confirm}"
    );
    assert!(
        confirm.contains(&crate::layer_view::current_line(&state.runtime)),
        "and what would replace it: {confirm}"
    );

    let skipped = neko_domain::Skipped::Aux {
        name_hint: "node".to_owned(),
        group_hint: "servers".to_owned(),
        reason: neko_domain::SkipReason::ServerGone,
    };
    let mut plan = neko_domain::RestorePlan {
        profile_id: neko_domain::ProfileId::new(),
        socks: true,
        tun: false,
        tun_slot: None,
        tun_mega_slot: None,
        system_proxy: false,
        chain: neko_domain::ChainOutcome::Off,
        primary: None,
        aux: Vec::new(),
        mega: Vec::new(),
        zapret: Vec::new(),
        tier_armed: false,
        skipped: vec![skipped.clone()],
        warnings: Vec::new(),
    };
    let preview = |plan: neko_domain::RestorePlan| neko_domain::LayerPreview {
        summary: saved.clone(),
        expected_generation: 0,
        verdict: neko_domain::RestoreVerdict::Ready(plan),
    };

    // The partial prompt is the one that matters: a restore that drops half the snapshot without
    // saying which half, and why, is the silent surprise §8 exists to prevent.
    let partial = crate::layer_view::restore_confirm_body(&preview(plan.clone()));
    assert!(
        partial.starts_with("RESTORING: DB > STATE\n\n"),
        "the header says which way the read goes: {partial}"
    );
    assert!(
        partial.contains(&crate::layer_view::skipped_name(&skipped)),
        "the element is named: {partial}"
    );
    assert!(
        partial.contains(&crate::layer_view::reason_text(&skipped)),
        "and so is its reason: {partial}"
    );
    assert!(partial.contains("Restore the rest"), "{partial}");

    plan.skipped.clear();
    let complete = crate::layer_view::restore_confirm_body(&preview(plan));
    assert!(complete.contains("Continue?"), "{complete}");
    assert!(!complete.contains('•'), "nothing is skipped: {complete}");

    // Every refusal names an action, and the profile mismatch names both profiles.
    for refusal in [
        neko_domain::RestoreRefusal::UnknownSchema { found: 21 },
        neko_domain::RestoreRefusal::CorruptLayer {
            reason: "bad json".to_owned(),
        },
        neko_domain::RestoreRefusal::PrimaryMissingForChain {
            name_hint: "edge".to_owned(),
        },
    ] {
        let sentence = crate::layer_view::refusal_sentence(&refusal);
        assert!(!sentence.is_empty(), "{refusal:?}");
        let body = crate::layer_view::refusal_body(&refusal);
        assert!(body.contains(&sentence), "{body}");
    }
}

/// **`ADR-0149`: a restore is one transaction, so the raw tier does not answer "off" from the
/// transaction's own stop.**
///
/// The restore's preparation stops every exit as its opening move and raises them again through
/// the container placement, which writes the store row and emits nothing (`ADR-0041`). The single
/// event the window therefore carries says `Idle`, and reading it as an answer is the reported
/// flicker: the control goes white and the virtual group leaves the walk for the whole restore,
/// then comes back.
#[test]
fn a_running_restore_holds_the_tier_it_is_rewriting() {
    let mut state = test_state();
    // The tier is steering when the transaction opens — the case the report describes.
    state.zapret.status = neko_domain::ZapretEngineStatus::Running;
    assert!(state.zapret_enabled(), "the premise");
    let mut operation = running_restore();
    upsert_operation(&mut state, operation.clone());
    assert!(
        state.restore_tier_hold,
        "the hold is taken from the tier's answer as the transaction opens, before it touches one"
    );

    // What the transaction's preparation reports, and all it ever reports.
    state.zapret.status = neko_domain::ZapretEngineStatus::Idle;
    assert!(
        state.zapret_enabled(),
        "the report: the control is white and the group is gone mid-restore"
    );
    assert!(
        state.zapret_entry_present(),
        "the virtual group does not leave the walk for the length of a transaction"
    );
    assert_eq!(
        state.zapret_control(),
        ZapretControl::Armed,
        "blue, because *on and waiting* is what a transaction in flight is; purple would claim \
         traffic is steering over exits that are down"
    );

    // The transaction ends: the hold is dropped and the read-back lands the truth.
    operation.state = OperationState::Finished;
    upsert_operation(&mut state, operation);
    assert!(
        !state.restore_tier_hold,
        "the hold is not carried past the end"
    );
    assert!(
        !state.zapret_enabled(),
        "with the tier genuinely off once it is over, it reads off again"
    );
    assert_eq!(state.zapret_control(), ZapretControl::Off);
}

/// ...and the hold is never taken for a tier that was **off**. Claiming "on and waiting" over a
/// restore whose snapshot leaves the tier off would be the same falsehood in the other
/// direction, which is why the tier's answer at the opening is what is remembered.
#[test]
fn the_hold_is_not_taken_for_a_tier_that_was_off() {
    let mut state = test_state();
    assert!(!state.zapret_enabled(), "the premise");
    upsert_operation(&mut state, running_restore());
    assert!(!state.restore_tier_hold);
    assert!(!state.zapret_enabled());
    assert_eq!(state.zapret_control(), ZapretControl::Off);
}
