use crate::{
    ConfigRestorePlan, ConfigRestoreResult, ServerNameHint, SourceImportApplyResult, StoredServer,
    SubscriptionReplaceResult,
    groups::{group_kind_from_db, group_kind_to_db},
    migrations::{migrate, now_ms, prepare_migration_backup},
    profiles::{ports_from_db, ports_to_db},
    runtime_journal::{
        DnsPersistedState, RuntimePersistedState, RuntimeSlotPersistedState,
        SystemProxyPersistedState,
    },
    zapret::{
        ZAPRET_SUMMARY_COLUMNS, asset_kind_to_db, asset_source_to_db, engine_family_to_db,
        engine_status_to_db, engine_to_db, group_list_from_db, group_list_to_db, row_engine_state,
        row_zapret_summary, search_key as zapret_search_key, test_outcome_to_db, tier_to_db,
    },
};
// The WARP row's writer, imported separately from the group above because an attribute on a nested
// `use`-tree item is not accepted by rustc — the whole statement has to carry the `cfg`.
#[cfg(feature = "warp")]
use crate::warp::{
    create_warp_device, delete_warp_device, delete_warp_endpoints, ensure_warp_group,
    fold_warp_node, insert_warp_node, list_warp_devices, list_warp_endpoints, read_warp_device,
    record_warp_endpoints, touch_warp_device,
};
use neko_domain::{
    AssetKind, AssetRef, AssetSource, DesiredRuntime, ErrorCode, GroupId, GroupKind, GroupSummary,
    GroupTestKind, Profile, ProfileId, PublicError, RequiredBackend, RuleId, RuntimeCompatibility,
    ServerId, ServerSpec, ServerSummary, SplitRule, StrategyProvenance, Subscription,
    SubscriptionId, TestOutcome, TestStatus, ZapretEngineSnapshot, ZapretStrategyId,
    ZapretStrategySpec, ZapretStrategySummary, ZapretTestDegree,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params, types::Type};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Instant,
};
use tokio::sync::{mpsc, oneshot};

const DB_QUEUE_CAPACITY: usize = 128;

#[derive(Debug, Default)]
pub struct StoreMetrics {
    pub queue_depth: AtomicUsize,
    pub queue_high_water: AtomicUsize,
}

/// What [`DbHandle::zapret_insert`] did.
///
/// A strategy's *name* is how a user selects it — `nekotui zapret enable 'general ALT9
/// [flowseal]'` — so a group holds at most one row per name **per engine** (ADR-0086), and storing
/// a strategy whose name is already taken by the same engine rewrites that row rather than adding a
/// second one. The distinction is reported rather than swallowed because the two outcomes read very
/// differently to the person who ran the import: "imported 22 of 22" on a second run of the same
/// command means the catalog was **replaced**, not that it doubled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZapretInsertOutcome {
    /// The row's id: the spec's own on a fresh insert, the **existing** row's when one was replaced.
    ///
    /// Carrying the existing id rather than the spec's is what keeps a replaced strategy addressable
    /// — including when it is the active one, because `zapret_engine_state` refers to strategies by
    /// id and a re-import must not orphan that reference.
    pub id: ZapretStrategyId,
    /// A strategy of this name was already in the group, and its row was rewritten in place.
    pub replaced: bool,
}

#[derive(Debug, Clone)]
pub struct DbHandle {
    tx: mpsc::Sender<DbMsg>,
    metrics: Arc<StoreMetrics>,
}

type Reply<T> = oneshot::Sender<Result<T, PublicError>>;

/// One speed-test observation, as the reporter has it.
///
/// Seven values that always travel together: the reporter knows the verdict, and every other field is
/// either a measurement or `None`. They cross the actor boundary as one value rather than as seven
/// positional arguments, four of which are `Option` — a call site that passed `down_mbps` where
/// `up_mbps` belongs compiled and said nothing (`iteration 66`).
#[derive(Debug, Clone)]
pub struct SpeedSample {
    /// The availability verdict this observation reports.
    pub status: TestStatus,
    /// The measured latency, or `None` when this observation measured none (the stored one is kept).
    pub latency_ms: Option<u32>,
    /// Measured downlink, in Mb/s.
    pub down_mbps: Option<f32>,
    /// Measured uplink, in Mb/s.
    pub up_mbps: Option<f32>,
    /// `GeoIP` country code, when a lookup succeeded.
    pub geo_country_code: Option<String>,
    /// `GeoIP` city, when a lookup succeeded.
    pub geo_city: Option<String>,
    /// `Some(true)` when the probe dialled through the chain, `None` when it did not measure.
    pub measured_via_chain: Option<bool>,
}

#[derive(Debug)]
enum DbMsg {
    ListGroups(Reply<Vec<GroupSummary>>),
    CreateGroup {
        name: String,
        kind: GroupKind,
        subscription_url: Option<String>,
        reply: Reply<GroupSummary>,
    },
    RenameGroup {
        id: GroupId,
        name: String,
        expected_revision: u64,
        reply: Reply<GroupSummary>,
    },
    UpdateGroup {
        id: GroupId,
        name: String,
        kind: GroupKind,
        subscription_url: Option<String>,
        expected_revision: u64,
        reply: Reply<GroupSummary>,
    },
    DeleteGroup {
        id: GroupId,
        expected_revision: u64,
        reply: Reply<()>,
    },
    ReorderGroups {
        ordered_ids: Vec<GroupId>,
        reply: Reply<()>,
    },
    ListSubscriptions(Reply<Vec<Subscription>>),
    GetSubscriptionForGroup {
        group_id: GroupId,
        reply: Reply<Option<Subscription>>,
    },
    MarkSubscriptionResult {
        group_id: GroupId,
        etag: Option<String>,
        last_modified: Option<String>,
        error: Option<String>,
        reply: Reply<()>,
    },
    ListSummaries {
        group_id: GroupId,
        reply: Reply<(u64, Vec<ServerSummary>)>,
    },
    GetServer {
        server_id: ServerId,
        reply: Reply<Option<StoredServer>>,
    },
    UpdateServer {
        group_id: GroupId,
        server: Box<StoredServer>,
        expected_revision: u64,
        reply: Reply<u64>,
    },
    ApplyImport {
        group_id: GroupId,
        expected_revision: u64,
        servers: Vec<StoredServer>,
        reply: Reply<(usize, usize, u64)>,
    },
    RestoreConfig {
        plan: ConfigRestorePlan,
        reply: Reply<ConfigRestoreResult>,
    },
    ApplySourceImport {
        source_name: String,
        source_url: String,
        source_type: String,
        servers: Vec<StoredServer>,
        reply: Reply<SourceImportApplyResult>,
    },
    ReplaceSubscription {
        group_id: GroupId,
        expected_source_rev: u64,
        servers: Vec<StoredServer>,
        etag: Option<String>,
        last_modified: Option<String>,
        reply: Reply<SubscriptionReplaceResult>,
    },
    DeleteServer {
        group_id: GroupId,
        server_id: ServerId,
        expected_revision: u64,
        reply: Reply<u64>,
    },
    SetCurrentGroup {
        group_id: GroupId,
        reply: Reply<()>,
    },
    CurrentGroup(Reply<Option<GroupId>>),
    ListProfiles(Reply<Vec<Profile>>),
    ActiveProfile(Reply<Option<Profile>>),
    /// Whether the routers list's `Off` entry is selected (`ADR-0247`).
    RoutingOff(Reply<bool>),
    SetRoutingOff {
        off: bool,
        reply: Reply<()>,
    },
    SaveSelection {
        profile_id: ProfileId,
        group_id: GroupId,
        server_id: ServerId,
        reply: Reply<()>,
    },
    SetActiveProfile {
        profile_id: ProfileId,
        reply: Reply<Profile>,
    },
    CreateProfile {
        name: String,
        ports: Vec<u16>,
        reply: Reply<Profile>,
    },
    UpdateProfile {
        profile_id: ProfileId,
        name: String,
        ports: Vec<u16>,
        reply: Reply<Profile>,
    },
    DeleteProfile {
        profile_id: ProfileId,
        reply: Reply<()>,
    },
    ListSplitRules {
        profile_id: ProfileId,
        reply: Reply<Vec<SplitRule>>,
    },
    ReplaceSplitRules {
        profile_id: ProfileId,
        rules: Vec<SplitRule>,
        reply: Reply<Vec<SplitRule>>,
    },
    ReorderServers {
        group_id: GroupId,
        ordered_ids: Vec<ServerId>,
        expected_revision: u64,
        reply: Reply<u64>,
    },
    DedupeGroup {
        group_id: GroupId,
        expected_revision: u64,
        reply: Reply<(usize, u64)>,
    },
    DropUnavailable {
        group_id: GroupId,
        expected_revision: u64,
        reply: Reply<(usize, u64)>,
    },
    LoadRuntimeState(Reply<RuntimePersistedState>),
    SaveRuntimeDesired {
        desired: DesiredRuntime,
        last_error: Option<String>,
        reply: Reply<()>,
    },
    ClearRuntimeDesired {
        generation: u64,
        reply: Reply<()>,
    },
    PatchLatency {
        server_id: ServerId,
        status: TestStatus,
        latency_ms: Option<u32>,
        measured_via_chain: Option<bool>,
        reply: Reply<u64>,
    },
    ClearStaleError {
        server_id: ServerId,
        reply: Reply<u64>,
    },
    PatchSpeed {
        server_id: ServerId,
        sample: SpeedSample,
        reply: Reply<u64>,
    },
    PatchTestDegree {
        server_id: ServerId,
        degree: ZapretTestDegree,
        reply: Reply<u64>,
    },
    PatchColo {
        server_id: ServerId,
        colo: Option<String>,
        reply: Reply<u64>,
    },
    #[cfg(feature = "warp")]
    WarpListDevices(Reply<Vec<neko_domain::WarpDeviceSummary>>),
    #[cfg(feature = "warp")]
    WarpCreateDevice {
        name: String,
        kind: neko_domain::WarpTunnelKind,
        device_id: String,
        account_json: String,
        decoy_json: String,
        reply: Reply<neko_domain::WarpDeviceSummary>,
    },
    #[cfg(feature = "warp")]
    WarpReadDevice {
        id: String,
        reply: Reply<Option<crate::warp::WarpDeviceRecord>>,
    },
    #[cfg(feature = "warp")]
    WarpDeleteDevice {
        id: String,
        reply: Reply<()>,
    },
    #[cfg(feature = "warp")]
    WarpTouchDevice {
        id: String,
        reply: Reply<()>,
    },
    #[cfg(feature = "warp")]
    WarpListEndpoints {
        device_id: String,
        reply: Reply<Vec<neko_domain::WarpEndpointSummary>>,
    },
    #[cfg(feature = "warp")]
    WarpRecordEndpoints {
        device_id: String,
        rows: Vec<neko_domain::WarpEndpointSummary>,
        seed: Option<String>,
        reply: Reply<()>,
    },
    #[cfg(feature = "warp")]
    WarpDeleteEndpoints {
        device_id: String,
        reply: Reply<()>,
    },
    AddTraffic {
        server_id: ServerId,
        up_delta: u64,
        down_delta: u64,
        reply: Reply<(u64, u64, u64)>,
    },
    LoadRuntimeJournal(Reply<Vec<RuntimeSlotPersistedState>>),
    ReplaceRuntimeJournal {
        entries: Vec<RuntimeSlotPersistedState>,
        reply: Reply<()>,
    },
    ClearRuntimeJournal(Reply<()>),
    LoadSystemProxyJournal(Reply<SystemProxyPersistedState>),
    SaveSystemProxyJournal {
        state: SystemProxyPersistedState,
        reply: Reply<()>,
    },
    LoadDnsJournal(Reply<DnsPersistedState>),
    SaveDnsJournal {
        state: DnsPersistedState,
        reply: Reply<()>,
    },
    /// The runtime snapshot layer's singleton row (snapshot handbook §6.3). `None` means there is no
    /// layer; an unknown schema or a corrupt payload is an error, never `None`.
    LoadRuntimeLayer(Reply<Option<neko_domain::RuntimeLayer>>),
    RuntimeLayerExists(Reply<bool>),
    SaveRuntimeLayer {
        layer: neko_domain::RuntimeLayer,
        reply: Reply<()>,
    },
    /// The daemon's **own** observation of what was live (iteration 63). A separate row from
    /// `LoadRuntimeLayer` on purpose: the manual snapshot is a decision and this one is a reading, and
    /// a capture of either must never reach the other.
    LoadAutoLayer(Reply<Option<neko_domain::RuntimeLayer>>),
    SaveAutoLayer {
        layer: neko_domain::RuntimeLayer,
        reply: Reply<()>,
    },
    /// Forget the observation — a user's stop, after which "nothing was connected" is the truth.
    ClearAutoLayer(Reply<()>),
    /// The specifications of the named servers, for the restore's `chain_support` question (§8.1).
    LoadServerSpecs {
        ids: Vec<ServerId>,
        reply: Reply<HashMap<ServerId, neko_domain::ServerSpec>>,
    },
    /// The name and group of the named servers, for a layer's `*_hint` fields (§5.1).
    LoadServerNames {
        ids: Vec<ServerId>,
        reply: Reply<HashMap<ServerId, ServerNameHint>>,
    },
    /// The id of the group a WARP node is acquired into, creating it if it is not there yet.
    ///
    /// A store operation rather than a service loop so that "find the group by its label, or make
    /// one" is one statement under one transaction — the acquire path may run twice concurrently
    /// (`a` pressed on two clients), and a find-then-insert in the caller would race.
    #[cfg(feature = "warp")]
    WarpEnsureGroup {
        name: String,
        reply: Reply<GroupId>,
    },
    /// Bring **one node's** row to its contract — create it, or update it in place on a re-acquire.
    ///
    /// A store operation rather than a service loop, so that the row's shape (the tunnel's endpoint
    /// as the address, the transport as the protocol, the credentials inside `spec_json`) has exactly
    /// one owner. `ADR-0117` explains why the node is self-contained and `ADR-0118` why no sidecar
    /// port is stored: the port is chosen per start and never belongs to the row.
    #[cfg(feature = "warp")]
    WarpInsertNode {
        group_id: GroupId,
        expected_revision: u64,
        name: String,
        dedupe_key: String,
        spec: ServerSpec,
        reply: Reply<ServerId>,
    },
    /// The iteration-39 fold: write one old profile as a self-contained node.
    #[cfg(feature = "warp")]
    WarpFoldNode {
        server_id: Option<ServerId>,
        group_id: GroupId,
        name: String,
        dedupe_key: String,
        spec: ServerSpec,
        reply: Reply<ServerId>,
    },
    /// The fold's first step: what the retired catalogue held.
    ///
    /// An empty list when the table is already gone, which is every start after the first.
    #[cfg(feature = "warp")]
    WarpLegacyProfiles(Reply<Vec<crate::warp::WarpLegacyProfile>>),
    /// The fold's last step: the catalogue table is gone.
    #[cfg(feature = "warp")]
    WarpDropProfilesTable(Reply<()>),
    /// The fold's other last step: the subsystem state row's table is gone.
    #[cfg(feature = "warp")]
    WarpDropStateTable(Reply<()>),
    ExplainSummaryQuery {
        group_id: GroupId,
        reply: Reply<Vec<String>>,
    },
    ZapretListSummaries {
        group_id: GroupId,
        reply: Reply<Vec<ZapretStrategySummary>>,
    },
    ZapretGetSpec {
        id: ZapretStrategyId,
        reply: Reply<ZapretStrategySpec>,
    },
    ZapretInsert {
        group_id: GroupId,
        spec: Box<ZapretStrategySpec>,
        provenance: StrategyProvenance,
        /// Former names of the same strategy, matched when `spec.name` matches nothing (ADR-0086).
        aliases: Vec<String>,
        reply: Reply<ZapretInsertOutcome>,
    },
    ZapretPackInstall {
        group_id: GroupId,
        pack_id: String,
        rows: Vec<ZapretPackRow>,
        reply: Reply<ZapretPackInstallOutcome>,
    },
    ZapretDelete {
        id: ZapretStrategyId,
        reply: Reply<()>,
    },
    ZapretSetActive {
        id: Option<ZapretStrategyId>,
        reply: Reply<()>,
    },
    ZapretRecordTest {
        id: ZapretStrategyId,
        outcome: TestOutcome,
        degree: ZapretTestDegree,
        /// Why this verdict, when the verdict is not a number — the engine's own words.
        ///
        /// `None` for a run that measured something: an ordinary `reachable`/`unreachable` observation
        /// needs no explanation beyond its numbers, and storing an empty string for it is what keeps a
        /// stale reason from surviving a later successful run.
        reason: Option<String>,
        reply: Reply<u64>,
    },
    ZapretAssetKnown {
        sha256: [u8; 32],
        reply: Reply<bool>,
    },
    ZapretAssetRegister {
        asset: Box<AssetRef>,
        kind: AssetKind,
        source: AssetSource,
        reply: Reply<()>,
    },
    ZapretLoadEngineState(Reply<ZapretEngineSnapshot>),
    ZapretSaveEngineState {
        snapshot: Box<ZapretEngineSnapshot>,
        reply: Reply<()>,
    },
    Shutdown,
}

impl DbHandle {
    pub fn open(path: PathBuf) -> Result<Self, PublicError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io_error)?;
        }
        let (tx, mut rx) = mpsc::channel(DB_QUEUE_CAPACITY);
        let metrics = Arc::new(StoreMetrics::default());
        let metrics_thread = Arc::clone(&metrics);
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        thread::Builder::new()
            .name("nekotui-db-actor".into())
            .spawn(move || {
                if let Err(err) = prepare_migration_backup(&path) {
                    let _ = ready_tx.send(Err(db_error(err)));
                    return;
                }
                let mut conn = match Connection::open(&path) {
                    Ok(conn) => conn,
                    Err(err) => {
                        let _ = ready_tx.send(Err(db_error(err)));
                        return;
                    }
                };
                if let Err(err) = migrate(&conn) {
                    let _ = ready_tx.send(Err(db_error(err)));
                    return;
                }
                let _ = ready_tx.send(Ok(()));
                while let Some(msg) = rx.blocking_recv() {
                    metrics_thread.queue_depth.fetch_sub(1, Ordering::Relaxed);
                    if matches!(msg, DbMsg::Shutdown) {
                        break;
                    }
                    handle_msg(&mut conn, msg);
                }
            })
            .map_err(io_error)?;
        ready_rx.recv().map_err(|_| {
            PublicError::new(ErrorCode::DatabaseError, "DB actor failed during startup")
        })??;
        Ok(Self { tx, metrics })
    }

    #[must_use]
    pub fn metrics(&self) -> Arc<StoreMetrics> {
        Arc::clone(&self.metrics)
    }

    async fn send(&self, msg: DbMsg) -> Result<(), PublicError> {
        let depth = self.metrics.queue_depth.fetch_add(1, Ordering::Relaxed) + 1;
        self.metrics
            .queue_high_water
            .fetch_max(depth, Ordering::Relaxed);
        if let Err(_err) = self.tx.send(msg).await {
            self.metrics.queue_depth.fetch_sub(1, Ordering::Relaxed);
            return Err(PublicError::new(
                ErrorCode::DatabaseError,
                "DB actor is unavailable",
            ));
        }
        Ok(())
    }

    pub async fn list_groups(&self) -> Result<Vec<GroupSummary>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ListGroups(tx)).await?;
        recv(rx).await
    }

    pub async fn create_group(
        &self,
        name: String,
        kind: GroupKind,
        subscription_url: Option<String>,
    ) -> Result<GroupSummary, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::CreateGroup {
            name,
            kind,
            subscription_url,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn rename_group(
        &self,
        id: GroupId,
        name: String,
        expected_revision: u64,
    ) -> Result<GroupSummary, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::RenameGroup {
            id,
            name,
            expected_revision,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn update_group(
        &self,
        id: GroupId,
        name: String,
        kind: GroupKind,
        subscription_url: Option<String>,
        expected_revision: u64,
    ) -> Result<GroupSummary, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::UpdateGroup {
            id,
            name,
            kind,
            subscription_url,
            expected_revision,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn delete_group(
        &self,
        id: GroupId,
        expected_revision: u64,
    ) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::DeleteGroup {
            id,
            expected_revision,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn reorder_groups(&self, ordered_ids: Vec<GroupId>) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ReorderGroups {
            ordered_ids,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn list_subscriptions(&self) -> Result<Vec<Subscription>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ListSubscriptions(tx)).await?;
        recv(rx).await
    }

    pub async fn subscription_for_group(
        &self,
        group_id: GroupId,
    ) -> Result<Option<Subscription>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::GetSubscriptionForGroup {
            group_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn mark_subscription_result(
        &self,
        group_id: GroupId,
        etag: Option<String>,
        last_modified: Option<String>,
        error: Option<String>,
    ) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::MarkSubscriptionResult {
            group_id,
            etag,
            last_modified,
            error,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn list_summaries(
        &self,
        group_id: GroupId,
    ) -> Result<(u64, Vec<ServerSummary>), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ListSummaries {
            group_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn get_server(
        &self,
        server_id: ServerId,
    ) -> Result<Option<StoredServer>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::GetServer {
            server_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn update_server(
        &self,
        group_id: GroupId,
        server: StoredServer,
        expected_revision: u64,
    ) -> Result<u64, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::UpdateServer {
            group_id,
            server: Box::new(server),
            expected_revision,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn apply_import(
        &self,
        group_id: GroupId,
        expected_revision: u64,
        servers: Vec<StoredServer>,
    ) -> Result<(usize, usize, u64), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ApplyImport {
            group_id,
            expected_revision,
            servers,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn restore_config(
        &self,
        plan: ConfigRestorePlan,
    ) -> Result<ConfigRestoreResult, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::RestoreConfig { plan, reply: tx }).await?;
        recv(rx).await
    }

    pub async fn apply_source_import(
        &self,
        source_name: String,
        source_url: String,
        source_type: String,
        servers: Vec<StoredServer>,
    ) -> Result<SourceImportApplyResult, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ApplySourceImport {
            source_name,
            source_url,
            source_type,
            servers,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn replace_subscription(
        &self,
        group_id: GroupId,
        expected_source_rev: u64,
        servers: Vec<StoredServer>,
        etag: Option<String>,
        last_modified: Option<String>,
    ) -> Result<SubscriptionReplaceResult, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ReplaceSubscription {
            group_id,
            expected_source_rev,
            servers,
            etag,
            last_modified,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn delete_server(
        &self,
        group_id: GroupId,
        server_id: ServerId,
        expected_revision: u64,
    ) -> Result<u64, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::DeleteServer {
            group_id,
            server_id,
            expected_revision,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn set_current_group(&self, group_id: GroupId) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::SetCurrentGroup {
            group_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn current_group(&self) -> Result<Option<GroupId>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::CurrentGroup(tx)).await?;
        recv(rx).await
    }

    pub async fn list_profiles(&self) -> Result<Vec<Profile>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ListProfiles(tx)).await?;
        recv(rx).await
    }

    pub async fn active_profile(&self) -> Result<Option<Profile>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ActiveProfile(tx)).await?;
        recv(rx).await
    }

    /// Whether the active router is parked (`ADR-0247`).
    pub async fn routing_off(&self) -> Result<bool, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::RoutingOff(tx)).await?;
        recv(rx).await
    }

    /// Park or unpark the active router. The active row and its port set are untouched: `Off` is a
    /// state of the router, not a second router (`ADR-0247`).
    pub async fn set_routing_off(&self, off: bool) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::SetRoutingOff { off, reply: tx }).await?;
        recv(rx).await
    }

    pub async fn save_selection(
        &self,
        profile_id: ProfileId,
        group_id: GroupId,
        server_id: ServerId,
    ) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::SaveSelection {
            profile_id,
            group_id,
            server_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn set_active_profile(&self, profile_id: ProfileId) -> Result<Profile, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::SetActiveProfile {
            profile_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn create_profile(
        &self,
        name: String,
        ports: Vec<u16>,
    ) -> Result<Profile, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::CreateProfile {
            name,
            ports,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn update_profile(
        &self,
        profile_id: ProfileId,
        name: String,
        ports: Vec<u16>,
    ) -> Result<Profile, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::UpdateProfile {
            profile_id,
            name,
            ports,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn delete_profile(&self, profile_id: ProfileId) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::DeleteProfile {
            profile_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn list_split_rules(
        &self,
        profile_id: ProfileId,
    ) -> Result<Vec<SplitRule>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ListSplitRules {
            profile_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn replace_split_rules(
        &self,
        profile_id: ProfileId,
        rules: Vec<SplitRule>,
    ) -> Result<Vec<SplitRule>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ReplaceSplitRules {
            profile_id,
            rules,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn reorder_servers(
        &self,
        group_id: GroupId,
        ordered_ids: Vec<ServerId>,
        expected_revision: u64,
    ) -> Result<u64, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ReorderServers {
            group_id,
            ordered_ids,
            expected_revision,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn dedupe_group(
        &self,
        group_id: GroupId,
        expected_revision: u64,
    ) -> Result<(usize, u64), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::DedupeGroup {
            group_id,
            expected_revision,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn drop_unavailable(
        &self,
        group_id: GroupId,
        expected_revision: u64,
    ) -> Result<(usize, u64), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::DropUnavailable {
            group_id,
            expected_revision,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn load_runtime_state(&self) -> Result<RuntimePersistedState, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::LoadRuntimeState(tx)).await?;
        recv(rx).await
    }

    pub async fn save_runtime_desired(
        &self,
        desired: DesiredRuntime,
        last_error: Option<String>,
    ) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::SaveRuntimeDesired {
            desired,
            last_error,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn clear_runtime_desired(&self, generation: u64) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ClearRuntimeDesired {
            generation,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn load_runtime_journal(
        &self,
    ) -> Result<Vec<RuntimeSlotPersistedState>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::LoadRuntimeJournal(tx)).await?;
        recv(rx).await
    }

    pub async fn replace_runtime_journal(
        &self,
        entries: Vec<RuntimeSlotPersistedState>,
    ) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ReplaceRuntimeJournal { entries, reply: tx })
            .await?;
        recv(rx).await
    }

    pub async fn clear_runtime_journal(&self) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ClearRuntimeJournal(tx)).await?;
        recv(rx).await
    }

    pub async fn patch_latency(
        &self,
        server_id: ServerId,
        status: TestStatus,
        latency_ms: Option<u32>,
        measured_via_chain: Option<bool>,
    ) -> Result<u64, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::PatchLatency {
            server_id,
            status,
            latency_ms,
            measured_via_chain,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    /// Forget an `error` that was never a measurement (see [`clear_stale_error`]).
    pub async fn clear_stale_error(&self, server_id: ServerId) -> Result<u64, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ClearStaleError {
            server_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn patch_speed(
        &self,
        server_id: ServerId,
        sample: SpeedSample,
    ) -> Result<u64, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::PatchSpeed {
            server_id,
            sample,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn patch_test_degree(
        &self,
        server_id: ServerId,
        degree: ZapretTestDegree,
    ) -> Result<u64, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::PatchTestDegree {
            server_id,
            degree,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    /// Write the colo a WARP probe observed on this node's row (`ADR-0217`). `None` clears it; the
    /// probe path never passes `None` for a failed request.
    pub async fn patch_colo(
        &self,
        server_id: ServerId,
        colo: Option<String>,
    ) -> Result<u64, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::PatchColo {
            server_id,
            colo,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    #[cfg(feature = "warp")]
    pub async fn warp_list_devices(
        &self,
    ) -> Result<Vec<neko_domain::WarpDeviceSummary>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpListDevices(tx)).await?;
        recv(rx).await
    }

    #[cfg(feature = "warp")]
    pub async fn warp_create_device(
        &self,
        name: String,
        kind: neko_domain::WarpTunnelKind,
        device_id: String,
        account_json: String,
        decoy_json: String,
    ) -> Result<neko_domain::WarpDeviceSummary, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpCreateDevice {
            name,
            kind,
            device_id,
            account_json,
            decoy_json,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    #[cfg(feature = "warp")]
    pub async fn warp_read_device(
        &self,
        id: String,
    ) -> Result<Option<crate::warp::WarpDeviceRecord>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpReadDevice { id, reply: tx }).await?;
        recv(rx).await
    }

    #[cfg(feature = "warp")]
    pub async fn warp_delete_device(&self, id: String) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpDeleteDevice { id, reply: tx }).await?;
        recv(rx).await
    }

    #[cfg(feature = "warp")]
    pub async fn warp_touch_device(&self, id: String) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpTouchDevice { id, reply: tx }).await?;
        recv(rx).await
    }

    #[cfg(feature = "warp")]
    pub async fn warp_list_endpoints(
        &self,
        device_id: String,
    ) -> Result<Vec<neko_domain::WarpEndpointSummary>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpListEndpoints {
            device_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    #[cfg(feature = "warp")]
    pub async fn warp_record_endpoints(
        &self,
        device_id: String,
        rows: Vec<neko_domain::WarpEndpointSummary>,
        seed: Option<String>,
    ) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpRecordEndpoints {
            device_id,
            rows,
            seed,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    #[cfg(feature = "warp")]
    pub async fn warp_delete_endpoints(&self, device_id: String) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpDeleteEndpoints {
            device_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn add_traffic(
        &self,
        server_id: ServerId,
        up_delta: u64,
        down_delta: u64,
    ) -> Result<(u64, u64, u64), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::AddTraffic {
            server_id,
            up_delta,
            down_delta,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn load_system_proxy_journal(
        &self,
    ) -> Result<SystemProxyPersistedState, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::LoadSystemProxyJournal(tx)).await?;
        recv(rx).await
    }

    pub async fn save_system_proxy_journal(
        &self,
        state: SystemProxyPersistedState,
    ) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::SaveSystemProxyJournal { state, reply: tx })
            .await?;
        recv(rx).await
    }

    pub async fn load_dns_journal(&self) -> Result<DnsPersistedState, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::LoadDnsJournal(tx)).await?;
        recv(rx).await
    }

    pub async fn save_dns_journal(&self, state: DnsPersistedState) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::SaveDnsJournal { state, reply: tx })
            .await?;
        recv(rx).await
    }

    /// The saved snapshot layer, or `None` when none was taken (snapshot handbook §6.3).
    pub async fn load_runtime_layer(
        &self,
    ) -> Result<Option<neko_domain::RuntimeLayer>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::LoadRuntimeLayer(tx)).await?;
        recv(rx).await
    }

    /// Whether a snapshot layer row exists at all — including one this build cannot parse (§7.1 C-2).
    pub async fn runtime_layer_exists(&self) -> Result<bool, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::RuntimeLayerExists(tx)).await?;
        recv(rx).await
    }

    /// Write the snapshot layer, replacing whatever was there (§6.2).
    pub async fn save_runtime_layer(
        &self,
        layer: neko_domain::RuntimeLayer,
    ) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::SaveRuntimeLayer { layer, reply: tx })
            .await?;
        recv(rx).await
    }

    /// The daemon's observation of what was live, or `None` when it never wrote one.
    pub async fn load_auto_layer(&self) -> Result<Option<neko_domain::RuntimeLayer>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::LoadAutoLayer(tx)).await?;
        recv(rx).await
    }

    /// Replace the daemon's observation.
    pub async fn save_auto_layer(
        &self,
        layer: neko_domain::RuntimeLayer,
    ) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::SaveAutoLayer { layer, reply: tx }).await?;
        recv(rx).await
    }

    /// Forget the observation: a user's stop means "nothing was connected" is what a start must see.
    pub async fn clear_auto_layer(&self) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ClearAutoLayer(tx)).await?;
        recv(rx).await
    }

    /// The specifications of the named servers (§8.1). Ids the catalogue does not hold are absent.
    pub async fn load_server_specs(
        &self,
        ids: Vec<ServerId>,
    ) -> Result<HashMap<ServerId, neko_domain::ServerSpec>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::LoadServerSpecs { ids, reply: tx }).await?;
        recv(rx).await
    }

    /// The name and group of the named servers (§5.1). Ids the catalogue does not hold are absent.
    pub async fn load_server_names(
        &self,
        ids: Vec<ServerId>,
    ) -> Result<HashMap<ServerId, ServerNameHint>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::LoadServerNames { ids, reply: tx }).await?;
        recv(rx).await
    }

    /// The id of the group WARP nodes are acquired into, creating it if it is not there yet
    /// (`ADR-0117`).
    ///
    /// Found by the `warp_label` flag, never by name: the label is what scopes the `a` key and what
    /// pins the group to the front of the walk, and a user who renames the group keeps both.
    #[cfg(feature = "warp")]
    pub async fn warp_ensure_group(&self, name: String) -> Result<GroupId, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpEnsureGroup { name, reply: tx })
            .await?;
        recv(rx).await
    }

    /// Write one self-contained WARP node row (`ADR-0117`); idempotent per dedupe key.
    #[cfg(feature = "warp")]
    pub async fn warp_insert_node(
        &self,
        group_id: GroupId,
        expected_revision: u64,
        name: String,
        dedupe_key: String,
        spec: ServerSpec,
    ) -> Result<ServerId, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpInsertNode {
            group_id,
            expected_revision,
            name,
            dedupe_key,
            spec,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    /// The iteration-39 fold: one old profile becomes a self-contained node row.
    #[cfg(feature = "warp")]
    pub async fn warp_fold_node(
        &self,
        server_id: Option<ServerId>,
        group_id: GroupId,
        name: String,
        dedupe_key: String,
        spec: ServerSpec,
    ) -> Result<ServerId, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpFoldNode {
            server_id,
            group_id,
            name,
            dedupe_key,
            spec,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    /// The fold's first step: what the retired catalogue held, or an empty list once it is gone.
    #[cfg(feature = "warp")]
    pub async fn warp_legacy_profiles(
        &self,
    ) -> Result<Vec<crate::warp::WarpLegacyProfile>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpLegacyProfiles(tx)).await?;
        recv(rx).await
    }

    /// The fold's last step: drop the catalogue table.
    #[cfg(feature = "warp")]
    pub async fn warp_drop_profiles_table(&self) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpDropProfilesTable(tx)).await?;
        recv(rx).await
    }

    /// The fold's other last step: drop the subsystem state table.
    #[cfg(feature = "warp")]
    pub async fn warp_drop_state_table(&self) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::WarpDropStateTable(tx)).await?;
        recv(rx).await
    }

    pub async fn explain_summary_query(
        &self,
        group_id: GroupId,
    ) -> Result<Vec<String>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ExplainSummaryQuery {
            group_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    /// Compact summaries of the strategies of a zapret group, ordered for display.
    ///
    /// The full IR is never loaded here; use [`DbHandle::zapret_get_spec`] for that.
    ///
    /// # Errors
    ///
    /// Returns `NotFound` when the group does not exist, `DatabaseError` on a failed read.
    pub async fn zapret_list_summaries(
        &self,
        group_id: GroupId,
    ) -> Result<Vec<ZapretStrategySummary>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ZapretListSummaries {
            group_id,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    /// The persisted IR of one strategy.
    ///
    /// # Errors
    ///
    /// Returns `NotFound` when the strategy does not exist, `DatabaseError` on a failed read or a
    /// stored IR that no longer deserialises.
    pub async fn zapret_get_spec(
        &self,
        id: ZapretStrategyId,
    ) -> Result<ZapretStrategySpec, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ZapretGetSpec { id, reply: tx }).await?;
        recv(rx).await
    }

    /// Store a strategy in a [`GroupKind::Zapret`] group and bump the group revision.
    ///
    /// `provenance` is persisted in its own column; callers normally pass `spec.provenance` so the
    /// two copies agree.
    ///
    /// **A name is the identity within a group, scoped to one engine.** When the group already
    /// holds a strategy of the same `spec.engine` called `spec.name`, that row is rewritten in
    /// place and [`ZapretInsertOutcome::replaced`] is `true`; nothing is added. Scoping to the
    /// engine is what lets `general ALT11 [flowseal]` exist twice — once on `nfqws1`, once on
    /// `nfqws2` — without the two import paths rewriting each other's rows (ADR-0086): the pack
    /// reconciles by slug and never matches a name, and this path now only ever matches its own
    /// engine's row.
    ///
    /// `aliases` is the migration half of the same decision: names written before ADR-0086 were
    /// slugs (`general-alt11`), so a row found under one of them is renamed in place instead of
    /// being left behind as a duplicate. Re-importing a release therefore updates the catalog
    /// instead of doubling it, and the row keeps its id — which matters because the engine snapshot
    /// and the active marker both refer to a strategy by id.
    ///
    /// # Errors
    ///
    /// Returns `NotFound` for an unknown group, `InvalidArgument` when the target group is not a
    /// zapret group or the name is empty, `DatabaseError` on a failed write.
    pub async fn zapret_insert(
        &self,
        group_id: GroupId,
        spec: ZapretStrategySpec,
        provenance: StrategyProvenance,
        aliases: Vec<String>,
    ) -> Result<ZapretInsertOutcome, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ZapretInsert {
            group_id,
            spec: Box::new(spec),
            provenance,
            aliases,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    /// Reconcile a group against a pack, by `provenance.slug` (handbook §10.5).
    ///
    /// # Errors
    ///
    /// Returns `NotFound` for an unknown group, `InvalidArgument` when the group is not a zapret
    /// group or a row violates V1–V6, `DatabaseError` on a failed write.
    pub async fn zapret_pack_install(
        &self,
        group_id: GroupId,
        pack_id: String,
        rows: Vec<ZapretPackRow>,
    ) -> Result<ZapretPackInstallOutcome, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ZapretPackInstall {
            group_id,
            pack_id,
            rows,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    /// Delete a strategy, deactivating it first when it is the active one.
    ///
    /// # Errors
    ///
    /// Returns `NotFound` when the strategy does not exist, `DatabaseError` on a failed write.
    pub async fn zapret_delete(&self, id: ZapretStrategyId) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ZapretDelete { id, reply: tx }).await?;
        recv(rx).await
    }

    /// Set the machine-wide active strategy, or clear it with `None`.
    ///
    /// This is a state change, not a structural one, so `groups.revision` is left alone; the UI
    /// learns about it from the engine snapshot event.
    ///
    /// # Errors
    ///
    /// Returns `NotFound` when the requested strategy does not exist, `DatabaseError` on a failed
    /// write.
    pub async fn zapret_set_active(&self, id: Option<ZapretStrategyId>) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ZapretSetActive { id, reply: tx }).await?;
        recv(rx).await
    }

    /// Record a connectivity probe result and return the new `update_rev`.
    ///
    /// `reason` is the explanation a non-numeric verdict carries — `unusable` and `harmful` are the
    /// two — and it is stored verbatim so that the answer to "why is this row not a number" survives
    /// the daemon's log rotation. It is written on **every** call, with `''` when there is nothing to
    /// say, so a strategy that was `unusable` and now answers cannot keep its old refusal text beside
    /// its new green row.
    ///
    /// # Errors
    ///
    /// Returns `NotFound` when the strategy does not exist, `DatabaseError` on a failed write.
    pub async fn zapret_record_test(
        &self,
        id: ZapretStrategyId,
        outcome: TestOutcome,
        degree: ZapretTestDegree,
        reason: Option<String>,
    ) -> Result<u64, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ZapretRecordTest {
            id,
            outcome,
            degree,
            reason,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    /// Whether an asset is already registered, so materialisation can be skipped.
    ///
    /// # Errors
    ///
    /// Returns `DatabaseError` on a failed read.
    pub async fn zapret_asset_known(&self, sha256: &[u8; 32]) -> Result<bool, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ZapretAssetKnown {
            sha256: *sha256,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    /// Register an asset's metadata; idempotent for a digest already present.
    ///
    /// # Errors
    ///
    /// Returns `DatabaseError` on a failed write.
    pub async fn zapret_asset_register(
        &self,
        asset: AssetRef,
        kind: AssetKind,
        source: AssetSource,
    ) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ZapretAssetRegister {
            asset: Box::new(asset),
            kind,
            source,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    /// The persisted raw-tier engine slot.
    ///
    /// # Errors
    ///
    /// Returns `DatabaseError` on a failed read.
    pub async fn zapret_engine_state(&self) -> Result<ZapretEngineSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ZapretLoadEngineState(tx)).await?;
        recv(rx).await
    }

    /// Persist the raw-tier engine slot.
    ///
    /// # Errors
    ///
    /// Returns `DatabaseError` on a failed write.
    pub async fn zapret_save_engine_state(
        &self,
        snapshot: ZapretEngineSnapshot,
    ) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::ZapretSaveEngineState {
            snapshot: Box::new(snapshot),
            reply: tx,
        })
        .await?;
        recv(rx).await
    }
}

