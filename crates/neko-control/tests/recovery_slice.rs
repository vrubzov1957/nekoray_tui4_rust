//! The recovery slice — what **the next start** does with the journal a crashed one left behind.
//!
//! # Why this file exists
//!
//! `ADR-0174` was reported from a real machine: a power cut left the runtime journal naming the
//! Primary's engine pid, the reboot handed that number to an unrelated process, and from then on
//! `nekotui` printed `runtime journal PID 5008 for Primary was reused by a foreign process` and
//! never opened — on every attempt, because the journal row is cleared only **after** a successful
//! recovery. The unit tests in `neko_runtime::recovery` prove the verdict; these two tests prove the
//! seam that bricked, which is a different claim: `recover_before_runtime_start` returns `Ok`, and
//! **the row is gone afterwards** so the next start does not meet it again.
//!
//! # What the "foreign process" is
//!
//! The test process's own pid, recorded with an identity it does not have. That is the exact
//! arithmetic of a recycled pid, and it makes the safety property self-proving: if recovery ever
//! signalled the holder of the number, the test binary would die mid-assertion.

use neko_domain::RuntimeSlot;
use neko_platform::{AppPaths, ProcessIdentity};
use neko_store::{DbHandle, RuntimeSlotPersistedState};

struct TempRoot {
    root: std::path::PathBuf,
    paths: AppPaths,
    db: DbHandle,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "nekotui-recovery-slice-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let paths = AppPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            state_dir: root.join("state"),
            runtime_dir: root.join("runtime"),
            log_dir: root.join("logs"),
        };
        paths.ensure().expect("create the temporary root");
        let db = DbHandle::open(paths.db_file()).expect("open the catalog database");
        Self { root, paths, db }
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn row(
    slot: RuntimeSlot,
    pid: Option<u32>,
    process_start_id: Option<&str>,
    config_path: Option<std::path::PathBuf>,
) -> RuntimeSlotPersistedState {
    RuntimeSlotPersistedState {
        slot,
        generation: 1,
        plan_hash: "plan".to_owned(),
        owner_instance_id: "instance".to_owned(),
        pid,
        process_start_id: process_start_id.map(str::to_owned),
        config_path: config_path.map(|path| path.display().to_string()),
        privileged: false,
        status: "running".to_owned(),
    }
}

/// The reported failure, at the seam that produced it: the start succeeds, nothing is signalled, the
/// journalled config is reaped, and the row does not survive to block the next start.
#[tokio::test]
async fn a_recycled_pid_neither_blocks_the_next_start_nor_survives_it() {
    let temp = TempRoot::new("recycled");
    let me = ProcessIdentity::current().expect("the test process exists");
    let config = temp.paths.runtime_dir.join("candidate-primary-1.json");
    std::fs::write(&config, b"{}").expect("write the journalled config");
    temp.db
        .replace_runtime_journal(vec![row(
            RuntimeSlot::Primary,
            Some(me.pid),
            // A real creation time, and not this process's: the arithmetic of a recycle.
            Some("start:0"),
            Some(config.clone()),
        )])
        .await
        .expect("seal the journal");

    let report =
        neko_control::runtime_recovery::recover_before_runtime_start(&temp.db, &temp.paths)
            .await
            .expect("a recycled pid is not a startup failure");

    assert_eq!(
        report.stopped, 0,
        "an unrelated process may never be signalled"
    );
    assert_eq!(report.already_gone, 1);
    assert!(!config.exists(), "the journalled config is stale and ours");
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("now names a different process")),
        "the reason has to be readable after the row is gone: {:?}",
        report.warnings
    );
    assert!(
        temp.db
            .load_runtime_journal()
            .await
            .expect("read the journal")
            .is_empty(),
        "a row that survived is the defect: every later start failed on this one"
    );
}

/// A row recovery cannot decide on is quarantined, not fatal — and it is retired all the same, so it
/// cannot become the permanent failure the recycled pid was.
#[tokio::test]
async fn a_row_without_an_identity_is_retired_instead_of_failing_the_start() {
    let temp = TempRoot::new("no-identity");
    let me = ProcessIdentity::current().expect("the test process exists");
    temp.db
        .replace_runtime_journal(vec![row(
            RuntimeSlot::Tun,
            Some(me.pid),
            None,
            Some(temp.paths.runtime_dir.join("candidate-tun-1.json")),
        )])
        .await
        .expect("seal the journal");

    let report =
        neko_control::runtime_recovery::recover_before_runtime_start(&temp.db, &temp.paths)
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
    assert!(
        temp.db
            .load_runtime_journal()
            .await
            .expect("read the journal")
            .is_empty()
    );
}
