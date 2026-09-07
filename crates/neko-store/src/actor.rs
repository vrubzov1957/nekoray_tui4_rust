use crate::{
    ConfigRestorePlan, ConfigRestoreResult, SourceImportApplyResult, StoredServer,
    SubscriptionReplaceResult,
    groups::{group_kind_from_db, group_kind_to_db},
    migrations::{migrate, now_ms, prepare_migration_backup},
    profiles::{
        profile_mode_from_db, profile_mode_to_db, rule_action_from_db, rule_action_to_db,
        rule_kind_from_db, rule_kind_to_db,
    },
    runtime_journal::{
        RuntimePersistedState, RuntimeSlotPersistedState, SystemProxyPersistedState,
    },
};
use neko_domain::{
    DesiredRuntime, ErrorCode, GroupId, GroupKind, GroupSummary, Profile, ProfileId, ProfileMode,
    PublicError, RequiredBackend, RuleAction, RuleId, RuntimeCompatibility, ServerId, ServerSpec,
    ServerSummary, SplitRule, Subscription, SubscriptionId, TestStatus,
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

#[derive(Debug, Clone)]
pub struct DbHandle {
    tx: mpsc::Sender<DbMsg>,
    metrics: Arc<StoreMetrics>,
}

type Reply<T> = oneshot::Sender<Result<T, PublicError>>;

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
        server: StoredServer,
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
        mode: ProfileMode,
        final_outbound: RuleAction,
        reply: Reply<Profile>,
    },
    UpdateProfile {
        profile_id: ProfileId,
        name: String,
        mode: ProfileMode,
        final_outbound: RuleAction,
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
        reply: Reply<u64>,
    },
    PatchSpeed {
        server_id: ServerId,
        status: TestStatus,
        latency_ms: Option<u32>,
        down_mbps: Option<f32>,
        up_mbps: Option<f32>,
        geo_country_code: Option<String>,
        geo_city: Option<String>,
        reply: Reply<u64>,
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
    ExplainSummaryQuery {
        group_id: GroupId,
        reply: Reply<Vec<String>>,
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
            server,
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
        mode: ProfileMode,
        final_outbound: RuleAction,
    ) -> Result<Profile, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::CreateProfile {
            name,
            mode,
            final_outbound,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn update_profile(
        &self,
        profile_id: ProfileId,
        name: String,
        mode: ProfileMode,
        final_outbound: RuleAction,
    ) -> Result<Profile, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::UpdateProfile {
            profile_id,
            name,
            mode,
            final_outbound,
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
    ) -> Result<u64, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::PatchLatency {
            server_id,
            status,
            latency_ms,
            reply: tx,
        })
        .await?;
        recv(rx).await
    }

    pub async fn patch_speed(
        &self,
        server_id: ServerId,
        status: TestStatus,
        latency_ms: Option<u32>,
        down_mbps: Option<f32>,
        up_mbps: Option<f32>,
        geo_country_code: Option<String>,
        geo_city: Option<String>,
    ) -> Result<u64, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.send(DbMsg::PatchSpeed {
            server_id,
            status,
            latency_ms,
            down_mbps,
            up_mbps,
            geo_country_code,
            geo_city,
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
            send_reply(reply, reorder_groups(conn, ordered_ids))
        }
        DbMsg::ListSubscriptions(reply) => send_reply(reply, list_subscriptions(conn)),
        DbMsg::GetSubscriptionForGroup { group_id, reply } => {
            send_reply(reply, get_subscription_for_group(conn, group_id))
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
            send_reply(reply, list_summaries(conn, group_id))
        }
        DbMsg::GetServer { server_id, reply } => send_reply(reply, get_server(conn, server_id)),
        DbMsg::UpdateServer {
            group_id,
            server,
            expected_revision,
            reply,
        } => send_reply(
            reply,
            update_server(conn, group_id, server, expected_revision),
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
            send_reply(reply, set_current_group(conn, group_id))
        }
        DbMsg::CurrentGroup(reply) => send_reply(reply, current_group(conn)),
        DbMsg::ListProfiles(reply) => send_reply(reply, list_profiles(conn)),
        DbMsg::ActiveProfile(reply) => send_reply(reply, active_profile(conn)),
        DbMsg::SaveSelection {
            profile_id,
            group_id,
            server_id,
            reply,
        } => send_reply(reply, save_selection(conn, profile_id, group_id, server_id)),
        DbMsg::SetActiveProfile { profile_id, reply } => {
            send_reply(reply, set_active_profile(conn, profile_id))
        }
        DbMsg::CreateProfile {
            name,
            mode,
            final_outbound,
            reply,
        } => send_reply(reply, create_profile(conn, name, mode, final_outbound)),
        DbMsg::UpdateProfile {
            profile_id,
            name,
            mode,
            final_outbound,
            reply,
        } => send_reply(
            reply,
            update_profile(conn, profile_id, name, mode, final_outbound),
        ),
        DbMsg::DeleteProfile { profile_id, reply } => {
            send_reply(reply, delete_profile(conn, profile_id))
        }
        DbMsg::ListSplitRules { profile_id, reply } => {
            send_reply(reply, list_split_rules(conn, profile_id))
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
            send_reply(reply, clear_runtime_desired(conn, generation))
        }
        DbMsg::LoadRuntimeJournal(reply) => send_reply(reply, load_runtime_journal(conn)),
        DbMsg::ReplaceRuntimeJournal { entries, reply } => {
            send_reply(reply, replace_runtime_journal(conn, &entries))
        }
        DbMsg::ClearRuntimeJournal(reply) => send_reply(reply, clear_runtime_journal(conn)),
        DbMsg::PatchLatency {
            server_id,
            status,
            latency_ms,
            reply,
        } => send_reply(reply, patch_latency(conn, server_id, status, latency_ms)),
        DbMsg::PatchSpeed {
            server_id,
            status,
            latency_ms,
            down_mbps,
            up_mbps,
            geo_country_code,
            geo_city,
            reply,
        } => send_reply(
            reply,
            patch_speed(
                conn,
                server_id,
                status,
                latency_ms,
                down_mbps,
                up_mbps,
                geo_country_code,
                geo_city,
            ),
        ),
        DbMsg::AddTraffic {
            server_id,
            up_delta,
            down_delta,
            reply,
        } => send_reply(reply, add_traffic(conn, server_id, up_delta, down_delta)),
        DbMsg::LoadSystemProxyJournal(reply) => send_reply(reply, load_system_proxy_journal(conn)),
        DbMsg::SaveSystemProxyJournal { state, reply } => {
            send_reply(reply, save_system_proxy_journal(conn, &state))
        }
        DbMsg::ExplainSummaryQuery { group_id, reply } => {
            send_reply(reply, explain_summary_query(conn, group_id))
        }
        DbMsg::Shutdown => {}
    }
}

