use neko_domain::PublicError;
use neko_platform::AppPaths;
use neko_runtime::recovery::{
    RuntimeJournalRecord, RuntimeRecoveryReport, recover_runtime_journal,
};
use neko_store::DbHandle;
use std::path::PathBuf;

/// Crash-recovery boundary used by both `nekotui --embedded` and `nekotuid` before a new
/// `RuntimeManager` is created. The runtime crate never talks to SQLite directly; control maps
/// durable store rows into the runtime-neutral recovery contract.
pub async fn recover_before_runtime_start(
    db: &DbHandle,
    paths: &AppPaths,
) -> Result<RuntimeRecoveryReport, PublicError> {
    let stored = db.load_runtime_journal().await?;
    let records = stored
        .into_iter()
        .map(|entry| RuntimeJournalRecord {
            slot: entry.slot,
            generation: entry.generation,
            plan_hash: entry.plan_hash,
            owner_instance_id: entry.owner_instance_id,
            pid: entry.pid,
            process_start_id: entry.process_start_id,
            config_path: entry.config_path.map(PathBuf::from),
            privileged: entry.privileged,
            status: entry.status,
        })
        .collect::<Vec<_>>();
    let report = recover_runtime_journal(paths, &records).await?;
    db.clear_runtime_journal().await?;
    Ok(report)
}