impl Drop for DbHandle {
    fn drop(&mut self) {
        if self.tx.strong_count() == 1 {
            let _ = self.tx.try_send(DbMsg::Shutdown);
        }
    }
}

async fn recv<T>(rx: oneshot::Receiver<Result<T, PublicError>>) -> Result<T, PublicError> {
    rx.await
        .map_err(|_| PublicError::new(ErrorCode::DatabaseError, "DB actor response was dropped"))?
}

fn handle_msg(conn: &mut Connection, msg: DbMsg) {
    match msg {
        DbMsg::ListGroups(reply) => send_reply(reply, list_groups(conn)),
        DbMsg::CreateGroup {
            name,
            kind,
            subscription_url,
            reply,
        } => send_reply(reply, create_group(conn, name, kind, subscription_url)),
        DbMsg::RenameGroup {
            id,
            name,
            expected_revision,
            reply,
        } => send_reply(reply, rename_group(conn, id, name, expected_revision)),
        DbMsg::UpdateGroup {
            id,
            name,
            kind,
            subscription_url,
            expected_revision,
            reply,
        } => send_reply(
            reply,
            update_group(conn, id, name, kind, subscription_url, expected_revision),
        ),
        DbMsg::DeleteGroup {
            id,
            expected_revision,
            reply,
        } => send_reply(reply, delete_group(conn, id, expected_revision)),
        DbMsg::ReorderGroups { ordered_ids, reply } => {
            send_reply(reply, reorder_groups(conn, ordered_ids));
        }
        DbMsg::ListSubscriptions(reply) => send_reply(reply, list_subscriptions(conn)),
        DbMsg::GetSubscriptionForGroup { group_id, reply } => {
            send_reply(reply, get_subscription_for_group(conn, group_id));
        }
        DbMsg::MarkSubscriptionResult {
            group_id,
            etag,
            last_modified,
            error,
            reply,
        } => send_reply(
            reply,
            mark_subscription_result(conn, group_id, etag, last_modified, error),
        ),
        DbMsg::ListSummaries { group_id, reply } => {
            send_reply(reply, list_summaries(conn, group_id));
        }
        DbMsg::GetServer { server_id, reply } => send_reply(reply, get_server(conn, server_id)),
        DbMsg::UpdateServer {
            group_id,
            server,
            expected_revision,
            reply,
        } => send_reply(
            reply,
            update_server(conn, group_id, *server, expected_revision),
        ),
        DbMsg::ApplyImport {
            group_id,
            expected_revision,
            servers,
            reply,
        } => send_reply(
            reply,
            apply_import(conn, group_id, expected_revision, servers),
        ),
        DbMsg::RestoreConfig { plan, reply } => send_reply(reply, restore_config(conn, plan)),
        DbMsg::ApplySourceImport {
            source_name,
            source_url,
            source_type,
            servers,
            reply,
        } => send_reply(
            reply,
            apply_source_import(conn, source_name, source_url, source_type, servers),
        ),
        DbMsg::ReplaceSubscription {
            group_id,
            expected_source_rev,
            servers,
            etag,
            last_modified,
            reply,
        } => send_reply(
            reply,
            replace_subscription(
                conn,
                group_id,
                expected_source_rev,
                servers,
                etag,
                last_modified,
            ),
        ),
        DbMsg::DeleteServer {
            group_id,
            server_id,
            expected_revision,
            reply,
        } => send_reply(
            reply,
            delete_server(conn, group_id, server_id, expected_revision),
        ),
        DbMsg::SetCurrentGroup { group_id, reply } => {
            send_reply(reply, set_current_group(conn, group_id));
        }
        DbMsg::CurrentGroup(reply) => send_reply(reply, current_group(conn)),
        DbMsg::ListProfiles(reply) => send_reply(reply, list_profiles(conn)),
        DbMsg::ActiveProfile(reply) => send_reply(reply, active_profile(conn)),
        DbMsg::RoutingOff(reply) => send_reply(reply, routing_off(conn)),
        DbMsg::SetRoutingOff { off, reply } => send_reply(reply, set_routing_off(conn, off)),
        DbMsg::SaveSelection {
            profile_id,
            group_id,
            server_id,
            reply,
        } => send_reply(reply, save_selection(conn, profile_id, group_id, server_id)),
        DbMsg::SetActiveProfile { profile_id, reply } => {
            send_reply(reply, set_active_profile(conn, profile_id));
        }
        DbMsg::CreateProfile { name, ports, reply } => {
            send_reply(reply, create_profile(conn, name, ports))
        }
        DbMsg::UpdateProfile {
            profile_id,
            name,
            ports,
            reply,
        } => send_reply(reply, update_profile(conn, profile_id, name, ports)),
        DbMsg::DeleteProfile { profile_id, reply } => {
            send_reply(reply, delete_profile(conn, profile_id));
        }
        DbMsg::ListSplitRules { profile_id, reply } => {
            send_reply(reply, list_split_rules(conn, profile_id));
        }
        DbMsg::ReplaceSplitRules {
            profile_id,
            rules,
            reply,
        } => send_reply(reply, replace_split_rules(conn, profile_id, rules)),
        DbMsg::ReorderServers {
            group_id,
            ordered_ids,
            expected_revision,
            reply,
        } => send_reply(
            reply,
            reorder_servers(conn, group_id, ordered_ids, expected_revision),
        ),
        DbMsg::DedupeGroup {
            group_id,
            expected_revision,
            reply,
        } => send_reply(reply, dedupe_group(conn, group_id, expected_revision)),
        DbMsg::DropUnavailable {
            group_id,
            expected_revision,
            reply,
        } => send_reply(reply, drop_unavailable(conn, group_id, expected_revision)),
        DbMsg::LoadRuntimeState(reply) => send_reply(reply, load_runtime_state(conn)),
        DbMsg::SaveRuntimeDesired {
            desired,
            last_error,
            reply,
        } => send_reply(
            reply,
            save_runtime_desired(conn, &desired, last_error.as_deref()),
        ),
        DbMsg::ClearRuntimeDesired { generation, reply } => {
            send_reply(reply, clear_runtime_desired(conn, generation));
        }
        DbMsg::LoadRuntimeJournal(reply) => send_reply(reply, load_runtime_journal(conn)),
        DbMsg::ReplaceRuntimeJournal { entries, reply } => {
            send_reply(reply, replace_runtime_journal(conn, &entries));
        }
        DbMsg::ClearRuntimeJournal(reply) => send_reply(reply, clear_runtime_journal(conn)),
        DbMsg::PatchLatency {
            server_id,
            status,
            latency_ms,
            measured_via_chain,
            reply,
        } => send_reply(
            reply,
            patch_latency(conn, server_id, status, latency_ms, measured_via_chain),
        ),
        DbMsg::ClearStaleError { server_id, reply } => {
            send_reply(reply, clear_stale_error(conn, server_id));
        }
        DbMsg::PatchSpeed {
            server_id,
            sample,
            reply,
        } => send_reply(reply, patch_speed(conn, server_id, sample)),
        DbMsg::PatchTestDegree {
            server_id,
            degree,
            reply,
        } => send_reply(reply, patch_test_degree(conn, server_id, &degree)),
        DbMsg::AddTraffic {
            server_id,
            up_delta,
            down_delta,
            reply,
        } => send_reply(reply, add_traffic(conn, server_id, up_delta, down_delta)),
        DbMsg::LoadSystemProxyJournal(reply) => send_reply(reply, load_system_proxy_journal(conn)),
        DbMsg::SaveSystemProxyJournal { state, reply } => {
            send_reply(reply, save_system_proxy_journal(conn, &state));
        }
        DbMsg::LoadDnsJournal(reply) => send_reply(reply, load_dns_journal(conn)),
        DbMsg::SaveDnsJournal { state, reply } => {
            send_reply(reply, save_dns_journal(conn, &state));
        }
        DbMsg::LoadRuntimeLayer(reply) => send_reply(reply, crate::layer::load_runtime_layer(conn)),
        DbMsg::RuntimeLayerExists(reply) => send_reply(reply, crate::layer::layer_exists(conn)),
        DbMsg::SaveRuntimeLayer { layer, reply } => {
            send_reply(reply, crate::layer::save_runtime_layer(conn, &layer));
        }
        DbMsg::LoadAutoLayer(reply) => send_reply(reply, crate::layer::load_auto_layer(conn)),
        DbMsg::SaveAutoLayer { layer, reply } => {
            send_reply(reply, crate::layer::save_auto_layer(conn, &layer));
        }
        DbMsg::ClearAutoLayer(reply) => send_reply(reply, crate::layer::clear_auto_layer(conn)),
        DbMsg::LoadServerSpecs { ids, reply } => {
            send_reply(reply, crate::layer::load_server_specs(conn, &ids));
        }
        DbMsg::LoadServerNames { ids, reply } => {
            send_reply(reply, crate::layer::load_server_names(conn, &ids));
        }
        #[cfg(feature = "warp")]
        DbMsg::WarpEnsureGroup { name, reply } => {
            send_reply(reply, ensure_warp_group(conn, &name));
        }
        DbMsg::PatchColo {
            server_id,
            colo,
            reply,
        } => send_reply(reply, patch_colo(conn, server_id, colo.as_deref())),
        #[cfg(feature = "warp")]
        DbMsg::WarpListDevices(reply) => send_reply(reply, list_warp_devices(conn)),
        #[cfg(feature = "warp")]
        DbMsg::WarpCreateDevice {
            name,
            kind,
            device_id,
            account_json,
            decoy_json,
            reply,
        } => send_reply(
            reply,
            create_warp_device(conn, &name, kind, &device_id, &account_json, &decoy_json),
        ),
        #[cfg(feature = "warp")]
        DbMsg::WarpReadDevice { id, reply } => send_reply(reply, read_warp_device(conn, &id)),
        #[cfg(feature = "warp")]
        DbMsg::WarpDeleteDevice { id, reply } => send_reply(reply, delete_warp_device(conn, &id)),
        #[cfg(feature = "warp")]
        DbMsg::WarpTouchDevice { id, reply } => send_reply(reply, touch_warp_device(conn, &id)),
        #[cfg(feature = "warp")]
        DbMsg::WarpListEndpoints { device_id, reply } => {
            send_reply(reply, list_warp_endpoints(conn, &device_id));
        }
        #[cfg(feature = "warp")]
        DbMsg::WarpRecordEndpoints {
            device_id,
            rows,
            seed,
            reply,
        } => send_reply(
            reply,
            record_warp_endpoints(conn, &device_id, &rows, seed.as_deref()),
        ),
        #[cfg(feature = "warp")]
        DbMsg::WarpDeleteEndpoints { device_id, reply } => {
            send_reply(reply, delete_warp_endpoints(conn, &device_id));
        }
        #[cfg(feature = "warp")]
        DbMsg::WarpInsertNode {
            group_id,
            expected_revision,
            name,
            dedupe_key,
            spec,
            reply,
        } => send_reply(
            reply,
            insert_warp_node(conn, group_id, expected_revision, &name, &dedupe_key, spec),
        ),
        #[cfg(feature = "warp")]
        DbMsg::WarpFoldNode {
            server_id,
            group_id,
            name,
            dedupe_key,
            spec,
            reply,
        } => send_reply(
            reply,
            fold_warp_node(conn, server_id, group_id, &name, &dedupe_key, spec),
        ),
        #[cfg(feature = "warp")]
        DbMsg::WarpLegacyProfiles(reply) => {
            send_reply(reply, crate::warp::read_legacy_warp_profiles(conn));
        }
        #[cfg(feature = "warp")]
        DbMsg::WarpDropProfilesTable(reply) => {
            send_reply(reply, crate::warp::drop_warp_profiles_table(conn));
        }
        #[cfg(feature = "warp")]
        DbMsg::WarpDropStateTable(reply) => {
            send_reply(reply, crate::warp::drop_warp_state_table(conn));
        }
        DbMsg::ExplainSummaryQuery { group_id, reply } => {
            send_reply(reply, explain_summary_query(conn, group_id));
        }
        DbMsg::ZapretListSummaries { group_id, reply } => {
            send_reply(reply, zapret_list_summaries(conn, group_id));
        }
        DbMsg::ZapretGetSpec { id, reply } => send_reply(reply, zapret_get_spec(conn, id)),
        DbMsg::ZapretInsert {
            group_id,
            spec,
            provenance,
            aliases,
            reply,
        } => send_reply(
            reply,
            zapret_insert(conn, group_id, &spec, &provenance, &aliases),
        ),
        DbMsg::ZapretPackInstall {
            group_id,
            pack_id,
            rows,
            reply,
        } => send_reply(reply, zapret_pack_install(conn, group_id, &pack_id, rows)),
        DbMsg::ZapretDelete { id, reply } => send_reply(reply, zapret_delete(conn, id)),
        DbMsg::ZapretSetActive { id, reply } => send_reply(reply, zapret_set_active(conn, id)),
        DbMsg::ZapretRecordTest {
            id,
            outcome,
            degree,
            reason,
            reply,
        } => {
            send_reply(
                reply,
                zapret_record_test(conn, id, outcome, &degree, reason.as_deref()),
            );
        }
        DbMsg::ZapretAssetKnown { sha256, reply } => {
            send_reply(reply, zapret_asset_known(conn, &sha256));
        }
        DbMsg::ZapretAssetRegister {
            asset,
            kind,
            source,
            reply,
        } => send_reply(reply, zapret_asset_register(conn, &asset, kind, source)),
        DbMsg::ZapretLoadEngineState(reply) => send_reply(reply, zapret_load_engine_state(conn)),
        DbMsg::ZapretSaveEngineState { snapshot, reply } => {
            send_reply(reply, zapret_save_engine_state(conn, &snapshot));
        }
        DbMsg::Shutdown => {}
    }
}

fn send_reply<T>(reply: Reply<T>, value: Result<T, PublicError>) {
    let _ = reply.send(value);
}

pub(crate) fn db_error(err: rusqlite::Error) -> PublicError {
    PublicError::new(ErrorCode::DatabaseError, "SQLite operation failed").detail(err.to_string())
}

fn io_error(err: std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "filesystem operation failed").detail(err.to_string())
}

pub(crate) fn invalid_db(message: impl Into<String>) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        Type::Text,
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            message.into(),
        )),
    )
}

pub(crate) fn parse_id<T: FromStr>(s: String) -> rusqlite::Result<T>
where
    T::Err: std::error::Error + Send + Sync + 'static,
{
    s.parse()
        .map_err(|err| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(err)))
}

fn protocol_from_db(value: &str) -> rusqlite::Result<neko_domain::ProtocolKind> {
    use neko_domain::ProtocolKind;
    match value {
        "vless" => Ok(ProtocolKind::Vless),
        "vmess" => Ok(ProtocolKind::Vmess),
        "shadowsocks" => Ok(ProtocolKind::Shadowsocks),
        "trojan" => Ok(ProtocolKind::Trojan),
        "hysteria" => Ok(ProtocolKind::Hysteria),
        "hysteria2" => Ok(ProtocolKind::Hysteria2),
        "tuic" => Ok(ProtocolKind::Tuic),
        "socks" => Ok(ProtocolKind::Socks),
        "http" => Ok(ProtocolKind::Http),
        "naive" => Ok(ProtocolKind::Naive),
        "anytls" => Ok(ProtocolKind::AnyTls),
        // The two WARP node kinds (`ADR-0113`). They are ordinary `protocol` column values rather
        // than a WARP-private encoding, which is what lets a node of this kind be listed, searched,
        // exported and re-read by the generic catalogue path with no special case.
        // `wg` is the protocol; `wgx` is the pre-iteration-88 spelling of the same row and stays
        // readable forever (`ADR-0236`).
        "wg" | "wgx" => Ok(ProtocolKind::Wg),
        // A MASQUE row is `masque`; `mx` and `mu` are the pre-iteration-88 spellings of the same row
        // and stay readable forever (`ADR-0236`).
        "masque" | "mx" | "mu" => Ok(ProtocolKind::Masque),
        // The `mieru` protocol, carried by the `mieru` sidecar (`ADR-0251`).
        "mieru" => Ok(ProtocolKind::Mieru),
        // AmneziaWG, built by the `sing-box-lx` sidecar (`ADR-0209`).
        "awg" => Ok(ProtocolKind::Awg),
        other => Err(invalid_db(format!("unknown protocol {other}"))),
    }
}

pub(crate) fn backend_to_db(value: RequiredBackend) -> &'static str {
    match value {
        RequiredBackend::SingBox => "sing_box",
        RequiredBackend::Xray => "xray",
        RequiredBackend::SingBoxLx => "sing_box_lx",
        RequiredBackend::Mieru => "mieru",
    }
}

fn backend_from_db(value: &str) -> rusqlite::Result<RequiredBackend> {
    match value {
        "sing_box" => Ok(RequiredBackend::SingBox),
        "xray" => Ok(RequiredBackend::Xray),
        "mieru" => Ok(RequiredBackend::Mieru),
        // The `sing-box-lx` build (`ADR-0209`). `0003`'s CHECK is widened by `0025`; a database that
        // predates it cannot hold this value, which is the point of the migration.
        "sing_box_lx" => Ok(RequiredBackend::SingBoxLx),
        _ => Err(invalid_db("invalid runtime backend")),
    }
}

pub(crate) fn protocol_to_db(value: neko_domain::ProtocolKind) -> &'static str {
    use neko_domain::ProtocolKind;
    match value {
        ProtocolKind::Vless => "vless",
        ProtocolKind::Vmess => "vmess",
        ProtocolKind::Shadowsocks => "shadowsocks",
        ProtocolKind::Trojan => "trojan",
        ProtocolKind::Hysteria => "hysteria",
        ProtocolKind::Hysteria2 => "hysteria2",
        ProtocolKind::Tuic => "tuic",
        ProtocolKind::Socks => "socks",
        ProtocolKind::Http => "http",
        ProtocolKind::Naive => "naive",
        ProtocolKind::AnyTls => "anytls",
        // The wire spelling of the two WARP node kinds (`ADR-0113`), lowercase like every other
        // value in this column. `protocol_from_db` is the inverse, and the pair is asserted together
        // in this module's tests so a value added to one and not the other fails a check.
        ProtocolKind::Wg => "wg",
        ProtocolKind::Masque => "masque",
        ProtocolKind::Awg => "awg",
        ProtocolKind::Mieru => "mieru",
    }
}

fn test_status_from_db(value: &str) -> rusqlite::Result<TestStatus> {
    match value {
        "unknown" => Ok(TestStatus::Unknown),
        "running" => Ok(TestStatus::Running),
        "reachable" => Ok(TestStatus::Reachable),
        "available" => Ok(TestStatus::Available),
        "unavailable" => Ok(TestStatus::Unavailable),
        "error" => Ok(TestStatus::Error),
        other => Err(invalid_db(format!("unknown test status {other}"))),
    }
}