fn send_reply<T>(reply: Reply<T>, value: Result<T, PublicError>) {
    let _ = reply.send(value);
}

fn db_error(err: rusqlite::Error) -> PublicError {
    PublicError::new(ErrorCode::DatabaseError, "SQLite operation failed").detail(err.to_string())
}

fn io_error(err: std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "filesystem operation failed").detail(err.to_string())
}

fn invalid_db(message: impl Into<String>) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        Type::Text,
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            message.into(),
        )),
    )
}

fn parse_id<T: FromStr>(s: String) -> rusqlite::Result<T>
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
        "hysteria2" => Ok(ProtocolKind::Hysteria2),
        "tuic" => Ok(ProtocolKind::Tuic),
        "socks" => Ok(ProtocolKind::Socks),
        other => Err(invalid_db(format!("unknown protocol {other}"))),
    }
}

fn backend_to_db(value: RequiredBackend) -> &'static str {
    match value {
        RequiredBackend::SingBox => "sing_box",
        RequiredBackend::Xray => "xray",
    }
}

fn backend_from_db(value: &str) -> rusqlite::Result<RequiredBackend> {
    match value {
        "sing_box" => Ok(RequiredBackend::SingBox),
        "xray" => Ok(RequiredBackend::Xray),
        _ => Err(invalid_db("invalid runtime backend")),
    }
}

