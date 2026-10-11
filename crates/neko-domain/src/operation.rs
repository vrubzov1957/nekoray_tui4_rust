use crate::{OperationId, PublicError, TestStatus};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    Import,
    SubscriptionRefresh,
    LatencyTest,
    SpeedTest,
    RuntimeApply,
    Update,
    /// Activating or deactivating a zapret strategy, which starts or stops a raw-tier engine.
    ZapretApply,
    /// Connectivity probe of a zapret strategy (handbook §9.4).
    ZapretTest,
    /// Restoring the saved runtime snapshot (snapshot handbook §9, `layer_restore`).
    ///
    /// Its own kind rather than a flag on `RuntimeApply`, because it is the one operation that
    /// **rolls back**: a failure ends in `Finished` with a `LayerPartial` error or in `Failed` with
    /// `LayerRolledBack`/`LayerRecoveryNeeded`, and the footer's severity rule (snapshot handbook
    /// §13.7) reads the error rather than the state to tell "restored" from "restored partly". The
    /// capture side has no kind: it is a short synchronous call (snapshot handbook §1.2).
    LayerRestore,
    /// Registering the WARP account: the network round trip plus the atomic write of the secret file
    /// (handbook §6.3). Its own kind rather than a flag on a generic one, because it is the only
    /// operation in the product that writes a secret and the only one whose result cannot be undone by
    /// `down`.
    #[cfg(feature = "warp")]
    WarpSetup,
    /// Bringing the WARP sidecar up or down, and the `w` toggle that moves the Primary role.
    #[cfg(feature = "warp")]
    WarpApply,
    /// Probing WARP transport variants.
    #[cfg(feature = "warp")]
    WarpTest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TestOrder {
    #[default]
    Original,
    Name,
    Latency,
    Speed,
    Traffic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationState {
    Pending,
    Running,
    Finished,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestProgressSummary {
    /// Relaxed/light probe succeeded (`TestStatus::Reachable`).
    pub reachable: u64,
    /// Full/strict probe succeeded (`TestStatus::Available`).
    pub available: u64,
    pub unavailable: u64,
    pub errors: u64,
}

impl TestProgressSummary {
    pub fn record(&mut self, status: TestStatus) {
        match status {
            TestStatus::Reachable => self.reachable = self.reachable.saturating_add(1),
            TestStatus::Available => self.available = self.available.saturating_add(1),
            TestStatus::Unavailable => self.unavailable = self.unavailable.saturating_add(1),
            TestStatus::Error => self.errors = self.errors.saturating_add(1),
            TestStatus::Unknown | TestStatus::Running => {}
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationSnapshot {
    pub id: OperationId,
    pub kind: OperationKind,
    pub state: OperationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    pub completed: u64,
    pub total: Option<u64>,
    pub message: Option<String>,
    pub error: Option<PublicError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_progress: Option<TestProgressSummary>,
}