pub(crate) fn test_status_to_db(value: TestStatus) -> &'static str {
    match value {
        TestStatus::Unknown => "unknown",
        TestStatus::Running => "running",
        TestStatus::Reachable => "reachable",
        TestStatus::Available => "available",
        TestStatus::Unavailable => "unavailable",
        TestStatus::Error => "error",
    }
}

pub(crate) fn group_revision(conn: &Connection, group_id: GroupId) -> Result<u64, PublicError> {
    let value: Option<i64> = conn
        .query_row(
            "SELECT revision FROM groups WHERE id=?1",
            [group_id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let value = value.ok_or_else(|| PublicError::new(ErrorCode::NotFound, "group not found"))?;
    u64::try_from(value)
        .map_err(|_| PublicError::new(ErrorCode::DatabaseError, "invalid group revision"))
}

pub(crate) fn check_revision(
    conn: &Connection,
    group_id: GroupId,
    expected: u64,
) -> Result<u64, PublicError> {
    let current = group_revision(conn, group_id)?;
    if current != expected {
        return Err(
            PublicError::new(ErrorCode::StaleRevision, "group revision changed")
                .with_revision(current),
        );
    }
    Ok(current)
}

fn row_group(row: &Row<'_>) -> rusqlite::Result<GroupSummary> {
    let id: GroupId = parse_id(row.get::<_, String>(0)?)?;
    let kind_text: String = row.get(2)?;
    let kind = group_kind_from_db(&kind_text).ok_or_else(|| invalid_db("invalid group kind"))?;
    Ok(GroupSummary {
        id,
        name: row.get(1)?,
        kind,
        revision: u64::try_from(row.get::<_, i64>(3)?).unwrap_or_default(),
        server_count: u32::try_from(row.get::<_, i64>(4)?).unwrap_or(u32::MAX),
        zapret_strategy_count: u32::try_from(row.get::<_, i64>(5)?).unwrap_or(u32::MAX),
        traffic_up_total: u64::try_from(row.get::<_, i64>(6)?).unwrap_or_default(),
        traffic_down_total: u64::try_from(row.get::<_, i64>(7)?).unwrap_or_default(),
        last_update_at_ms: row.get(8)?,
        last_error: row.get(9)?,
        warp_label: row.get::<_, i64>(10)? != 0,
        last_test_at_ms: row.get(11)?,
        last_test_kind: row
            .get::<_, Option<String>>(12)?
            .as_deref()
            .and_then(group_test_kind_from_db),
        // `0032`: the subscription's last valid count and the group's last opening. Both are
        // nullable in the schema and read straight through: `NULL` is "not known", and clamping it
        // to zero would turn "never refreshed since the column existed" into a measurement.
        subscription_valid: row
            .get::<_, Option<i64>>(13)?
            .and_then(|value| u32::try_from(value).ok()),
        last_opened_at_ms: row.get(14)?,
    })
}

fn group_test_kind_from_db(value: &str) -> Option<GroupTestKind> {
    match value {
        "latency" => Some(GroupTestKind::Latency),
        "speed" => Some(GroupTestKind::Speed),
        _ => None,
    }
}

fn group_test_kind_to_db(kind: GroupTestKind) -> &'static str {
    match kind {
        GroupTestKind::Latency => "latency",
        GroupTestKind::Speed => "speed",
    }
}

// `zapret_strategy_count` is a correlated subquery rather than another join: joining both `servers`
// and `zapret_strategies` would multiply the counts of whichever side had more rows, and the two
// sides are mutually exclusive by the group-kind invariant anyway.
const GROUP_SELECT: &str = "SELECT g.id,g.name,g.kind,g.revision,COUNT(s.id),(SELECT COUNT(1) FROM zapret_strategies zs WHERE zs.group_id=g.id),g.traffic_up_total,g.traffic_down_total,sub.last_update_at,sub.last_error,g.warp_label,g.last_test_at,g.last_test_kind,sub.valid_count,g.last_opened_at FROM groups g LEFT JOIN servers s ON s.group_id=g.id LEFT JOIN subscriptions sub ON sub.group_id=g.id GROUP BY g.id,g.name,g.kind,g.revision,g.traffic_up_total,g.traffic_down_total,sub.last_update_at,sub.last_error,g.sort_order,g.created_at,g.warp_label,g.last_test_at,g.last_test_kind,sub.valid_count,g.last_opened_at";

fn list_groups(conn: &Connection) -> Result<Vec<GroupSummary>, PublicError> {
    let mut stmt = conn
        .prepare(&format!(
            "{GROUP_SELECT} ORDER BY g.sort_order,g.created_at,g.id"
        ))
        .map_err(db_error)?;
    let rows = stmt.query_map([], row_group).map_err(db_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_error)
}

fn get_group(conn: &Connection, id: GroupId) -> Result<GroupSummary, PublicError> {
    conn.query_row(
        &format!("{GROUP_SELECT} HAVING g.id=?1"),
        [id.to_string()],
        row_group,
    )
    .optional()
    .map_err(db_error)?
    .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "group not found"))
}

/// The stored kind of a group, or `NotFound`.
fn stored_group_kind(conn: &Connection, group_id: GroupId) -> Result<GroupKind, PublicError> {
    let value: Option<String> = conn
        .query_row(
            "SELECT kind FROM groups WHERE id=?1",
            [group_id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let value = value.ok_or_else(|| PublicError::new(ErrorCode::NotFound, "group not found"))?;
    group_kind_from_db(&value)
        .ok_or_else(|| PublicError::new(ErrorCode::Internal, "stored group kind is invalid"))
}

/// Row count of `table` restricted to one group. `table` is always a literal from this module.
fn group_row_count(conn: &Connection, table: &str, group_id: GroupId) -> Result<i64, PublicError> {
    conn.query_row(
        &format!("SELECT COUNT(1) FROM {table} WHERE group_id=?1"),
        [group_id.to_string()],
        |row| row.get(0),
    )
    .map_err(db_error)
}

fn create_group(
    conn: &mut Connection,
    name: String,
    kind: GroupKind,
    subscription_url: Option<String>,
) -> Result<GroupSummary, PublicError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "group name cannot be empty",
        ));
    }
    if kind == GroupKind::Subscription
        && subscription_url
            .as_deref()
            .is_none_or(|url| url.trim().is_empty())
    {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "subscription group requires URL",
        ));
    }
    // The inverse is an error too, not something to ignore: a `manual`/`zapret` group carrying a
    // URL would silently grow a `subscriptions` row, and the group would then be refreshed from the
    // network while claiming to be hand-managed.
    if kind != GroupKind::Subscription
        && subscription_url
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty())
    {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "only a subscription group can carry a subscription URL",
        ));
    }
    let tx = conn.transaction().map_err(db_error)?;
    let id = GroupId::new();
    let now = now_ms();
    let next_sort: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(sort_order), -10) + 10 FROM groups",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    tx.execute(
        "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at,sort_order) VALUES(?1,?2,?3,1,0,0,?4,?4,?5)",
        params![id.to_string(), name, group_kind_to_db(kind), now, next_sort],
    )
    .map_err(db_error)?;
    if let Some(url) = subscription_url {
        let sid = SubscriptionId::new();
        tx.execute(
            "INSERT INTO subscriptions(id,group_id,url,source_type,enabled,source_rev,created_at,updated_at) VALUES(?1,?2,?3,'auto',1,1,?4,?4)",
            params![sid.to_string(), id.to_string(), url.trim(), now],
        )
        .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)?;
    get_group(conn, id)
}

fn rename_group(
    conn: &mut Connection,
    id: GroupId,
    name: String,
    expected_revision: u64,
) -> Result<GroupSummary, PublicError> {
    check_revision(conn, id, expected_revision)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "group name cannot be empty",
        ));
    }
    let changed = conn.execute(
        "UPDATE groups SET name=?1,revision=revision+1,updated_at=?2 WHERE id=?3 AND revision=?4",
        params![name, now_ms(), id.to_string(), i64::try_from(expected_revision).unwrap_or(i64::MAX)],
    ).map_err(db_error)?;
    if changed != 1 {
        return Err(PublicError::new(
            ErrorCode::StaleRevision,
            "group revision changed",
        ));
    }
    get_group(conn, id)
}

fn update_group(
    conn: &mut Connection,
    id: GroupId,
    name: String,
    kind: GroupKind,
    subscription_url: Option<String>,
    expected_revision: u64,
) -> Result<GroupSummary, PublicError> {
    check_revision(conn, id, expected_revision)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "group name cannot be empty",
        ));
    }
    let subscription_url = subscription_url
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if kind == GroupKind::Subscription && subscription_url.is_none() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "subscription group requires URL",
        ));
    }

    // A group holds either servers or strategies, never both (handbook §1 п.4). Changing a kind is
    // only allowed while the losing side is empty, so the invariant cannot be broken by a rename
    // form that silently reinterprets existing rows.
    let current_kind = stored_group_kind(conn, id)?;
    if current_kind == GroupKind::Zapret
        && kind != GroupKind::Zapret
        && group_row_count(conn, "zapret_strategies", id)? > 0
    {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "a zapret group with strategies cannot change kind",
        ));
    }
    if current_kind != GroupKind::Zapret
        && kind == GroupKind::Zapret
        && group_row_count(conn, "servers", id)? > 0
    {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "a group with servers cannot become a zapret group",
        ));
    }

    let tx = conn.transaction().map_err(db_error)?;
    let changed = tx
        .execute(
            "UPDATE groups SET name=?1,kind=?2,revision=revision+1,updated_at=?3 WHERE id=?4 AND revision=?5",
            params![
                name,
                group_kind_to_db(kind),
                now_ms(),
                id.to_string(),
                i64::try_from(expected_revision).unwrap_or(i64::MAX)
            ],
        )
        .map_err(db_error)?;
    if changed != 1 {
        return Err(PublicError::new(
            ErrorCode::StaleRevision,
            "group revision changed",
        ));
    }

    match kind {
        // Neither a manual nor a zapret group can carry subscription settings.
        GroupKind::Manual | GroupKind::Zapret => {
            tx.execute(
                "DELETE FROM subscriptions WHERE group_id=?1",
                [id.to_string()],
            )
            .map_err(db_error)?;
        }
        GroupKind::Subscription => {
            let Some(url) = subscription_url else {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "subscription group requires URL",
                ));
            };
            let existing: Option<String> = tx
                .query_row(
                    "SELECT id FROM subscriptions WHERE group_id=?1",
                    [id.to_string()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(db_error)?;
            if let Some(subscription_id) = existing {
                tx.execute(
                    "UPDATE subscriptions SET url=?1,enabled=1,source_rev=source_rev+1,last_error=NULL,updated_at=?2 WHERE id=?3",
                    params![url, now_ms(), subscription_id],
                )
                .map_err(db_error)?;
            } else {
                tx.execute(
                    "INSERT INTO subscriptions(id,group_id,url,source_type,enabled,source_rev,created_at,updated_at) VALUES(?1,?2,?3,'auto',1,1,?4,?4)",
                    params![SubscriptionId::new().to_string(), id.to_string(), url, now_ms()],
                )
                .map_err(db_error)?;
            }
        }
    }
    tx.commit().map_err(db_error)?;
    get_group(conn, id)
}

fn delete_group(
    conn: &mut Connection,
    id: GroupId,
    expected_revision: u64,
) -> Result<(), PublicError> {
    check_revision(conn, id, expected_revision)?;
    let count: i64 = conn
        .query_row("SELECT COUNT(1) FROM groups", [], |row| row.get(0))
        .map_err(db_error)?;
    if count <= 1 {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "cannot delete the last group",
        ));
    }
    // A `GroupKind::Zapret` group holds **strategies**, not servers, and `zapret_strategies.group_id`
    // is `ON DELETE CASCADE` — so deleting the group silently deletes the whole catalog it holds. The
    // virtual `Zapret` view in the interface is a view over that catalog, so the visible result was
    // "deleting a group that looked empty removed every strategy".
    //
    // The refusal is the same rule `update_group` already applies one function up ("a zapret group
    // with strategies cannot change kind"): a zapret group that still holds something is not a group
    // the user can delete out from under its contents. A genuinely empty one still deletes cleanly,
    // which is what the report asked for — deleting an empty group must not delete strategies, and
    // with nothing in it there is nothing to delete.
    if stored_group_kind(conn, id)? == GroupKind::Zapret {
        let strategies = group_row_count(conn, "zapret_strategies", id)?;
        if strategies > 0 {
            return Err(PublicError::new(
                ErrorCode::Conflict,
                format!("this group holds {strategies} zapret strategies; delete them first"),
            )
            .detail(
                "a zapret group's strategies are removed with the group, and the Zapret view is a \
                 view over exactly those strategies — so deleting the group would empty that view",
            ));
        }
    }
    let tx = conn.transaction().map_err(db_error)?;
    let replacement: Option<String> = tx
        .query_row(
            "SELECT id FROM groups WHERE id<>?1 ORDER BY sort_order,created_at,id LIMIT 1",
            [id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    tx.execute(
        "UPDATE app_state SET current_group_id=?1,updated_at=?2 WHERE id=1 AND current_group_id=?3",
        params![replacement, now_ms(), id.to_string()],
    )
    .map_err(db_error)?;
    let changed = tx
        .execute(
            "DELETE FROM groups WHERE id=?1 AND revision=?2",
            params![
                id.to_string(),
                i64::try_from(expected_revision).unwrap_or(i64::MAX)
            ],
        )
        .map_err(db_error)?;
    if changed != 1 {
        return Err(PublicError::new(
            ErrorCode::StaleRevision,
            "group revision changed",
        ));
    }
    tx.commit().map_err(db_error)
}

fn reorder_groups(conn: &mut Connection, ordered_ids: Vec<GroupId>) -> Result<(), PublicError> {
    if ordered_ids.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "group reorder cannot be empty",
        ));
    }
    let existing = {
        let mut stmt = conn
            .prepare("SELECT id FROM groups ORDER BY sort_order,created_at,id")
            .map_err(db_error)?;
        stmt.query_map([], |row| row.get::<_, String>(0))
            .map_err(db_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_error)?
    };
    if existing.len() != ordered_ids.len() {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "group set changed while reordering",
        ));
    }
    let existing_set = existing.into_iter().collect::<HashSet<_>>();
    let ordered_set = ordered_ids
        .iter()
        .map(ToString::to_string)
        .collect::<HashSet<_>>();
    if existing_set != ordered_set || ordered_set.len() != ordered_ids.len() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "group reorder must contain every group exactly once",
        ));
    }
    let tx = conn.transaction().map_err(db_error)?;
    let now = now_ms();
    for (index, id) in ordered_ids.iter().enumerate() {
        let order = i64::try_from(index).unwrap_or(i64::MAX).saturating_mul(10);
        tx.execute(
            "UPDATE groups SET sort_order=?1,updated_at=?2 WHERE id=?3",
            params![order, now, id.to_string()],
        )
        .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)
}

fn row_subscription(row: &Row<'_>) -> rusqlite::Result<Subscription> {
    Ok(Subscription {
        id: parse_id(row.get::<_, String>(0)?)?,
        group_id: parse_id(row.get::<_, String>(1)?)?,
        url: row.get(2)?,
        source_type: row.get(3)?,
        enabled: row.get::<_, i64>(4)? != 0,
        user_agent: row.get(5)?,
        etag: row.get(6)?,
        last_modified: row.get(7)?,
        source_rev: u64::try_from(row.get::<_, i64>(8)?).unwrap_or_default(),
        last_update_at_ms: row.get(9)?,
        last_error: row.get(10)?,
    })
}

const SUB_SELECT: &str = "SELECT id,group_id,url,source_type,enabled,user_agent,etag,last_modified,source_rev,last_update_at,last_error FROM subscriptions";

fn list_subscriptions(conn: &Connection) -> Result<Vec<Subscription>, PublicError> {
    let mut stmt = conn
        .prepare(&format!("{SUB_SELECT} ORDER BY created_at,id"))
        .map_err(db_error)?;
    let rows = stmt.query_map([], row_subscription).map_err(db_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_error)
}

fn get_subscription_for_group(
    conn: &Connection,
    group_id: GroupId,
) -> Result<Option<Subscription>, PublicError> {
    conn.query_row(
        &format!("{SUB_SELECT} WHERE group_id=?1"),
        [group_id.to_string()],
        row_subscription,
    )
    .optional()
    .map_err(db_error)
}

fn mark_subscription_result(
    conn: &Connection,
    group_id: GroupId,
    etag: Option<String>,
    last_modified: Option<String>,
    error: Option<String>,
) -> Result<(), PublicError> {
    let changed = conn.execute(
        "UPDATE subscriptions SET etag=COALESCE(?1,etag),last_modified=COALESCE(?2,last_modified),last_update_at=?3,last_error=?4,updated_at=?3 WHERE group_id=?5",
        params![etag, last_modified, now_ms(), error, group_id.to_string()],
    ).map_err(db_error)?;
    if changed == 0 {
        return Err(PublicError::new(
            ErrorCode::NotFound,
            "subscription not found",
        ));
    }
    Ok(())
}

fn row_summary(row: &Row<'_>) -> rusqlite::Result<ServerSummary> {
    let port_raw: i64 = row.get(3)?;
    let latency: Option<i64> = row.get(10)?;
    let up: i64 = row.get(13)?;
    let down: i64 = row.get(14)?;
    Ok(ServerSummary {
        id: parse_id(row.get::<_, String>(0)?)?,
        group_id: parse_id(row.get::<_, String>(1)?)?,
        protocol: protocol_from_db(&row.get::<_, String>(2)?)?,
        required_backend: backend_from_db(&row.get::<_, String>(4)?)?,
        address: row.get::<_, String>(5)?.into(),
        port: u16::try_from(port_raw).map_err(|_| invalid_db("invalid server port"))?,
        name: row.get::<_, String>(6)?.into(),
        geo_country_code: row.get::<_, Option<String>>(7)?.map(Into::into),
        geo_city: row.get::<_, Option<String>>(8)?.map(Into::into),
        test_status: test_status_from_db(&row.get::<_, String>(9)?)?,
        latency_ms: latency.and_then(|v| u32::try_from(v).ok()),
        speed_down_mbps: row.get(11)?,
        speed_up_mbps: row.get(12)?,
        traffic_up_total: u64::try_from(up).unwrap_or_default(),
        traffic_down_total: u64::try_from(down).unwrap_or_default(),
        sort_order: row.get(15)?,
        search_key: row.get::<_, String>(16)?.into(),
        update_rev: u64::try_from(row.get::<_, i64>(17)?).unwrap_or_default(),
        measured_via_chain: row.get::<_, i64>(18)? != 0,
        unencrypted: row.get::<_, i64>(19)? != 0,
        test_degree: row_test_degree(row)?,
        colo: row.get::<_, Option<String>>(24)?.map(Into::into),
    })
}

/// The four degree columns of a `servers` row, or `None` when the row has never been measured.
///
/// `test_total = 0` is the "never probed" state (`0028`), and it is why this returns an `Option`
/// rather than a zeroed degree: a suite that was cancelled or never ran must read as "no
/// observation", which the table renders differently from a measured `0/9`.
fn row_test_degree(row: &Row<'_>) -> rusqlite::Result<Option<ZapretTestDegree>> {
    let answered: i64 = row.get(20)?;
    let total: i64 = row.get(21)?;
    let clear: String = row.get(22)?;
    let partial: String = row.get(23)?;
    if total == 0 {
        return Ok(None);
    }
    Ok(Some(ZapretTestDegree {
        answered: u32::try_from(answered).unwrap_or_default(),
        total: u32::try_from(total).unwrap_or_default(),
        clear_groups: group_list_from_db(&clear),
        partial_groups: group_list_from_db(&partial),
    }))
}

const SUMMARY_COLUMNS: &str = "id,group_id,protocol,port,runtime_backend,address,name,geo_country_code,geo_city,test_status,latency_ms,speed_down_mbps,speed_up_mbps,traffic_up_total,traffic_down_total,sort_order,search_key,update_rev,measured_via_chain,unencrypted,test_answered,test_total,test_clear_groups,test_partial_groups,colo";

fn list_summaries(
    conn: &Connection,
    group_id: GroupId,
) -> Result<(u64, Vec<ServerSummary>), PublicError> {
    let start = Instant::now();
    let revision = group_revision(conn, group_id)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {SUMMARY_COLUMNS} FROM servers WHERE group_id=?1 ORDER BY sort_order,id"
        ))
        .map_err(db_error)?;
    let rows = stmt
        .query_map([group_id.to_string()], row_summary)
        .map_err(db_error)?;
    let result = rows.collect::<Result<Vec<_>, _>>().map_err(db_error)?;
    tracing::debug!(group_id=%group_id, server_count=result.len(), duration_ms=start.elapsed().as_millis(), "loaded compact catalog summary");
    Ok((revision, result))
}

fn get_server(conn: &Connection, server_id: ServerId) -> Result<Option<StoredServer>, PublicError> {
    let sql = format!(
        "SELECT {SUMMARY_COLUMNS},spec_json,canonical_uri,dedupe_key,source_meta_json FROM servers WHERE id=?1"
    );
    conn.query_row(&sql, [server_id.to_string()], |row| {
        let summary = row_summary(row)?;
        // The summary now ends at `colo` (index 24), so the spec and the three trailing columns
        // start after it. They are deliberately not in `SUMMARY_COLUMNS` (`DB-perf`), which is why
        // this is the only query that reads them and the only one that has to count past it.
        let spec_json: String = row.get(25)?;
        let spec: ServerSpec = serde_json::from_str(&spec_json).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(25, Type::Text, Box::new(err))
        })?;
        let canonical_uri: Option<String> = row.get(26)?;
        let dedupe_key: String = row.get(27)?;
        let meta: Option<String> = row.get(28)?;
        let compatibility = meta
            .as_deref()
            .and_then(read_compatibility)
            .unwrap_or(RuntimeCompatibility::Supported);
        Ok(StoredServer {
            summary,
            spec,
            compatibility,
            canonical_uri,
            dedupe_key,
        })
    })
    .optional()
    .map_err(db_error)
}

pub(crate) fn compatibility_json(
    compatibility: &RuntimeCompatibility,
) -> Result<String, PublicError> {
    serde_json::to_string(&serde_json::json!({"compatibility": compatibility})).map_err(|err| {
        PublicError::new(
            ErrorCode::Internal,
            "could not serialize server compatibility metadata",
        )
        .detail(err.to_string())
    })
}
fn read_compatibility(raw: &str) -> Option<RuntimeCompatibility> {
    serde_json::from_str::<serde_json::Value>(raw)
        .ok()?
        .get("compatibility")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
}

pub(crate) fn insert_server(
    tx: &Transaction<'_>,
    server: &StoredServer,
) -> Result<usize, PublicError> {
    let spec_json = serde_json::to_string(&server.spec).map_err(|err| {
        PublicError::new(ErrorCode::Internal, "could not serialize server spec")
            .detail(err.to_string())
    })?;
    let meta_json = compatibility_json(&server.compatibility)?;
    let now = now_ms();
    tx.execute(
        "INSERT OR IGNORE INTO servers(id,group_id,protocol,runtime_backend,address,port,name,geo_country_code,geo_city,dedupe_schema,dedupe_key,sort_order,test_status,latency_ms,speed_down_mbps,speed_up_mbps,traffic_up_total,traffic_down_total,search_key,update_rev,spec_schema_version,spec_json,canonical_uri,source_meta_json,unencrypted,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,1,?20,?21,?22,?23,?24,?24)",
        params![
            server.summary.id.to_string(), server.summary.group_id.to_string(), protocol_to_db(server.summary.protocol), backend_to_db(server.summary.required_backend), server.summary.address.as_ref(), i64::from(server.summary.port), server.summary.name.as_ref(), server.summary.geo_country_code.as_deref(), server.summary.geo_city.as_deref(), server.dedupe_key, server.summary.sort_order, test_status_to_db(server.summary.test_status), server.summary.latency_ms.map(i64::from), server.summary.speed_down_mbps, server.summary.speed_up_mbps, i64::try_from(server.summary.traffic_up_total).unwrap_or(i64::MAX), i64::try_from(server.summary.traffic_down_total).unwrap_or(i64::MAX), server.summary.search_key.as_ref(), i64::try_from(server.summary.update_rev).unwrap_or(i64::MAX), spec_json, server.canonical_uri, meta_json, i64::from(server.summary.unencrypted), now
        ],
    ).map_err(db_error)
}

fn apply_import(
    conn: &mut Connection,
    group_id: GroupId,
    expected_revision: u64,
    servers: Vec<StoredServer>,
) -> Result<(usize, usize, u64), PublicError> {
    check_revision(conn, group_id, expected_revision)?;
    if stored_group_kind(conn, group_id)? == GroupKind::Zapret {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "servers cannot be imported into a zapret group",
        ));
    }
    let tx = conn.transaction().map_err(db_error)?;
    let mut inserted = 0usize;
    let mut duplicates = 0usize;
    for server in &servers {
        let count = insert_server(&tx, server)?;
        if count == 1 {
            inserted += 1;
        } else {
            duplicates += 1;
        }
    }
    let revision = if inserted > 0 {
        tx.execute(
            "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
            params![now_ms(), group_id.to_string()],
        )
        .map_err(db_error)?;
        expected_revision.saturating_add(1)
    } else {
        expected_revision
    };
    tx.commit().map_err(db_error)?;
    Ok((inserted, duplicates, revision))
}

fn restore_config(
    conn: &mut Connection,
    mut plan: ConfigRestorePlan,
) -> Result<ConfigRestoreResult, PublicError> {
    if plan.groups.is_empty() || plan.profiles.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "configuration backup must contain at least one group and profile",
        ));
    }

    let mut group_ids = HashSet::new();
    let mut server_ids = HashSet::new();
    let mut subscription_ids = HashSet::new();
    let mut server_group = HashMap::new();
    let mut subscription_count = 0usize;
    let mut server_count = 0usize;
    for group in &mut plan.groups {
        if group.name.trim().is_empty() || !group_ids.insert(group.id) {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "configuration backup contains an empty or duplicate group",
            ));
        }
        match (group.kind, group.subscription.as_ref()) {
            (GroupKind::Zapret, _) => {
                // Fail closed rather than silently dropping a zapret group from a backup: the
                // catalog and its assets are not part of `ConfigBackupV1` yet, so restoring one
                // would lose data without saying so.
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "configuration backups do not carry zapret groups yet",
                ));
            }
            (GroupKind::Subscription, Some(subscription)) => {
                let source_type = subscription.source_type.trim();
                if subscription.url.trim().is_empty()
                    || !matches!(source_type, "auto" | "file" | "http")
                    || !subscription_ids.insert(subscription.id)
                {
                    return Err(PublicError::new(
                        ErrorCode::InvalidArgument,
                        "configuration backup contains an invalid subscription",
                    ));
                }
                subscription_count = subscription_count.saturating_add(1);
            }
            (GroupKind::Subscription, None) => {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "subscription group is missing subscription settings",
                ));
            }
            (GroupKind::Manual, Some(_)) => {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "manual group cannot carry subscription settings",
                ));
            }
            (GroupKind::Manual, None) => {}
        }
        let mut dedupe_keys = HashSet::new();
        for server in &mut group.servers {
            if !server_ids.insert(server.summary.id)
                || server.dedupe_key.trim().is_empty()
                || !dedupe_keys.insert(server.dedupe_key.clone())
            {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "configuration backup contains duplicate or invalid servers",
                ));
            }
            server.summary.group_id = group.id;
            server_group.insert(server.summary.id, group.id);
            server_count = server_count.saturating_add(1);
        }
    }
    if !group_ids.contains(&plan.current_group_id) {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "configuration backup current group does not exist",
        ));
    }

    let mut profile_ids = HashSet::new();
    let mut rule_ids = HashSet::new();
    let mut active_profile_id = None;
    let mut rule_count = 0usize;
    for restored in &mut plan.profiles {
        let profile = &restored.profile;
        if profile.name.trim().is_empty() || !profile_ids.insert(profile.id) {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "configuration backup contains an empty or duplicate profile",
            ));
        }
        if profile.active && active_profile_id.replace(profile.id).is_some() {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "configuration backup contains more than one active profile",
            ));
        }
        if let Some(group_id) = profile.selected_group_id
            && !group_ids.contains(&group_id)
        {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "profile selection references a missing group",
            ));
        }
        if let Some(server_id) = profile.selected_server_id {
            let Some(group_id) = server_group.get(&server_id).copied() else {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "profile selection references a missing server",
                ));
            };
            if profile.selected_group_id != Some(group_id) {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "profile server selection belongs to a different group",
                ));
            }
        }
        // A backup written before the shuffle model carries rules with no target (and old rules
        // with an action instead). They cannot be expressed here, so they are dropped without
        // failing the whole restore (`ADR-0247`) — the profiles and their inbound sets still load.
        restored
            .rules
            .retain(|rule| !rule.value.trim().is_empty() && rule.target_port != 0);
        for rule in &mut restored.rules {
            if !rule_ids.insert(rule.id) {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "configuration backup contains a duplicate split rule",
                ));
            }
            rule.profile_id = profile.id;
            rule_count = rule_count.saturating_add(1);
        }
    }
    let Some(active_profile_id) = active_profile_id else {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "configuration backup must contain one active profile",
        ));
    };

    let tx = conn.transaction().map_err(db_error)?;
    tx.execute("DELETE FROM split_rules", [])
        .map_err(db_error)?;
    tx.execute("DELETE FROM profiles", []).map_err(db_error)?;
    tx.execute("DELETE FROM servers", []).map_err(db_error)?;
    tx.execute("DELETE FROM subscriptions", [])
        .map_err(db_error)?;
    tx.execute("DELETE FROM groups", []).map_err(db_error)?;
    let now = now_ms();

    for (index, group) in plan.groups.iter().enumerate() {
        let sort_order = i64::try_from(index).unwrap_or(i64::MAX).saturating_mul(10);
        tx.execute(
            "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at,sort_order) VALUES(?1,?2,?3,1,0,0,?4,?4,?5)",
            params![
                group.id.to_string(),
                group.name.trim(),
                group_kind_to_db(group.kind),
                now,
                sort_order
            ],
        )
        .map_err(db_error)?;
        if let Some(subscription) = &group.subscription {
            tx.execute(
                "INSERT INTO subscriptions(id,group_id,url,source_type,enabled,user_agent,source_rev,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,1,?7,?7)",
                params![
                    subscription.id.to_string(),
                    group.id.to_string(),
                    subscription.url.trim(),
                    subscription.source_type.trim(),
                    i64::from(subscription.enabled),
                    subscription.user_agent.as_deref(),
                    now
                ],
            )
            .map_err(db_error)?;
        }
        for server in &group.servers {
            if insert_server(&tx, server)? != 1 {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "configuration backup server could not be restored uniquely",
                ));
            }
        }
    }

    for restored in &plan.profiles {
        let profile = &restored.profile;
        tx.execute(
            "INSERT INTO profiles(id,name,selected_group_id,selected_server_id,active,ports,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?7)",
            params![
                profile.id.to_string(),
                profile.name.trim(),
                profile.selected_group_id.map(|id| id.to_string()),
                profile.selected_server_id.map(|id| id.to_string()),
                i64::from(profile.active),
                ports_to_db(&profile.ports),
                now
            ],
        )
        .map_err(db_error)?;
        for rule in &restored.rules {
            tx.execute(
                "INSERT INTO split_rules(id,profile_id,value,negate,enabled,sort_order,target_port,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
                params![
                    rule.id.to_string(),
                    profile.id.to_string(),
                    rule.value.trim(),
                    i64::from(rule.negate),
                    i64::from(rule.enabled),
                    rule.sort_order,
                    i64::from(rule.target_port),
                    now
                ],
            )
            .map_err(db_error)?;
        }
    }
    tx.execute(
        "UPDATE app_state SET current_group_id=?1,current_profile_id=?2,updated_at=?3 WHERE id=1",
        params![
            plan.current_group_id.to_string(),
            active_profile_id.to_string(),
            now
        ],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;

    Ok(ConfigRestoreResult {
        groups: plan.groups.len(),
        servers: server_count,
        subscriptions: subscription_count,
        profiles: plan.profiles.len(),
        rules: rule_count,
    })
}