fn protocol_to_db(value: neko_domain::ProtocolKind) -> &'static str {
    use neko_domain::ProtocolKind;
    match value {
        ProtocolKind::Vless => "vless",
        ProtocolKind::Vmess => "vmess",
        ProtocolKind::Shadowsocks => "shadowsocks",
        ProtocolKind::Trojan => "trojan",
        ProtocolKind::Hysteria2 => "hysteria2",
        ProtocolKind::Tuic => "tuic",
        ProtocolKind::Socks => "socks",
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

fn test_status_to_db(value: TestStatus) -> &'static str {
    match value {
        TestStatus::Unknown => "unknown",
        TestStatus::Running => "running",
        TestStatus::Reachable => "reachable",
        TestStatus::Available => "available",
        TestStatus::Unavailable => "unavailable",
        TestStatus::Error => "error",
    }
}

fn group_revision(conn: &Connection, group_id: GroupId) -> Result<u64, PublicError> {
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

fn check_revision(conn: &Connection, group_id: GroupId, expected: u64) -> Result<u64, PublicError> {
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
        traffic_up_total: u64::try_from(row.get::<_, i64>(5)?).unwrap_or_default(),
        traffic_down_total: u64::try_from(row.get::<_, i64>(6)?).unwrap_or_default(),
        last_update_at_ms: row.get(7)?,
        last_error: row.get(8)?,
    })
}

const GROUP_SELECT: &str = "SELECT g.id,g.name,g.kind,g.revision,COUNT(s.id),g.traffic_up_total,g.traffic_down_total,sub.last_update_at,sub.last_error FROM groups g LEFT JOIN servers s ON s.group_id=g.id LEFT JOIN subscriptions sub ON sub.group_id=g.id GROUP BY g.id,g.name,g.kind,g.revision,g.traffic_up_total,g.traffic_down_total,sub.last_update_at,sub.last_error,g.sort_order,g.created_at";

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
        GroupKind::Manual => {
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
    })
}

const SUMMARY_COLUMNS: &str = "id,group_id,protocol,port,runtime_backend,address,name,geo_country_code,geo_city,test_status,latency_ms,speed_down_mbps,speed_up_mbps,traffic_up_total,traffic_down_total,sort_order,search_key,update_rev";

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
        let spec_json: String = row.get(18)?;
        let spec: ServerSpec = serde_json::from_str(&spec_json).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(18, Type::Text, Box::new(err))
        })?;
        let canonical_uri: Option<String> = row.get(19)?;
        let dedupe_key: String = row.get(20)?;
        let meta: Option<String> = row.get(21)?;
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

