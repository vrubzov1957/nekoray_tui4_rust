use crate::{
    StoredServer, SubscriptionReplaceResult,
    groups::{group_kind_from_db, group_kind_to_db},
    migrations::{migrate, now_ms},
    profiles::{profile_mode_from_db, rule_action_from_db},
    runtime_journal::RuntimePersistedState,
};
use neko_domain::{
    DesiredRuntime, ErrorCode, GroupId, GroupKind, GroupSummary, Profile, ProfileId, PublicError,
    RuntimeCompatibility, ServerId, ServerSpec, ServerSummary, Subscription, SubscriptionId,
    TestStatus,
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
    DeleteGroup {
        id: GroupId,
        expected_revision: u64,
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
    ApplyImport {
        group_id: GroupId,
        expected_revision: u64,
        servers: Vec<StoredServer>,
        reply: Reply<(usize, usize, u64)>,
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
    LoadRuntimeState(Reply<RuntimePersistedState>),
    SaveRuntimeDesired {
        desired: DesiredRuntime,
        last_error: Option<String>,
        reply: Reply<()>,
    },
    PatchLatency {
        server_id: ServerId,
        status: TestStatus,
        latency_ms: Option<u32>,
        reply: Reply<u64>,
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
        DbMsg::DeleteGroup {
            id,
            expected_revision,
            reply,
        } => send_reply(reply, delete_group(conn, id, expected_revision)),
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
        DbMsg::ApplyImport {
            group_id,
            expected_revision,
            servers,
            reply,
        } => send_reply(
            reply,
            apply_import(conn, group_id, expected_revision, servers),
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
        DbMsg::LoadRuntimeState(reply) => send_reply(reply, load_runtime_state(conn)),
        DbMsg::SaveRuntimeDesired {
            desired,
            last_error,
            reply,
        } => send_reply(
            reply,
            save_runtime_desired(conn, &desired, last_error.as_deref()),
        ),
        DbMsg::PatchLatency {
            server_id,
            status,
            latency_ms,
            reply,
        } => send_reply(reply, patch_latency(conn, server_id, status, latency_ms)),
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

const GROUP_SELECT: &str = "SELECT g.id,g.name,g.kind,g.revision,COUNT(s.id),g.traffic_up_total,g.traffic_down_total,sub.last_update_at,sub.last_error FROM groups g LEFT JOIN servers s ON s.group_id=g.id LEFT JOIN subscriptions sub ON sub.group_id=g.id GROUP BY g.id,g.name,g.kind,g.revision,g.traffic_up_total,g.traffic_down_total,sub.last_update_at,sub.last_error";

fn list_groups(conn: &Connection) -> Result<Vec<GroupSummary>, PublicError> {
    let mut stmt = conn
        .prepare(&format!("{GROUP_SELECT} ORDER BY g.created_at,g.id"))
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
    tx.execute(
        "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at) VALUES(?1,?2,?3,1,0,0,?4,?4)",
        params![id.to_string(), name, group_kind_to_db(kind), now],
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
            "SELECT id FROM groups WHERE id<>?1 ORDER BY created_at,id LIMIT 1",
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
    let latency: Option<i64> = row.get(9)?;
    let up: i64 = row.get(12)?;
    let down: i64 = row.get(13)?;
    Ok(ServerSummary {
        id: parse_id(row.get::<_, String>(0)?)?,
        group_id: parse_id(row.get::<_, String>(1)?)?,
        protocol: protocol_from_db(&row.get::<_, String>(2)?)?,
        address: row.get::<_, String>(4)?.into(),
        port: u16::try_from(port_raw).map_err(|_| invalid_db("invalid server port"))?,
        name: row.get::<_, String>(5)?.into(),
        geo_country_code: row.get::<_, Option<String>>(6)?.map(Into::into),
        geo_city: row.get::<_, Option<String>>(7)?.map(Into::into),
        test_status: test_status_from_db(&row.get::<_, String>(8)?)?,
        latency_ms: latency.and_then(|v| u32::try_from(v).ok()),
        speed_down_mbps: row.get(10)?,
        speed_up_mbps: row.get(11)?,
        traffic_up_total: u64::try_from(up).unwrap_or_default(),
        traffic_down_total: u64::try_from(down).unwrap_or_default(),
        sort_order: row.get(14)?,
        search_key: row.get::<_, String>(15)?.into(),
        update_rev: u64::try_from(row.get::<_, i64>(16)?).unwrap_or_default(),
    })
}

const SUMMARY_COLUMNS: &str = "id,group_id,protocol,port,address,name,geo_country_code,geo_city,test_status,latency_ms,speed_down_mbps,speed_up_mbps,traffic_up_total,traffic_down_total,sort_order,search_key,update_rev";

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
        "SELECT {SUMMARY_COLUMNS},spec_json,canonical_uri,dedupe_key FROM servers WHERE id=?1"
    );
    conn.query_row(&sql, [server_id.to_string()], |row| {
        let summary = row_summary(row)?;
        let spec_json: String = row.get(17)?;
        let spec: ServerSpec = serde_json::from_str(&spec_json).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(17, Type::Text, Box::new(err))
        })?;
        let canonical_uri: Option<String> = row.get(18)?;
        let dedupe_key: String = row.get(19)?;
        Ok(StoredServer {
            summary,
            spec,
            compatibility: RuntimeCompatibility::Supported,
            canonical_uri,
            dedupe_key,
        })
    })
    .optional()
    .map_err(db_error)
}

fn insert_server(tx: &Transaction<'_>, server: &StoredServer) -> Result<usize, PublicError> {
    let spec_json = serde_json::to_string(&server.spec).map_err(|err| {
        PublicError::new(ErrorCode::Internal, "could not serialize server spec")
            .detail(err.to_string())
    })?;
    let now = now_ms();
    tx.execute(
        "INSERT OR IGNORE INTO servers(id,group_id,protocol,address,port,name,geo_country_code,geo_city,dedupe_schema,dedupe_key,sort_order,test_status,latency_ms,speed_down_mbps,speed_up_mbps,traffic_up_total,traffic_down_total,search_key,update_rev,spec_schema_version,spec_json,canonical_uri,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,1,?19,?20,?21,?21)",
        params![
            server.summary.id.to_string(), server.summary.group_id.to_string(), protocol_to_db(server.summary.protocol), server.summary.address.as_ref(), i64::from(server.summary.port), server.summary.name.as_ref(), server.summary.geo_country_code.as_deref(), server.summary.geo_city.as_deref(), server.dedupe_key, server.summary.sort_order, test_status_to_db(server.summary.test_status), server.summary.latency_ms.map(i64::from), server.summary.speed_down_mbps, server.summary.speed_up_mbps, i64::try_from(server.summary.traffic_up_total).unwrap_or(i64::MAX), i64::try_from(server.summary.traffic_down_total).unwrap_or(i64::MAX), server.summary.search_key.as_ref(), i64::try_from(server.summary.update_rev).unwrap_or(i64::MAX), spec_json, server.canonical_uri, now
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

#[derive(Debug, Clone)]
struct ExistingRow {
    id: ServerId,
    test_status: TestStatus,
    latency_ms: Option<u32>,
    speed_down_mbps: Option<f32>,
    speed_up_mbps: Option<f32>,
    traffic_up_total: u64,
    traffic_down_total: u64,
    geo_country_code: Option<String>,
    geo_city: Option<String>,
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

    let mut existing = HashMap::<String, ExistingRow>::new();
    {
        let mut stmt = tx.prepare("SELECT dedupe_key,id,test_status,latency_ms,speed_down_mbps,speed_up_mbps,traffic_up_total,traffic_down_total,geo_country_code,geo_city FROM servers WHERE group_id=?1").map_err(db_error)?;
        let rows = stmt
            .query_map([group_id.to_string()], |row| {
                let key: String = row.get(0)?;
                let latency: Option<i64> = row.get(3)?;
                Ok((
                    key,
                    ExistingRow {
                        id: parse_id(row.get::<_, String>(1)?)?,
                        test_status: test_status_from_db(&row.get::<_, String>(2)?)?,
                        latency_ms: latency.and_then(|v| u32::try_from(v).ok()),
                        speed_down_mbps: row.get(4)?,
                        speed_up_mbps: row.get(5)?,
                        traffic_up_total: u64::try_from(row.get::<_, i64>(6)?).unwrap_or_default(),
                        traffic_down_total: u64::try_from(row.get::<_, i64>(7)?)
                            .unwrap_or_default(),
                        geo_country_code: row.get(8)?,
                        geo_city: row.get(9)?,
                    },
                ))
            })
            .map_err(db_error)?;
        for row in rows {
            let (key, value) = row.map_err(db_error)?;
            existing.insert(key, value);
        }
    }

    let mut kept_ids = HashSet::new();
    let mut inserted = 0usize;
    let mut updated = 0usize;
    for server in &mut servers {
        if let Some(old) = existing.get(&server.dedupe_key) {
            server.summary.id = old.id;
            server.summary.test_status = old.test_status;
            server.summary.latency_ms = old.latency_ms;
            server.summary.speed_down_mbps = old.speed_down_mbps;
            server.summary.speed_up_mbps = old.speed_up_mbps;
            server.summary.traffic_up_total = old.traffic_up_total;
            server.summary.traffic_down_total = old.traffic_down_total;
            server.summary.geo_country_code = old.geo_country_code.clone().map(Into::into);
            server.summary.geo_city = old.geo_city.clone().map(Into::into);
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
    tx.execute(
        "UPDATE servers SET protocol=?1,address=?2,port=?3,name=?4,geo_country_code=?5,geo_city=?6,sort_order=?7,test_status=?8,latency_ms=?9,speed_down_mbps=?10,speed_up_mbps=?11,traffic_up_total=?12,traffic_down_total=?13,search_key=?14,update_rev=update_rev+1,spec_schema_version=1,spec_json=?15,canonical_uri=?16,updated_at=?17 WHERE id=?18",
        params![protocol_to_db(server.summary.protocol),server.summary.address.as_ref(),i64::from(server.summary.port),server.summary.name.as_ref(),server.summary.geo_country_code.as_deref(),server.summary.geo_city.as_deref(),server.summary.sort_order,test_status_to_db(server.summary.test_status),server.summary.latency_ms.map(i64::from),server.summary.speed_down_mbps,server.summary.speed_up_mbps,i64::try_from(server.summary.traffic_up_total).unwrap_or(i64::MAX),i64::try_from(server.summary.traffic_down_total).unwrap_or(i64::MAX),server.summary.search_key.as_ref(),spec_json,server.canonical_uri,now_ms(),server.summary.id.to_string()],
    ).map_err(db_error)?;
    Ok(())
}

fn delete_server(
    conn: &mut Connection,
    group_id: GroupId,
    server_id: ServerId,
    expected_revision: u64,
) -> Result<u64, PublicError> {
    check_revision(conn, group_id, expected_revision)?;
    let tx = conn.transaction().map_err(db_error)?;
    let changed = tx
        .execute(
            "DELETE FROM servers WHERE id=?1 AND group_id=?2",
            params![server_id.to_string(), group_id.to_string()],
        )
        .map_err(db_error)?;
    if changed == 0 {
        return Err(PublicError::new(ErrorCode::NotFound, "server not found"));
    }
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now_ms(), group_id.to_string()],
    )
    .map_err(db_error)?;
    tx.execute(
        "UPDATE profiles SET selected_server_id=NULL,updated_at=?1 WHERE selected_server_id=?2",
        params![now_ms(), server_id.to_string()],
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