fn apply_source_import(
    conn: &mut Connection,
    source_name: String,
    source_url: String,
    source_type: String,
    mut servers: Vec<StoredServer>,
) -> Result<SourceImportApplyResult, PublicError> {
    let name = source_name.trim();
    let url = source_url.trim();
    if name.is_empty() || url.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "source import requires a name and URL",
        ));
    }
    let source_type = match source_type.trim() {
        "file" => "file",
        "http" => "http",
        _ => "auto",
    };
    let tx = conn.transaction().map_err(db_error)?;
    let existing: Option<(String, i64)> = tx
        .query_row(
            "SELECT g.id,g.revision FROM groups g JOIN subscriptions s ON s.group_id=g.id WHERE lower(trim(g.name))=lower(trim(?1)) AND trim(s.url)=trim(?2) ORDER BY g.created_at,g.id LIMIT 1",
            params![name, url],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(db_error)?;
    let now = now_ms();
    let (group_id, mut revision, group_created) = if let Some((id, revision)) = existing {
        let group_id = GroupId::from_str(&id).map_err(|_| {
            PublicError::new(
                ErrorCode::DatabaseError,
                "invalid group id in source import",
            )
        })?;
        tx.execute(
            "UPDATE subscriptions SET source_type=?1,enabled=1,updated_at=?2 WHERE group_id=?3",
            params![source_type, now, group_id.to_string()],
        )
        .map_err(db_error)?;
        (group_id, u64::try_from(revision).unwrap_or_default(), false)
    } else {
        let group_id = GroupId::new();
        let next_sort: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(sort_order), -10) + 10 FROM groups",
                [],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        tx.execute(
            "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at,sort_order) VALUES(?1,?2,'subscription',1,0,0,?3,?3,?4)",
            params![group_id.to_string(), name, now, next_sort],
        )
        .map_err(db_error)?;
        tx.execute(
            "INSERT INTO subscriptions(id,group_id,url,source_type,enabled,source_rev,created_at,updated_at) VALUES(?1,?2,?3,?4,1,1,?5,?5)",
            params![SubscriptionId::new().to_string(), group_id.to_string(), url, source_type, now],
        )
        .map_err(db_error)?;
        (group_id, 1, true)
    };

    let existing = existing_rows_for_group(&tx, group_id)?;
    let base_order: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM servers WHERE group_id=?1",
            [group_id.to_string()],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    let mut inserted = 0usize;
    let mut duplicates = 0usize;
    let mut changed = false;
    let mut seen = HashSet::new();
    for server in &mut servers {
        server.summary.group_id = group_id;
        if !seen.insert(server.dedupe_key.clone()) {
            duplicates = duplicates.saturating_add(1);
            continue;
        }
        if let Some(old) = existing.get(&server.dedupe_key) {
            server.summary.id = old.id;
            server.summary.sort_order = old.sort_order;
            preserve_observed_server_state(server, old);
            update_existing_server(&tx, server)?;
            duplicates = duplicates.saturating_add(1);
            changed = true;
        } else {
            server.summary.sort_order =
                base_order.saturating_add(i64::try_from(inserted).unwrap_or(i64::MAX));
            let count = insert_server(&tx, server)?;
            if count == 1 {
                inserted = inserted.saturating_add(1);
                changed = true;
            } else {
                duplicates = duplicates.saturating_add(1);
            }
        }
    }
    if changed {
        tx.execute(
            "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
            params![now, group_id.to_string()],
        )
        .map_err(db_error)?;
        revision = revision.saturating_add(1);
    }
    tx.commit().map_err(db_error)?;
    Ok(SourceImportApplyResult {
        group_id,
        group_created,
        inserted,
        duplicates,
        revision,
    })
}

#[derive(Debug, Clone)]
struct ExistingRow {
    id: ServerId,
    sort_order: i64,
    test_status: TestStatus,
    latency_ms: Option<u32>,
    speed_down_mbps: Option<f32>,
    speed_up_mbps: Option<f32>,
    traffic_up_total: u64,
    traffic_down_total: u64,
    geo_country_code: Option<String>,
    geo_city: Option<String>,
}

fn existing_rows_for_group(
    tx: &Transaction<'_>,
    group_id: GroupId,
) -> Result<HashMap<String, ExistingRow>, PublicError> {
    let mut existing = HashMap::<String, ExistingRow>::new();
    let mut stmt = tx.prepare("SELECT dedupe_key,id,sort_order,test_status,latency_ms,speed_down_mbps,speed_up_mbps,traffic_up_total,traffic_down_total,geo_country_code,geo_city FROM servers WHERE group_id=?1").map_err(db_error)?;
    let rows = stmt
        .query_map([group_id.to_string()], |row| {
            let key: String = row.get(0)?;
            let latency: Option<i64> = row.get(4)?;
            Ok((
                key,
                ExistingRow {
                    id: parse_id(row.get::<_, String>(1)?)?,
                    sort_order: row.get(2)?,
                    test_status: test_status_from_db(&row.get::<_, String>(3)?)?,
                    latency_ms: latency.and_then(|v| u32::try_from(v).ok()),
                    speed_down_mbps: row.get(5)?,
                    speed_up_mbps: row.get(6)?,
                    traffic_up_total: u64::try_from(row.get::<_, i64>(7)?).unwrap_or_default(),
                    traffic_down_total: u64::try_from(row.get::<_, i64>(8)?).unwrap_or_default(),
                    geo_country_code: row.get(9)?,
                    geo_city: row.get(10)?,
                },
            ))
        })
        .map_err(db_error)?;
    for row in rows {
        let (key, value) = row.map_err(db_error)?;
        existing.insert(key, value);
    }
    Ok(existing)
}

fn preserve_observed_server_state(server: &mut StoredServer, old: &ExistingRow) {
    server.summary.test_status = old.test_status;
    server.summary.latency_ms = old.latency_ms;
    server.summary.speed_down_mbps = old.speed_down_mbps;
    server.summary.speed_up_mbps = old.speed_up_mbps;
    server.summary.traffic_up_total = old.traffic_up_total;
    server.summary.traffic_down_total = old.traffic_down_total;
    server.summary.geo_country_code = old.geo_country_code.clone().map(Into::into);
    server.summary.geo_city = old.geo_city.clone().map(Into::into);
}

fn replace_subscription(
    conn: &mut Connection,
    group_id: GroupId,
    expected_source_rev: u64,
    mut servers: Vec<StoredServer>,
    etag: Option<String>,
    last_modified: Option<String>,
) -> Result<SubscriptionReplaceResult, PublicError> {
    let tx = conn.transaction().map_err(db_error)?;
    let source_rev: Option<i64> = tx
        .query_row(
            "SELECT source_rev FROM subscriptions WHERE group_id=?1",
            [group_id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let source_rev = source_rev
        .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "subscription not found"))?;
    if u64::try_from(source_rev).unwrap_or_default() != expected_source_rev {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "subscription source changed during refresh",
        ));
    }

    let existing = existing_rows_for_group(&tx, group_id)?;

    let mut kept_ids = HashSet::new();
    let mut inserted = 0usize;
    let mut updated = 0usize;
    for server in &mut servers {
        if let Some(old) = existing.get(&server.dedupe_key) {
            server.summary.id = old.id;
            preserve_observed_server_state(server, old);
            server.summary.update_rev = server.summary.update_rev.saturating_add(1);
            update_existing_server(&tx, server)?;
            kept_ids.insert(old.id);
            updated += 1;
        } else {
            insert_server(&tx, server)?;
            kept_ids.insert(server.summary.id);
            inserted += 1;
        }
    }

    let removed = existing
        .values()
        .filter(|row| !kept_ids.contains(&row.id))
        .count();
    if !existing.is_empty() {
        let keys: HashSet<&str> = servers
            .iter()
            .map(|server| server.dedupe_key.as_str())
            .collect();
        let mut stmt = tx
            .prepare("SELECT id,dedupe_key FROM servers WHERE group_id=?1")
            .map_err(db_error)?;
        let rows = stmt
            .query_map([group_id.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(db_error)?;
        let mut remove_ids = Vec::new();
        for row in rows {
            let (id, key) = row.map_err(db_error)?;
            if !keys.contains(key.as_str()) {
                remove_ids.push(id);
            }
        }
        drop(stmt);
        for id in remove_ids {
            tx.execute("DELETE FROM servers WHERE id=?1", [id])
                .map_err(db_error)?;
        }
    }

    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now_ms(), group_id.to_string()],
    )
    .map_err(db_error)?;
    // `0032`: the number the refresh *offered*, after the importer's deduplication and rejection.
    // It is recorded in the same transaction as the rows themselves, so the denominator can never
    // describe a different refresh than the surviving count beside it.
    let valid = i64::try_from(servers.len()).unwrap_or(i64::MAX);
    tx.execute("UPDATE subscriptions SET etag=?1,last_modified=?2,last_update_at=?3,last_error=NULL,valid_count=?4,updated_at=?3 WHERE group_id=?5", params![etag,last_modified,now_ms(),valid,group_id.to_string()]).map_err(db_error)?;
    let revision: i64 = tx
        .query_row(
            "SELECT revision FROM groups WHERE id=?1",
            [group_id.to_string()],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(SubscriptionReplaceResult {
        inserted,
        updated,
        removed,
        revision: u64::try_from(revision).unwrap_or_default(),
    })
}

fn update_existing_server(tx: &Transaction<'_>, server: &StoredServer) -> Result<(), PublicError> {
    let spec_json = serde_json::to_string(&server.spec).map_err(|err| {
        PublicError::new(ErrorCode::Internal, "could not serialize server spec")
            .detail(err.to_string())
    })?;
    let meta_json = compatibility_json(&server.compatibility)?;
    tx.execute(
        "UPDATE servers SET protocol=?1,runtime_backend=?2,address=?3,port=?4,name=?5,geo_country_code=?6,geo_city=?7,sort_order=?8,test_status=?9,latency_ms=?10,speed_down_mbps=?11,speed_up_mbps=?12,traffic_up_total=?13,traffic_down_total=?14,search_key=?15,update_rev=update_rev+1,spec_schema_version=1,spec_json=?16,canonical_uri=?17,source_meta_json=?18,unencrypted=?19,updated_at=?20 WHERE id=?21",
        params![protocol_to_db(server.summary.protocol),backend_to_db(server.summary.required_backend),server.summary.address.as_ref(),i64::from(server.summary.port),server.summary.name.as_ref(),server.summary.geo_country_code.as_deref(),server.summary.geo_city.as_deref(),server.summary.sort_order,test_status_to_db(server.summary.test_status),server.summary.latency_ms.map(i64::from),server.summary.speed_down_mbps,server.summary.speed_up_mbps,i64::try_from(server.summary.traffic_up_total).unwrap_or(i64::MAX),i64::try_from(server.summary.traffic_down_total).unwrap_or(i64::MAX),server.summary.search_key.as_ref(),spec_json,server.canonical_uri,meta_json,i64::from(server.summary.unencrypted),now_ms(),server.summary.id.to_string()],
    ).map_err(db_error)?;
    Ok(())
}

fn update_server(
    conn: &mut Connection,
    group_id: GroupId,
    server: StoredServer,
    expected_revision: u64,
) -> Result<u64, PublicError> {
    check_revision(conn, group_id, expected_revision)?;
    if server.summary.group_id != group_id {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "server group does not match update target",
        ));
    }
    let current_group: Option<String> = conn
        .query_row(
            "SELECT group_id FROM servers WHERE id=?1",
            [server.summary.id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let Some(current_group) = current_group else {
        return Err(PublicError::new(ErrorCode::NotFound, "server not found"));
    };
    if current_group != group_id.to_string() {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "server belongs to a different group",
        ));
    }
    let duplicate: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM servers WHERE group_id=?1 AND dedupe_key=?2 AND id<>?3)",
            params![
                group_id.to_string(),
                server.dedupe_key.as_str(),
                server.summary.id.to_string()
            ],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if duplicate {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "another server in this group has the same canonical identity",
        ));
    }
    let tx = conn.transaction().map_err(db_error)?;
    update_existing_server(&tx, &server)?;
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now_ms(), group_id.to_string()],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(expected_revision.saturating_add(1))
}

fn delete_server(
    conn: &mut Connection,
    group_id: GroupId,
    server_id: ServerId,
    expected_revision: u64,
) -> Result<u64, PublicError> {
    check_revision(conn, group_id, expected_revision)?;
    let tx = conn.transaction().map_err(db_error)?;
    let server_key = server_id.to_string();
    let group_key = group_id.to_string();
    let deleted_order: i64 = tx
        .query_row(
            "SELECT sort_order FROM servers WHERE id=?1 AND group_id=?2",
            params![&server_key, &group_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?
        .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "server not found"))?;

    // Selection repair is part of the same transaction as deletion. Prefer the row that moves
    // into the deleted projected position, otherwise the previous row. This keeps profile
    // selection deterministic and avoids relying on the FK ON DELETE SET NULL side effect.
    let next: Option<String> = tx.query_row(
        "SELECT id FROM servers WHERE group_id=?1 AND id<>?2 AND (sort_order>?3 OR (sort_order=?3 AND id>?2)) ORDER BY sort_order,id LIMIT 1",
        params![&group_key, &server_key, deleted_order],
        |row| row.get(0),
    ).optional().map_err(db_error)?;
    let replacement = match next {
        Some(id) => Some(id),
        None => tx.query_row(
            "SELECT id FROM servers WHERE group_id=?1 AND id<>?2 AND (sort_order<?3 OR (sort_order=?3 AND id<?2)) ORDER BY sort_order DESC,id DESC LIMIT 1",
            params![&group_key, &server_key, deleted_order],
            |row| row.get(0),
        ).optional().map_err(db_error)?,
    };
    tx.execute(
        "UPDATE profiles SET selected_group_id=?1,selected_server_id=?2,updated_at=?3 WHERE selected_server_id=?4",
        params![&group_key, replacement.as_deref(), now_ms(), &server_key],
    ).map_err(db_error)?;

    let changed = tx
        .execute(
            "DELETE FROM servers WHERE id=?1 AND group_id=?2",
            params![&server_key, &group_key],
        )
        .map_err(db_error)?;
    if changed == 0 {
        return Err(PublicError::new(ErrorCode::NotFound, "server not found"));
    }
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now_ms(), &group_key],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(expected_revision.saturating_add(1))
}

fn set_current_group(conn: &Connection, group_id: GroupId) -> Result<(), PublicError> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM groups WHERE id=?1)",
            [group_id.to_string()],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if !exists {
        return Err(PublicError::new(ErrorCode::NotFound, "group not found"));
    }
    conn.execute(
        "UPDATE app_state SET current_group_id=?1,updated_at=?2 WHERE id=1",
        params![group_id.to_string(), now_ms()],
    )
    .map_err(db_error)?;
    // `0032`: the group remembers that it was looked at, which is what the "tested and not read"
    // mark is measured against. The write is **coarse on purpose**: flipping through groups with
    // `[`/`]` is a burst of small reads, and a timestamp that lags by at most half a minute keeps the
    // mark honest without turning every keystroke into a disk write. A group whose stored value is
    // already fresh is left alone, and so is one whose timestamps cannot be compared.
    let opened = now_ms();
    conn.execute(
        "UPDATE groups SET last_opened_at=?2          WHERE id=?1 AND (last_opened_at IS NULL OR last_opened_at < ?3)",
        params![group_id.to_string(), opened, opened.saturating_sub(30_000)],
    )
    .map_err(db_error)?;
    Ok(())
}

fn current_group(conn: &Connection) -> Result<Option<GroupId>, PublicError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT current_group_id FROM app_state WHERE id=1",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    raw.map(|s| {
        s.parse().map_err(|err: uuid::Error| {
            PublicError::new(ErrorCode::DatabaseError, "invalid current group id")
                .detail(err.to_string())
        })
    })
    .transpose()
}

fn row_profile(row: &Row<'_>) -> rusqlite::Result<Profile> {
    let ports_text: String = row.get(5)?;
    Ok(Profile {
        id: parse_id(row.get::<_, String>(0)?)?,
        name: row.get(1)?,
        selected_group_id: row.get::<_, Option<String>>(2)?.map(parse_id).transpose()?,
        selected_server_id: row.get::<_, Option<String>>(3)?.map(parse_id).transpose()?,
        ports: ports_from_db(&ports_text),
        active: row.get::<_, i64>(4)? != 0,
    })
}

const PROFILE_SELECT: &str =
    "SELECT id,name,selected_group_id,selected_server_id,active,ports FROM profiles";

fn list_profiles(conn: &Connection) -> Result<Vec<Profile>, PublicError> {
    // Creation order, and **only** creation order (`ADR-0247`). It used to put the active row first,
    // so selecting a router moved it under the cursor and the list read as if it had shuffled itself.
    // The active row is marked, not moved: a list the user learned the positions of must not
    // rearrange itself because they pressed Enter.
    let mut stmt = conn
        .prepare(&format!("{PROFILE_SELECT} ORDER BY created_at,id"))
        .map_err(db_error)?;
    let rows = stmt.query_map([], row_profile).map_err(db_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_error)
}

fn active_profile(conn: &Connection) -> Result<Option<Profile>, PublicError> {
    conn.query_row(
        &format!("{PROFILE_SELECT} WHERE active=1 LIMIT 1"),
        [],
        row_profile,
    )
    .optional()
    .map_err(db_error)
}

/// Whether the active router is parked (`ADR-0247`).
fn routing_off(conn: &Connection) -> Result<bool, PublicError> {
    let value: Option<i64> = conn
        .query_row("SELECT routing_off FROM app_state WHERE id=1", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(db_error)?;
    Ok(value.is_some_and(|value| value != 0))
}

/// Park or unpark the active router (`ADR-0247`).
///
/// The `active` flag and the port set are deliberately untouched: parking is what the list's `Off`
/// row says, and it must be reversible by one Enter on the router without re-assigning its ports.
/// The selection memory on the row is untouched for the same reason — it belongs to the channels,
/// not to the rules.
fn set_routing_off(conn: &Connection, off: bool) -> Result<(), PublicError> {
    let changed = conn
        .execute(
            "UPDATE app_state SET routing_off=?1,updated_at=?2 WHERE id=1",
            params![i64::from(off), now_ms()],
        )
        .map_err(db_error)?;
    if changed == 0 {
        return Err(PublicError::new(
            ErrorCode::DatabaseError,
            "application state is missing",
        ));
    }
    Ok(())
}

fn save_selection(
    conn: &Connection,
    profile_id: ProfileId,
    group_id: GroupId,
    server_id: ServerId,
) -> Result<(), PublicError> {
    let valid: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM servers WHERE id=?1 AND group_id=?2)",
            params![server_id.to_string(), group_id.to_string()],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if !valid {
        return Err(PublicError::new(
            ErrorCode::NotFound,
            "server no longer exists in this group",
        ));
    }
    let changed = conn.execute("UPDATE profiles SET selected_group_id=?1,selected_server_id=?2,updated_at=?3 WHERE id=?4", params![group_id.to_string(),server_id.to_string(),now_ms(),profile_id.to_string()]).map_err(db_error)?;
    if changed == 0 {
        return Err(PublicError::new(ErrorCode::NotFound, "profile not found"));
    }
    Ok(())
}

fn set_active_profile(
    conn: &mut Connection,
    profile_id: ProfileId,
) -> Result<Profile, PublicError> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE id=?1)",
            [profile_id.to_string()],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if !exists {
        return Err(PublicError::new(ErrorCode::NotFound, "profile not found"));
    }
    let tx = conn.transaction().map_err(db_error)?;
    tx.execute(
        "UPDATE profiles SET active=0,updated_at=?1 WHERE active=1",
        [now_ms()],
    )
    .map_err(db_error)?;
    tx.execute(
        "UPDATE profiles SET active=1,updated_at=?1 WHERE id=?2",
        params![now_ms(), profile_id.to_string()],
    )
    .map_err(db_error)?;
    tx.execute(
        "UPDATE app_state SET current_profile_id=?1,routing_off=0,updated_at=?2 WHERE id=1",
        params![profile_id.to_string(), now_ms()],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    active_profile(conn)?.ok_or_else(|| {
        PublicError::new(
            ErrorCode::DatabaseError,
            "active profile update did not persist",
        )
    })
}

fn profile_by_id(conn: &Connection, profile_id: ProfileId) -> Result<Profile, PublicError> {
    conn.query_row(
        &format!("{PROFILE_SELECT} WHERE id=?1"),
        [profile_id.to_string()],
        row_profile,
    )
    .optional()
    .map_err(db_error)?
    .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "profile not found"))
}

fn create_profile(
    conn: &Connection,
    name: String,
    ports: Vec<u16>,
) -> Result<Profile, PublicError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "router name is empty",
        ));
    }
    let id = ProfileId::new();
    let now = now_ms();
    conn.execute(
        "INSERT INTO profiles(id,name,selected_group_id,selected_server_id,active,ports,created_at,updated_at) VALUES(?1,?2,NULL,NULL,0,?3,?4,?4)",
        params![id.to_string(), name, ports_to_db(&ports), now],
    )
    .map_err(db_error)?;
    profile_by_id(conn, id)
}

fn update_profile(
    conn: &Connection,
    profile_id: ProfileId,
    name: String,
    ports: Vec<u16>,
) -> Result<Profile, PublicError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "router name is empty",
        ));
    }
    let changed = conn
        .execute(
            "UPDATE profiles SET name=?1,ports=?2,updated_at=?3 WHERE id=?4",
            params![name, ports_to_db(&ports), now_ms(), profile_id.to_string()],
        )
        .map_err(db_error)?;
    if changed == 0 {
        return Err(PublicError::new(ErrorCode::NotFound, "profile not found"));
    }
    profile_by_id(conn, profile_id)
}

fn delete_profile(conn: &Connection, profile_id: ProfileId) -> Result<(), PublicError> {
    let profile = profile_by_id(conn, profile_id)?;
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM profiles", [], |row| row.get(0))
        .map_err(db_error)?;
    if count <= 1 {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "last profile cannot be deleted",
        ));
    }
    if profile.active {
        // A parked active row is memory, not the plan (`ADR-0247`): routing is off, so deleting it
        // changes nothing on the wire. Unparked, it is the row the engines read and the workspace
        // refuses to pull it from under them. Either way there must be an active row afterwards, so
        // the successor takes over in the same transaction and the parked flag is untouched.
        if !routing_off(conn)? {
            return Err(PublicError::new(
                ErrorCode::Conflict,
                "active profile cannot be deleted",
            ));
        }
        let now = now_ms();
        let tx = conn.unchecked_transaction().map_err(db_error)?;
        tx.execute(
            "UPDATE profiles SET active=0,updated_at=?1 WHERE id=?2",
            params![now, profile_id.to_string()],
        )
        .map_err(db_error)?;
        tx.execute(
            "UPDATE profiles SET active=1,updated_at=?1 WHERE id = (\
             SELECT id FROM profiles WHERE id<>?2 ORDER BY created_at,id LIMIT 1)",
            params![now, profile_id.to_string()],
        )
        .map_err(db_error)?;
        tx.execute("DELETE FROM profiles WHERE id=?1", [profile_id.to_string()])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        return Ok(());
    }
    conn.execute("DELETE FROM profiles WHERE id=?1", [profile_id.to_string()])
        .map_err(db_error)?;
    Ok(())
}

fn replace_split_rules(
    conn: &mut Connection,
    profile_id: ProfileId,
    mut rules: Vec<SplitRule>,
) -> Result<Vec<SplitRule>, PublicError> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE id=?1)",
            [profile_id.to_string()],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if !exists {
        return Err(PublicError::new(ErrorCode::NotFound, "profile not found"));
    }
    let tx = conn.transaction().map_err(db_error)?;
    tx.execute(
        "DELETE FROM split_rules WHERE profile_id=?1",
        [profile_id.to_string()],
    )
    .map_err(db_error)?;
    let now = now_ms();
    for (index, rule) in rules.iter_mut().enumerate() {
        let value = rule.value.trim();
        // A rule with no pattern or no destination is not a shuffle. The window cannot produce one;
        // a legacy backup can, and it is dropped rather than stored as a rule that can never fire
        // (`ADR-0247`).
        if value.is_empty() || rule.target_port == 0 {
            continue;
        }
        rule.profile_id = profile_id;
        if rule.sort_order == 0 {
            rule.sort_order = i64::try_from(index).unwrap_or(i64::MAX).saturating_mul(10);
        }
        tx.execute(
            "INSERT INTO split_rules(id,profile_id,value,negate,enabled,sort_order,target_port,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
            params![
                rule.id.to_string(),
                profile_id.to_string(),
                value,
                i64::from(rule.negate),
                i64::from(rule.enabled),
                rule.sort_order,
                i64::from(rule.target_port),
                now
            ],
        )
        .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)?;
    list_split_rules(conn, profile_id)
}

fn list_split_rules(
    conn: &Connection,
    profile_id: ProfileId,
) -> Result<Vec<SplitRule>, PublicError> {
    let mut stmt = conn.prepare("SELECT id,profile_id,value,negate,enabled,sort_order,target_port FROM split_rules WHERE profile_id=?1 ORDER BY sort_order,id").map_err(db_error)?;
    let rows = stmt
        .query_map([profile_id.to_string()], |row| {
            Ok(SplitRule {
                id: parse_id::<RuleId>(row.get::<_, String>(0)?)?,
                profile_id: parse_id::<ProfileId>(row.get::<_, String>(1)?)?,
                value: row.get(2)?,
                negate: row.get::<_, i64>(3)? != 0,
                enabled: row.get::<_, i64>(4)? != 0,
                sort_order: row.get(5)?,
                target_port: u16::try_from(row.get::<_, i64>(6)?)
                    .map_err(|_| invalid_db("split rule target port is out of range"))?,
            })
        })
        .map_err(db_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_error)
}

fn reorder_servers(
    conn: &mut Connection,
    group_id: GroupId,
    ordered_ids: Vec<ServerId>,
    expected_revision: u64,
) -> Result<u64, PublicError> {
    check_revision(conn, group_id, expected_revision)?;
    let mut existing = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT id FROM servers WHERE group_id=?1 ORDER BY sort_order,id")
            .map_err(db_error)?;
        let rows = stmt
            .query_map([group_id.to_string()], |row| row.get::<_, String>(0))
            .map_err(db_error)?;
        for row in rows {
            existing.push(row.map_err(db_error)?);
        }
    }
    if existing.len() != ordered_ids.len() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "reorder must contain every server exactly once",
        ));
    }
    let existing_set = existing.into_iter().collect::<HashSet<_>>();
    let ordered_set = ordered_ids
        .iter()
        .map(ToString::to_string)
        .collect::<HashSet<_>>();
    if existing_set != ordered_set || ordered_set.len() != ordered_ids.len() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "reorder contains missing or duplicate server IDs",
        ));
    }
    let tx = conn.transaction().map_err(db_error)?;
    for (index, id) in ordered_ids.iter().enumerate() {
        tx.execute(
            "UPDATE servers SET sort_order=?1,updated_at=?2 WHERE id=?3 AND group_id=?4",
            params![
                i64::try_from(index).unwrap_or(i64::MAX),
                now_ms(),
                id.to_string(),
                group_id.to_string()
            ],
        )
        .map_err(db_error)?;
    }
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now_ms(), group_id.to_string()],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(expected_revision.saturating_add(1))
}