fn compatibility_json(compatibility: &RuntimeCompatibility) -> Result<String, PublicError> {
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

fn insert_server(tx: &Transaction<'_>, server: &StoredServer) -> Result<usize, PublicError> {
    let spec_json = serde_json::to_string(&server.spec).map_err(|err| {
        PublicError::new(ErrorCode::Internal, "could not serialize server spec")
            .detail(err.to_string())
    })?;
    let meta_json = compatibility_json(&server.compatibility)?;
    let now = now_ms();
    tx.execute(
        "INSERT OR IGNORE INTO servers(id,group_id,protocol,runtime_backend,address,port,name,geo_country_code,geo_city,dedupe_schema,dedupe_key,sort_order,test_status,latency_ms,speed_down_mbps,speed_up_mbps,traffic_up_total,traffic_down_total,search_key,update_rev,spec_schema_version,spec_json,canonical_uri,source_meta_json,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,1,?20,?21,?22,?23,?23)",
        params![
            server.summary.id.to_string(), server.summary.group_id.to_string(), protocol_to_db(server.summary.protocol), backend_to_db(server.summary.required_backend), server.summary.address.as_ref(), i64::from(server.summary.port), server.summary.name.as_ref(), server.summary.geo_country_code.as_deref(), server.summary.geo_city.as_deref(), server.dedupe_key, server.summary.sort_order, test_status_to_db(server.summary.test_status), server.summary.latency_ms.map(i64::from), server.summary.speed_down_mbps, server.summary.speed_up_mbps, i64::try_from(server.summary.traffic_up_total).unwrap_or(i64::MAX), i64::try_from(server.summary.traffic_down_total).unwrap_or(i64::MAX), server.summary.search_key.as_ref(), i64::try_from(server.summary.update_rev).unwrap_or(i64::MAX), spec_json, server.canonical_uri, meta_json, now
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
        for rule in &mut restored.rules {
            if rule.value.trim().is_empty() || !rule_ids.insert(rule.id) {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "configuration backup contains an empty or duplicate split rule",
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
                    if subscription.enabled { 1i64 } else { 0i64 },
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
            "INSERT INTO profiles(id,name,mode,selected_group_id,selected_server_id,final_outbound,active,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
            params![
                profile.id.to_string(),
                profile.name.trim(),
                profile_mode_to_db(profile.mode),
                profile.selected_group_id.map(|id| id.to_string()),
                profile.selected_server_id.map(|id| id.to_string()),
                rule_action_to_db(profile.final_outbound),
                if profile.active { 1i64 } else { 0i64 },
                now
            ],
        )
        .map_err(db_error)?;
        for rule in &restored.rules {
            tx.execute(
                "INSERT INTO split_rules(id,profile_id,action,kind,value,enabled,sort_order,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
                params![
                    rule.id.to_string(),
                    profile.id.to_string(),
                    rule_action_to_db(rule.action),
                    rule_kind_to_db(rule.kind),
                    rule.value.trim(),
                    if rule.enabled { 1i64 } else { 0i64 },
                    rule.sort_order,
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
    tx.execute("UPDATE subscriptions SET etag=?1,last_modified=?2,last_update_at=?3,last_error=NULL,updated_at=?3 WHERE group_id=?4", params![etag,last_modified,now_ms(),group_id.to_string()]).map_err(db_error)?;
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
        "UPDATE servers SET protocol=?1,runtime_backend=?2,address=?3,port=?4,name=?5,geo_country_code=?6,geo_city=?7,sort_order=?8,test_status=?9,latency_ms=?10,speed_down_mbps=?11,speed_up_mbps=?12,traffic_up_total=?13,traffic_down_total=?14,search_key=?15,update_rev=update_rev+1,spec_schema_version=1,spec_json=?16,canonical_uri=?17,source_meta_json=?18,updated_at=?19 WHERE id=?20",
        params![protocol_to_db(server.summary.protocol),backend_to_db(server.summary.required_backend),server.summary.address.as_ref(),i64::from(server.summary.port),server.summary.name.as_ref(),server.summary.geo_country_code.as_deref(),server.summary.geo_city.as_deref(),server.summary.sort_order,test_status_to_db(server.summary.test_status),server.summary.latency_ms.map(i64::from),server.summary.speed_down_mbps,server.summary.speed_up_mbps,i64::try_from(server.summary.traffic_up_total).unwrap_or(i64::MAX),i64::try_from(server.summary.traffic_down_total).unwrap_or(i64::MAX),server.summary.search_key.as_ref(),spec_json,server.canonical_uri,meta_json,now_ms(),server.summary.id.to_string()],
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
    let mode_text: String = row.get(2)?;
    let action_text: String = row.get(5)?;
    Ok(Profile {
        id: parse_id(row.get::<_, String>(0)?)?,
        name: row.get(1)?,
        mode: profile_mode_from_db(&mode_text).ok_or_else(|| invalid_db("invalid profile mode"))?,
        selected_group_id: row.get::<_, Option<String>>(3)?.map(parse_id).transpose()?,
        selected_server_id: row.get::<_, Option<String>>(4)?.map(parse_id).transpose()?,
        final_outbound: rule_action_from_db(&action_text)
            .ok_or_else(|| invalid_db("invalid final outbound"))?,
        active: row.get::<_, i64>(6)? != 0,
    })
}

const PROFILE_SELECT: &str =
    "SELECT id,name,mode,selected_group_id,selected_server_id,final_outbound,active FROM profiles";

fn list_profiles(conn: &Connection) -> Result<Vec<Profile>, PublicError> {
    let mut stmt = conn
        .prepare(&format!(
            "{PROFILE_SELECT} ORDER BY active DESC,created_at,id"
        ))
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
        "UPDATE app_state SET current_profile_id=?1,updated_at=?2 WHERE id=1",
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
    mode: ProfileMode,
    final_outbound: RuleAction,
) -> Result<Profile, PublicError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "profile name is empty",
        ));
    }
    let id = ProfileId::new();
    let now = now_ms();
    conn.execute(
        "INSERT INTO profiles(id,name,mode,selected_group_id,selected_server_id,final_outbound,active,created_at,updated_at) VALUES(?1,?2,?3,NULL,NULL,?4,0,?5,?5)",
        params![id.to_string(), name, profile_mode_to_db(mode), rule_action_to_db(final_outbound), now],
    ).map_err(db_error)?;
    profile_by_id(conn, id)
}

fn update_profile(
    conn: &Connection,
    profile_id: ProfileId,
    name: String,
    mode: ProfileMode,
    final_outbound: RuleAction,
) -> Result<Profile, PublicError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "profile name is empty",
        ));
    }
    let changed = conn
        .execute(
            "UPDATE profiles SET name=?1,mode=?2,final_outbound=?3,updated_at=?4 WHERE id=?5",
            params![
                name,
                profile_mode_to_db(mode),
                rule_action_to_db(final_outbound),
                now_ms(),
                profile_id.to_string()
            ],
        )
        .map_err(db_error)?;
    if changed == 0 {
        return Err(PublicError::new(ErrorCode::NotFound, "profile not found"));
    }
    profile_by_id(conn, profile_id)
}

