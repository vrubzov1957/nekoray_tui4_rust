#![forbid(unsafe_code)]

mod actor;
mod backup;
mod catalog;
mod groups;
mod migrations;
mod profiles;
mod runtime_journal;
#[cfg(feature = "warp")]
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
// can hold a secret (rule §22.11) — `0012`'s column list is the proof, and a test asserts it. Both
// are behind the `warp` feature (`ADR-0084`); the **migration** that creates the table is not, so a
// database's schema never depends on which features a build was made with.
#[cfg(feature = "warp")]
pub use warp::{
    WarpPersistedState, WarpProfileDraft, WarpProfileRow, WarpRowEnsure, WarpRowRequest,
};