fn dedupe_group(
    conn: &mut Connection,
    group_id: GroupId,
    expected_revision: u64,
) -> Result<(usize, u64), PublicError> {
    check_revision(conn, group_id, expected_revision)?;
    let mut groups: HashMap<String, Vec<(String, i64, i64)>> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT id,dedupe_key,sort_order,created_at FROM servers WHERE group_id=?1 ORDER BY sort_order,created_at,id").map_err(db_error)?;
        let rows = stmt
            .query_map([group_id.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
            .map_err(db_error)?;
        for row in rows {
            let (id, key, order, created) = row.map_err(db_error)?;
            groups.entry(key).or_default().push((id, order, created));
        }
    }
    let mut losers = Vec::new();
    for rows in groups.values_mut() {
        if rows.len() <= 1 {
            continue;
        }
        rows.sort_by_key(|(_, order, created)| (*order, *created));
        losers.extend(rows.iter().skip(1).map(|(id, _, _)| id.clone()));
    }
    if losers.is_empty() {
        return Ok((0, expected_revision));
    }
    let tx = conn.transaction().map_err(db_error)?;
    for id in &losers {
        tx.execute(
            "DELETE FROM servers WHERE id=?1 AND group_id=?2",
            params![id, group_id.to_string()],
        )
        .map_err(db_error)?;
    }
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now_ms(), group_id.to_string()],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok((losers.len(), expected_revision.saturating_add(1)))
}

fn drop_unavailable(
    conn: &mut Connection,
    group_id: GroupId,
    expected_revision: u64,
) -> Result<(usize, u64), PublicError> {
    check_revision(conn, group_id, expected_revision)?;
    let tx = conn.transaction().map_err(db_error)?;
    let changed = tx
        .execute(
            "DELETE FROM servers WHERE group_id=?1 AND test_status='unavailable'",
            [group_id.to_string()],
        )
        .map_err(db_error)?;
    let revision = if changed > 0 {
        tx.execute(
            "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
            params![now_ms(), group_id.to_string()],
        )
        .map_err(db_error)?;
        expected_revision.saturating_add(1)
    } else {
        expected_revision
    };
    tx.commit().map_err(db_error)?;
    Ok((changed, revision))
}

fn load_runtime_state(conn: &Connection) -> Result<RuntimePersistedState, PublicError> {
    let (generation, desired_json, last_error): (i64, String, Option<String>) = conn
        .query_row(
            "SELECT desired_generation,desired_json,last_apply_error FROM runtime_state WHERE id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(db_error)?;
    let desired = if desired_json == "null" {
        None
    } else {
        Some(serde_json::from_str(&desired_json).map_err(|err| {
            PublicError::new(ErrorCode::DatabaseError, "invalid persisted runtime state")
                .detail(err.to_string())
        })?)
    };
    Ok(RuntimePersistedState {
        generation: u64::try_from(generation).unwrap_or_default(),
        desired,
        last_apply_error: last_error,
    })
}

fn save_runtime_desired(
    conn: &Connection,
    desired: &DesiredRuntime,
    last_error: Option<&str>,
) -> Result<(), PublicError> {
    let json = serde_json::to_string(desired).map_err(|err| {
        PublicError::new(
            ErrorCode::Internal,
            "could not serialize runtime desired state",
        )
        .detail(err.to_string())
    })?;
    conn.execute("UPDATE runtime_state SET desired_generation=?1,desired_json=?2,last_apply_error=?3,updated_at=?4 WHERE id=1", params![i64::try_from(desired.generation).unwrap_or(i64::MAX),json,last_error,now_ms()]).map_err(db_error)?;
    Ok(())
}

fn clear_runtime_desired(conn: &Connection, generation: u64) -> Result<(), PublicError> {
    conn.execute(
        "UPDATE runtime_state SET desired_generation=?1,desired_json='null',last_apply_error=NULL,updated_at=?2 WHERE id=1",
        params![i64::try_from(generation).unwrap_or(i64::MAX), now_ms()],
    ).map_err(db_error)?;
    Ok(())
}

/// Clear an `error` that this build wrote for a row it simply refuses to probe.
///
/// Before `ADR-0244`, a sweep painted `RuntimeCompatibility::Unsupported` as a node failure. The
/// cause is fixed, but the marks it already wrote would otherwise be permanent: no sweep will ever
/// probe such a row again, so nothing would overwrite them. This clears **only** `error`, so a real
/// verdict is never erased, and it deliberately leaves `last_test_at` alone — no test ran, and the
/// group-row mark must not claim one did.
fn clear_stale_error(conn: &Connection, server_id: ServerId) -> Result<u64, PublicError> {
    conn.execute(
        "UPDATE servers SET test_status=?1, update_rev=update_rev+1, updated_at=?2 \
         WHERE id=?3 AND test_status='error'",
        params![
            test_status_to_db(TestStatus::Unknown),
            now_ms(),
            server_id.to_string()
        ],
    )
    .map_err(db_error)?;
    let rev: i64 = conn
        .query_row(
            "SELECT update_rev FROM servers WHERE id=?1",
            [server_id.to_string()],
            |row| row.get(0),
        )
        .map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => {
                PublicError::new(ErrorCode::NotFound, "server not found")
            }
            other => db_error(other),
        })?;
    Ok(u64::try_from(rev).unwrap_or_default())
}

fn patch_latency(
    conn: &Connection,
    server_id: ServerId,
    status: TestStatus,
    latency_ms: Option<u32>,
    measured_via_chain: Option<bool>,
) -> Result<u64, PublicError> {
    // `measured_via_chain` is tri-state on purpose (`ADR-0133`, `neko-domain::ServerPatch`): `NULL`
    // means this write is not a measurement — a `Running` status, or a cancelled probe restoring the
    // previous verdict — and must not erase the mark a real measurement left. The same `CASE WHEN ?
    // IS NULL` shape `patch_speed` already uses for `latency_ms`.
    let at = now_ms();
    let changed = conn.execute("UPDATE servers SET test_status=?1,latency_ms=?2,last_test_at=?3,update_rev=update_rev+1,updated_at=?3,measured_via_chain=CASE WHEN ?5 IS NULL THEN measured_via_chain ELSE ?5 END WHERE id=?4", params![test_status_to_db(status),latency_ms.map(i64::from),at,server_id.to_string(),measured_via_chain.map(i64::from)]).map_err(db_error)?;
    if changed == 0 {
        return Err(PublicError::new(ErrorCode::NotFound, "server not found"));
    }
    // A group row says when its last tester finished, not when the next one started: `Running` is
    // the only status a sweep writes on the way in, and it is not a measurement.
    if status != TestStatus::Running {
        touch_group_test(conn, server_id, GroupTestKind::Latency, at)?;
    }
    let rev: i64 = conn
        .query_row(
            "SELECT update_rev FROM servers WHERE id=?1",
            [server_id.to_string()],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    Ok(u64::try_from(rev).unwrap_or_default())
}

fn patch_speed(
    conn: &Connection,
    server_id: ServerId,
    sample: SpeedSample,
) -> Result<u64, PublicError> {
    let SpeedSample {
        status,
        latency_ms,
        down_mbps,
        up_mbps,
        geo_country_code,
        geo_city,
        measured_via_chain,
    } = sample;
    // Speed is the current availability verdict and therefore always replaces test_status and
    // speed metrics. Latency is best-effort metadata: a speed test that cannot measure it must
    // not erase a prior latency value. GeoIP is even more conservative: only a successful lookup
    // supplies geo_country_code; failures pass None and preserve both existing geo fields.
    // `measured_via_chain` follows the same rule as latency: `None` is not a measurement, so it
    // preserves the mark rather than clearing it (`ADR-0133`).
    let at = now_ms();
    let changed = conn
        .execute(
            "UPDATE servers SET test_status=?1,latency_ms=CASE WHEN ?2 IS NULL THEN latency_ms ELSE ?2 END,speed_down_mbps=?3,speed_up_mbps=?4,geo_country_code=CASE WHEN ?5 IS NULL THEN geo_country_code ELSE ?5 END,geo_city=CASE WHEN ?5 IS NULL THEN geo_city ELSE ?6 END,last_test_at=?7,update_rev=update_rev+1,updated_at=?7,measured_via_chain=CASE WHEN ?9 IS NULL THEN measured_via_chain ELSE ?9 END WHERE id=?8",
            params![
                test_status_to_db(status),
                latency_ms.map(i64::from),
                down_mbps,
                up_mbps,
                geo_country_code,
                geo_city,
                at,
                server_id.to_string(),
                measured_via_chain.map(i64::from)
            ],
        )
        .map_err(db_error)?;
    if changed == 0 {
        return Err(PublicError::new(ErrorCode::NotFound, "server not found"));
    }
    if status != TestStatus::Running {
        touch_group_test(conn, server_id, GroupTestKind::Speed, at)?;
    }
    let rev: i64 = conn
        .query_row(
            "SELECT update_rev FROM servers WHERE id=?1",
            [server_id.to_string()],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    Ok(u64::try_from(rev).unwrap_or_default())
}

/// Keep the group's own "last tester" aggregate beside the server measurement it describes.
///
/// The group list reads one row per group and must not aggregate over `servers` on every refresh, so
/// the write is moved here: one small `UPDATE` in the same transaction as the measurement it
/// belongs to. The `<=` guard makes a late write for an older measurement (a sweep that finished out
/// of order) unable to move the group backwards, and the subquery keeps the caller from having to
/// look the group up first.
fn touch_group_test(
    conn: &Connection,
    server_id: ServerId,
    kind: GroupTestKind,
    at: i64,
) -> Result<(), PublicError> {
    conn.execute(
        "UPDATE groups SET last_test_at=?1,last_test_kind=?2 \
         WHERE id=(SELECT group_id FROM servers WHERE id=?3) \
           AND (last_test_at IS NULL OR last_test_at<=?1)",
        params![at, group_test_kind_to_db(kind), server_id.to_string()],
    )
    .map_err(db_error)?;
    Ok(())
}

/// Record a WARP node's service suite (`ADR-0215`).
///
/// All four columns are written together, for the reason `zapret_record_test` writes its four
/// together: a row that carried a count without the group lists would render a badge that does not
/// match the numbers beside it. There is no `CASE WHEN` here — unlike latency, a degree has no
/// "restore the previous verdict" call: a caller with no observation does not call this at all.
fn patch_colo(
    conn: &Connection,
    server_id: ServerId,
    colo: Option<&str>,
) -> Result<u64, PublicError> {
    // The caller only passes a measured code; a probe without an answer does not call this. A
    // future explicit clear would write SQL `NULL`, which is why the parameter is an `Option`.
    let changed = conn
        .execute(
            "UPDATE servers SET colo=?1,update_rev=update_rev+1,updated_at=?2 WHERE id=?3",
            params![colo, now_ms(), server_id.to_string()],
        )
        .map_err(db_error)?;
    if changed == 0 {
        return Err(PublicError::new(ErrorCode::NotFound, "server not found"));
    }
    let rev: i64 = conn
        .query_row(
            "SELECT update_rev FROM servers WHERE id=?1",
            [server_id.to_string()],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    Ok(u64::try_from(rev).unwrap_or_default())
}

fn patch_test_degree(
    conn: &Connection,
    server_id: ServerId,
    degree: &ZapretTestDegree,
) -> Result<u64, PublicError> {
    let changed = conn
        .execute(
            "UPDATE servers SET test_answered=?1,test_total=?2,test_clear_groups=?3,test_partial_groups=?4,update_rev=update_rev+1,updated_at=?5 WHERE id=?6",
            params![
                i64::from(degree.answered),
                i64::from(degree.total),
                group_list_to_db(&degree.clear_groups),
                group_list_to_db(&degree.partial_groups),
                now_ms(),
                server_id.to_string()
            ],
        )
        .map_err(db_error)?;
    if changed == 0 {
        return Err(PublicError::new(ErrorCode::NotFound, "server not found"));
    }
    let rev: i64 = conn
        .query_row(
            "SELECT update_rev FROM servers WHERE id=?1",
            [server_id.to_string()],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    Ok(u64::try_from(rev).unwrap_or_default())
}

fn add_traffic(
    conn: &mut Connection,
    server_id: ServerId,
    up_delta: u64,
    down_delta: u64,
) -> Result<(u64, u64, u64), PublicError> {
    if up_delta == 0 && down_delta == 0 {
        let (up, down, rev): (i64, i64, i64) = conn
            .query_row(
                "SELECT traffic_up_total,traffic_down_total,update_rev FROM servers WHERE id=?1",
                [server_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(db_error)?;
        return Ok((
            u64::try_from(up).unwrap_or_default(),
            u64::try_from(down).unwrap_or_default(),
            u64::try_from(rev).unwrap_or_default(),
        ));
    }
    let tx = conn.transaction().map_err(db_error)?;
    let group_id: String = tx
        .query_row(
            "SELECT group_id FROM servers WHERE id=?1",
            [server_id.to_string()],
            |row| row.get(0),
        )
        .map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => {
                PublicError::new(ErrorCode::NotFound, "server not found")
            }
            other => db_error(other),
        })?;
    let now = now_ms();
    tx.execute(
        "UPDATE servers SET traffic_up_total=traffic_up_total+?1,traffic_down_total=traffic_down_total+?2,update_rev=update_rev+1,updated_at=?3 WHERE id=?4",
        params![i64::try_from(up_delta).unwrap_or(i64::MAX), i64::try_from(down_delta).unwrap_or(i64::MAX), now, server_id.to_string()],
    ).map_err(db_error)?;
    tx.execute(
        "UPDATE groups SET traffic_up_total=traffic_up_total+?1,traffic_down_total=traffic_down_total+?2,updated_at=?3 WHERE id=?4",
        params![i64::try_from(up_delta).unwrap_or(i64::MAX), i64::try_from(down_delta).unwrap_or(i64::MAX), now, group_id],
    ).map_err(db_error)?;
    let (up, down, rev): (i64, i64, i64) = tx
        .query_row(
            "SELECT traffic_up_total,traffic_down_total,update_rev FROM servers WHERE id=?1",
            [server_id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok((
        u64::try_from(up).unwrap_or_default(),
        u64::try_from(down).unwrap_or_default(),
        u64::try_from(rev).unwrap_or_default(),
    ))
}

fn runtime_slot_from_db(value: &str) -> Result<neko_domain::RuntimeSlot, PublicError> {
    match value {
        "primary" => Ok(neko_domain::RuntimeSlot::Primary),
        "tun" => Ok(neko_domain::RuntimeSlot::Tun),
        "aux" => Ok(neko_domain::RuntimeSlot::Aux),
        "mega" => Ok(neko_domain::RuntimeSlot::Mega),
        "zapret" => Ok(neko_domain::RuntimeSlot::Zapret),
        _ => Err(PublicError::new(
            ErrorCode::DatabaseError,
            format!("invalid runtime journal slot: {value}"),
        )),
    }
}

fn runtime_slot_to_db(value: neko_domain::RuntimeSlot) -> &'static str {
    match value {
        neko_domain::RuntimeSlot::Primary => "primary",
        neko_domain::RuntimeSlot::Tun => "tun",
        neko_domain::RuntimeSlot::Aux => "aux",
        neko_domain::RuntimeSlot::Mega => "mega",
        neko_domain::RuntimeSlot::Zapret => "zapret",
    }
}

fn load_runtime_journal(conn: &Connection) -> Result<Vec<RuntimeSlotPersistedState>, PublicError> {
    // The slot order is spelled out for every variant rather than left to an `ELSE`, so adding a
    // sixth plane cannot silently land it in whatever bucket the fallback happened to name. The
    // trailing `ELSE 99` is unreachable for rows this build wrote (the CHECK constraint in
    // `0005_runtime_journal_zapret_slot.sql` bounds the column) and exists only so a row written by
    // a *newer* build sorts last instead of being dropped; `runtime_slot_from_db` still refuses it.
    let mut stmt = conn.prepare(
        "SELECT slot,generation,plan_hash,owner_instance_id,pid,process_start_id,config_path,privileged,status FROM runtime_journal ORDER BY CASE slot WHEN 'primary' THEN 0 WHEN 'tun' THEN 1 WHEN 'aux' THEN 2 WHEN 'mega' THEN 3 WHEN 'zapret' THEN 4 ELSE 99 END"
    ).map_err(db_error)?;
    let mut rows = stmt.query([]).map_err(db_error)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(db_error)? {
        let slot: String = row.get(0).map_err(db_error)?;
        let generation: i64 = row.get(1).map_err(db_error)?;
        let pid: Option<i64> = row.get(4).map_err(db_error)?;
        out.push(RuntimeSlotPersistedState {
            slot: runtime_slot_from_db(&slot)?,
            generation: u64::try_from(generation).unwrap_or_default(),
            plan_hash: row.get(2).map_err(db_error)?,
            owner_instance_id: row.get(3).map_err(db_error)?,
            pid: pid.and_then(|value| u32::try_from(value).ok()),
            process_start_id: row.get(5).map_err(db_error)?,
            config_path: row.get(6).map_err(db_error)?,
            privileged: row.get::<_, i64>(7).map_err(db_error)? != 0,
            status: row.get(8).map_err(db_error)?,
        });
    }
    Ok(out)
}

fn replace_runtime_journal(
    conn: &mut Connection,
    entries: &[RuntimeSlotPersistedState],
) -> Result<(), PublicError> {
    let tx = conn.transaction().map_err(db_error)?;
    tx.execute("DELETE FROM runtime_journal", [])
        .map_err(db_error)?;
    for entry in entries {
        tx.execute(
            "INSERT INTO runtime_journal(slot,generation,plan_hash,owner_instance_id,pid,process_start_id,config_path,privileged,status,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                runtime_slot_to_db(entry.slot),
                i64::try_from(entry.generation).unwrap_or(i64::MAX),
                &entry.plan_hash,
                &entry.owner_instance_id,
                entry.pid.map(i64::from),
                entry.process_start_id.as_deref(),
                entry.config_path.as_deref(),
                i64::from(entry.privileged),
                &entry.status,
                now_ms(),
            ],
        ).map_err(db_error)?;
    }
    tx.commit().map_err(db_error)?;
    Ok(())
}

fn clear_runtime_journal(conn: &Connection) -> Result<(), PublicError> {
    conn.execute("DELETE FROM runtime_journal", [])
        .map_err(db_error)?;
    Ok(())
}

fn load_system_proxy_journal(conn: &Connection) -> Result<SystemProxyPersistedState, PublicError> {
    conn.query_row("SELECT generation,backend,enabled_by_us,snapshot_json,applied_state_json,ownership_fingerprint,status FROM system_proxy_journal WHERE id=1",[],|row|Ok(SystemProxyPersistedState{
        generation:u64::try_from(row.get::<_,i64>(0)?).unwrap_or_default(),backend:row.get(1)?,enabled_by_us:row.get::<_,i64>(2)?!=0,snapshot_json:row.get(3)?,applied_state_json:row.get(4)?,ownership_fingerprint:row.get(5)?,status:row.get(6)?
    })).map_err(db_error)
}

fn save_system_proxy_journal(
    conn: &Connection,
    state: &SystemProxyPersistedState,
) -> Result<(), PublicError> {
    conn.execute("UPDATE system_proxy_journal SET generation=?1,backend=?2,enabled_by_us=?3,snapshot_json=?4,applied_state_json=?5,ownership_fingerprint=?6,status=?7,updated_at=?8 WHERE id=1",params![i64::try_from(state.generation).unwrap_or(i64::MAX),state.backend,i64::from(state.enabled_by_us),state.snapshot_json,state.applied_state_json,state.ownership_fingerprint,state.status,now_ms()]).map_err(db_error)?;
    Ok(())
}

fn load_dns_journal(conn: &Connection) -> Result<DnsPersistedState, PublicError> {
    conn.query_row("SELECT generation,intent,backend,enabled_by_us,snapshot_json,applied_state_json,upstreams_json,last_incident_json,status FROM dns_journal WHERE id=1",[],|row|Ok(DnsPersistedState{
        generation:u64::try_from(row.get::<_,i64>(0)?).unwrap_or_default(),intent:row.get::<_,i64>(1)?!=0,backend:row.get(2)?,enabled_by_us:row.get::<_,i64>(3)?!=0,snapshot_json:row.get(4)?,applied_state_json:row.get(5)?,upstreams_json:row.get(6)?,last_incident_json:row.get(7)?,status:row.get(8)?
    })).map_err(db_error)
}

fn save_dns_journal(conn: &Connection, state: &DnsPersistedState) -> Result<(), PublicError> {
    conn.execute("UPDATE dns_journal SET generation=?1,intent=?2,backend=?3,enabled_by_us=?4,snapshot_json=?5,applied_state_json=?6,upstreams_json=?7,last_incident_json=?8,status=?9,updated_at=?10 WHERE id=1",params![i64::try_from(state.generation).unwrap_or(i64::MAX),i64::from(state.intent),state.backend,i64::from(state.enabled_by_us),state.snapshot_json,state.applied_state_json,state.upstreams_json,state.last_incident_json,state.status,now_ms()]).map_err(db_error)?;
    Ok(())
}

fn explain_summary_query(conn: &Connection, group_id: GroupId) -> Result<Vec<String>, PublicError> {
    let query = format!(
        "EXPLAIN QUERY PLAN SELECT {SUMMARY_COLUMNS} FROM servers WHERE group_id=?1 ORDER BY sort_order,id"
    );
    let mut stmt = conn.prepare(&query).map_err(db_error)?;
    let rows = stmt
        .query_map([group_id.to_string()], |row| row.get::<_, String>(3))
        .map_err(db_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_error)
}

fn zapret_list_summaries(
    conn: &Connection,
    group_id: GroupId,
) -> Result<Vec<ZapretStrategySummary>, PublicError> {
    // Reading a missing group must not look like an empty catalog.
    group_revision(conn, group_id)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {ZAPRET_SUMMARY_COLUMNS} FROM zapret_strategies WHERE group_id=?1 ORDER BY sort_order,id"
        ))
        .map_err(db_error)?;
    let rows = stmt
        .query_map([group_id.to_string()], row_zapret_summary)
        .map_err(db_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_error)
}

fn zapret_get_spec(
    conn: &Connection,
    id: ZapretStrategyId,
) -> Result<ZapretStrategySpec, PublicError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT ir_json FROM zapret_strategies WHERE id=?1",
            [id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let raw =
        raw.ok_or_else(|| PublicError::new(ErrorCode::NotFound, "zapret strategy not found"))?;
    serde_json::from_str(&raw).map_err(|err| {
        PublicError::new(
            ErrorCode::DatabaseError,
            "stored zapret strategy IR is not readable",
        )
        .detail(err.to_string())
    })
}

/// Store a strategy, replacing the group's row of the same name when there is one.
///
/// The whole operation is one transaction, and the lookup is inside it rather than done by the
/// caller: "is this name taken?" followed by "then write it" is a race in any other arrangement, and
/// the two halves have to agree about *which* row is being replaced. Every write goes through the
/// store's single actor, so no two of these can interleave; two *processes* importing at once are
/// serialised by `SQLite`'s own write lock, which fails the loser rather than duplicating the row.
///
/// The lookup is by `(group_id, name)` and reads `idx_zapret_strategies_group_name`, which exists for
/// it. That index is deliberately **not** unique, and the rule is enforced here rather than by the
/// schema:
///
/// * a catalog written before the rule existed can already hold two rows of one name, and a migration
///   that made the index enforcing would have to delete rows to get there — an irreversible repair of
///   every installation, for a state only a development catalog can be in;
/// * the same-name-in-two-groups case stays legal, because a group is the scope a name belongs to,
///   even though resolution searches the whole catalog and therefore cannot address that name;
/// * a duplicate that does slip in is *reported* by the catalog rather than being invisible, which is
///   what [`crate::DbHandle::zapret_list_summaries`]'s callers can see and act on.
fn zapret_insert(
    conn: &mut Connection,
    group_id: GroupId,
    spec: &ZapretStrategySpec,
    provenance: &StrategyProvenance,
    aliases: &[String],
) -> Result<ZapretInsertOutcome, PublicError> {
    if stored_group_kind(conn, group_id)? != GroupKind::Zapret {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "strategies can only be stored in a zapret group",
        ));
    }
    let name = spec.name.trim();
    if name.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "strategy name cannot be empty",
        ));
    }
    let ir_json = spec_json(spec)?;
    let provenance_json = serde_json::to_string(provenance).map_err(|err| {
        PublicError::new(ErrorCode::Internal, "could not serialize zapret provenance")
            .detail(err.to_string())
    })?;

    let tx = conn.transaction().map_err(db_error)?;
    // Name matches are scoped to the incoming engine (ADR-0086): `general ALT11 [flowseal]` may
    // exist once per engine in a group, and an `nfqws1` import must never rewrite the `nfqws2`
    // row that happens to carry the same display name (the pack's row).
    let engine = engine_family_to_db(spec.engine);
    let find = |candidate: &str| -> Result<Option<(String, String)>, rusqlite::Error> {
        tx.query_row(
            "SELECT id,ir_json FROM zapret_strategies WHERE group_id=?1 AND name=?2 \
             AND engine_family=?3 ORDER BY sort_order,id LIMIT 1",
            params![group_id.to_string(), candidate, engine],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
    };
    let mut existing = find(name).map_err(db_error)?;
    if existing.is_none() {
        // The pre-ADR-0086 name (a slug of the source file). Matching it renames the legacy row
        // in place instead of leaving it behind next to its own replacement.
        for alias in aliases.iter().filter(|alias| !alias.is_empty()) {
            if let Some(found) = find(alias).map_err(db_error)? {
                existing = Some(found);
                break;
            }
        }
    }
    let now = now_ms();
    let outcome = if let Some((found_id, found_ir)) = existing {
        let id: ZapretStrategyId = parse_id(found_id).map_err(db_error)?;
        // The row keeps **its own** id, so the IR is rewritten under that id rather than the one
        // the importer just minted. Writing the minted one would leave `zapret_get_spec(row.id)`
        // returning a spec whose `id` field names a row that does not exist — and the engine
        // snapshot refers to strategies by id.
        let mut stored = spec.clone();
        stored.id = id;
        // A probe result describes the strategy that was probed, so it survives a replacement
        // only when the strategy really is the same. A byte comparison cannot answer that: the
        // importer mints a fresh id per conversion and the id is part of the persisted IR, so
        // every re-import would look like a change. Comparing the specs with the id normalised
        // away is what answers it. A stored IR that does not parse counts as changed, because
        // the honest reading of "I cannot tell" is "reset it" rather than "it is still valid".
        let strategy_changed = !serde_json::from_str::<ZapretStrategySpec>(&found_ir)
            .is_ok_and(|previous| previous == stored);
        let stored_json = spec_json(&stored)?;
        tx.execute(
                "UPDATE zapret_strategies SET name=?11,ir_json=?1,provenance_json=?2,tier=?3,platform_mask=?4,\
                 ir_schema_version=?5,search_key=?6,engine_family=?10,\
                 test_outcome=CASE WHEN ?7 THEN 'unknown' ELSE test_outcome END,\
                 last_test_at=CASE WHEN ?7 THEN NULL ELSE last_test_at END,\
                 update_rev=update_rev+1,updated_at=?8 WHERE id=?9",
                params![
                    stored_json,
                    provenance_json,
                    tier_to_db(stored.capability_tier()),
                    i64::from(stored.derived_platforms().bits()),
                    i64::from(stored.ir_schema_version),
                    zapret_search_key(name),
                    strategy_changed,
                    now,
                    id.to_string(),
                    engine_family_to_db(stored.engine),
                    name
                ],
            )
            .map_err(db_error)?;
        ZapretInsertOutcome { id, replaced: true }
    } else {
        let next_sort: i64 = tx
                .query_row(
                    "SELECT COALESCE(MAX(sort_order), -10) + 10 FROM zapret_strategies WHERE group_id=?1",
                    [group_id.to_string()],
                    |row| row.get(0),
                )
                .map_err(db_error)?;
        tx.execute(
                "INSERT INTO zapret_strategies(id,group_id,name,tier,platform_mask,active,test_outcome,last_test_at,sort_order,search_key,update_rev,ir_schema_version,engine_family,ir_json,provenance_json,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,0,'unknown',NULL,?6,?7,1,?8,?9,?10,?11,?12,?12)",
                params![
                    spec.id.to_string(),
                    group_id.to_string(),
                    name,
                    tier_to_db(spec.capability_tier()),
                    i64::from(spec.derived_platforms().bits()),
                    next_sort,
                    zapret_search_key(name),
                    i64::from(spec.ir_schema_version),
                    engine_family_to_db(spec.engine),
                    ir_json,
                    provenance_json,
                    now
                ],
            )
            .map_err(db_error)?;
        ZapretInsertOutcome {
            id: spec.id,
            replaced: false,
        }
    };
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now, group_id.to_string()],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(outcome)
}

/// One strategy a `pack install` wants present in the group (handbook §10.5).
///
/// Carries the `sort_order` from the pack rather than letting the store assign the next free one,
/// because the pack's order is the band order a curator chose (handbook §2.1 Z4).
#[derive(Debug, Clone)]
pub struct ZapretPackRow {
    pub spec: ZapretStrategySpec,
    pub sort_order: i64,
}