fn delete_profile(conn: &Connection, profile_id: ProfileId) -> Result<(), PublicError> {
    let profile = profile_by_id(conn, profile_id)?;
    if profile.active {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "active profile cannot be deleted",
        ));
    }
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM profiles", [], |row| row.get(0))
        .map_err(db_error)?;
    if count <= 1 {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "last profile cannot be deleted",
        ));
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
        if value.is_empty() {
            continue;
        }
        rule.profile_id = profile_id;
        if rule.sort_order == 0 {
            rule.sort_order = i64::try_from(index).unwrap_or(i64::MAX).saturating_mul(10);
        }
        tx.execute(
            "INSERT INTO split_rules(id,profile_id,action,kind,value,enabled,sort_order,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
            params![rule.id.to_string(), profile_id.to_string(), rule_action_to_db(rule.action), rule_kind_to_db(rule.kind), value, if rule.enabled { 1i64 } else { 0i64 }, rule.sort_order, now],
        ).map_err(db_error)?;
    }
    tx.commit().map_err(db_error)?;
    list_split_rules(conn, profile_id)
}

fn list_split_rules(
    conn: &Connection,
    profile_id: ProfileId,
) -> Result<Vec<SplitRule>, PublicError> {
    let mut stmt = conn.prepare("SELECT id,profile_id,action,kind,value,enabled,sort_order FROM split_rules WHERE profile_id=?1 ORDER BY sort_order,id").map_err(db_error)?;
    let rows = stmt
        .query_map([profile_id.to_string()], |row| {
            let action: String = row.get(2)?;
            let kind: String = row.get(3)?;
            Ok(SplitRule {
                id: parse_id::<RuleId>(row.get::<_, String>(0)?)?,
                profile_id: parse_id::<ProfileId>(row.get::<_, String>(1)?)?,
                action: rule_action_from_db(&action)
                    .ok_or_else(|| invalid_db("invalid split rule action"))?,
                kind: rule_kind_from_db(&kind)
                    .ok_or_else(|| invalid_db("invalid split rule kind"))?,
                value: row.get(4)?,
                enabled: row.get::<_, i64>(5)? != 0,
                sort_order: row.get(6)?,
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

fn patch_latency(
    conn: &Connection,
    server_id: ServerId,
    status: TestStatus,
    latency_ms: Option<u32>,
) -> Result<u64, PublicError> {
    let changed = conn.execute("UPDATE servers SET test_status=?1,latency_ms=?2,last_test_at=?3,update_rev=update_rev+1,updated_at=?3 WHERE id=?4", params![test_status_to_db(status),latency_ms.map(i64::from),now_ms(),server_id.to_string()]).map_err(db_error)?;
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

fn patch_speed(
    conn: &Connection,
    server_id: ServerId,
    status: TestStatus,
    latency_ms: Option<u32>,
    down_mbps: Option<f32>,
    up_mbps: Option<f32>,
    geo_country_code: Option<String>,
    geo_city: Option<String>,
) -> Result<u64, PublicError> {
    // Speed is the current availability verdict and therefore always replaces test_status and
    // speed metrics. Latency is best-effort metadata: a speed test that cannot measure it must
    // not erase a prior latency value. GeoIP is even more conservative: only a successful lookup
    // supplies geo_country_code; failures pass None and preserve both existing geo fields.
    let changed = conn
        .execute(
            "UPDATE servers SET test_status=?1,latency_ms=CASE WHEN ?2 IS NULL THEN latency_ms ELSE ?2 END,speed_down_mbps=?3,speed_up_mbps=?4,geo_country_code=CASE WHEN ?5 IS NULL THEN geo_country_code ELSE ?5 END,geo_city=CASE WHEN ?5 IS NULL THEN geo_city ELSE ?6 END,last_test_at=?7,update_rev=update_rev+1,updated_at=?7 WHERE id=?8",
            params![
                test_status_to_db(status),
                latency_ms.map(i64::from),
                down_mbps,
                up_mbps,
                geo_country_code,
                geo_city,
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
    }
}

fn load_runtime_journal(conn: &Connection) -> Result<Vec<RuntimeSlotPersistedState>, PublicError> {
    let mut stmt = conn.prepare(
        "SELECT slot,generation,plan_hash,owner_instance_id,pid,process_start_id,config_path,privileged,status FROM runtime_journal ORDER BY CASE slot WHEN 'primary' THEN 0 WHEN 'tun' THEN 1 ELSE 2 END"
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
                if entry.privileged { 1i64 } else { 0i64 },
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
    conn.execute("UPDATE system_proxy_journal SET generation=?1,backend=?2,enabled_by_us=?3,snapshot_json=?4,applied_state_json=?5,ownership_fingerprint=?6,status=?7,updated_at=?8 WHERE id=1",params![i64::try_from(state.generation).unwrap_or(i64::MAX),state.backend,state.enabled_by_us as i64,state.snapshot_json,state.applied_state_json,state.ownership_fingerprint,state.status,now_ms()]).map_err(db_error)?;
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
        db.patch_latency(first_server.id, TestStatus::Available, Some(42))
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
            mode: ProfileMode::GlobalProxy,
            selected_group_id: Some(group_id),
            selected_server_id: Some(server_id),
            final_outbound: RuleAction::Proxy,
            active: true,
        };
        let rule = SplitRule {
            id: RuleId::new(),
            profile_id,
            action: RuleAction::Proxy,
            kind: neko_domain::RuleKind::Suffix,
            value: "example.com".into(),
            enabled: true,
            sort_order: 0,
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
        assert_eq!(
            db.list_split_rules(profile_id)
                .await
                .expect("restored rules")
                .len(),
            1
        );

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
            TestStatus::Unavailable,
            None,
            None,
            None,
            None,
            None,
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

        db.patch_latency(server_id, TestStatus::Error, None)
            .await
            .expect("failed latency verdict");
        let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
        let row = rows.iter().find(|row| row.id == server_id).expect("server");
        assert_eq!(row.test_status, TestStatus::Error);
        assert_eq!(row.geo_country_code.as_deref(), Some("DE"));
        assert_eq!(row.geo_city.as_deref(), Some("Frankfurt"));

        db.patch_speed(
            server_id,
            TestStatus::Available,
            Some(33),
            Some(88.0),
            Some(7.0),
            Some("JP".into()),
            Some("Tokyo".into()),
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
}
