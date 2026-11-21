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
    /// Whether the last measurement ran through an applied chain (`CD-14`, `ADR-0133`).
    ///
    /// `None` means "this write is not a measurement, leave the mark alone" — the shape the other
    /// optional fields here use, and the reason it is not a `bool`: a `Running` status or a cancelled
    /// probe restoring a previous verdict must not erase the mark a real measurement left.
    #[serde(default)]
    pub measured_via_chain: Option<bool>,
    /// The per-service degree a WARP node's own tunnel produced (`ADR-0215`).
    ///
    /// `None` is "this write is not a service measurement, leave the badge alone"; `Some(None)`
    /// clears it. A cancelled or failed suite must write `None` here rather than an empty degree:
    /// "not measured" and "nothing answered" are different claims and the table renders them
    /// differently.
    #[serde(default)]
    pub test_degree: Option<Option<ZapretTestDegree>>,
    /// The Cloudflare colo a WARP node's endpoint last exited through (`ADR-0217`).
    ///
    /// `None` is "this write is not a colo observation"; `Some(None)` clears it. A probe that did not
    /// answer writes neither, because the last successful answer is still the last fact.
    #[serde(default)]
    pub colo: Option<Option<String>>,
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

/// Which stream a [`TrafficPoint`] belongs to.
///
/// Four scopes rather than a partition: they are views, and two of them can name the same bytes.
/// In **chain** mode every AUX payload is also carried by the Primary (each AUX process dials the
/// Primary's `chain-in`, `CD-03`), so `Primary` and `Aux` overlap on purpose. `All` is the only
/// scope that promises "each byte once".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrafficScope {
    /// The Primary controller: everything that leaves through the Primary process, including the
    /// AUX payload it carries when a chain is applied.
    Primary,
    /// The AUX controller: everything through the auxiliary sing-box process, whether it dials its
    /// server directly or through the Primary's chain hop.
    Aux,
    /// The running zapret container exits, summed. A probe exit is never included.
    Zapret,
    /// The union: each payload once. In chain mode the AUX bytes are already inside `Primary`, so
    /// they are not added a second time.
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
    /// The complete live-session set changed (`ADR-0219`).
    ///
    /// A whole replacement rather than a patch: the set is at most one entry per connected WARP row,
    /// it has no `update_rev`, and a reader that merged deltas would have to decide when a session it
    /// never saw stop was gone. Emitted only when something actually changed, so an unchanged 20 s
    /// supervisor probe does not repaint the interface.
    ServerLive {
        entries: Vec<crate::ServerLive>,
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