/// What one `pack install` did, exactly as §10.5 requires it to be reported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZapretPackInstallOutcome {
    /// Slugs that had no row and got one.
    pub added: usize,
    /// Rows whose IR changed and were rewritten in place.
    pub replaced: usize,
    /// Rows whose IR was already this pack's, so nothing was written.
    pub unchanged: usize,
    /// Rows of this pack that the new pack no longer curates and that were marked `superseded`.
    pub superseded: usize,
}

/// Reconcile a group against a pack, by `provenance.slug` (handbook §10.5).
///
/// Three rules shape it, and all three are §22.8:
///
/// * a row whose provenance is **not** `Pack` is never touched — a user's imported `.bat`, a
///   hand-authored strategy and a `zapret://` link are theirs;
/// * a slug the new pack does not ship is **marked**, not deleted: `provenance.superseded = true`, so
///   a user's existing selection does not vanish because a curator dropped a strategy;
/// * a row whose IR is unchanged keeps its probe result; a rewritten one is reset to `unknown`,
///   because a probe measured the strategy that used to be there.
fn zapret_pack_install(
    conn: &mut Connection,
    group_id: GroupId,
    pack_id: &str,
    rows: Vec<ZapretPackRow>,
) -> Result<ZapretPackInstallOutcome, PublicError> {
    if stored_group_kind(conn, group_id)? != GroupKind::Zapret {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "pack install can only target a zapret group",
        ));
    }
    // The identity of an existing pack row is its slug, which lives inside `provenance_json`. Reading
    // every Pack row of the group and matching in Rust rather than asking SQLite to parse JSON keeps
    // this working on a build without the JSON1 extension, and the group holds tens of rows, not
    // thousands.
    let existing: Vec<(String, String, String, i64)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id,ir_json,provenance_json,sort_order FROM zapret_strategies WHERE group_id=?1",
            )
            .map_err(db_error)?;
        let mapped = stmt
            .query_map([group_id.to_string()], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .map_err(db_error)?;
        mapped
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_error)?
    };
    let mut by_slug: std::collections::HashMap<String, (ZapretStrategyId, String)> =
        std::collections::HashMap::new();
    let mut pack_rows: Vec<(ZapretStrategyId, String, String, String)> = Vec::new();
    for (id, ir_json, provenance_json, _sort) in &existing {
        let Ok(provenance) = serde_json::from_str::<StrategyProvenance>(provenance_json) else {
            continue;
        };
        let StrategyProvenance::Pack { slug, source, .. } = provenance else {
            continue;
        };
        let id = parse_id(id.clone()).map_err(db_error)?;
        by_slug.insert(slug.clone(), (id, ir_json.clone()));
        pack_rows.push((id, slug, source, provenance_json.clone()));
    }

    let now = now_ms();
    let tx = conn.transaction().map_err(db_error)?;
    let mut outcome = ZapretPackInstallOutcome::default();
    let mut incoming: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut incoming_sources = std::collections::BTreeSet::new();
    for row in rows {
        row.spec.validate().map_err(|invalid| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "pack strategy {:?} violates {}",
                    row.spec.name,
                    invalid.rule.id()
                ),
            )
            .detail(invalid.to_string())
        })?;
        let StrategyProvenance::Pack { slug, source, .. } = &row.spec.provenance else {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "a pack row must carry `StrategyProvenance::Pack`",
            ));
        };
        incoming.insert(slug.clone());
        incoming_sources.insert(source.clone());
        let provenance_json = serde_json::to_string(&row.spec.provenance).map_err(|err| {
            PublicError::new(ErrorCode::Internal, "could not serialize pack provenance")
                .detail(err.to_string())
        })?;
        if let Some((id, existing_ir)) = by_slug.get(slug) {
            // Compare with the id normalised away: the pack mints a fresh id per row on every
            // build, so a raw comparison would call every re-install a replacement.
            let mut stored = row.spec.clone();
            stored.id = *id;
            let changed = !serde_json::from_str::<ZapretStrategySpec>(existing_ir)
                .is_ok_and(|previous| previous == stored);
            let stored_json = spec_json(&stored)?;
            tx.execute(
                    "UPDATE zapret_strategies SET name=?11,search_key=?12,ir_json=?1,provenance_json=?2,tier=?3,\n                     platform_mask=?4,ir_schema_version=?5,sort_order=?6,engine_family=?7,\n                     test_outcome=CASE WHEN ?8 THEN 'unknown' ELSE test_outcome END,\n                     last_test_at=CASE WHEN ?8 THEN NULL ELSE last_test_at END,\n                     update_rev=update_rev+1,updated_at=?9 WHERE id=?10",
                    params![
                        stored_json,
                        provenance_json,
                        tier_to_db(stored.capability_tier()),
                        i64::from(stored.derived_platforms().bits()),
                        i64::from(stored.ir_schema_version),
                        row.sort_order,
                        engine_family_to_db(stored.engine),
                        changed,
                        now,
                        id.to_string(),
                        // The name travels with the IR: ADR-0085 promises a re-install renames an
                        // existing row, and the summary list and `resolve` read this column, not
                        // `ir_json` — leaving it stale would make the new name unresolvable.
                        stored.name.trim(),
                        zapret_search_key(&stored.name)
                    ],
                )
                .map_err(db_error)?;
            if changed {
                outcome.replaced += 1;
            } else {
                outcome.unchanged += 1;
            }
            continue;
        }
        {
            // Not in the group yet: a first install of this slug, or one whose row the user
            // deleted by hand.
            let stored_json = spec_json(&row.spec)?;
            tx.execute(
                    "INSERT INTO zapret_strategies(id,group_id,name,tier,platform_mask,active,\n                     test_outcome,last_test_at,sort_order,search_key,update_rev,ir_schema_version,\n                     engine_family,ir_json,provenance_json,created_at,updated_at)\n                     VALUES(?1,?2,?3,?4,?5,0,'unknown',NULL,?6,?7,1,?8,?9,?10,?11,?12,?12)",
                    params![
                        row.spec.id.to_string(),
                        group_id.to_string(),
                        row.spec.name.trim(),
                        tier_to_db(row.spec.capability_tier()),
                        i64::from(row.spec.derived_platforms().bits()),
                        row.sort_order,
                        zapret_search_key(&row.spec.name),
                        i64::from(row.spec.ir_schema_version),
                        engine_family_to_db(row.spec.engine),
                        stored_json,
                        provenance_json,
                        now
                    ],
                )
                .map_err(db_error)?;
            outcome.added += 1;
        }
    }

    // A catalog can now receive more than one independently pinned pack (for example Flowseal's
    // git pack followed by ZapretGUI's installer pack). A pack may supersede only rows from its own
    // source lineage; otherwise installing the second pack would mark every strategy from the first
    // pack stale. One pack must have one source header, so reject a malformed mixed-source pack.
    let incoming_source = match incoming_sources.len() {
        0 => None,
        1 => incoming_sources.into_iter().next(),
        _ => {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "a pack must contain one source lineage",
            ));
        }
    };
    // Rule §10.5 п.5: a slug the new pack dropped is marked, never deleted.
    for (id, slug, source, provenance_json) in pack_rows {
        if incoming.contains(&slug) || incoming_source.as_deref() != Some(source.as_str()) {
            continue;
        }
        let Ok(mut provenance) = serde_json::from_str::<StrategyProvenance>(&provenance_json)
        else {
            continue;
        };
        let StrategyProvenance::Pack {
            pack_id: old_pack,
            superseded,
            ..
        } = &mut provenance
        else {
            continue;
        };
        if *superseded && old_pack == pack_id {
            continue;
        }
        *superseded = true;
        let updated = serde_json::to_string(&provenance).map_err(|err| {
            PublicError::new(ErrorCode::Internal, "could not serialize pack provenance")
                .detail(err.to_string())
        })?;
        tx.execute(
            "UPDATE zapret_strategies SET provenance_json=?1,update_rev=update_rev+1,updated_at=?2 \
             WHERE id=?3",
            params![updated, now, id.to_string()],
        )
        .map_err(db_error)?;
        outcome.superseded += 1;
    }
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now, group_id.to_string()],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(outcome)
}

/// The persisted form of a strategy, with the one error a caller must not confuse with a store
/// failure: a spec this build cannot serialise is a defect here, not a problem with the database.
fn spec_json(spec: &ZapretStrategySpec) -> Result<String, PublicError> {
    serde_json::to_string(spec).map_err(|err| {
        PublicError::new(
            ErrorCode::Internal,
            "could not serialize the zapret strategy IR",
        )
        .detail(err.to_string())
    })
}

fn zapret_delete(conn: &mut Connection, id: ZapretStrategyId) -> Result<(), PublicError> {
    let tx = conn.transaction().map_err(db_error)?;
    let group_id: Option<String> = tx
        .query_row(
            "SELECT group_id FROM zapret_strategies WHERE id=?1",
            [id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let Some(group_id) = group_id else {
        return Err(PublicError::new(
            ErrorCode::NotFound,
            "zapret strategy not found",
        ));
    };
    // Deleting the active strategy implies a disable first (handbook §9.7): the engine slot must
    // never keep pointing at a row that no longer exists, and it must not stay `running` either.
    let now = now_ms();
    tx.execute(
        "UPDATE zapret_engine_state SET active_strategy_id=NULL,engine=NULL,pid=NULL,status='idle',last_error=NULL,updated_at=?1 WHERE id=1 AND active_strategy_id=?2",
        params![now, id.to_string()],
    )
    .map_err(db_error)?;
    tx.execute(
        "DELETE FROM zapret_strategies WHERE id=?1",
        [id.to_string()],
    )
    .map_err(db_error)?;
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now, group_id],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(())
}

fn zapret_set_active(
    conn: &mut Connection,
    id: Option<ZapretStrategyId>,
) -> Result<(), PublicError> {
    let tx = conn.transaction().map_err(db_error)?;
    if let Some(id) = id {
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM zapret_strategies WHERE id=?1)",
                [id.to_string()],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if !exists {
            return Err(PublicError::new(
                ErrorCode::NotFound,
                "zapret strategy not found",
            ));
        }
        // Clear first: `idx_zapret_strategies_one_active` admits exactly one active row.
        tx.execute(
            "UPDATE zapret_strategies SET active=0,updated_at=?1 WHERE active=1",
            [now_ms()],
        )
        .map_err(db_error)?;
        tx.execute(
            "UPDATE zapret_strategies SET active=1,updated_at=?1 WHERE id=?2",
            params![now_ms(), id.to_string()],
        )
        .map_err(db_error)?;
        // Choosing a strategy *is* remembering it, so the memory is written here rather than by
        // each caller — a caller that forgot would produce the exact defect this column exists to
        // fix, and it would do so silently. The upsert rather than a plain `UPDATE` because this is
        // the only write to `last_strategy_id` and it must not depend on the engine-state row
        // already existing: `zapret_save_engine_state` would create it, but only *after* this call,
        // which would lose the choice on a database that had never enabled anything.
        tx.execute(
            "INSERT INTO zapret_engine_state(id,last_strategy_id,updated_at) VALUES(1,?1,?2)
             ON CONFLICT(id) DO UPDATE SET last_strategy_id=excluded.last_strategy_id,updated_at=excluded.updated_at",
            params![id.to_string(), now_ms()],
        )
        .map_err(db_error)?;
    } else {
        // Only the *active* flag is cleared. `last_strategy_id` deliberately survives, because
        // surviving a stop is the whole point of it (migration `0007`): the next `z` has to
        // re-activate the strategy the user chose, not the first row in the catalog.
        tx.execute(
            "UPDATE zapret_strategies SET active=0,updated_at=?1 WHERE active=1",
            [now_ms()],
        )
        .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)?;
    Ok(())
}

fn zapret_record_test(
    conn: &mut Connection,
    id: ZapretStrategyId,
    outcome: TestOutcome,
    degree: &ZapretTestDegree,
    reason: Option<&str>,
) -> Result<u64, PublicError> {
    let tx = conn.transaction().map_err(db_error)?;
    let current: Option<i64> = tx
        .query_row(
            "SELECT update_rev FROM zapret_strategies WHERE id=?1",
            [id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let Some(current) = current else {
        return Err(PublicError::new(
            ErrorCode::NotFound,
            "zapret strategy not found",
        ));
    };
    let next = u64::try_from(current).unwrap_or_default().saturating_add(1);
    let now = now_ms();
    // `test_reason` is written unconditionally, `''` included: the column describes the **last** test,
    // so a run with nothing to explain must clear whatever the previous run explained. A conditional
    // write would leave yesterday's `could not mod tls` beside today's nine-of-nine.
    tx.execute(
        "UPDATE zapret_strategies SET test_outcome=?1,last_test_at=?2,update_rev=?3,updated_at=?2,test_answered=?5,test_total=?6,test_clear_groups=?7,test_partial_groups=?8,test_reason=?9 WHERE id=?4",
        params![
            test_outcome_to_db(outcome),
            now,
            i64::try_from(next).unwrap_or(i64::MAX),
            id.to_string(),
            i64::from(degree.answered),
            i64::from(degree.total),
            group_list_to_db(&degree.clear_groups),
            group_list_to_db(&degree.partial_groups),
            reason.unwrap_or_default()
        ],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(next)
}

fn zapret_asset_known(conn: &Connection, sha256: &[u8; 32]) -> Result<bool, PublicError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM zapret_assets WHERE sha256=?1)",
        [sha256.as_slice()],
        |row| row.get(0),
    )
    .map_err(db_error)
}

fn zapret_asset_register(
    conn: &Connection,
    asset: &AssetRef,
    kind: AssetKind,
    source: AssetSource,
) -> Result<(), PublicError> {
    conn.execute(
        "INSERT OR IGNORE INTO zapret_assets(sha256,name,size,kind,source,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            asset.sha256.as_slice(),
            asset.name.as_str(),
            i64::try_from(asset.size).unwrap_or(i64::MAX),
            asset_kind_to_db(kind),
            asset_source_to_db(source),
            now_ms()
        ],
    )
    .map_err(db_error)?;
    Ok(())
}

fn zapret_load_engine_state(conn: &Connection) -> Result<ZapretEngineSnapshot, PublicError> {
    conn.query_row(
        "SELECT active_strategy_id,engine,generation,pid,status,last_error,updated_at,last_strategy_id FROM zapret_engine_state WHERE id=1",
        [],
        row_engine_state,
    )
    .optional()
    .map_err(db_error)?
    .ok_or_else(|| {
        PublicError::new(
            ErrorCode::DatabaseError,
            "zapret engine state row is missing",
        )
    })
}

