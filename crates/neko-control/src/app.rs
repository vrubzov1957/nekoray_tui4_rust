use crate::{
    catalog::CatalogHandle, event_hub::EventHub, import_registry::ImportRegistry,
    subscription_service,
};
use neko_domain::{
    BackendMode, BootstrapSnapshot, CatalogReason, CatalogSnapshot, DesiredRuntime,
    DiagnosticsSnapshot, ErrorCode, Event, GroupId, GroupKind, GroupSummary, InfoSnapshot,
    InstanceId, Profile, PublicError, RuntimeConnection, ServerDetails, ServerId, ServerPatch,
    SourceKind, SourceMeta, StatusSnapshot, SystemProxySnapshot, TestStatus,
};
use neko_import::{preview_text, source::SourceLimits};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::RuntimeHandle;
use neko_store::{DbHandle, StoredServer};
use std::{collections::HashMap, sync::Arc, time::Instant};

#[derive(Debug, Clone)]
pub struct AppServiceConfig {
    pub mode: BackendMode,
    pub app_version: String,
    pub sing_box_version: Option<String>,
    pub instance_id: InstanceId,
    pub paths: AppPaths,
    pub app_config: AppConfig,
}
#[derive(Clone)]
pub struct AppService {
    inner: Arc<Inner>,
}
struct Inner {
    cfg: AppServiceConfig,
    db: DbHandle,
    catalog: CatalogHandle,
    runtime: RuntimeHandle,
    events: EventHub,
    imports: ImportRegistry,
    http: reqwest::Client,
}
impl std::fmt::Debug for AppService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppService")
            .field("instance_id", &self.inner.cfg.instance_id)
            .finish_non_exhaustive()
    }
}
impl AppService {
    pub async fn new(
        cfg: AppServiceConfig,
        db: DbHandle,
        runtime: RuntimeHandle,
    ) -> Result<Self, PublicError> {
        let events = EventHub::spawn(cfg.instance_id);
        let this = Self {
            inner: Arc::new(Inner {
                cfg,
                db,
                catalog: CatalogHandle::spawn(),
                runtime,
                events,
                imports: ImportRegistry::spawn(),
                http: subscription_service::client()?,
            }),
        };
        if let Some(group) = this.inner.db.current_group().await? {
            this.reload_catalog(group, CatalogReason::GroupSwitch)
                .await?;
        }
        this.inner
            .events
            .emit(Event::BackendReady {
                instance_id: this.inner.cfg.instance_id,
            })
            .await;
        this.inner
            .events
            .log(
                "success",
                format!("backend ready ({:?})", this.inner.cfg.mode),
            )
            .await;
        Ok(this)
    }
    pub fn events(&self) -> EventHub {
        self.inner.events.clone()
    }
    pub fn info(&self) -> InfoSnapshot {
        InfoSnapshot {
            api_major: 1,
            api_minor: 0,
            app_version: self.inner.cfg.app_version.clone(),
            instance_id: self.inner.cfg.instance_id,
            capabilities: vec![
                "sse".into(),
                "aux".into(),
                "profiles".into(),
                "import_preview".into(),
                "subscriptions".into(),
            ],
            sing_box_version: self.inner.cfg.sing_box_version.clone(),
            mode: self.inner.cfg.mode,
        }
    }
    pub async fn bootstrap(&self) -> Result<BootstrapSnapshot, PublicError> {
        let status = self.status().await?;
        Ok(BootstrapSnapshot {
            info: self.info(),
            status,
            groups: self.inner.db.list_groups().await?,
            profiles: self.inner.db.list_profiles().await?,
            subscriptions: self.inner.db.list_subscriptions().await?,
            catalog: self.inner.catalog.snapshot().await,
            log_tail: self.inner.events.logs(0, 500).await,
        })
    }
    pub async fn status(&self) -> Result<StatusSnapshot, PublicError> {
        let current = self.inner.db.current_group().await?;
        let cat = self.inner.catalog.snapshot().await;
        let active = self.inner.db.active_profile().await?;
        Ok(StatusSnapshot {
            info: self.info(),
            current_group_id: current,
            current_group_revision: cat.as_ref().map(|c| c.revision),
            current_group_server_count: cat
                .as_ref()
                .map_or(0, |c| u32::try_from(c.total).unwrap_or(u32::MAX)),
            active_profile_id: active.as_ref().map(|p| p.id),
            selected_primary_server_id: active.as_ref().and_then(|p| p.selected_server_id),
            runtime: self.inner.runtime.snapshot(),
            system_proxy: SystemProxySnapshot::default(),
            operations: Vec::new(),
            health_errors: Vec::new(),
        })
    }
    pub async fn groups(&self) -> Result<Vec<GroupSummary>, PublicError> {
        self.inner.db.list_groups().await
    }
    pub async fn profiles(&self) -> Result<Vec<Profile>, PublicError> {
        self.inner.db.list_profiles().await
    }
    pub async fn catalog(&self, group_id: GroupId) -> Result<CatalogSnapshot, PublicError> {
        if self
            .inner
            .catalog
            .snapshot()
            .await
            .as_ref()
            .is_none_or(|c| c.group_id != group_id)
        {
            self.reload_catalog(group_id, CatalogReason::GroupSwitch)
                .await?;
        }
        self.inner
            .catalog
            .snapshot()
            .await
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "catalog unavailable"))
    }
    pub async fn set_current_group(
        &self,
        group_id: GroupId,
    ) -> Result<CatalogSnapshot, PublicError> {
        self.inner.db.set_current_group(group_id).await?;
        self.reload_catalog(group_id, CatalogReason::GroupSwitch)
            .await?;
        self.inner
            .catalog
            .snapshot()
            .await
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "catalog unavailable"))
    }
    pub async fn create_group(
        &self,
        name: String,
        kind: GroupKind,
        subscription_url: Option<String>,
    ) -> Result<GroupSummary, PublicError> {
        let g = self
            .inner
            .db
            .create_group(name, kind, subscription_url)
            .await?;
        self.inner
            .events
            .emit(Event::GroupsChanged {
                revision: now_ms() as u64,
            })
            .await;
        Ok(g)
    }
    pub async fn server_details(&self, id: ServerId) -> Result<ServerDetails, PublicError> {
        let stored = self
            .inner
            .db
            .get_server(id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "server not found"))?;
        Ok(ServerDetails {
            summary: stored.summary,
            spec: stored.spec,
            canonical_uri: stored.canonical_uri,
        })
    }
    pub async fn delete_server(
        &self,
        group_id: GroupId,
        server_id: ServerId,
        expected_revision: u64,
    ) -> Result<u64, PublicError> {
        if self
            .inner
            .runtime
            .snapshot()
            .applied
            .connections
            .iter()
            .any(|c| c.server_id == server_id)
        {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                "disconnect the server before deleting it",
            ));
        }
        let revision = self
            .inner
            .db
            .delete_server(group_id, server_id, expected_revision)
            .await?;
        self.reload_catalog(group_id, CatalogReason::Mutation)
            .await?;
        self.inner
            .events
            .log("info", format!("server deleted: {server_id}"))
            .await;
        Ok(revision)
    }
    pub async fn preview_import(
        &self,
        text: &str,
        source_kind: SourceKind,
        source_name: Option<String>,
    ) -> Result<neko_domain::ImportPreview, PublicError> {
        let meta = SourceMeta {
            source_kind,
            source_name,
            imported_at_ms: now_ms(),
            original_format: neko_domain::ImportFormat::Mixed,
        };
        let mut preview = preview_text(text, meta, SourceLimits::default())?;
        let token = self.inner.imports.put(preview.clone()).await;
        preview.token = token;
        self.inner
            .events
            .log(
                "info",
                format!(
                    "import preview: {} valid, {} invalid, {} duplicates",
                    preview.servers.len(),
                    preview.invalid.len(),
                    preview.duplicates_in_input
                ),
            )
            .await;
        Ok(preview)
    }
    pub async fn apply_import(
        &self,
        group_id: GroupId,
        expected_revision: u64,
        token: String,
    ) -> Result<neko_domain::ImportApplyResult, PublicError> {
        let preview = self.inner.imports.take(token).await?;
        let found = preview.found;
        let invalid = preview.invalid.len();
        let input_dupes = preview.duplicates_in_input;
        let servers = preview
            .servers
            .into_iter()
            .enumerate()
            .map(|(i, d)| {
                StoredServer::from_draft(
                    ServerId::new(),
                    group_id,
                    i64::try_from(i).unwrap_or(i64::MAX),
                    d,
                )
            })
            .collect();
        let (imported, db_dupes, revision) = self
            .inner
            .db
            .apply_import(group_id, expected_revision, servers)
            .await?;
        self.reload_catalog(group_id, CatalogReason::Import).await?;
        self.inner
            .events
            .log("success", format!("import applied: {imported} new servers"))
            .await;
        Ok(neko_domain::ImportApplyResult {
            found,
            imported,
            duplicates: input_dupes + db_dupes,
            invalid,
            revision,
        })
    }
    pub async fn refresh_subscription(
        &self,
        group_id: GroupId,
    ) -> Result<neko_store::SubscriptionReplaceResult, PublicError> {
        let sub = self
            .inner
            .db
            .subscription_for_group(group_id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "group has no subscription"))?;
        if sub.url.starts_with("http://") {
            self.inner
                .events
                .log("warn", "subscription uses plain HTTP")
                .await;
        }
        let (body, etag, lm) = subscription_service::fetch(
            &self.inner.http,
            &sub.url,
            sub.etag.as_deref(),
            sub.last_modified.as_deref(),
        )
        .await?;
        if body.is_empty() {
            self.inner
                .db
                .mark_subscription_result(group_id, etag, lm, None)
                .await?;
            return Ok(neko_store::SubscriptionReplaceResult::default());
        }
        let meta = SourceMeta {
            source_kind: SourceKind::Subscription,
            source_name: Some(sub.url.clone()),
            imported_at_ms: now_ms(),
            original_format: neko_domain::ImportFormat::Mixed,
        };
        let preview = preview_text(&body, meta, SourceLimits::default())?;
        let servers = preview
            .servers
            .into_iter()
            .enumerate()
            .map(|(i, d)| {
                StoredServer::from_draft(
                    ServerId::new(),
                    group_id,
                    i64::try_from(i).unwrap_or(i64::MAX),
                    d,
                )
            })
            .collect();
        let result = self
            .inner
            .db
            .replace_subscription(group_id, sub.source_rev, servers, etag, lm)
            .await?;
        self.reload_catalog(group_id, CatalogReason::SubscriptionRefresh)
            .await?;
        self.inner
            .events
            .log(
                "subscription",
                format!(
                    "subscription refreshed: +{} ~{} -{}",
                    result.inserted, result.updated, result.removed
                ),
            )
            .await;
        Ok(result)
    }
    pub async fn select_server(&self, server_id: ServerId) -> Result<(), PublicError> {
        let profile = self
            .inner
            .db
            .active_profile()
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "active profile missing"))?;
        let server = self
            .inner
            .db
            .get_server(server_id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "server not found"))?;
        self.inner
            .db
            .save_selection(profile.id, server.summary.group_id, server_id)
            .await?;
        self.inner
            .events
            .emit(Event::ProfilesChanged {
                revision: now_ms() as u64,
            })
            .await;
        Ok(())
    }
    pub async fn connect_primary(
        &self,
        server_id: ServerId,
    ) -> Result<neko_domain::RuntimeSnapshot, PublicError> {
        let profile = self
            .inner
            .db
            .active_profile()
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "active profile missing"))?;
        let server = self
            .inner
            .db
            .get_server(server_id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "server not found"))?;
        let generation = self
            .inner
            .runtime
            .snapshot()
            .applied
            .generation
            .saturating_add(1);
        let desired = DesiredRuntime {
            generation,
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: false,
            connections: vec![RuntimeConnection {
                group_id: server.summary.group_id,
                server_id,
                profile_id: profile.id,
                socks_port: None,
                primary: true,
                share_lan: false,
            }],
        };
        let mut specs = HashMap::new();
        specs.insert(server_id, server.spec);
        self.inner
            .db
            .save_runtime_desired(desired.clone(), None)
            .await?;
        match self.inner.runtime.apply(desired, specs, profile).await {
            Ok(snapshot) => {
                if let Some(applied_desired) = snapshot.desired.clone() {
                    self.inner
                        .db
                        .save_runtime_desired(applied_desired, None)
                        .await?;
                }
                self.inner
                    .events
                    .emit(Event::RuntimeChanged {
                        snapshot: snapshot.clone(),
                    })
                    .await;
                self.inner
                    .events
                    .log(
                        "success",
                        format!(
                            "Primary connected: {}:{}",
                            server.summary.address, server.summary.port
                        ),
                    )
                    .await;
                Ok(snapshot)
            }
            Err(err) => {
                self.inner.events.log("error", err.message.clone()).await;
                Err(err)
            }
        }
    }
    pub async fn toggle_aux(
        &self,
        server_id: ServerId,
        pinned_port: Option<u16>,
    ) -> Result<neko_domain::RuntimeSnapshot, PublicError> {
        let profile = self
            .inner
            .db
            .active_profile()
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "active profile missing"))?;
        let server = self
            .inner
            .db
            .get_server(server_id)
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "server not found"))?;
        let current = self.inner.runtime.snapshot();
        if current.applied.connections.is_empty() {
            return self.connect_primary(server_id).await;
        }
        let mut conns = current
            .desired
            .clone()
            .map_or_else(Vec::new, |d| d.connections);
        let primary_port = current
            .applied
            .connections
            .iter()
            .find(|c| c.primary)
            .map(|c| c.socks_addr.port());
        if let Some(target) = pinned_port {
            if primary_port == Some(target) {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "pinned AUX port cannot be the active Primary role port",
                ));
            }
            let cursor_pos = conns.iter().position(|c| c.server_id == server_id);
            let exact = cursor_pos.is_some_and(|pos| conns[pos].socks_port == Some(target));
            if exact {
                let pos = cursor_pos.expect("checked");
                if pos == 0 {
                    return Err(PublicError::new(
                        ErrorCode::InvalidArgument,
                        "Primary cannot be removed through a pinned AUX slot",
                    ));
                }
                conns.remove(pos);
            } else {
                let was_primary = cursor_pos == Some(0);
                if was_primary && conns.len() == 1 {
                    return Err(PublicError::new(
                        ErrorCode::Conflict,
                        "cannot move the sole Primary into a pinned AUX slot",
                    ));
                }
                if let Some(pos) = cursor_pos {
                    conns.remove(pos);
                }
                if let Some(pos) = conns.iter().position(|c| c.socks_port == Some(target)) {
                    conns.remove(pos);
                }
                if was_primary {
                    let promote = conns
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, c)| c.socks_port.unwrap_or(u16::MAX))
                        .map(|(i, _)| i)
                        .ok_or_else(|| {
                            PublicError::new(
                                ErrorCode::Conflict,
                                "no AUX connection can be promoted",
                            )
                        })?;
                    conns.swap(0, promote);
                    conns[0].primary = true;
                    conns[0].socks_port = primary_port;
                }
                conns.push(RuntimeConnection {
                    group_id: server.summary.group_id,
                    server_id,
                    profile_id: profile.id,
                    socks_port: Some(target),
                    primary: false,
                    share_lan: false,
                });
            }
        } else if let Some(pos) = conns.iter().position(|c| c.server_id == server_id) {
            let was_primary = pos == 0;
            conns.remove(pos);
            if conns.is_empty() {
                return self.stop_runtime().await;
            }
            if was_primary {
                let promote = conns
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, c)| c.socks_port.unwrap_or(u16::MAX))
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                conns.swap(0, promote);
                conns[0].primary = true;
                conns[0].socks_port = primary_port;
            }
        } else {
            if conns.len() >= 16 {
                return Err(PublicError::new(
                    ErrorCode::ConnectionLimit,
                    "maximum 16 SOCKS connections reached",
                ));
            }
            conns.push(RuntimeConnection {
                group_id: server.summary.group_id,
                server_id,
                profile_id: profile.id,
                socks_port: None,
                primary: false,
                share_lan: false,
            });
        }
        if conns.len() > 16 {
            return Err(PublicError::new(
                ErrorCode::ConnectionLimit,
                "maximum 16 SOCKS connections reached",
            ));
        }
        for (index, conn) in conns.iter_mut().enumerate() {
            conn.primary = index == 0;
        }
        let generation = current.applied.generation.saturating_add(1);
        let desired = DesiredRuntime {
            generation,
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: current.desired.as_ref().is_some_and(|d| d.tun_enabled),
            connections: conns,
        };
        let specs = self.load_runtime_specs(&desired).await?;
        let snapshot = self.inner.runtime.apply(desired, specs, profile).await?;
        if let Some(applied_desired) = snapshot.desired.clone() {
            self.inner
                .db
                .save_runtime_desired(applied_desired, None)
                .await?;
        }
        self.inner
            .events
            .emit(Event::RuntimeChanged {
                snapshot: snapshot.clone(),
            })
            .await;
        Ok(snapshot)
    }
    pub async fn toggle_lan(
        &self,
        server_id: ServerId,
    ) -> Result<neko_domain::RuntimeSnapshot, PublicError> {
        let profile = self
            .inner
            .db
            .active_profile()
            .await?
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "active profile missing"))?;
        let current = self.inner.runtime.snapshot();
        let mut desired = current.desired.clone().ok_or_else(|| {
            PublicError::new(ErrorCode::RuntimeConflict, "server is not connected")
        })?;
        let conn = desired
            .connections
            .iter_mut()
            .find(|c| c.server_id == server_id)
            .ok_or_else(|| {
                PublicError::new(ErrorCode::RuntimeConflict, "server is not connected")
            })?;
        conn.share_lan = !conn.share_lan;
        let enabled = conn.share_lan;
        desired.generation = current.applied.generation.saturating_add(1);
        let specs = self.load_runtime_specs(&desired).await?;
        let snapshot = self.inner.runtime.apply(desired, specs, profile).await?;
        if let Some(applied_desired) = snapshot.desired.clone() {
            self.inner
                .db
                .save_runtime_desired(applied_desired, None)
                .await?;
        }
        self.inner
            .events
            .emit(Event::RuntimeChanged {
                snapshot: snapshot.clone(),
            })
            .await;
        if enabled {
            self.inner.events.log("warn",format!("LAN sharing enabled for {server_id}; local network peers can use this SOCKS port")).await;
        } else {
            self.inner
                .events
                .log("info", format!("LAN sharing disabled for {server_id}"))
                .await;
        }
        Ok(snapshot)
    }
    pub async fn stop_runtime(&self) -> Result<neko_domain::RuntimeSnapshot, PublicError> {
        let snapshot = self.inner.runtime.stop().await?;
        self.inner
            .events
            .emit(Event::RuntimeChanged {
                snapshot: snapshot.clone(),
            })
            .await;
        self.inner.events.log("info", "runtime stopped").await;
        Ok(snapshot)
    }
    pub async fn latency_current(&self) -> Result<(), PublicError> {
        let cat = self
            .inner
            .catalog
            .snapshot()
            .await
            .ok_or_else(|| PublicError::new(ErrorCode::NotFound, "no active catalog"))?;
        for row in cat.rows.iter().take(2000) {
            let start = Instant::now();
            let addr = format!("{}:{}", row.address, row.port);
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(8),
                tokio::net::TcpStream::connect(addr),
            )
            .await;
            let (status, latency) = match result {
                Ok(Ok(_)) => (
                    TestStatus::Available,
                    Some(u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX)),
                ),
                _ => (TestStatus::Unavailable, None),
            };
            let rev = self.inner.db.patch_latency(row.id, status, latency).await?;
            let patch = ServerPatch {
                test_status: Some(status),
                latency_ms: Some(latency),
                speed_down_mbps: None,
                speed_up_mbps: None,
                traffic_up_total: None,
                traffic_down_total: None,
            };
            self.inner.catalog.patch(row.id, rev, patch.clone()).await;
            self.inner
                .events
                .emit(Event::ServerPatched {
                    id: row.id,
                    update_rev: rev,
                    patch,
                })
                .await;
        }
        Ok(())
    }
    pub async fn diagnostics(&self) -> DiagnosticsSnapshot {
        let cat = self.inner.catalog.snapshot().await;
        let (seq, replay) = self.inner.events.stats().await;
        let metrics = self.inner.db.metrics();
        DiagnosticsSnapshot {
            catalog_size: cat.as_ref().map_or(0, |c| c.total),
            catalog_revision: cat.as_ref().map_or(0, |c| c.revision),
            catalog_load_ms_last: 0,
            catalog_snapshot_bytes_last: 0,
            ui_rendered_rows_last: 0,
            dropped_or_coalesced_telemetry: 0,
            event_seq: seq,
            event_replay_size: replay,
            db_queue_depth: metrics
                .queue_depth
                .load(std::sync::atomic::Ordering::Relaxed),
            runtime_restart_count: 0,
            runtime_readiness_failures: 0,
            parser_entries_seen: 0,
            parser_imported: 0,
            parser_invalid: 0,
            sing_box_version: self.inner.cfg.sing_box_version.clone(),
        }
    }
    async fn load_runtime_specs(
        &self,
        desired: &DesiredRuntime,
    ) -> Result<HashMap<ServerId, neko_domain::ServerSpec>, PublicError> {
        let mut specs = HashMap::with_capacity(desired.connections.len());
        for c in &desired.connections {
            let stored = self
                .inner
                .db
                .get_server(c.server_id)
                .await?
                .ok_or_else(|| {
                    PublicError::new(ErrorCode::NotFound, "runtime server disappeared")
                })?;
            specs.insert(c.server_id, stored.spec);
        }
        Ok(specs)
    }
    async fn reload_catalog(
        &self,
        group_id: GroupId,
        reason: CatalogReason,
    ) -> Result<(), PublicError> {
        let (revision, rows) = self.inner.db.list_summaries(group_id).await?;
        self.inner.catalog.install(group_id, revision, rows).await;
        self.inner
            .events
            .emit(Event::CatalogInvalidated {
                group_id,
                revision,
                reason,
            })
            .await;
        Ok(())
    }
}
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |v| i64::try_from(v.as_millis()).unwrap_or(i64::MAX))
}
