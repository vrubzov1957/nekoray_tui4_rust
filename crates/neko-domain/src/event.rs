use crate::{
    DnsSnapshot, GroupId, InstanceId, OperationSnapshot, RuntimeSnapshot, ServerId,
    SystemProxySnapshot, TestOutcome, TestStatus, ZapretEngineSnapshot, ZapretStrategyId,
    ZapretTestDegree,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogReason {
    GroupSwitch,
    Import,
    SubscriptionRefresh,
    Mutation,
    Reorder,
    Dedupe,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerPatch {
    pub test_status: Option<TestStatus>,
    pub latency_ms: Option<Option<u32>>,
    pub speed_down_mbps: Option<Option<f32>>,
    pub speed_up_mbps: Option<Option<f32>>,
    /// `None` means no geo update; `Some(None)` clears a previously stored value.
    pub geo_country_code: Option<Option<String>>,
    /// Applied only together with a geo observation. `Some(None)` represents country-only `GeoIP`.
    pub geo_city: Option<Option<String>>,
    pub traffic_up_total: Option<u64>,
    pub traffic_down_total: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Event,
    Error,
    Critical,
    Subscription,
    Success,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicLogEntry {
    pub seq: u64,
    pub at_ms: i64,
    pub level: LogLevel,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrafficScope {
    Primary,
    All,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrafficPoint {
    pub at_ms: i64,
    pub up_bps: u64,
    pub down_bps: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Event {
    BackendReady {
        instance_id: InstanceId,
    },
    CatalogInvalidated {
        group_id: GroupId,
        revision: u64,
        reason: CatalogReason,
    },
    ServerPatched {
        id: ServerId,
        update_rev: u64,
        patch: ServerPatch,
    },
    GroupsChanged {
        revision: u64,
    },
    ProfilesChanged {
        revision: u64,
    },
    RuntimeChanged {
        snapshot: RuntimeSnapshot,
    },
    SystemProxyChanged {
        snapshot: SystemProxySnapshot,
    },
    /// Full snapshot of the DNS subsystem's observable state.
    ///
    /// A whole snapshot rather than a patch: the state is small, machine-wide, and changes as one
    /// thing (a transaction, a guard verdict, a drift), so a reader that had to merge deltas would be
    /// reconstructing the one value this event already carries.
    DnsStateChanged {
        snapshot: DnsSnapshot,
    },
    /// Full snapshot of the WARP subsystem's observable state (handbook §12.2).
    ///
    /// Pushed rather than polled, for the same reason as `DnsStateChanged`: the sidecar can stop on
    /// its own — the process died, or two background probes did not tunnel — and an interface that
    /// only learned of changes it had itself caused would keep painting `w ●` over a machine whose
    /// emergency channel has already gone.
    ///
    /// A whole snapshot, and a type that cannot hold a secret (rule §22.11): the event crosses into
    /// the interface and, from W-4, into an API response, so what it carries is the property.
    #[cfg(feature = "warp")]
    WarpStateChanged {
        snapshot: crate::warp::WarpSnapshot,
    },
    OperationProgress {
        snapshot: OperationSnapshot,
    },
    OperationFinished {
        snapshot: OperationSnapshot,
    },
    LogBatch {
        from_seq: u64,
        to_seq: u64,
        entries: Vec<PublicLogEntry>,
    },
    TrafficSample {
        scope: TrafficScope,
        sample: TrafficPoint,
    },
    /// Point patch of one strategy row (test outcome / revision), never a whole-catalog
    /// invalidation.
    ZapretStrategyChanged {
        id: ZapretStrategyId,
        update_rev: u64,
        outcome: Option<TestOutcome>,
        /// The measurement `outcome` was judged from, when the producer measured one.
        ///
        /// Carried alongside the verdict rather than left for the reader to fetch, because a sweep
        /// is exactly the case this event exists for: it rewrites one row every few seconds, and a
        /// reader that had to re-read the catalog to learn the degree would either poll (which is
        /// what this event removes) or show a row whose verdict and numbers disagree.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        degree: Option<ZapretTestDegree>,
    },
    /// Full snapshot of the single raw-tier engine slot, which is small and machine-wide.
    ZapretEngineChanged {
        snapshot: ZapretEngineSnapshot,
    },
    ResyncRequired {
        reason: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub instance_id: InstanceId,
    pub seq: u64,
    pub at_ms: i64,
    pub event: Event,
}