fn zapret_save_engine_state(
    conn: &Connection,
    snapshot: &ZapretEngineSnapshot,
) -> Result<(), PublicError> {
    // `last_strategy_id` is absent from both halves of this statement on purpose, and its absence is
    // load-bearing rather than an oversight: this is the write a `disable` performs, and a column
    // list that "completed" itself here would clear the remembered choice on every stop — which is
    // the one thing migration `0007` exists to prevent. The choice is written by
    // `zapret_set_active`, the only place a strategy is chosen.
    conn.execute(
        "INSERT INTO zapret_engine_state(id,active_strategy_id,engine,generation,pid,status,last_error,updated_at) VALUES(1,?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(id) DO UPDATE SET active_strategy_id=excluded.active_strategy_id,engine=excluded.engine,generation=excluded.generation,pid=excluded.pid,status=excluded.status,last_error=excluded.last_error,updated_at=excluded.updated_at",
        params![
            snapshot.active_strategy_id.map(|value| value.to_string()),
            snapshot.engine.map(engine_to_db),
            i64::try_from(snapshot.generation).unwrap_or(i64::MAX),
            snapshot.pid.map(i64::from),
            engine_status_to_db(snapshot.status),
            snapshot.last_error.as_deref(),
            snapshot.updated_at_ms
        ],
    )
    .map_err(db_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_stored_server(group_id: GroupId, port: u16) -> StoredServer {
        let draft = neko_domain::ServerDraft {
            name: format!("node-{port}"),
            spec: neko_domain::ServerSpec::Socks(neko_domain::SocksSpec {
                endpoint: neko_domain::Endpoint {
                    host: "127.0.0.1".into(),
                    port,
                },
                version: neko_domain::SocksVersion::V5,
                username: None,
                password: None,
                source: neko_domain::SourceMeta {
                    source_kind: neko_domain::SourceKind::Url,
                    source_name: Some("sub.txt".into()),
                    imported_at_ms: 0,
                    original_format: neko_domain::ImportFormat::Uri,
                },
            }),
            compatibility: RuntimeCompatibility::Supported,
            canonical_uri: None,
            dedupe_key: format!("socks:127.0.0.1:{port}"),
        };
        StoredServer::from_draft(ServerId::new(), group_id, 0, draft)
    }

    /// The protocol column writes the protocol's own name and reads the old spellings (`ADR-0236`):
    /// a saved `mx`/`mu` row must still list, test and export, and a new row is written `masque`.
    #[test]
    fn the_warp_protocol_spellings_round_trip() {
        for spelling in ["masque", "mx", "mu"] {
            assert_eq!(
                protocol_from_db(spelling).expect("legacy MASQUE spelling reads"),
                neko_domain::ProtocolKind::Masque
            );
        }
        assert_eq!(protocol_to_db(neko_domain::ProtocolKind::Masque), "masque");
        assert_eq!(
            protocol_from_db("wgx").expect("legacy WG spelling reads"),
            neko_domain::ProtocolKind::Wg
        );
        assert_eq!(
            protocol_from_db("wg").expect("WG reads"),
            neko_domain::ProtocolKind::Wg
        );
        assert_eq!(protocol_to_db(neko_domain::ProtocolKind::Wg), "wg");
    }

    #[tokio::test]
    async fn source_import_creates_and_reuses_subscription_group_atomically() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-source-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let default_group = db.list_groups().await.expect("groups").remove(0);
        let first = db
            .apply_source_import(
                "sub.txt".into(),
                "https://example.com/sub.txt".into(),
                "http".into(),
                vec![test_stored_server(default_group.id, 1080)],
            )
            .await
            .expect("first source import");
        assert!(first.group_created);
        assert_ne!(first.group_id, default_group.id);
        assert_eq!(first.inserted, 1);
        let subscription = db
            .subscription_for_group(first.group_id)
            .await
            .expect("subscription")
            .expect("subscription exists");
        assert_eq!(subscription.url, "https://example.com/sub.txt");
        assert_eq!(subscription.source_type, "http");

        let (_, rows) = db.list_summaries(first.group_id).await.expect("summaries");
        let first_server = rows.first().expect("first imported server").clone();
        db.patch_latency(first_server.id, TestStatus::Available, Some(42), None)
            .await
            .expect("patch latency before re-import");
        let mut reimported = test_stored_server(default_group.id, 1080);
        reimported.summary.name = "renamed-node".into();
        let second = db
            .apply_source_import(
                "sub.txt".into(),
                "https://example.com/sub.txt".into(),
                "http".into(),
                vec![reimported],
            )
            .await
            .expect("second source import");
        assert!(!second.group_created);
        assert_eq!(second.group_id, first.group_id);
        assert_eq!(second.inserted, 0);
        assert_eq!(second.duplicates, 1);
        let (_, rows) = db.list_summaries(first.group_id).await.expect("summaries");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, first_server.id);
        assert_eq!(rows[0].name.as_ref(), "renamed-node");
        assert_eq!(rows[0].test_status, TestStatus::Available);
        assert_eq!(rows[0].latency_ms, Some(42));

        let third = db
            .apply_source_import(
                "sub.txt".into(),
                "https://example.com/sub.txt".into(),
                "http".into(),
                vec![test_stored_server(default_group.id, 1081)],
            )
            .await
            .expect("third source import");
        assert!(!third.group_created);
        assert_eq!(third.group_id, first.group_id);
        assert_eq!(third.inserted, 1);
        let (_, rows) = db.list_summaries(first.group_id).await.expect("summaries");
        assert_eq!(rows.len(), 2);

        let renamed = db
            .apply_source_import(
                "Renamed By User".into(),
                "https://example.com/sub.txt".into(),
                "http".into(),
                vec![test_stored_server(default_group.id, 1082)],
            )
            .await
            .expect("same URL with independent source name");
        assert!(renamed.group_created);
        assert_ne!(renamed.group_id, first.group_id);
        assert_eq!(renamed.inserted, 1);

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn full_config_restore_replaces_config_in_one_database_transaction() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-restore-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let old_group = db.list_groups().await.expect("groups").remove(0);

        let group_id = GroupId::new();
        let server = test_stored_server(group_id, 1180);
        let server_id = server.summary.id;
        let profile_id = ProfileId::new();
        let profile = Profile {
            id: profile_id,
            name: "Restored".into(),
            selected_group_id: Some(group_id),
            selected_server_id: Some(server_id),
            ports: vec![2080],
            active: true,
        };
        let rule = SplitRule {
            id: RuleId::new(),
            profile_id,
            value: "example.com".into(),
            negate: false,
            enabled: true,
            sort_order: 0,
            target_port: 2082,
        };
        let restored = db
            .restore_config(ConfigRestorePlan {
                current_group_id: group_id,
                groups: vec![crate::RestoreGroup {
                    id: group_id,
                    name: "Restored group".into(),
                    kind: GroupKind::Manual,
                    subscription: None,
                    servers: vec![server],
                }],
                profiles: vec![crate::RestoreProfile {
                    profile,
                    rules: vec![rule],
                }],
            })
            .await
            .expect("restore config");

        assert_eq!(restored.groups, 1);
        assert_eq!(restored.servers, 1);
        assert_eq!(restored.profiles, 1);
        assert_eq!(restored.rules, 1);
        assert_eq!(
            db.current_group().await.expect("current group"),
            Some(group_id)
        );
        let groups = db.list_groups().await.expect("restored groups");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, group_id);
        assert_ne!(groups[0].id, old_group.id);
        let (_, rows) = db
            .list_summaries(group_id)
            .await
            .expect("restored summaries");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, server_id);
        let profiles = db.list_profiles().await.expect("restored profiles");
        assert_eq!(profiles.len(), 1);
        assert!(profiles[0].active);
        assert_eq!(profiles[0].selected_server_id, Some(server_id));
        // `ADR-0247`: a config backup carries the router's inbound set and its shuffle targets, or
        // a restore would silently turn every router off.
        assert_eq!(profiles[0].ports, vec![2080]);
        let rules = db
            .list_split_rules(profile_id)
            .await
            .expect("restored rules");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].target_port, 2082);
        assert!(!rules[0].negate);

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// `0032`: a refresh records the number it **offered**, and the group row reads it back.
    ///
    /// The number is the import's own output — the rows that survived deduplication and rejection —
    /// and it is deliberately not the surviving `server_count`: the whole reason to keep it is that
    /// the two differ once the user prunes the group by hand.
    #[tokio::test]
    async fn a_refresh_records_the_count_it_offered_and_the_group_row_returns_it() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-valid-count-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group(
                "Remote".into(),
                GroupKind::Subscription,
                Some("https://example.com/nodes.txt".into()),
            )
            .await
            .expect("create the subscription group");
        let listed = db
            .list_groups()
            .await
            .expect("groups")
            .into_iter()
            .find(|candidate| candidate.id == group.id)
            .expect("the new group is listed");
        assert_eq!(
            listed.subscription_valid, None,
            "never refreshed: unknown, not zero"
        );

        let subscription = db
            .subscription_for_group(group.id)
            .await
            .expect("subscription")
            .expect("subscription exists");
        db.replace_subscription(
            group.id,
            subscription.source_rev,
            vec![
                test_stored_server(group.id, 1080),
                test_stored_server(group.id, 1081),
                test_stored_server(group.id, 1082),
            ],
            None,
            None,
        )
        .await
        .expect("refresh");

        let listed = db
            .list_groups()
            .await
            .expect("groups")
            .into_iter()
            .find(|candidate| candidate.id == group.id)
            .expect("the group is listed");
        assert_eq!(listed.subscription_valid, Some(3));
        assert_eq!(
            listed.server_count, 3,
            "the two numbers agree after a refresh"
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// `0032`: opening a group records when, coarsely. A second opening inside the debounce window
    /// does not rewrite the row, which is what keeps `[`/`]` from turning into a write per press.
    #[tokio::test]
    async fn opening_a_group_records_the_time_once_per_window() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-opened-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db.list_groups().await.expect("groups").remove(0);
        assert_eq!(group.last_opened_at_ms, None, "never opened");

        db.set_current_group(group.id)
            .await
            .expect("open the group");
        let opened = db
            .list_groups()
            .await
            .expect("groups")
            .into_iter()
            .find(|candidate| candidate.id == group.id)
            .expect("the group is listed")
            .last_opened_at_ms
            .expect("the opening is recorded");
        assert!(opened > 0);

        // Inside the window the stored value is left alone, so the second press is a read.
        db.set_current_group(group.id).await.expect("open it again");
        let again = db
            .list_groups()
            .await
            .expect("groups")
            .into_iter()
            .find(|candidate| candidate.id == group.id)
            .expect("the group is listed")
            .last_opened_at_ms
            .expect("the opening is recorded");
        assert_eq!(again, opened, "the debounce kept the row untouched");

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn group_settings_switch_manual_and_subscription_atomically() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-group-settings-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db.list_groups().await.expect("groups").remove(0);

        let subscribed = db
            .update_group(
                group.id,
                "Remote nodes".into(),
                GroupKind::Subscription,
                Some("https://example.com/a.txt".into()),
                group.revision,
            )
            .await
            .expect("switch to subscription");
        assert_eq!(subscribed.kind, GroupKind::Subscription);
        assert_eq!(subscribed.name, "Remote nodes");
        assert_eq!(subscribed.revision, group.revision + 1);
        let first_subscription = db
            .subscription_for_group(group.id)
            .await
            .expect("subscription query")
            .expect("subscription exists");
        assert_eq!(first_subscription.url, "https://example.com/a.txt");

        let updated = db
            .update_group(
                group.id,
                "Remote nodes".into(),
                GroupKind::Subscription,
                Some("https://example.com/b.txt".into()),
                subscribed.revision,
            )
            .await
            .expect("update subscription URL");
        let second_subscription = db
            .subscription_for_group(group.id)
            .await
            .expect("subscription query")
            .expect("subscription exists");
        assert_eq!(second_subscription.id, first_subscription.id);
        assert_eq!(second_subscription.url, "https://example.com/b.txt");
        assert_eq!(
            second_subscription.source_rev,
            first_subscription.source_rev + 1
        );

        let manual = db
            .update_group(
                group.id,
                "Local nodes".into(),
                GroupKind::Manual,
                None,
                updated.revision,
            )
            .await
            .expect("switch to manual");
        assert_eq!(manual.kind, GroupKind::Manual);
        assert!(
            db.subscription_for_group(group.id)
                .await
                .expect("subscription query")
                .is_none()
        );

        let stale = db
            .update_group(
                group.id,
                "stale".into(),
                GroupKind::Manual,
                None,
                group.revision,
            )
            .await
            .expect_err("old revision must fail");
        assert_eq!(stale.code, ErrorCode::StaleRevision);

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn drop_unavailable_keeps_reachable_and_error_evidence() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-drop-unavailable-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db.list_groups().await.expect("groups").remove(0);

        let mut unavailable = test_stored_server(group.id, 1080);
        unavailable.summary.test_status = TestStatus::Unavailable;
        let unavailable_id = unavailable.summary.id;
        let mut reachable = test_stored_server(group.id, 1081);
        reachable.summary.test_status = TestStatus::Reachable;
        let reachable_id = reachable.summary.id;
        let mut error = test_stored_server(group.id, 1082);
        error.summary.test_status = TestStatus::Error;
        let error_id = error.summary.id;

        let (inserted, duplicates, applied_revision) = db
            .apply_import(
                group.id,
                group.revision,
                vec![unavailable, reachable, error],
            )
            .await
            .expect("seed rows");
        assert_eq!(inserted, 3);
        assert_eq!(duplicates, 0);
        let (removed, revision) = db
            .drop_unavailable(group.id, applied_revision)
            .await
            .expect("drop unavailable");
        assert_eq!(removed, 1);
        assert_eq!(revision, applied_revision + 1);

        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        let ids = rows.iter().map(|row| row.id).collect::<Vec<_>>();
        assert!(!ids.contains(&unavailable_id));
        assert!(ids.contains(&reachable_id));
        assert!(ids.contains(&error_id));

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn speed_verdict_overrides_old_reachable_without_erasing_geo() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-speed-geo-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db.list_groups().await.expect("groups").remove(0);

        let mut server = test_stored_server(group.id, 1083);
        server.summary.test_status = TestStatus::Reachable;
        server.summary.latency_ms = Some(71);
        server.summary.speed_down_mbps = Some(12.5);
        server.summary.geo_country_code = Some("DE".into());
        server.summary.geo_city = Some("Frankfurt".into());
        let server_id = server.summary.id;
        db.apply_import(group.id, group.revision, vec![server])
            .await
            .expect("seed server");

        db.patch_speed(
            server_id,
            SpeedSample {
                status: TestStatus::Unavailable,
                latency_ms: None,
                down_mbps: None,
                up_mbps: None,
                geo_country_code: None,
                geo_city: None,
                measured_via_chain: None,
            },
        )
        .await
        .expect("failed speed verdict");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        let row = rows.iter().find(|row| row.id == server_id).expect("server");
        assert_eq!(row.test_status, TestStatus::Unavailable);
        assert_eq!(row.latency_ms, Some(71));
        assert_eq!(row.speed_down_mbps, None);
        assert_eq!(row.speed_up_mbps, None);
        assert_eq!(row.geo_country_code.as_deref(), Some("DE"));
        assert_eq!(row.geo_city.as_deref(), Some("Frankfurt"));

        db.patch_latency(server_id, TestStatus::Error, None, None)
            .await
            .expect("failed latency verdict");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        let row = rows.iter().find(|row| row.id == server_id).expect("server");
        assert_eq!(row.test_status, TestStatus::Error);
        assert_eq!(row.geo_country_code.as_deref(), Some("DE"));
        assert_eq!(row.geo_city.as_deref(), Some("Frankfurt"));

        db.patch_speed(
            server_id,
            SpeedSample {
                status: TestStatus::Available,
                latency_ms: Some(33),
                down_mbps: Some(88.0),
                up_mbps: Some(7.0),
                geo_country_code: Some("JP".into()),
                geo_city: Some("Tokyo".into()),
                measured_via_chain: None,
            },
        )
        .await
        .expect("successful speed geo refresh");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        let row = rows.iter().find(|row| row.id == server_id).expect("server");
        assert_eq!(row.test_status, TestStatus::Available);
        assert_eq!(row.latency_ms, Some(33));
        assert_eq!(row.geo_country_code.as_deref(), Some("JP"));
        assert_eq!(row.geo_city.as_deref(), Some("Tokyo"));

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// An `error` written for a row we now refuse to probe can be cleared, and clearing it claims no
    /// measurement: the status and latency go, the group's `last_test_at` stays (`ADR-0244`).
    #[tokio::test]
    async fn clearing_a_stale_error_claims_no_measurement() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-clear-stale-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db.list_groups().await.expect("groups").remove(0);
        let server = test_stored_server(group.id, 1085);
        let server_id = server.summary.id;
        db.apply_import(group.id, group.revision, vec![server])
            .await
            .expect("seed server");

        db.patch_latency(server_id, TestStatus::Error, None, None)
            .await
            .expect("write the stale error");
        let after_error = db.list_groups().await.expect("groups").remove(0);
        assert!(after_error.last_test_at_ms.is_some());

        let rev = db
            .clear_stale_error(server_id)
            .await
            .expect("clear the stale error");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        let row = rows.iter().find(|row| row.id == server_id).expect("server");
        assert_eq!(row.test_status, TestStatus::Unknown);
        assert_eq!(row.latency_ms, None);
        let after_clear = db.list_groups().await.expect("groups").remove(0);
        assert_eq!(
            after_clear.last_test_at_ms, after_error.last_test_at_ms,
            "no test ran, so the group's stamp must not move"
        );

        // The clear is a no-op on a row with no `error`, and a real verdict survives it.
        db.patch_latency(server_id, TestStatus::Available, Some(7), None)
            .await
            .expect("write a real verdict");
        db.clear_stale_error(server_id)
            .await
            .expect("clear does nothing here");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        let row = rows.iter().find(|row| row.id == server_id).expect("server");
        assert_eq!(row.test_status, TestStatus::Available);
        assert_eq!(row.latency_ms, Some(7));
        assert!(rev > 0);

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// A group's last-tester aggregate is written by the same transaction as the measurement, and a
    /// `Running` status — the only non-measurement the sweep writes — does not move it.
    #[tokio::test]
    async fn a_group_records_the_last_tester_and_its_kind() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-group-test-kind-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db.list_groups().await.expect("groups").remove(0);
        assert_eq!(group.last_test_at_ms, None);
        assert_eq!(group.last_test_kind, None);

        let server = test_stored_server(group.id, 1084);
        let server_id = server.summary.id;
        db.apply_import(group.id, group.revision, vec![server])
            .await
            .expect("seed server");

        db.patch_latency(server_id, TestStatus::Running, None, None)
            .await
            .expect("start a latency probe");
        let after_running = db.list_groups().await.expect("groups").remove(0);
        assert_eq!(
            after_running.last_test_at_ms, None,
            "starting a sweep is not a measurement"
        );

        db.patch_latency(server_id, TestStatus::Available, Some(12), None)
            .await
            .expect("finish a latency probe");
        let after_latency = db.list_groups().await.expect("groups").remove(0);
        assert!(after_latency.last_test_at_ms.is_some());
        assert_eq!(
            after_latency.last_test_kind,
            Some(GroupTestKind::Latency),
            "the row says which tester ran, not merely that one did"
        );

        db.patch_speed(
            server_id,
            SpeedSample {
                status: TestStatus::Available,
                latency_ms: Some(11),
                down_mbps: Some(42.0),
                up_mbps: Some(5.0),
                geo_country_code: None,
                geo_city: None,
                measured_via_chain: None,
            },
        )
        .await
        .expect("finish a speed probe");
        let after_speed = db.list_groups().await.expect("groups").remove(0);
        assert!(
            after_speed.last_test_at_ms >= after_latency.last_test_at_ms,
            "the newer test is the one the row names"
        );
        assert_eq!(after_speed.last_test_kind, Some(GroupTestKind::Speed));

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// The `measured_via_chain` mark is tri-state at the write, and the third state is the point
    /// (`CD-14`, `ADR-0133`).
    ///
    /// The tester's verdict is `Some(bool)`; every other write on this path — the `Running` status,
    /// a cancelled probe restoring the previous verdict, the compatibility pre-check that never ran a
    /// probe — passes `None`. If `None` wrote `false` instead of leaving the column alone, a status
    /// flip would silently erase the mark a real measurement left, which is the one thing the column
    /// exists to prevent. So the test walks the whole cycle: unset, set, preserved across a
    /// non-measurement write, cleared by a genuine direct measurement, and set again by speed.
    #[tokio::test]
    async fn a_non_measurement_write_preserves_the_chain_mark() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-chain-mark-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db.list_groups().await.expect("groups").remove(0);
        let server = test_stored_server(group.id, 1084);
        let server_id = server.summary.id;
        db.apply_import(group.id, group.revision, vec![server])
            .await
            .expect("seed server");

        let marked = |rows: &[ServerSummary], id: ServerId| {
            rows.iter()
                .find(|row| row.id == id)
                .expect("the row exists")
                .measured_via_chain
        };
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        assert!(!marked(&rows, server_id), "a fresh row has never chained");

        // A real measurement through a chain sets it.
        db.patch_latency(server_id, TestStatus::Available, Some(12), Some(true))
            .await
            .expect("a chained latency verdict");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        assert!(
            marked(&rows, server_id),
            "a chained measurement marks the row"
        );

        // `Running` is not a measurement: it must not clear the mark.
        db.patch_latency(server_id, TestStatus::Running, None, None)
            .await
            .expect("the running status");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        assert!(
            marked(&rows, server_id),
            "a `Running` write is not a measurement and must preserve the mark"
        );

        // A direct measurement is: it clears the mark, because the row now describes a direct run.
        db.patch_latency(server_id, TestStatus::Available, Some(9), Some(false))
            .await
            .expect("a direct latency verdict");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        assert!(!marked(&rows, server_id), "a direct measurement clears it");

        // The speed path carries the same tri-state, through its own SQL.
        db.patch_speed(
            server_id,
            SpeedSample {
                status: TestStatus::Available,
                latency_ms: Some(8),
                down_mbps: Some(50.0),
                up_mbps: Some(5.0),
                geo_country_code: None,
                geo_city: None,
                measured_via_chain: Some(true),
            },
        )
        .await
        .expect("a chained speed verdict");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        assert!(marked(&rows, server_id), "speed sets it too");
        db.patch_speed(
            server_id,
            SpeedSample {
                status: TestStatus::Available,
                latency_ms: Some(8),
                down_mbps: Some(50.0),
                up_mbps: Some(5.0),
                geo_country_code: None,
                geo_city: None,
                measured_via_chain: None,
            },
        )
        .await
        .expect("a speed write that is not a measurement");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        assert!(
            marked(&rows, server_id),
            "a speed write with `None` preserves the mark as well"
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// `0028` (`ADR-0215`): a service degree survives a round trip through the summary query, and a
    /// row that was never measured stays `None` rather than becoming `0/0`.
    ///
    /// The second half is the one worth a test: a zeroed degree and "never measured" are the same
    /// four default columns, and only `test_total = 0` separates them. If this ever wrote a degree for
    /// an unmeasured row, the table would show `0/9` beside every new WARP node — a claim that nine
    /// endpoints were exercised and none answered.
    #[tokio::test]
    async fn a_service_degree_round_trips_and_never_measured_stays_none() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-test-degree-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db.list_groups().await.expect("groups").remove(0);
        let server = test_stored_server(group.id, 1085);
        let server_id = server.summary.id;
        db.apply_import(group.id, group.revision, vec![server])
            .await
            .expect("seed server");

        let degree_of = |rows: &[ServerSummary]| {
            rows.iter()
                .find(|row| row.id == server_id)
                .expect("the row exists")
                .test_degree
                .clone()
        };
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        assert_eq!(degree_of(&rows), None, "a fresh row has no observation");

        let degree = ZapretTestDegree {
            answered: 4,
            total: 9,
            clear_groups: vec!["Discord".to_owned()],
            partial_groups: vec!["YouTube".to_owned()],
        };
        db.patch_test_degree(server_id, degree.clone())
            .await
            .expect("record the suite");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        assert_eq!(degree_of(&rows), Some(degree));

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn summary_query_does_not_select_spec_json() {
        let path =
            std::env::temp_dir().join(format!("nekotui-store-{}.sqlite3", uuid::Uuid::now_v7()));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db.list_groups().await.expect("groups").remove(0);
        let plan = db.explain_summary_query(group.id).await.expect("plan");
        assert!(!plan.is_empty());
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    // -----------------------------------------------------------------------------------------
    // Z0 — zapret strategy catalog (domain + storage only, no runtime/import/UI)
    // -----------------------------------------------------------------------------------------

    /// A probe degree for a test that does not care which endpoints answered.
    ///
    /// Every recording call has to pass one, so a helper keeps the tests about the *thing under
    /// test* rather than about §9.4's target set. It has no partial group, which is what the tests
    /// that call it are asserting about; `test_degree_partial` is the other half.
    fn test_degree(answered: u32, total: u32, clear: &[&str]) -> ZapretTestDegree {
        test_degree_partial(answered, total, clear, &[])
    }

    /// A probe degree that also names the groups which came back only half-way.
    fn test_degree_partial(
        answered: u32,
        total: u32,
        clear: &[&str],
        partial: &[&str],
    ) -> ZapretTestDegree {
        ZapretTestDegree {
            answered,
            total,
            clear_groups: clear.iter().map(|group| (*group).to_owned()).collect(),
            partial_groups: partial.iter().map(|group| (*group).to_owned()).collect(),
        }
    }

    fn test_zapret_spec(name: &str) -> ZapretStrategySpec {
        ZapretStrategySpec {
            id: ZapretStrategyId::new(),
            name: name.into(),
            description: Some("Z0 acceptance fixture".into()),
            window: neko_domain::WindowSpec {
                tcp: vec![neko_domain::PortSpec::new("443").expect("port")],
                udp: vec![neko_domain::PortSpec::new("443-65535").expect("port")],
                inbound: false,
            },
            profiles: vec![neko_domain::ZapretProfile {
                name: "udp-discord".into(),
                filter: neko_domain::FilterSet {
                    proto: neko_domain::Proto::Udp,
                    ports: vec![neko_domain::PortSpec::new("443-65535").expect("port")],
                    l3: None,
                    l7: vec!["discord".into()],
                    hostlist: Vec::new(),
                    hostlist_exclude: Vec::new(),
                    hostlist_domains: Vec::new(),
                    hostlist_exclude_domains: Vec::new(),
                    ipset: Vec::new(),
                    ipset_exclude: Vec::new(),
                },
                // `Fake` injects packets, so the whole spec is `RawRequired`.
                ops: vec![neko_domain::Technique::Fake {
                    repeats: Some(2),
                    fooling: vec![neko_domain::Fooling::BadSeq],
                    any_protocol: false,
                    tls_mod: None,
                    badseq_increment: None,
                    fake: neko_domain::FakePayloads {
                        quic: vec![neko_domain::FakePayload::Asset {
                            asset: AssetRef {
                                sha256: [0xAB; 32],
                                name: "quic_initial.bin".into(),
                                size: 1200,
                            },
                        }],
                        ..neko_domain::FakePayloads::default()
                    },
                }],
                cutoff: Some("d1".into()),
            }],
            hostlists: Vec::new(),
            payloads: Vec::new(),
            provenance: StrategyProvenance::BatConvert {
                source_file: "general (ALT11).bat".into(),
                upstream_tag: "1.10.3".into(),
            },
            engine: neko_domain::EngineFamily::Nfqws1,
            nfqws2: None,
            engine_compat: Vec::new(),
            ir_schema_version: neko_domain::IR_SCHEMA_VERSION,
        }
    }

    /// A zapret2 strategy stored in the same group reads back with its engine family, without the
    /// list path ever materialising `ir_json` (handbook §8.1 rule 2).
    #[tokio::test]
    async fn a_zapret2_strategy_projects_its_engine_family() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret2-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("Zapret Strategies".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");

        let spec = neko_domain::ZapretStrategySpec {
            id: ZapretStrategyId::new(),
            name: "general ALT".into(),
            description: None,
            window: neko_domain::WindowSpec {
                tcp: vec![neko_domain::PortSpec::new("443").expect("port")],
                udp: Vec::new(),
                inbound: false,
            },
            profiles: Vec::new(),
            hostlists: Vec::new(),
            payloads: Vec::new(),
            provenance: neko_domain::StrategyProvenance::Pack {
                pack_id: "2026.10.1".into(),
                slug: "flowseal-z2-alt".into(),
                source: "zapretgui@abc123".into(),
                license: "MIT".into(),
                superseded: false,
            },
            engine_compat: Vec::new(),
            engine: neko_domain::EngineFamily::Nfqws2,
            nfqws2: Some(neko_domain::Nfqws2Program {
                lua: Vec::new(),
                globals: Vec::new(),
                blobs: Vec::new(),
                profiles: vec![neko_domain::Nfqws2Profile {
                    name: "tcp443".into(),
                    filter: neko_domain::FilterSet {
                        proto: neko_domain::Proto::Tcp,
                        ports: vec![neko_domain::PortSpec::new("443").expect("port")],
                        l3: None,
                        l7: Vec::new(),
                        hostlist: Vec::new(),
                        hostlist_exclude: Vec::new(),
                        hostlist_domains: Vec::new(),
                        hostlist_exclude_domains: Vec::new(),
                        ipset: Vec::new(),
                        ipset_exclude: Vec::new(),
                    },
                    steps: vec![neko_domain::Nfqws2Step::Desync {
                        call: neko_domain::Nfqws2Call {
                            func: "multisplit".into(),
                            args: Vec::new(),
                        },
                    }],
                }],
            }),
            ir_schema_version: neko_domain::IR_SCHEMA_VERSION,
        };
        let id = spec.id;
        db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert z2 strategy");

        let summaries = db
            .zapret_list_summaries(group.id)
            .await
            .expect("list summaries");
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].engine, neko_domain::EngineFamily::Nfqws2);
        assert_eq!(summaries[0].platforms, neko_domain::PlatformMask::LINUX);
        assert_eq!(
            db.zapret_get_spec(id).await.expect("get spec"),
            spec,
            "the full IR round-trips byte-for-byte"
        );

        // Re-inserting the same strategy keeps the row and its engine family.
        let replaced = db
            .zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("replace z2 strategy");
        assert!(replaced.replaced);
        assert_eq!(
            db.zapret_list_summaries(group.id).await.expect("rows")[0].engine,
            neko_domain::EngineFamily::Nfqws2
        );
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// ADR-0086: a display name is identity **within one engine**, and a row stored under the name
    /// it had before ADR-0086 is renamed in place when the import comes back with the new one.
    ///
    /// Both halves exist because `zapret-ctr-setup` runs the z1 import and the pack install into
    /// the same group on every setup: without engine scoping the z1 import would rewrite the pack's
    /// row (same display name, and the pack's row sorts first), and without the legacy alias every
    /// setup would double the catalog.
    #[tokio::test]
    async fn a_name_is_identity_within_an_engine_and_a_legacy_slug_renames_in_place() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-name-engine-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("zapret".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");

        // The pack's row sorts first, so a name match that ignores the engine would find it first.
        let pack_twin = neko_domain::ZapretStrategySpec {
            name: "general ALT11 [flowseal]".into(),
            engine: neko_domain::EngineFamily::Nfqws2,
            provenance: StrategyProvenance::Pack {
                pack_id: "2026.10.6".into(),
                slug: "flowseal-z2-general-alt11".into(),
                source: "flowseal-z2@local".into(),
                license: "MIT".into(),
                superseded: false,
            },
            nfqws2: Some(neko_domain::Nfqws2Program {
                lua: Vec::new(),
                globals: Vec::new(),
                blobs: Vec::new(),
                profiles: vec![neko_domain::Nfqws2Profile {
                    name: "tcp443".into(),
                    filter: neko_domain::FilterSet {
                        proto: neko_domain::Proto::Tcp,
                        ports: vec![neko_domain::PortSpec::new("443").expect("port")],
                        l3: None,
                        l7: Vec::new(),
                        hostlist: Vec::new(),
                        hostlist_exclude: Vec::new(),
                        hostlist_domains: Vec::new(),
                        hostlist_exclude_domains: Vec::new(),
                        ipset: Vec::new(),
                        ipset_exclude: Vec::new(),
                    },
                    steps: vec![neko_domain::Nfqws2Step::Desync {
                        call: neko_domain::Nfqws2Call {
                            func: "multidisorder".into(),
                            args: Vec::new(),
                        },
                    }],
                }],
            }),
            ..test_zapret_spec("general ALT11 [flowseal]")
        };
        let pack_id = pack_twin.id;
        let pack_row = db
            .zapret_insert(
                group.id,
                pack_twin.clone(),
                pack_twin.provenance.clone(),
                vec![],
            )
            .await
            .expect("insert the pack row");
        assert_eq!(pack_row.id, pack_id);

        // The z1 row as a pre-ADR-0086 catalog holds it: named by the slug of its source file.
        let legacy = test_zapret_spec("general-alt11");
        let legacy_id = legacy.id;
        let first = db
            .zapret_insert(group.id, legacy.clone(), legacy.provenance.clone(), vec![])
            .await
            .expect("insert the legacy row");
        assert_eq!(first.id, legacy_id);
        assert!(!first.replaced);

        // The renamed re-import finds the legacy row by its former name and keeps its id.
        let renamed = neko_domain::ZapretStrategySpec {
            name: "general ALT11 [flowseal]".into(),
            ..legacy.clone()
        };
        let second = db
            .zapret_insert(
                group.id,
                renamed.clone(),
                renamed.provenance.clone(),
                vec!["general-alt11".to_owned()],
            )
            .await
            .expect("rename the legacy row");
        assert!(second.replaced);
        assert_eq!(second.id, legacy_id, "renamed in place, not doubled");

        // And from now on the new name alone finds the z1 row, never the pack's twin: without the
        // engine scope this call would rewrite `pack_id`, which sorts first.
        let third = db
            .zapret_insert(
                group.id,
                renamed.clone(),
                renamed.provenance.clone(),
                vec![],
            )
            .await
            .expect("re-import under the new name");
        assert!(third.replaced);
        assert_eq!(third.id, legacy_id, "the engine scope picks the z1 row");
        assert_eq!(
            db.zapret_get_spec(pack_id).await.expect("pack row"),
            pack_twin,
            "the pack's row is untouched"
        );

        let summaries = db
            .zapret_list_summaries(group.id)
            .await
            .expect("list summaries");
        assert_eq!(summaries.len(), 2, "two engines, one group, no duplicates");
        assert!(summaries.iter().all(|row| row.name == renamed.name));
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// The Z0 exit criterion, verbatim: create a `GroupKind::Zapret` group, insert a
    /// `ZapretStrategySpec`, read the `ZapretStrategySummary` list, delete — all through
    /// `neko-store`, with no runtime, importer or UI in the loop.
    #[tokio::test]
    async fn zapret_catalog_round_trips_through_the_store() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");

        let group = db
            .create_group("Zapret Strategies".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");
        assert_eq!(group.kind, GroupKind::Zapret);
        assert_eq!(group.zapret_strategy_count, 0);
        let revision_after_create = group.revision;

        let spec = test_zapret_spec("general (ALT11)");
        let spec_id = spec.id;
        let inserted = db
            .zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert strategy");
        assert_eq!(inserted.id, spec_id);
        assert!(
            !inserted.replaced,
            "a name the group did not hold is an insert, not a replacement"
        );

        let summaries = db
            .zapret_list_summaries(group.id)
            .await
            .expect("list summaries");
        assert_eq!(summaries.len(), 1);
        let summary = &summaries[0];
        assert_eq!(summary.id, spec_id);
        assert_eq!(summary.group_id, group.id);
        assert_eq!(summary.name, "general (ALT11)");
        assert_eq!(summary.tier, neko_domain::CapabilityTier::RawRequired);
        assert_eq!(
            summary.platforms,
            neko_domain::PlatformMask::WINDOWS
                .union(neko_domain::PlatformMask::LINUX)
                .union(neko_domain::PlatformMask::MACOS_DIVERT)
        );
        assert!(!summary.active);
        assert_eq!(summary.engine, neko_domain::EngineFamily::Nfqws1);
        // No probe has run yet, so there is no observation to report.
        assert_eq!(summary.last_test, None);
        assert_eq!(summary.update_rev, 1);

        // The full IR only ever comes back through the explicit get, byte-for-byte.
        let fetched = db.zapret_get_spec(spec_id).await.expect("get spec");
        assert_eq!(fetched, spec);

        let groups = db.list_groups().await.expect("groups");
        let stored = groups
            .iter()
            .find(|candidate| candidate.id == group.id)
            .expect("zapret group");
        assert_eq!(stored.zapret_strategy_count, 1);
        assert!(stored.revision > revision_after_create);
        // The default group must not have picked up the zapret count.
        assert_eq!(
            groups
                .iter()
                .find(|candidate| candidate.kind == GroupKind::Zapret)
                .map(|candidate| candidate.zapret_strategy_count),
            Some(1)
        );

        db.zapret_delete(spec_id).await.expect("delete strategy");
        assert!(
            db.zapret_list_summaries(group.id)
                .await
                .expect("summaries after delete")
                .is_empty()
        );
        assert_eq!(
            db.zapret_get_spec(spec_id)
                .await
                .expect_err("deleted strategy is gone")
                .code,
            ErrorCode::NotFound
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn zapret_summary_ordering_follows_insertion_order() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-order-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("Ordered".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");

        let mut ids = Vec::new();
        for name in ["first", "second", "third"] {
            let spec = test_zapret_spec(name);
            ids.push(spec.id);
            db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
                .await
                .expect("insert");
        }
        let summaries = db
            .zapret_list_summaries(group.id)
            .await
            .expect("list summaries");
        let names: Vec<&str> = summaries.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["first", "second", "third"]);
        let listed: Vec<ZapretStrategyId> = summaries.iter().map(|row| row.id).collect();
        assert_eq!(listed, ids);

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn re_importing_a_name_replaces_its_row_instead_of_adding_one() {
        // The defect this pins: `nekotui zapret import <release>` run twice used to leave 44
        // strategies in a group of 22 names, and `enable general-alt9` then refused because the name
        // matched two rows. A name is how a strategy is selected, so a group holds one row per name.
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-upsert-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("Upsert".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");

        let first = test_zapret_spec("general");
        let inserted = db
            .zapret_insert(group.id, first.clone(), first.provenance.clone(), vec![])
            .await
            .expect("insert");
        assert!(!inserted.replaced);

        // A second import of the *same* bytes: same name, same IR, a different spec id because the
        // importer mints one per conversion.
        let again = test_zapret_spec("general");
        assert_ne!(again.id, first.id, "each conversion mints a fresh id");
        let replaced = db
            .zapret_insert(group.id, again.clone(), again.provenance.clone(), vec![])
            .await
            .expect("replace");
        assert!(replaced.replaced);
        assert_eq!(
            replaced.id, first.id,
            "the row keeps its id, so the active marker and the engine snapshot still resolve"
        );

        let summaries = db
            .zapret_list_summaries(group.id)
            .await
            .expect("list summaries");
        assert_eq!(summaries.len(), 1, "one name, one row");
        assert_eq!(summaries[0].name, "general");
        assert_eq!(summaries[0].id, first.id);
        // `update_rev` is how a UI learns the row changed; a replacement is a change.
        assert_eq!(summaries[0].update_rev, 2);
        // The stored IR is the one that was just imported — under the row's own id, so the spec a
        // caller reads back always names the row it came from.
        let mut expected = again.clone();
        expected.id = first.id;
        assert_eq!(db.zapret_get_spec(first.id).await.expect("spec"), expected);

        // A *different* name is still an insert — the rule is per name, not per group.
        let other = test_zapret_spec("general-alt");
        assert!(
            !db.zapret_insert(group.id, other.clone(), other.provenance.clone(), vec![])
                .await
                .expect("insert sibling")
                .replaced
        );
        assert_eq!(
            db.zapret_list_summaries(group.id)
                .await
                .expect("summaries")
                .len(),
            2
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn replacing_a_strategy_drops_a_probe_result_only_when_the_strategy_changed() {
        // A probe outcome describes the strategy that was probed. Re-importing the same release must
        // not discard the tests that were just run; re-importing a *different* strategy under the
        // same name must, because the old result is now about something else.
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-replace-test-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("Replace".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");

        let spec = test_zapret_spec("general");
        db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert");
        db.zapret_record_test(
            spec.id,
            TestOutcome::Reachable,
            test_degree(9, 9, &["Discord", "YouTube"]),
            None,
        )
        .await
        .expect("record");
        let summary = |rows: Vec<ZapretStrategySummary>| rows.into_iter().next().expect("a row");
        let recorded = summary(db.zapret_list_summaries(group.id).await.expect("summaries"));
        assert_eq!(recorded.last_test, Some(TestOutcome::Reachable));

        // Identical bytes under the same name: the observation still describes the strategy.
        let identical = test_zapret_spec("general");
        db.zapret_insert(
            group.id,
            identical.clone(),
            identical.provenance.clone(),
            vec![],
        )
        .await
        .expect("re-import");
        assert_eq!(
            summary(db.zapret_list_summaries(group.id).await.expect("rows")).last_test,
            Some(TestOutcome::Reachable),
            "an unchanged strategy keeps its probe result"
        );

        // A different strategy under the same name: the observation is about the old one.
        let mut changed = test_zapret_spec("general");
        changed.description = Some("a different strategy entirely".to_owned());
        db.zapret_insert(
            group.id,
            changed.clone(),
            changed.provenance.clone(),
            vec![],
        )
        .await
        .expect("replace with different bytes");
        assert_eq!(
            summary(db.zapret_list_summaries(group.id).await.expect("rows")).last_test,
            None,
            "a replaced strategy has not been probed"
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn zapret_exactly_one_strategy_is_active_at_a_time() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-active-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("Active".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");

        let first = test_zapret_spec("first");
        let second = test_zapret_spec("second");
        db.zapret_insert(group.id, first.clone(), first.provenance.clone(), vec![])
            .await
            .expect("insert first");
        db.zapret_insert(group.id, second.clone(), second.provenance.clone(), vec![])
            .await
            .expect("insert second");

        db.zapret_set_active(Some(first.id))
            .await
            .expect("activate first");
        let active_ids = |rows: &[ZapretStrategySummary]| -> Vec<ZapretStrategyId> {
            rows.iter()
                .filter(|row| row.active)
                .map(|row| row.id)
                .collect()
        };
        let rows = db
            .zapret_list_summaries(group.id)
            .await
            .expect("list summaries");
        assert_eq!(active_ids(&rows), vec![first.id]);

        // Activating the second must implicitly deactivate the first, never trip the partial
        // unique index.
        db.zapret_set_active(Some(second.id))
            .await
            .expect("activate second");
        let rows = db
            .zapret_list_summaries(group.id)
            .await
            .expect("list summaries");
        assert_eq!(active_ids(&rows), vec![second.id]);

        // `None` clears the machine-wide slot.
        db.zapret_set_active(None).await.expect("clear active");
        let rows = db
            .zapret_list_summaries(group.id)
            .await
            .expect("list summaries");
        assert!(active_ids(&rows).is_empty());

        // Activating a strategy that does not exist is a `NotFound`, not a silent no-op.
        assert_eq!(
            db.zapret_set_active(Some(ZapretStrategyId::new()))
                .await
                .expect_err("unknown id")
                .code,
            ErrorCode::NotFound
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn zapret_delete_deactivates_the_active_strategy() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-delete-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("Delete".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");
        let spec = test_zapret_spec("only");
        let id = spec.id;
        db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert");
        db.zapret_set_active(Some(id)).await.expect("activate");
        db.zapret_save_engine_state(ZapretEngineSnapshot {
            active_strategy_id: Some(id),
            engine: Some(neko_domain::RawEngineKind::Winws),
            generation: 4,
            pid: Some(4242),
            status: neko_domain::ZapretEngineStatus::Running,
            last_error: None,
            updated_at_ms: 1_700_000_000_000,
            last_strategy_id: Some(id),
        })
        .await
        .expect("save engine state");

        db.zapret_delete(id).await.expect("delete active strategy");

        // Deleting the active strategy implies a disable first (handbook §9.7): the engine slot
        // must not keep pointing at a row that no longer exists.
        let snapshot = db.zapret_engine_state().await.expect("engine state");
        assert_eq!(snapshot.active_strategy_id, None);
        assert_eq!(snapshot.engine, None);
        assert_eq!(snapshot.pid, None);
        assert_eq!(snapshot.status, neko_domain::ZapretEngineStatus::Idle);

        assert_eq!(
            db.zapret_delete(id).await.expect_err("second delete").code,
            ErrorCode::NotFound
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn deleting_a_zapret_group_is_refused_while_it_holds_strategies() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-group-delete-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("zapret".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");
        let spec = test_zapret_spec("kept");
        let id = spec.id;
        db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert");
        // Inserting a strategy bumps the group's revision, so the summary `create_group` returned is
        // already stale — re-read it, because the delete is revision-checked before it looks at the
        // contents and a stale revision would answer `StaleRevision` instead of the refusal under test.
        let revision = current_group_revision(&db, group.id).await;

        // `zapret_strategies.group_id` is `ON DELETE CASCADE` and the virtual `Zapret` view in the
        // interface is a view over exactly these rows, so a group that still holds strategies must not
        // be deletable: deleting it looked like "remove a group that read as empty" and emptied the
        // whole view. The refusal is the same rule `update_group` already applies to a kind change.
        let error = db
            .delete_group(group.id, revision)
            .await
            .expect_err("a zapret group with strategies must not be deletable");
        assert_eq!(error.code, ErrorCode::Conflict);
        assert!(
            error.message.contains("1 zapret strategies"),
            "the refusal says how much would be destroyed: {}",
            error.message
        );
        assert_eq!(
            db.zapret_list_summaries(group.id)
                .await
                .expect("catalog")
                .len(),
            1,
            "nothing was cascaded"
        );
        assert!(db.zapret_get_spec(id).await.is_ok());

        // An *empty* zapret group is a group with nothing to lose, and it still deletes: the guard is
        // about the contents, not about the kind.
        db.zapret_delete(id).await.expect("empty the group");
        let revision = current_group_revision(&db, group.id).await;
        db.delete_group(group.id, revision)
            .await
            .expect("an empty zapret group deletes cleanly");

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// The group's revision as the store currently holds it.
    ///
    /// Every write to a group's contents bumps its revision, so a test that writes and then deletes has
    /// to re-read the number between the two — the delete is revision-checked first.
    async fn current_group_revision(db: &DbHandle, id: GroupId) -> u64 {
        db.list_groups()
            .await
            .expect("groups")
            .into_iter()
            .find(|candidate| candidate.id == id)
            .expect("the group is listed")
            .revision
    }

    #[tokio::test]
    async fn zapret_record_test_bumps_only_the_update_revision() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-test-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("Probe".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");
        let spec = test_zapret_spec("probe");
        let id = spec.id;
        db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert");
        let revision_before = db
            .list_groups()
            .await
            .expect("groups")
            .into_iter()
            .find(|candidate| candidate.id == group.id)
            .expect("group")
            .revision;

        let next = db
            .zapret_record_test(
                id,
                TestOutcome::Reachable,
                test_degree(4, 9, &["Discord"]),
                None,
            )
            .await
            .expect("record test");
        assert_eq!(next, 2);

        let summary = db
            .zapret_list_summaries(group.id)
            .await
            .expect("summaries")
            .into_iter()
            .find(|row| row.id == id)
            .expect("summary");
        assert_eq!(summary.last_test, Some(TestOutcome::Reachable));
        assert_eq!(summary.update_rev, 2);
        // The degree is part of the same observation, so it lands in the same write: the verdict
        // alone cannot distinguish 4-of-9 from nothing-at-all (both are `unreachable`), and the
        // sweep that reads these rows back ranks strategies by exactly this pair.
        assert_eq!(
            summary.last_test_degree,
            Some(test_degree(4, 9, &["Discord"]))
        );
        assert!(summary.last_test_at_ms.is_some());

        // A probe observation is not a structural edit, so the group revision must not move.
        let revision_after = db
            .list_groups()
            .await
            .expect("groups")
            .into_iter()
            .find(|candidate| candidate.id == group.id)
            .expect("group")
            .revision;
        assert_eq!(revision_after, revision_before);

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// The reason behind a verdict with no numbers is **kept**, and a later run that explains itself
    /// with numbers clears it.
    ///
    /// Both halves are the point. `unusable` and `harmful` are the two verdicts `degree()` suppresses
    /// (`ADR-0092`), so the row shows one word and nothing else; before `test_reason` the *why* lived
    /// only in a `tracing::warn!` and in the text of one CLI invocation, and the daemon's log rotates
    /// at 10 MB — a run from two days ago was already outside `nekotuid.log.4`
    /// (`zapret-strategy-audit-2026-11-11` §4.3). A column that only ever accumulated would be the
    /// other half of the defect: a strategy that was `unusable` yesterday and answers nine of nine
    /// today must not still read `could not mod tls` beside today's green row, which is why the write
    /// path stores `''` for a run with nothing to explain rather than skipping the column.
    ///
    /// The column is read here through a second connection rather than through a summary, and that is
    /// deliberate: it is **not** on `ZapretStrategySummary`, so no UI can show it — the row stays one
    /// word. Its reader today is `sqlite3`.
    #[tokio::test]
    async fn the_reason_a_verdict_carries_is_recorded_and_a_later_success_clears_it() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-reason-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("Probe".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");
        let spec = test_zapret_spec("reason");
        let id = spec.id;
        db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert");

        let stored_reason = || -> String {
            let conn = Connection::open(&path).expect("open a reader");
            conn.query_row(
                "SELECT test_reason FROM zapret_strategies WHERE id=?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .expect("the column exists and holds a string")
        };

        db.zapret_record_test(
            id,
            TestOutcome::Unusable,
            test_degree(0, 0, &[]),
            Some("could not mod tls".to_owned()),
        )
        .await
        .expect("record the refusal");
        assert_eq!(
            stored_reason(),
            "could not mod tls",
            "the engine's own words must survive the log rotation"
        );

        db.zapret_record_test(
            id,
            TestOutcome::Reachable,
            test_degree(9, 9, &["Discord"]),
            None,
        )
        .await
        .expect("record the successful run");
        assert_eq!(
            stored_reason(),
            "",
            "a run with nothing to explain must not leave yesterday's reason beside today's row"
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }
    /// An `error` observation keeps its verdict and stores no degree, and an all-cut one keeps both.
    ///
    /// `ADR-0092`: a run that reached no endpoint measured nothing about the strategy, so
    /// `ZapretTestReport::degree()` returns an empty degree for it. The empty degree is not a second
    /// state to persist — `row_zapret_summary` already reads `test_total == 0` as "no observation" —
    /// so the row keeps its verdict and loses its numbers. That is the whole chain behind the TUI
    /// printing `error` where it used to print `0/9`, and it is asserted here because the link is a
    /// column convention rather than a type: nothing in the compiler would notice if `total` stopped
    /// being the discriminator.
    #[tokio::test]
    async fn an_error_observation_keeps_its_verdict_and_drops_its_degree() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-error-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("Probe".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");
        let spec = test_zapret_spec("no-verdict");
        let id = spec.id;
        db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert");

        db.zapret_record_test(id, TestOutcome::Error, test_degree(0, 0, &[]), None)
            .await
            .expect("record test");

        let row = db
            .zapret_list_summaries(group.id)
            .await
            .expect("summaries")
            .into_iter()
            .find(|row| row.id == id)
            .expect("summary");
        assert_eq!(
            row.last_test,
            Some(TestOutcome::Error),
            "the verdict is an observation and must be kept"
        );
        assert_eq!(
            row.last_test_degree, None,
            "an error has no numbers, and `test_total == 0` is how the row says so"
        );
        assert!(
            row.last_test_at_ms.is_some(),
            "and it still counts as having been observed"
        );

        // The same zero answered with nine cut is a *measurement* — nine endpoints exercised, none
        // answering — so it keeps its count. The rule is about the empty degree, not about the
        // verdict being an unhappy one.
        db.zapret_record_test(id, TestOutcome::Unreachable, test_degree(0, 9, &[]), None)
            .await
            .expect("record test");
        let row = db
            .zapret_list_summaries(group.id)
            .await
            .expect("summaries")
            .into_iter()
            .find(|row| row.id == id)
            .expect("summary");
        assert_eq!(
            row.last_test_degree.as_ref().map(ZapretTestDegree::ratio),
            Some("0/9".to_owned()),
            "an all-cut run is a measurement and keeps its count"
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// Both of a degree's group lists survive the round trip, and they stay separate.
    ///
    /// This is the end-to-end proof for the second column, and it is a separate test from the one
    /// above because it is a different failure: that one pins what a *verdict* does to the degree,
    /// this one pins that the two lists are two columns. A build that wrote the partial list into
    /// `test_clear_groups` — the shape a single-list implementation would take — would pass every
    /// in-memory test and turn every partly-answered service into a claim that it works.
    #[tokio::test]
    async fn a_partly_answered_service_survives_the_round_trip_in_its_own_column() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-partial-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("Probe".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");
        let spec = test_zapret_spec("partial-groups");
        let id = spec.id;
        db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert");

        db.zapret_record_test(
            id,
            TestOutcome::Unreachable,
            test_degree_partial(8, 9, &["Discord", "Google"], &["YouTube"]),
            None,
        )
        .await
        .expect("record test");

        let row = db
            .zapret_list_summaries(group.id)
            .await
            .expect("summaries")
            .into_iter()
            .find(|row| row.id == id)
            .expect("summary");
        let degree = row.last_test_degree.expect("the degree was recorded");
        assert_eq!(degree.ratio(), "8/9");
        assert_eq!(
            degree.clear_groups,
            vec!["Discord".to_owned(), "Google".to_owned()],
            "the whole services keep their own column, in the order they were recorded"
        );
        assert_eq!(
            degree.partial_groups,
            vec!["YouTube".to_owned()],
            "and the partly-answered service is in neither the other column nor lost"
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn zapret_insert_refuses_groups_that_are_not_zapret() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-kind-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let manual = db.list_groups().await.expect("groups").remove(0);
        assert_eq!(manual.kind, GroupKind::Manual);

        let spec = test_zapret_spec("misfiled");
        assert_eq!(
            db.zapret_insert(manual.id, spec.clone(), spec.provenance.clone(), vec![])
                .await
                .expect_err("manual group must reject strategies")
                .code,
            ErrorCode::InvalidArgument
        );

        // And the reverse: servers cannot be imported into a zapret group.
        let zapret = db
            .create_group("Zapret".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");
        assert_eq!(
            db.apply_import(
                zapret.id,
                zapret.revision,
                vec![test_stored_server(zapret.id, 1080)],
            )
            .await
            .expect_err("zapret group must reject servers")
            .code,
            ErrorCode::InvalidArgument
        );

        // A zapret group cannot carry subscription settings.
        assert_eq!(
            db.create_group(
                "Bad Zapret".into(),
                GroupKind::Zapret,
                Some("https://example.com/sub.txt".into()),
            )
            .await
            .expect_err("zapret group must reject a subscription url")
            .code,
            ErrorCode::InvalidArgument
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn zapret_assets_and_engine_state_round_trip() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-assets-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");

        let asset = AssetRef {
            sha256: [0x5A; 32],
            name: "hostlist.txt".into(),
            size: 4096,
        };
        assert!(!db.zapret_asset_known(&asset.sha256).await.expect("known"));
        db.zapret_asset_register(asset.clone(), AssetKind::Hostlist, AssetSource::CatalogPack)
            .await
            .expect("register");
        assert!(db.zapret_asset_known(&asset.sha256).await.expect("known"));
        // Re-registering the same digest is idempotent, not an error.
        db.zapret_asset_register(asset.clone(), AssetKind::Hostlist, AssetSource::CatalogPack)
            .await
            .expect("re-register");
        assert!(db.zapret_asset_known(&asset.sha256).await.expect("known"));

        // A freshly migrated database comes up with an idle engine slot, not a missing row. The
        // seeded row carries a real `updated_at_ms`, so only the logical fields are compared.
        let initial = db.zapret_engine_state().await.expect("engine state");
        assert_eq!(initial.active_strategy_id, None);
        assert_eq!(initial.engine, None);
        assert_eq!(initial.generation, 0);
        assert_eq!(initial.pid, None);
        assert_eq!(initial.status, neko_domain::ZapretEngineStatus::Idle);
        assert_eq!(initial.last_error, None);

        // `zapret_engine_state.active_strategy_id` is a real foreign key, so the slot can only
        // point at a strategy that exists.
        let group = db
            .create_group("Engine".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");
        let spec = test_zapret_spec("engine-target");
        let strategy_id = spec.id;
        db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert strategy");

        let snapshot = ZapretEngineSnapshot {
            active_strategy_id: Some(strategy_id),
            engine: Some(neko_domain::RawEngineKind::Zapretd),
            generation: 7,
            pid: Some(999),
            status: neko_domain::ZapretEngineStatus::Running,
            last_error: None,
            updated_at_ms: 1_700_000_000_123,
            // `zapret_save_engine_state` deliberately ignores the remembered choice, so this field
            // is not part of what that call round-trips — see
            // `the_remembered_strategy_survives_a_stop_and_not_a_delete` for the write that owns it.
            last_strategy_id: None,
        };
        db.zapret_save_engine_state(snapshot.clone())
            .await
            .expect("save engine state");
        assert_eq!(
            db.zapret_engine_state().await.expect("engine state"),
            snapshot
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// The remembered choice outlives a stop, and does not outlive the strategy.
    ///
    /// This is the whole point of `zapret_engine_state.last_strategy_id` (migration `0007`), and
    /// both halves of it are silent failures if they break: a `disable` that cleared the column
    /// would send the next `z` back to the first row in the catalog, and a delete that left it set
    /// would point the control at a strategy that no longer exists.
    #[tokio::test]
    async fn the_remembered_strategy_survives_a_stop_and_not_a_delete() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-zapret-remember-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db
            .create_group("Remember".into(), GroupKind::Zapret, None)
            .await
            .expect("create zapret group");
        let first = test_zapret_spec("first");
        let second = test_zapret_spec("second");
        for spec in [&first, &second] {
            db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
                .await
                .expect("insert");
        }
        assert_eq!(
            db.zapret_engine_state()
                .await
                .expect("engine state")
                .last_strategy_id,
            None,
            "a database that never chose anything remembers nothing"
        );

        // Choosing writes both halves: the active flag the catalog lists by, and the memory.
        db.zapret_set_active(Some(second.id))
            .await
            .expect("activate");
        db.zapret_save_engine_state(ZapretEngineSnapshot {
            active_strategy_id: Some(second.id),
            status: neko_domain::ZapretEngineStatus::Running,
            updated_at_ms: 1_700_000_000_000,
            ..ZapretEngineSnapshot::default()
        })
        .await
        .expect("save running state");
        let running = db.zapret_engine_state().await.expect("engine state");
        assert_eq!(running.active_strategy_id, Some(second.id));
        assert_eq!(running.last_strategy_id, Some(second.id));

        // A stop clears what is *running* and nothing else.
        db.zapret_set_active(None).await.expect("deactivate");
        db.zapret_save_engine_state(ZapretEngineSnapshot {
            active_strategy_id: None,
            status: neko_domain::ZapretEngineStatus::Idle,
            updated_at_ms: 1_700_000_000_001,
            ..ZapretEngineSnapshot::default()
        })
        .await
        .expect("save idle state");
        let stopped = db.zapret_engine_state().await.expect("engine state");
        assert_eq!(
            stopped.active_strategy_id, None,
            "nothing is steering after a stop"
        );
        assert_eq!(
            stopped.last_strategy_id,
            Some(second.id),
            "the choice survives the stop: the next `z` must re-activate it, not the first row"
        );
        // And the strategy the choice names is not the first one, so a fallback that ignored the
        // column would be observably different rather than accidentally right.
        assert_ne!(first.id, second.id);

        // Choosing a different one replaces the memory rather than accumulating.
        db.zapret_set_active(Some(first.id))
            .await
            .expect("activate the other");
        assert_eq!(
            db.zapret_engine_state()
                .await
                .expect("engine state")
                .last_strategy_id,
            Some(first.id)
        );

        // Deleting the strategy the memory names must not leave it dangling.
        db.zapret_delete(first.id).await.expect("delete");
        assert_eq!(
            db.zapret_engine_state()
                .await
                .expect("engine state")
                .last_strategy_id,
            None,
            "`ON DELETE SET NULL` keeps the memory from outliving the row it names"
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    // ───────────────────────────────────────────────────────────────────────
    // The WARP group's label and the one node writer (`ADR-0117`/`ADR-0118`)
    // ───────────────────────────────────────────────────────────────────────

    #[cfg(feature = "warp")]
    fn warp_db(tag: &str) -> (DbHandle, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-warp-{tag}-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        (db, path)
    }

    /// A code observed by a live session replaces the one a tester measured (`ADR-0219`,
    /// `ADR-0224`).
    ///
    /// The two callers share one writer, so this is the store half of the guarantee the supervisor
    /// relies on: `persist_live_colo` decides *whether* to write, and the write it makes must
    /// overwrite a different, already-persisted code rather than being ignored as "not new". The
    /// revision bump is what tells the interface the row changed.
    #[cfg(feature = "warp")]
    #[tokio::test]
    async fn a_live_colo_replaces_the_code_a_tester_measured() {
        let (db, path) = warp_db("colo-replace");
        let default_group = db.list_groups().await.expect("groups").remove(0);
        let import = db
            .apply_source_import(
                "sub.txt".into(),
                "https://example.com/sub.txt".into(),
                "http".into(),
                vec![test_stored_server(default_group.id, 1080)],
            )
            .await
            .expect("import");
        let (_, rows) = db.list_summaries(import.group_id).await.expect("summaries");
        let server_id = rows[0].id;

        let measured_rev = db
            .patch_colo(server_id, Some("ARN".to_owned()))
            .await
            .expect("tester colo");
        let (_, rows) = db.list_summaries(import.group_id).await.expect("summaries");
        assert_eq!(rows[0].colo.as_deref(), Some("ARN"));

        let live_rev = db
            .patch_colo(server_id, Some("DME".to_owned()))
            .await
            .expect("live colo");
        assert!(
            live_rev > measured_rev,
            "a different live code bumps the revision the interface watches"
        );
        let (_, rows) = db.list_summaries(import.group_id).await.expect("summaries");
        assert_eq!(
            rows[0].colo.as_deref(),
            Some("DME"),
            "the live observation wins over the tester's code"
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// The group is found by its **label**, not its name, and created exactly once — which is what
    /// keeps two `a` presses, or two clients, from making two groups.
    #[cfg(feature = "warp")]
    #[tokio::test]
    async fn the_warp_group_is_found_by_its_label_and_created_once() {
        let (db, path) = warp_db("group");
        let first = db
            .warp_ensure_group("WARP".to_owned())
            .await
            .expect("ensure");
        let second = db
            .warp_ensure_group("WARP (renamed)".to_owned())
            .await
            .expect("ensure again");
        assert_eq!(first, second, "the label, not the name, is the identity");
        let groups = db.list_groups().await.expect("groups");
        // Counted by label rather than by total: a fresh database already holds the `Default` group
        // the schema seeds, and what this test is about is that a *second* WARP group was not made.
        let labelled: Vec<_> = groups.iter().filter(|group| group.warp_label).collect();
        assert_eq!(labelled.len(), 1, "one WARP group, whatever else is there");
        assert_eq!(labelled[0].kind, GroupKind::Manual);
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// A user-created group carries no label, so the `a` key stays the ordinary add key everywhere
    /// else — the property that makes the label a label and not a kind.
    #[cfg(feature = "warp")]
    #[tokio::test]
    async fn an_ordinary_group_is_not_labelled() {
        let (db, path) = warp_db("plain");
        db.create_group("Servers".to_owned(), GroupKind::Manual, None)
            .await
            .expect("create");
        let groups = db.list_groups().await.expect("groups");
        assert!(groups.iter().all(|group| !group.warp_label));
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// The two catalogues round-trip, an endpoint is keyed by device × address × port, and a second
    /// measurement updates rather than duplicates (`ADR-0217`).
    #[cfg(feature = "warp")]
    #[tokio::test]
    async fn a_warp_device_and_its_endpoints_round_trip() {
        let (db, path) = warp_db("catalogue");
        let device = db
            .warp_create_device(
                "2de4 (WireGuard)".to_owned(),
                neko_domain::WarpTunnelKind::WireGuard,
                "device-2de4".to_owned(),
                "{\"private_key\":\"secret\"}".to_owned(),
                "{}".to_owned(),
            )
            .await
            .expect("create device");
        assert_eq!(device.device_id, "device-2de4");
        assert_eq!(db.warp_list_devices().await.expect("list").len(), 1);

        let record = db
            .warp_read_device(device.id.clone())
            .await
            .expect("read")
            .expect("the row is there");
        assert_eq!(record.account_json, "{\"private_key\":\"secret\"}");
        assert!(
            !format!("{record:?}").contains("secret"),
            "Debug is redacted"
        );

        let first = neko_domain::WarpEndpointSummary {
            address: "188.114.96.96".to_owned(),
            port: 2408,
            colo: Some("ARN".to_owned()),
            latency_ms: Some(41),
            measured_at_ms: 1,
        };
        let second = neko_domain::WarpEndpointSummary {
            address: "8.6.112.1".to_owned(),
            port: 2408,
            colo: Some("DME".to_owned()),
            latency_ms: Some(38),
            measured_at_ms: 1,
        };
        db.warp_record_endpoints(
            "device-2de4".to_owned(),
            vec![first.clone(), second.clone()],
            Some("7".to_owned()),
        )
        .await
        .expect("record");
        let rows = db
            .warp_list_endpoints("device-2de4".to_owned())
            .await
            .expect("list endpoints");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].address, "8.6.112.1", "best ping first");

        let mut remeasured = first.clone();
        remeasured.latency_ms = Some(12);
        remeasured.colo = Some("WAW".to_owned());
        db.warp_record_endpoints("device-2de4".to_owned(), vec![remeasured], None)
            .await
            .expect("re-record");
        let rows = db
            .warp_list_endpoints("device-2de4".to_owned())
            .await
            .expect("list endpoints");
        assert_eq!(
            rows.len(),
            2,
            "the same tuple updates, it does not duplicate"
        );
        assert_eq!(rows[0].address, "188.114.96.96");
        assert_eq!(rows[0].colo.as_deref(), Some("WAW"));

        db.warp_delete_endpoints("device-2de4".to_owned())
            .await
            .expect("clear");
        assert!(
            db.warp_list_endpoints("device-2de4".to_owned())
                .await
                .expect("list")
                .is_empty()
        );

        db.warp_delete_device(device.id).await.expect("delete");
        assert!(db.warp_list_devices().await.expect("list").is_empty());
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// The journal holds **several** third-level rows (`ADR-0240`): they share the `mega` slot name,
    /// so the composite `(slot, plan_hash)` key is what keeps them apart. Without it the second chain
    /// would overwrite the first and its process would never be reaped after a crash.
    #[tokio::test]
    async fn the_runtime_journal_holds_several_third_level_rows() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-journal-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let row = |slot: neko_domain::RuntimeSlot, hash: &str| RuntimeSlotPersistedState {
            slot,
            generation: 1,
            plan_hash: hash.to_owned(),
            owner_instance_id: "instance".to_owned(),
            pid: None,
            process_start_id: None,
            config_path: None,
            privileged: false,
            status: "running".to_owned(),
        };
        db.replace_runtime_journal(vec![
            row(neko_domain::RuntimeSlot::Primary, "primary"),
            row(neko_domain::RuntimeSlot::Aux, "aux"),
            row(neko_domain::RuntimeSlot::Mega, "mega-3081"),
            row(neko_domain::RuntimeSlot::Mega, "mega-3082"),
        ])
        .await
        .expect("two third-level rows are stored");
        let loaded = db.load_runtime_journal().await.expect("journal loads");
        assert_eq!(loaded.len(), 4);
        assert_eq!(
            loaded
                .iter()
                .filter(|row| row.slot == neko_domain::RuntimeSlot::Mega)
                .count(),
            2
        );
        drop(db);
        let _ = std::fs::remove_file(path);
    }
    /// `ADR-0247`: a router's inbound set and shuffle targets round-trip in a stable order.
    ///
    /// A target equal to one of the router's own inbound ports is **stored**, not refused: the
    /// compiler emits it on every other inbound and omits it only on its own listener
    /// (`compile_route_rules_scoped`). Refusing it here would make the ordinary shuffle table
    /// uneditable.
    #[tokio::test]
    async fn router_ports_and_shuffle_targets_round_trip() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-router-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let profile = db
            .create_profile("router".to_owned(), vec![2081, 2080, 2081])
            .await
            .expect("create the router");
        assert_eq!(profile.ports, vec![2080, 2081], "sorted and deduplicated");

        let rule = |port: u16, negate: bool| SplitRule {
            id: RuleId::new(),
            profile_id: profile.id,
            value: "yandex.ru".into(),
            negate,
            enabled: true,
            sort_order: 0,
            target_port: port,
        };
        let saved = db
            .replace_split_rules(profile.id, vec![rule(2082, false), rule(2080, true)])
            .await
            .expect("a self-target is stored as a rule, not refused");
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].target_port, 2082);
        assert!(saved[1].negate);
        assert!(
            profile.is_self_target(&saved[1]),
            "a target on an inbound port is stored as a real rule"
        );
        assert!(!profile.is_self_target(&saved[0]));

        let updated = db
            .update_profile(profile.id, "router".to_owned(), vec![2080, 2082])
            .await
            .expect("changing the inbound set is not refused either");
        assert_eq!(updated.ports, vec![2080, 2082]);
        assert_eq!(
            db.list_split_rules(profile.id).await.expect("rules").len(),
            2,
            "the rules keep their targets; the window marks the now-inert row"
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// `ADR-0247`: "off is the base state" is the database's own default, not a TUI opinion.
    #[tokio::test]
    async fn a_fresh_database_starts_with_routing_off() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-routing-default-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        assert!(
            db.routing_off().await.expect("the switch"),
            "a fresh database is parked"
        );
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// Selecting a router turns routing on; parking it turns the switch off without touching the
    /// row — the same router, its ports and its remembered node survive both gestures.
    #[tokio::test]
    async fn parking_a_router_keeps_its_ports_and_selection() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-park-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let group = db.list_groups().await.expect("groups").remove(0);
        let stored = test_stored_server(group.id, 1080);
        let server_id = stored.summary.id;
        let imported = db
            .apply_source_import(
                "sub.txt".into(),
                "https://example.com/sub.txt".into(),
                "http".into(),
                vec![stored],
            )
            .await
            .expect("import");
        assert!(db.routing_off().await.expect("the default"));

        let router = db
            .create_profile("office".to_owned(), vec![2080, 2081])
            .await
            .expect("create a router");
        db.save_selection(router.id, imported.group_id, server_id)
            .await
            .expect("remember a node");
        db.set_active_profile(router.id)
            .await
            .expect("select the router");
        assert!(
            !db.routing_off().await.expect("the switch"),
            "selecting a router is what turns routing on"
        );

        db.set_routing_off(true).await.expect("park it");
        assert!(db.routing_off().await.expect("the switch"));
        let parked = db
            .active_profile()
            .await
            .expect("active profile")
            .expect("the row is still the active one");
        assert_eq!(parked.id, router.id);
        assert_eq!(parked.ports, vec![2080, 2081], "parking is not deleting");
        assert_eq!(
            parked.selected_server_id,
            Some(server_id),
            "the remembered node belongs to the row, not to the rules"
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// The list is in creation order. It used to put the active row first, so selecting a router
    /// moved it under the cursor (`ADR-0247`).
    #[tokio::test]
    async fn selecting_a_router_does_not_reorder_the_list() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-router-order-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let first = db
            .create_profile("first".to_owned(), Vec::new())
            .await
            .expect("first");
        let second = db
            .create_profile("second".to_owned(), Vec::new())
            .await
            .expect("second");
        db.set_active_profile(second.id)
            .await
            .expect("select second");
        let ordered: Vec<_> = db
            .list_profiles()
            .await
            .expect("profiles")
            .into_iter()
            .map(|profile| profile.id)
            .collect();
        let first_position = ordered.iter().position(|id| *id == first.id);
        let second_position = ordered.iter().position(|id| *id == second.id);
        assert!(
            first_position < second_position,
            "the selected row keeps its place: {ordered:?}"
        );
        assert_eq!(
            db.active_profile()
                .await
                .expect("active")
                .expect("a row")
                .id,
            second.id
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }

    /// Deleting the active row is refused while it is routing and allowed while it is parked
    /// (`ADR-0247`). Either way the database keeps exactly one active row: the successor takes the
    /// flag in the same transaction, and the parked flag is not touched.
    #[tokio::test]
    async fn a_parked_router_can_be_deleted_and_a_successor_takes_over() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-store-delete-parked-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = DbHandle::open(path.clone()).expect("open db");
        let seeded = db
            .active_profile()
            .await
            .expect("active")
            .expect("the seeded row");
        let office = db
            .create_profile("office".to_owned(), vec![2080])
            .await
            .expect("create a router");
        db.set_active_profile(office.id)
            .await
            .expect("select the new router");

        let refused = db
            .delete_profile(office.id)
            .await
            .expect_err("the routed row is the plan");
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert!(
            !db.routing_off().await.expect("the switch"),
            "a refused delete leaves routing on"
        );

        db.set_routing_off(true).await.expect("park it");
        db.delete_profile(office.id)
            .await
            .expect("a parked row is memory, not the plan");
        let active = db
            .active_profile()
            .await
            .expect("active")
            .expect("the successor");
        assert_eq!(
            active.id, seeded.id,
            "the next row takes the active flag, so no apply has to guess"
        );
        assert!(
            db.routing_off().await.expect("the switch"),
            "deleting a parked row does not turn routing on"
        );
        assert!(
            db.list_profiles()
                .await
                .expect("profiles")
                .iter()
                .all(|profile| profile.id != office.id),
            "the row is gone"
        );

        drop(db);
        let _ = std::fs::remove_file(path);
    }
}
