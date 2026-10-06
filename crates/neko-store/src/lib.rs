#![forbid(unsafe_code)]

mod actor;
mod backup;
mod catalog;
mod groups;
mod migrations;
mod profiles;
mod runtime_journal;
mod warp;
mod zapret;

pub use actor::{
    DbHandle, StoreMetrics, ZapretInsertOutcome, ZapretPackInstallOutcome, ZapretPackRow,
};
pub use backup::{
    ConfigRestorePlan, ConfigRestoreResult, RestoreGroup, RestoreProfile, RestoreSubscription,
};
pub use catalog::{SourceImportApplyResult, StoredServer, SubscriptionReplaceResult};
pub use runtime_journal::{
    DnsPersistedState, RuntimePersistedState, RuntimeSlotPersistedState, SystemProxyPersistedState,
};
// The WARP row is a control-layer detail, so `WarpPersistedState` is public because `WarpService`
// reads and writes it and `WarpRowEnsure` because `warp up` reports what it had to do. Neither type
// can hold a secret (rule §22.11) — `0012`'s column list is the proof, and a test asserts it.
pub use warp::{WarpPersistedState, WarpRowEnsure};
