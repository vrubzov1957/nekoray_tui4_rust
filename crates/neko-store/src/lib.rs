#![forbid(unsafe_code)]

mod actor;
mod backup;
mod catalog;
mod groups;
mod layer;
mod migrations;
mod profiles;
mod runtime_journal;
#[cfg(feature = "warp")]
mod warp;
mod zapret;

pub use actor::{
    DbHandle, SpeedSample, StoreMetrics, ZapretInsertOutcome, ZapretPackInstallOutcome,
    ZapretPackRow,
};
pub use backup::{
    ConfigRestorePlan, ConfigRestoreResult, RestoreGroup, RestoreProfile, RestoreSubscription,
};
pub use catalog::{SourceImportApplyResult, StoredServer, SubscriptionReplaceResult};
// The snapshot layer's row shape (snapshot handbook §6.3). `ServerNameHint` is public because the
// control layer builds a layer's `*_hint` fields from it and the type has to cross the boundary;
// the three functions that read and write the row are `pub(crate)` and reached through `DbHandle`.
pub use layer::ServerNameHint;
pub use runtime_journal::{
    DnsPersistedState, RuntimePersistedState, RuntimeSlotPersistedState, SystemProxyPersistedState,
};
// The WARP row is a control-layer detail, so `WarpPersistedState` is public because `WarpService`
// reads and writes it and `WarpRowEnsure` because `warp up` reports what it had to do. Neither type
// can hold a secret (rule §22.11) — `0012`'s column list is the proof, and a test asserts it. Both
// are behind the `warp` feature (`ADR-0084`); the **migration** that creates the table is not, so a
// database's schema never depends on which features a build was made with.
// The WARP module's writers are `pub(crate)` and reached through `DbHandle`; nothing of it is part of
// this crate's public surface. What it owns now is the node's row shape, not a subsystem's state.
//
// One exception, and it is a **read**: [`WarpLegacyProfile`] is the retired catalogue's row as the
// iteration-39 fold consumes it. The control layer drives the fold (it is the only layer that can
// read the old secrets files), so the shape has to cross the crate boundary — and it is public only
// for as long as the table it reads still exists.
#[cfg(feature = "warp")]
pub use warp::{WarpDeviceRecord, WarpLegacyProfile};
