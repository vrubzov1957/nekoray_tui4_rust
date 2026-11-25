// Tests extracted from `crates/neko-runtime/src/recovery.rs` (lines 602-806) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

fn record(slot: RuntimeSlot) -> RuntimeJournalRecord {
    RuntimeJournalRecord {
        slot,
        generation: 1,
        plan_hash: "plan".to_owned(),
        owner_instance_id: "instance".to_owned(),
        pid: Some(4242),
        process_start_id: Some("start".to_owned()),
        config_path: None,
        privileged: true,
        status: "running".to_owned(),
    }
}

/// The three planes that are always processes this installation owns.
///
/// Only the macOS test below walks them — the other platforms stop their slots by pid — so the
/// constant is gated with it.
#[cfg(target_os = "macos")]
const OWNED_PLANES: [RuntimeSlot; 3] = [RuntimeSlot::Primary, RuntimeSlot::Tun, RuntimeSlot::Aux];

/// Only the raw-tier slot is routed through a control protocol, and only on the platform whose
/// raw tier *has* one.
///
/// This asserts the decision and deliberately not the request: taking the raw-tier branch would
/// open a socket, and on a machine that has the daemon installed that means stopping a datapath
/// the person running the suite may be relying on. The positive branch therefore belongs to the
/// flag-gated integration test (§19), like every other live-engine path in this track.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn only_the_raw_tier_slot_is_routed_through_a_control_plane() {
    for slot in OWNED_PLANES {
        assert_eq!(
            stop_raw_tier(&record(slot))
                .await
                .expect("this arm does no I/O"),
            None,
            "{slot:?} is a process we started; the daemon knows nothing about it"
        );
    }
}

/// Where the raw tier is a child process, its recovery is the identity-checked pid path.
#[cfg(not(target_os = "macos"))]
#[tokio::test]
async fn the_raw_tier_is_recovered_by_its_pid_where_it_is_a_process_we_own() {
    assert_eq!(
        stop_raw_tier(&record(RuntimeSlot::Zapret))
            .await
            .expect("this arm does no I/O"),
        None
    );
}

fn scratch_paths(label: &str) -> (AppPaths, PathBuf) {
    let root =
        std::env::temp_dir().join(format!("nekotui-recovery-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = AppPaths {
        config_dir: root.join("config"),
        data_dir: root.join("data"),
        state_dir: root.join("state"),
        runtime_dir: root.join("runtime"),
        log_dir: root.join("logs"),
    };
    std::fs::create_dir_all(&paths.runtime_dir).expect("create the runtime directory");
    (paths, root)
}

fn observed(start_id: &str) -> ProcessInstance {
    ProcessInstance {
        pid: 5008,
        start_id: start_id.to_owned(),
    }
}

/// The whole safety rule of the kill path, in one table. A real creation time that differs is
/// **proof** the recorded process exited; the placeholder is the **absence** of proof; and the
/// two authorize different actions.
#[test]
fn an_identity_is_owned_recycled_or_unreadable() {
    assert_eq!(
        journalled_process(&observed("start:1792748721"), "start:1792748721"),
        JournalledProcess::Owned
    );
    assert_eq!(
        journalled_process(&observed("start:1792758999"), "start:1792748721"),
        JournalledProcess::Reused
    );
    assert_eq!(
        journalled_process(&observed("pid:5008"), "start:1792748721"),
        JournalledProcess::Unverifiable
    );
}

/// **The reported power-cut failure.** The journalled pid was recycled by an unrelated process,
/// and the old code answered `RuntimeForeign`, which — because the row is only cleared on
/// success — made every later start fail with the same message. Now the row is retired and the
/// process holding the number is left alone; the holder here is **this test process**, so the
/// assertion that it is still running is the test continuing to run.
#[tokio::test]
async fn a_recycled_pid_is_retired_and_its_holder_is_never_signalled() {
    let (paths, root) = scratch_paths("recycled");
    let mut row = record(RuntimeSlot::Primary);
    row.pid = Some(std::process::id());
    // A real creation time, and not the one this process has: the arithmetic of a recycle.
    row.process_start_id = Some("start:0".to_owned());
    row.privileged = false;
    let report = recover_runtime_journal(&paths, &[row])
        .await
        .expect("a recycled pid is not a startup failure");
    assert_eq!(report.inspected, 1);
    assert_eq!(
        report.stopped, 0,
        "a different process may never be signalled"
    );
    assert_eq!(report.already_gone, 1);
    assert_eq!(report.quarantined, 0);
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("now names a different process")),
        "the reason must survive in the report: {:?}",
        report.warnings
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A row from a build that stamped no identity cannot authorize a kill, and cannot outlive the
/// start either: it is quarantined with its pid in the report.
#[tokio::test]
async fn a_row_without_an_identity_is_quarantined_not_fatal() {
    let (paths, root) = scratch_paths("no-identity");
    let mut row = record(RuntimeSlot::Tun);
    row.pid = Some(std::process::id());
    row.process_start_id = None;
    row.privileged = false;
    let report = recover_runtime_journal(&paths, &[row])
        .await
        .expect("a doubtful row is retired, not fatal");
    assert_eq!(report.stopped, 0);
    assert_eq!(report.quarantined, 1);
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("has no process-start identity")),
        "{:?}",
        report.warnings
    );
    let _ = std::fs::remove_dir_all(root);
}

/// The config path authorizes a **delete**, not a kill: a row written under another
/// `NEKOTUI_HOME` names a file this installation must not remove — and used to fail startup.
#[tokio::test]
async fn a_config_outside_the_runtime_root_is_left_alone() {
    let (paths, root) = scratch_paths("foreign-config");
    let outside = root.join("outside.json");
    std::fs::write(&outside, b"{}").expect("write the foreign config");
    let mut row = record(RuntimeSlot::Aux);
    row.pid = None;
    row.config_path = Some(outside.clone());
    row.privileged = false;
    let report = recover_runtime_journal(&paths, &[row])
        .await
        .expect("a foreign path is not a startup failure");
    assert!(outside.is_file(), "a file outside the root was deleted");
    assert_eq!(report.stale_files_removed, 0);
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("outside the runtime root")),
        "{:?}",
        report.warnings
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A row with no pid is a slot that never got as far as a process: its own config is reaped.
#[tokio::test]
async fn an_owned_config_of_a_slot_without_a_pid_is_reaped() {
    let (paths, root) = scratch_paths("reap");
    let config = paths.runtime_dir.join("candidate-primary-7.json");
    std::fs::write(&config, b"{}").expect("write the journalled config");
    let mut row = record(RuntimeSlot::Primary);
    row.pid = None;
    row.config_path = Some(config.clone());
    row.privileged = false;
    let report = recover_runtime_journal(&paths, &[row])
        .await
        .expect("no process, nothing to fail");
    assert!(!config.exists(), "the owned config is stale and must go");
    assert_eq!(report.stale_files_removed, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let _ = std::fs::remove_dir_all(root);
}
