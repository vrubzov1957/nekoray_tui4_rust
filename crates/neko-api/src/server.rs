use crate::{
    auth::require_local_auth,
    wire::{
        ApplyImport, AuxAction, BulkGroupAction, BulkResult, CreateGroup, DNS_DISABLE_PATH,
        DNS_DOCTOR_PATH, DNS_ENABLE_PATH, DeleteGroup, GroupUris, PreviewImport, ProfileAction,
        ProfileDraft, RenameGroup, ReorderAction, ReorderGroups, ReplaceRules, ServerAction,
        SetGroup, StartTest, SystemProxyAction, TestModeWire, TestScopeWire, UpdateGroup,
        UpdateServerText, ZAPRET_ARM_PATH, ZAPRET_CATALOG_PATH, ZAPRET_DISABLE_PATH,
        ZAPRET_ENABLE_PATH, ZAPRET_ENGINE_PATH, ZAPRET_EXIT_DOWN_PATH, ZAPRET_EXIT_LAN_PATH,
        ZAPRET_EXIT_PATH, ZAPRET_TEST_PATH, ZapretEnable, ZapretExitDown, ZapretExitLan,
        ZapretTestRequest,
    },
};
// The WARP wire names, imported separately from the tree above because an attribute on a nested
// `use`-tree item is not accepted by rustc — the whole statement has to carry the `cfg` (`ADR-0084`).
#[cfg(feature = "warp")]
use crate::wire::{
    WARP_DOCTOR_PATH, WARP_DOWN_PATH, WARP_ENSURE_PATH, WARP_FORGET_PATH, WARP_PROFILE_PATH,
    WARP_PROFILE_TEST_PATH, WARP_PROFILE_USE_PATH, WARP_PROFILES_PATH, WARP_SETUP_PATH,
    WARP_STATUS_PATH, WARP_TEST_PATH, WARP_TOGGLE_PATH, WARP_UP_PATH, WarpEnsureRequest,
    WarpEnsureResponse, WarpProfileAddRequest, WarpSetupRequest, WarpTestRequest, WarpUpRequest,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::StatusCode,
    middleware,
    response::{
        IntoResponse, Response,
        sse::{Event as SseEvent, KeepAlive, Sse},
    },
    routing::{get, post},
};
use futures_util::Stream;
use neko_control::{AppService, event_hub::Replay};
use neko_domain::{ErrorCode, Event as DomainEvent, EventEnvelope, GroupId, PublicError, ServerId};
use serde::Deserialize;
use std::{convert::Infallible, net::SocketAddr, time::Duration};

#[derive(Debug, Clone)]
pub struct ApiState {
    pub app: AppService,
    pub token: String,
}
#[derive(Debug, Clone)]
pub struct ApiServerConfig {
    pub addr: SocketAddr,
    pub token: String,
}
#[derive(Debug)]
pub struct ApiServer;

impl ApiServer {
    pub async fn serve(app: AppService, cfg: ApiServerConfig) -> Result<(), PublicError> {
        if !cfg.addr.ip().is_loopback() {
            return Err(PublicError::new(
                ErrorCode::PermissionDenied,
                "daemon API must bind loopback",
            ));
        }
        let listener = tokio::net::TcpListener::bind(cfg.addr).await.map_err(|e| {
            PublicError::new(ErrorCode::IoError, "daemon API bind failed").detail(e.to_string())
        })?;
        Self::serve_listener(app, cfg.token, listener).await
    }

    pub async fn serve_listener(
        app: AppService,
        token: String,
        listener: tokio::net::TcpListener,
    ) -> Result<(), PublicError> {
        let state = ApiState { app, token };
        // Normal API commands are intentionally capped at 1 MiB. Import is the only endpoint
        // family allowed to accept the larger bounded envelope from the handbook.
        let normal = Router::new()
            .route("/v1/info", get(info))
            .route("/v1/bootstrap", get(bootstrap))
            .route("/v1/status", get(status))
            .route("/v1/groups", get(groups).post(create_group))
            .route("/v1/groups/reorder", post(reorder_groups))
            .route(
                "/v1/groups/{id}",
                axum::routing::patch(rename_group).delete(delete_group),
            )
            .route(
                "/v1/groups/{id}/settings",
                axum::routing::patch(update_group),
            )
            .route("/v1/subscriptions", get(subscriptions))
            .route("/v1/groups/{id}/servers", get(catalog))
            .route("/v1/groups/{id}/uris", get(group_uris))
            .route("/v1/groups/dedupe", post(dedupe_group))
            .route("/v1/groups/dedupe-all", post(dedupe_all))
            .route("/v1/groups/drop-unavailable", post(drop_unavailable))
            .route("/v1/group/current", post(set_group))
            .route("/v1/profiles", get(profiles).post(create_profile))
            .route("/v1/profiles/active", post(set_active_profile))
            .route(
                "/v1/profiles/{id}",
                axum::routing::patch(update_profile).delete(delete_profile),
            )
            .route(
                "/v1/profiles/{id}/rules",
                get(split_rules).put(replace_split_rules),
            )
            .route(
                "/v1/servers/{id}",
                get(server_details)
                    .patch(update_server)
                    .delete(delete_server),
            )
            .route("/v1/servers/reorder", post(reorder_servers))
            .route("/v1/export/json", get(export_json))
            .route(
                "/v1/subscriptions/groups/{id}/refresh",
                post(refresh_subscription),
            )
            .route(
                "/v1/subscriptions/groups/{id}/refresh/start",
                post(start_refresh_subscription),
            )
            .route(
                "/v1/subscriptions/refresh-all",
                post(refresh_all_subscriptions),
            )
            .route(
                "/v1/subscriptions/refresh-all/start",
                post(start_refresh_all_subscriptions),
            )
            .route("/v1/selection/server", post(select_server))
            .route("/v1/runtime/connect", post(connect_primary))
            .route("/v1/runtime/aux", post(toggle_aux))
            .route("/v1/runtime/lan", post(toggle_lan))
            .route("/v1/runtime/tun", post(toggle_tun))
            .route("/v1/runtime/stop", post(stop_runtime))
            .route("/v1/runtime/flows", get(runtime_flows))
            .route("/v1/system-proxy", post(system_proxy))
            // The resolver. The state is read through `StatusSnapshot`, so what is here is the two
            // user actions and the diagnostic — see [`crate::wire::DNS_STATUS_PATH`] for why the read
            // has no route of its own.
            .route(DNS_ENABLE_PATH, post(dns_enable))
            .route(DNS_DISABLE_PATH, post(dns_disable))
            .route(DNS_DOCTOR_PATH, get(dns_doctor))
            .route("/v1/tests", post(start_test))
            .route("/v1/tests/latency-current", post(latency_current))
            .route("/v1/tests/latency-all", post(latency_all))
            .route("/v1/tests/speed-connected", post(speed_connected))
            .route("/v1/tests/speed-all-connected", post(speed_all_connected))
            .route("/v1/operations/{id}", get(operation))
            .route("/v1/operations/{id}/cancel", post(cancel_operation))
            .route("/v1/logs", get(logs))
            .route("/v1/doctor/summary", get(diagnostics))
            .route("/v1/service", get(service_status))
            .route("/v1/service/action", post(service_action))
            // The raw tier. Three reads and three writes rather than one "zapret action" verb because
            // the reads are what the TUI polls and the writes are what it triggers; folding them
            // together would make the read path carry a payload it never uses. The exit read is the
            // one the `m` window needs, because an exit is not a runtime slot and the applied-runtime
            // read cannot see it.
            .route(ZAPRET_CATALOG_PATH, get(zapret_catalog))
            .route(ZAPRET_ENGINE_PATH, get(zapret_engine))
            .route(ZAPRET_EXIT_PATH, get(zapret_exit))
            .route(ZAPRET_EXIT_DOWN_PATH, post(zapret_exit_down))
            .route(ZAPRET_EXIT_LAN_PATH, post(zapret_exit_lan))
            .route(ZAPRET_ENABLE_PATH, post(zapret_enable))
            .route(ZAPRET_ARM_PATH, post(zapret_arm))
            .route(ZAPRET_DISABLE_PATH, post(zapret_disable))
            .route(ZAPRET_TEST_PATH, post(zapret_test))
            .route("/v1/events", get(events))
            .layer(DefaultBodyLimit::max(1024 * 1024));
        // WARP (handbook §13.5). Appended as one `cfg`-gated statement rather than eight `cfg`-gated
        // chain links, because an attribute on a method-call expression is not something rustc
        // accepts — the `cfg` has to sit on a statement (`ADR-0084`). Route order carries no meaning
        // in axum, so appending here is the same router as registering them in place.
        #[cfg(feature = "warp")]
        let normal = normal
            .route(WARP_STATUS_PATH, get(warp_status))
            .route(WARP_SETUP_PATH, post(warp_setup))
            .route(WARP_UP_PATH, post(warp_up))
            .route(WARP_DOWN_PATH, post(warp_down))
            .route(WARP_TOGGLE_PATH, post(warp_toggle))
            .route(WARP_TEST_PATH, post(warp_test))
            .route(WARP_DOCTOR_PATH, get(warp_doctor))
            .route(WARP_FORGET_PATH, post(warp_forget))
            .route(WARP_ENSURE_PATH, post(warp_ensure))
            // The profile catalogue (`ADR-0100`). `GET` on the collection and `POST` on it are the
            // same path with two verbs, which is why they share one `route` call: registering them
            // as two calls would be two chances to typo the path into a second collection.
            .route(
                WARP_PROFILES_PATH,
                get(warp_profiles).post(warp_profile_add),
            )
            .route(WARP_PROFILE_PATH, axum::routing::delete(warp_profile_remove))
            .route(WARP_PROFILE_USE_PATH, post(warp_profile_use))
            .route(WARP_PROFILE_TEST_PATH, post(warp_profile_test));
        let import = Router::new()
            .route("/v1/import/preview", post(import_preview))
            .route("/v1/import/apply", post(import_apply))
            .layer(DefaultBodyLimit::max(32 * 1024 * 1024));
        let config_import = Router::new()
            .route("/v1/import/json", post(import_json))
            .layer(DefaultBodyLimit::max(64 * 1024 * 1024));
        let router = normal
            .merge(import)
            .merge(config_import)
            .layer(middleware::from_fn_with_state(
                state.clone(),
                require_local_auth,
            ))
            .with_state(state);
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .map_err(|e| {
            PublicError::new(ErrorCode::IoError, "daemon API server failed").detail(e.to_string())
        })
    }
}

async fn info(State(s): State<ApiState>) -> Json<neko_domain::InfoSnapshot> {
    Json(s.app.info())
}
async fn bootstrap(
    State(s): State<ApiState>,
) -> Result<Json<neko_domain::BootstrapSnapshot>, ApiErr> {
    Ok(Json(s.app.bootstrap().await?))
}
async fn status(State(s): State<ApiState>) -> Result<Json<neko_domain::StatusSnapshot>, ApiErr> {
    Ok(Json(s.app.status().await?))
}
async fn groups(State(s): State<ApiState>) -> Result<Json<Vec<neko_domain::GroupSummary>>, ApiErr> {
    Ok(Json(s.app.groups().await?))
}
async fn profiles(State(s): State<ApiState>) -> Result<Json<Vec<neko_domain::Profile>>, ApiErr> {
    Ok(Json(s.app.profiles().await?))
}
async fn set_active_profile(
    State(s): State<ApiState>,
    Json(v): Json<ProfileAction>,
) -> Result<Json<neko_domain::Profile>, ApiErr> {
    Ok(Json(s.app.set_active_profile(v.profile_id).await?))
}
async fn create_profile(
    State(s): State<ApiState>,
    Json(v): Json<ProfileDraft>,
) -> Result<Json<neko_domain::Profile>, ApiErr> {
    Ok(Json(
        s.app
            .create_profile(v.name, v.mode, v.final_outbound)
            .await?,
    ))
}
async fn update_profile(
    State(s): State<ApiState>,
    Path(id): Path<neko_domain::ProfileId>,
    Json(v): Json<ProfileDraft>,
) -> Result<Json<neko_domain::Profile>, ApiErr> {
    Ok(Json(
        s.app
            .update_profile(id, v.name, v.mode, v.final_outbound)
            .await?,
    ))
}
async fn delete_profile(
    State(s): State<ApiState>,
    Path(id): Path<neko_domain::ProfileId>,
) -> Result<StatusCode, ApiErr> {
    s.app.delete_profile(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn split_rules(
    State(s): State<ApiState>,
    Path(id): Path<neko_domain::ProfileId>,
) -> Result<Json<Vec<neko_domain::SplitRule>>, ApiErr> {
    Ok(Json(s.app.split_rules(id).await?))
}
async fn replace_split_rules(
    State(s): State<ApiState>,
    Path(id): Path<neko_domain::ProfileId>,
    Json(v): Json<ReplaceRules>,
) -> Result<Json<Vec<neko_domain::SplitRule>>, ApiErr> {
    Ok(Json(s.app.replace_split_rules(id, v.rules).await?))
}
async fn create_group(
    State(s): State<ApiState>,
    Json(v): Json<CreateGroup>,
) -> Result<Json<neko_domain::GroupSummary>, ApiErr> {
    Ok(Json(
        s.app
            .create_group(v.name, v.kind, v.subscription_url)
            .await?,
    ))
}
async fn rename_group(
    State(s): State<ApiState>,
    Path(id): Path<GroupId>,
    Json(v): Json<RenameGroup>,
) -> Result<Json<neko_domain::GroupSummary>, ApiErr> {
    Ok(Json(
        s.app.rename_group(id, v.name, v.expected_revision).await?,
    ))
}
async fn update_group(
    State(s): State<ApiState>,
    Path(id): Path<GroupId>,
    Json(v): Json<UpdateGroup>,
) -> Result<Json<neko_domain::GroupSummary>, ApiErr> {
    Ok(Json(
        s.app
            .update_group(id, v.name, v.kind, v.subscription_url, v.expected_revision)
            .await?,
    ))
}

async fn subscriptions(
    State(s): State<ApiState>,
) -> Result<Json<Vec<neko_domain::Subscription>>, ApiErr> {
    Ok(Json(s.app.subscriptions().await?))
}

async fn delete_group(
    State(s): State<ApiState>,
    Path(id): Path<GroupId>,
    Json(v): Json<DeleteGroup>,
) -> Result<StatusCode, ApiErr> {
    s.app.delete_group(id, v.expected_revision).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn reorder_groups(
    State(s): State<ApiState>,
    Json(v): Json<ReorderGroups>,
) -> Result<StatusCode, ApiErr> {
    s.app.reorder_groups(v.ordered_ids).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn set_group(
    State(s): State<ApiState>,
    Json(v): Json<SetGroup>,
) -> Result<Json<neko_domain::CatalogSnapshot>, ApiErr> {
    Ok(Json(s.app.set_current_group(v.group_id).await?))
}

#[derive(Debug, Deserialize)]
struct CatalogQuery {
    offset: Option<usize>,
    limit: Option<usize>,
}
async fn catalog(
    State(s): State<ApiState>,
    Path(id): Path<GroupId>,
    Query(q): Query<CatalogQuery>,
) -> Result<Json<neko_domain::CatalogSnapshot>, ApiErr> {
    let mut c = s.app.catalog(id).await?;
    let offset = q.offset.unwrap_or(0).min(c.rows.len());
    let limit = q.limit.unwrap_or(100_000).min(100_000);
    c.rows = c.rows.into_iter().skip(offset).take(limit).collect();
    Ok(Json(c))
}

async fn server_details(
    State(s): State<ApiState>,
    Path(id): Path<ServerId>,
) -> Result<Json<neko_domain::ServerDetails>, ApiErr> {
    Ok(Json(s.app.server_details(id).await?))
}
async fn update_server(
    State(s): State<ApiState>,
    Path(id): Path<ServerId>,
    Json(v): Json<UpdateServerText>,
) -> Result<Json<neko_domain::ServerDetails>, ApiErr> {
    Ok(Json(
        s.app
            .update_server_from_text(v.group_id, id, v.expected_revision, v.text)
            .await?,
    ))
}
#[derive(Debug, Deserialize)]
struct DeleteServerQuery {
    group_id: GroupId,
    expected_revision: u64,
}
async fn delete_server(
    State(s): State<ApiState>,
    Path(id): Path<ServerId>,
    Query(q): Query<DeleteServerQuery>,
) -> Result<Json<u64>, ApiErr> {
    Ok(Json(
        s.app
            .delete_server(q.group_id, id, q.expected_revision)
            .await?,
    ))
}
async fn reorder_servers(
    State(s): State<ApiState>,
    Json(v): Json<ReorderAction>,
) -> Result<Json<u64>, ApiErr> {
    Ok(Json(
        s.app
            .reorder_servers(v.group_id, v.ordered_ids, v.expected_revision)
            .await?,
    ))
}
async fn dedupe_group(
    State(s): State<ApiState>,
    Json(v): Json<BulkGroupAction>,
) -> Result<Json<BulkResult>, ApiErr> {
    let (changed, revision) = s.app.dedupe_group(v.group_id, v.expected_revision).await?;
    Ok(Json(BulkResult { changed, revision }))
}
async fn dedupe_all(State(s): State<ApiState>) -> Result<Json<usize>, ApiErr> {
    Ok(Json(s.app.dedupe_all().await?))
}
async fn group_uris(
    State(s): State<ApiState>,
    Path(id): Path<GroupId>,
) -> Result<Json<GroupUris>, ApiErr> {
    let (text, skipped) = s.app.group_uris(id).await?;
    Ok(Json(GroupUris { text, skipped }))
}
async fn drop_unavailable(
    State(s): State<ApiState>,
    Json(v): Json<BulkGroupAction>,
) -> Result<Json<BulkResult>, ApiErr> {
    let (changed, revision) = s
        .app
        .drop_unavailable(v.group_id, v.expected_revision)
        .await?;
    Ok(Json(BulkResult { changed, revision }))
}

async fn export_json(State(s): State<ApiState>) -> Result<Json<String>, ApiErr> {
    Ok(Json(s.app.export_json_v1().await?))
}
async fn import_preview(
    State(s): State<ApiState>,
    Json(v): Json<PreviewImport>,
) -> Result<Json<neko_domain::ImportPreview>, ApiErr> {
    Ok(Json(
        s.app
            .preview_import(&v.text, v.source_kind, v.source_name)
            .await?,
    ))
}
async fn import_apply(
    State(s): State<ApiState>,
    Json(v): Json<ApplyImport>,
) -> Result<Json<neko_domain::ImportApplyResult>, ApiErr> {
    Ok(Json(
        s.app
            .apply_import(v.group_id, v.expected_revision, v.token)
            .await?,
    ))
}
async fn import_json(
    State(s): State<ApiState>,
    text: String,
) -> Result<Json<neko_domain::ConfigImportResult>, ApiErr> {
    Ok(Json(s.app.import_json_v1(&text).await?))
}
async fn refresh_subscription(
    State(s): State<ApiState>,
    Path(id): Path<GroupId>,
) -> Result<Json<neko_store_wire::SubscriptionResult>, ApiErr> {
    let r = s.app.refresh_subscription(id).await?;
    Ok(Json(neko_store_wire::SubscriptionResult {
        inserted: r.inserted,
        updated: r.updated,
        removed: r.removed,
        revision: r.revision,
    }))
}
async fn refresh_all_subscriptions(State(s): State<ApiState>) -> Result<Json<usize>, ApiErr> {
    Ok(Json(s.app.refresh_all_subscriptions().await?))
}
async fn start_refresh_subscription(
    State(s): State<ApiState>,
    Path(id): Path<GroupId>,
) -> Result<Json<neko_domain::OperationSnapshot>, ApiErr> {
    Ok(Json(s.app.start_refresh_subscription(id).await?))
}
async fn start_refresh_all_subscriptions(
    State(s): State<ApiState>,
) -> Result<Json<neko_domain::OperationSnapshot>, ApiErr> {
    Ok(Json(s.app.start_refresh_all_subscriptions().await?))
}

async fn select_server(
    State(s): State<ApiState>,
    Json(v): Json<ServerAction>,
) -> Result<StatusCode, ApiErr> {
    s.app.select_server(v.server_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn connect_primary(
    State(s): State<ApiState>,
    Json(v): Json<ServerAction>,
) -> Result<Json<neko_domain::RuntimeSnapshot>, ApiErr> {
    Ok(Json(s.app.connect_primary(v.server_id).await?))
}
async fn toggle_aux(
    State(s): State<ApiState>,
    Json(v): Json<AuxAction>,
) -> Result<Json<neko_domain::RuntimeSnapshot>, ApiErr> {
    Ok(Json(s.app.toggle_aux(v.server_id, v.pinned_port).await?))
}
async fn toggle_lan(
    State(s): State<ApiState>,
    Json(v): Json<ServerAction>,
) -> Result<Json<neko_domain::RuntimeSnapshot>, ApiErr> {
    Ok(Json(s.app.toggle_lan(v.server_id).await?))
}
async fn toggle_tun(
    State(s): State<ApiState>,
) -> Result<Json<neko_domain::RuntimeSnapshot>, ApiErr> {
    Ok(Json(s.app.toggle_tun().await?))
}
async fn system_proxy(
    State(s): State<ApiState>,
    Json(v): Json<SystemProxyAction>,
) -> Result<Json<neko_domain::SystemProxySnapshot>, ApiErr> {
    Ok(Json(s.app.set_system_proxy(v.enabled).await?))
}
async fn dns_enable(State(s): State<ApiState>) -> Result<Json<neko_domain::DnsSnapshot>, ApiErr> {
    Ok(Json(s.app.enable_dns().await?))
}
async fn dns_disable(State(s): State<ApiState>) -> Result<Json<neko_domain::DnsSnapshot>, ApiErr> {
    Ok(Json(s.app.disable_dns().await?))
}
async fn dns_doctor(State(s): State<ApiState>) -> Json<neko_control::DnsDoctor> {
    Json(s.app.dns_doctor().await)
}

// ── WARP (handbook §13.5) ────────────────────────────────────────────────────────────────────────
//
// The setup handler is the one that reads a body, and it is where the TOS gate lives: the service
// always registers with the terms accepted, so the **only** place an unaccepted `setup` can be
// stopped is here, before the service is called. `warp status`, `up`, `down`, `toggle`, `test`,
// `doctor` and `forget` answer snapshots that cannot carry a secret (rule §22.11).
//
// Each handler carries its own `cfg` (`ADR-0084`): the router that names them is gated, the wire
// names they read are gated, and a handler left behind would be a `dead_code` warning in the very
// configuration the feature exists to produce.

#[cfg(feature = "warp")]
async fn warp_status(State(s): State<ApiState>) -> Json<neko_domain::warp::WarpSnapshot> {
    Json(s.app.warp_status())
}
#[cfg(feature = "warp")]
async fn warp_setup(
    State(s): State<ApiState>,
    Json(v): Json<WarpSetupRequest>,
) -> Result<Json<neko_control::WarpSetup>, ApiErr> {
    if !v.accept_tos {
        return Err(ApiErr(
            PublicError::new(
                ErrorCode::WarpTosRequired,
                "Cloudflare's terms have not been accepted",
            )
            .detail("the setup request must set `accept_tos`; the terms are accepted explicitly"),
        ));
    }
    Ok(Json(s.app.warp_setup(v.via.as_deref()).await?))
}
#[cfg(feature = "warp")]
async fn warp_up(
    State(s): State<ApiState>,
    Json(v): Json<WarpUpRequest>,
) -> Result<Json<neko_domain::warp::WarpSnapshot>, ApiErr> {
    Ok(Json(
        s.app
            .warp_up(v.profile.as_deref(), v.variant.as_deref())
            .await?,
    ))
}
#[cfg(feature = "warp")]
async fn warp_down(
    State(s): State<ApiState>,
) -> Result<Json<neko_domain::warp::WarpSnapshot>, ApiErr> {
    Ok(Json(s.app.warp_down().await?))
}
#[cfg(feature = "warp")]
async fn warp_toggle(
    State(s): State<ApiState>,
) -> Result<Json<neko_domain::warp::WarpSnapshot>, ApiErr> {
    Ok(Json(s.app.warp_toggle().await?))
}
#[cfg(feature = "warp")]
async fn warp_test(
    State(s): State<ApiState>,
    Json(v): Json<WarpTestRequest>,
) -> Result<Json<Vec<neko_domain::warp::WarpProbeReport>>, ApiErr> {
    Ok(Json(s.app.warp_test(v.profile.as_deref()).await?))
}

/// `POST /v1/warp/ensure` — the row a profile publishes as (`ADR-0112`).
///
/// The one route the pivot adds. `all` is the modal's case (a group with every node in it);
/// otherwise one profile, named or active.
#[cfg(feature = "warp")]
async fn warp_ensure(
    State(s): State<ApiState>,
    Json(v): Json<WarpEnsureRequest>,
) -> Result<Json<WarpEnsureResponse>, ApiErr> {
    if v.all {
        let ensured = s.app.warp_ensure_rows().await?;
        return Ok(Json(WarpEnsureResponse {
            ensured,
            ..WarpEnsureResponse::default()
        }));
    }
    let ensured = s.app.warp_ensure(v.profile.as_deref()).await?;
    Ok(Json(WarpEnsureResponse {
        server_id: Some(ensured.server_id),
        slot: Some(ensured.slot),
        port: Some(ensured.port),
        ensured: 1,
    }))
}
#[cfg(feature = "warp")]
async fn warp_doctor(State(s): State<ApiState>) -> Json<neko_control::WarpDoctor> {
    Json(s.app.warp_doctor().await)
}
#[cfg(feature = "warp")]
async fn warp_forget(
    State(s): State<ApiState>,
) -> Result<Json<neko_domain::warp::WarpSnapshot>, ApiErr> {
    Ok(Json(s.app.warp_forget().await?))
}

// ── WARP profiles (`ADR-0100`) ───────────────────────────────────────────────────────────────────
//
// The catalogue is shared state, so these five are plain reads and writes over it: no operation
// handle, no event, and no secret in any response — [`neko_domain::warp::WarpProfileSummary`] cannot
// hold one by construction (rule §22.11). The TUI reaches a profile only through here, which is why
// this surface exists at all rather than the view reading `warp_profiles` directly.

#[cfg(feature = "warp")]
async fn warp_profiles(
    State(s): State<ApiState>,
) -> Result<Json<Vec<neko_domain::warp::WarpProfileSummary>>, ApiErr> {
    Ok(Json(s.app.warp_profile_list().await?))
}

/// `POST /v1/warp/profiles` — the TOS gate lives here for the same reason it lives in `warp_setup`.
///
/// The service always registers with the terms accepted, so this is the only place an unaccepted add
/// can be stopped **before anything leaves the machine**. The two arms then differ in one thing that
/// matters: `Generate` contacts Cloudflare, `Import` reads a local file and never leaves the host.
#[cfg(feature = "warp")]
async fn warp_profile_add(
    State(s): State<ApiState>,
    Json(v): Json<WarpProfileAddRequest>,
) -> Result<Json<neko_control::WarpProfileAdded>, ApiErr> {
    // No consent check here: the gate is [`neko_control::AppService::warp_profile_add_generated`],
    // which both this handler and the embedded client go through. A second copy of the rule at this
    // layer would be a second thing to keep in step, and the one that drifted would be the one that
    // let a request out — so the flag is carried, not re-judged.
    //
    // The import arm needs no consent at all: it registers nothing with Cloudflare.
    match v {
        WarpProfileAddRequest::Generate {
            transport,
            via,
            accept_tos,
        } => Ok(Json(
            s.app
                .warp_profile_add_generated(transport, via.as_deref(), accept_tos)
                .await?,
        )),
        WarpProfileAddRequest::Import { path } => Ok(Json(
            s.app
                .warp_profile_add_import(std::path::Path::new(&path))
                .await?,
        )),
    }
}

#[cfg(feature = "warp")]
async fn warp_profile_remove(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<neko_domain::warp::WarpSnapshot>, ApiErr> {
    Ok(Json(s.app.warp_profile_remove(&id).await?))
}

#[cfg(feature = "warp")]
async fn warp_profile_use(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<neko_domain::warp::WarpSnapshot>, ApiErr> {
    Ok(Json(s.app.warp_profile_use(&id).await?))
}

#[cfg(feature = "warp")]
async fn warp_profile_test(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<neko_domain::warp::WarpProbeReport>>, ApiErr> {
    Ok(Json(s.app.warp_profile_test(Some(&id)).await?))
}
async fn runtime_flows(
    State(s): State<ApiState>,
) -> Result<Json<Vec<neko_domain::RuntimeFlowSummary>>, ApiErr> {
    Ok(Json(s.app.runtime_flows().await?))
}
async fn stop_runtime(
    State(s): State<ApiState>,
) -> Result<Json<neko_domain::RuntimeSnapshot>, ApiErr> {
    Ok(Json(s.app.stop_runtime().await?))
}
async fn start_test(
    State(s): State<ApiState>,
    Json(v): Json<StartTest>,
) -> Result<Json<neko_domain::OperationSnapshot>, ApiErr> {
    let snapshot = match (v.mode, v.scope) {
        (TestModeWire::Latency, TestScopeWire::CurrentGroup) => {
            s.app
                .start_latency_current_from(v.server_id, v.order)
                .await?
        }
        (TestModeWire::Latency, TestScopeWire::AllGroups) => s.app.start_latency_all().await?,
        (TestModeWire::Speed, TestScopeWire::CurrentGroup) => {
            s.app.start_speed_current_from(v.server_id, v.order).await?
        }
        (TestModeWire::Speed, TestScopeWire::Server) => {
            return Err(ApiErr(PublicError::new(
                ErrorCode::InvalidArgument,
                "single-server speed tests are not exposed; use current_group or all_groups",
            )));
        }
        (TestModeWire::Speed, TestScopeWire::AllGroups) => s.app.start_speed_all().await?,
        (TestModeWire::Speed, TestScopeWire::ActiveConnections) => {
            s.app.start_speed_all_connected().await?
        }
        _ => {
            return Err(ApiErr(PublicError::new(
                ErrorCode::InvalidArgument,
                "unsupported test mode/scope combination",
            )));
        }
    };
    Ok(Json(snapshot))
}
async fn operation(
    State(s): State<ApiState>,
    Path(id): Path<neko_domain::OperationId>,
) -> Result<Json<neko_domain::OperationSnapshot>, ApiErr> {
    Ok(Json(s.app.operation(id).await?))
}
async fn cancel_operation(
    State(s): State<ApiState>,
    Path(id): Path<neko_domain::OperationId>,
) -> Result<Json<neko_domain::OperationSnapshot>, ApiErr> {
    Ok(Json(s.app.cancel_operation(id).await?))
}

async fn latency_current(State(s): State<ApiState>) -> Result<Json<usize>, ApiErr> {
    Ok(Json(s.app.latency_current().await?))
}
async fn latency_all(State(s): State<ApiState>) -> Result<Json<usize>, ApiErr> {
    Ok(Json(s.app.latency_all().await?))
}
async fn speed_connected(
    State(s): State<ApiState>,
    Json(v): Json<ServerAction>,
) -> Result<StatusCode, ApiErr> {
    s.app.speed_connected(v.server_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn speed_all_connected(State(s): State<ApiState>) -> Result<Json<usize>, ApiErr> {
    Ok(Json(s.app.speed_all_connected().await?))
}

#[derive(Debug, Deserialize)]
struct LogQuery {
    after_seq: Option<u64>,
    limit: Option<usize>,
}
async fn logs(
    State(s): State<ApiState>,
    Query(q): Query<LogQuery>,
) -> Json<Vec<neko_domain::PublicLogEntry>> {
    Json(
        s.app
            .events()
            .logs(q.after_seq.unwrap_or(0), q.limit.unwrap_or(500))
            .await,
    )
}
async fn diagnostics(State(s): State<ApiState>) -> Json<neko_domain::DiagnosticsSnapshot> {
    Json(s.app.diagnostics().await)
}
async fn service_status(
    State(s): State<ApiState>,
) -> Result<Json<neko_domain::ServiceSnapshot>, ApiErr> {
    Ok(Json(s.app.service_status().await?))
}
async fn service_action(
    State(s): State<ApiState>,
    Json(action): Json<neko_domain::ServiceAction>,
) -> Result<Json<neko_domain::ServiceSnapshot>, ApiErr> {
    Ok(Json(s.app.service_action(action).await?))
}

async fn zapret_catalog(
    State(s): State<ApiState>,
) -> Result<Json<neko_control::ZapretCatalog>, ApiErr> {
    Ok(Json(s.app.zapret_catalog().await?))
}

async fn zapret_engine(
    State(s): State<ApiState>,
) -> Result<Json<neko_domain::ZapretEngineSnapshot>, ApiErr> {
    Ok(Json(s.app.zapret_engine().await?))
}

async fn zapret_enable(
    State(s): State<ApiState>,
    Json(v): Json<ZapretEnable>,
) -> Result<Json<neko_control::ZapretEnableOutcome>, ApiErr> {
    Ok(Json(s.app.zapret_enable_at(&v.selector, v.port).await?))
}

/// Enable the raw tier without choosing a strategy.
///
/// Answers with the snapshot it wrote and the readiness it verified, so a caller can report *what*
/// was checked. Refuses with `UnsupportedEnvironment` when the container tier cannot serve, which is
/// the one case where "enabled" would be a promise the machine cannot keep.
async fn zapret_arm(
    State(s): State<ApiState>,
) -> Result<Json<neko_control::ZapretArmOutcome>, ApiErr> {
    Ok(Json(s.app.zapret_arm().await?))
}

/// Which container exits exist, and whether this machine could start one.
///
/// A read that answers even when the answer is "none", because that is the normal state of a machine
/// that has never used the raw tier: the payload carries the runtime, the daemon and the image as
/// separate facts so the caller can tell "nothing is running" from "nothing can run" without a
/// second call.
async fn zapret_exit(
    State(s): State<ApiState>,
) -> Result<Json<neko_control::ZapretExitStatus>, ApiErr> {
    Ok(Json(s.app.zapret_exits().await?))
}

/// Stop the exits the payload names.
///
/// Answers with the containers that were removed, not with `204`: "there was nothing to stop" and
/// "it is stopped now" are the same state to the caller but different facts, and a toggle that
/// reported the second when the first was true would claim to have done work it did not do.
async fn zapret_exit_down(
    State(s): State<ApiState>,
    Json(v): Json<ZapretExitDown>,
) -> Result<Json<Vec<String>>, ApiErr> {
    Ok(Json(s.app.zapret_exit_down(&v.target).await?))
}

/// Turn an exit's LAN sharing on or off, re-creating its container on the same port.
///
/// Refuses when no exit runs that strategy, rather than starting one: `shift+-` is a share key, and
/// a state change it performs by *starting* a datapath is not one the user asked for.
async fn zapret_exit_lan(
    State(s): State<ApiState>,
    Json(v): Json<ZapretExitLan>,
) -> Result<Json<neko_control::ZapretExit>, ApiErr> {
    Ok(Json(s.app.zapret_exit_lan(&v.selector, v.lan).await?))
}

/// Take the raw tier down.
///
/// Answers with the engine's resulting snapshot rather than `204`, because the TUI needs the new
/// status to decide whether the `z` control is still lit and a second round trip to fetch it would
/// be a second chance to disagree with the write.
async fn zapret_disable(
    State(s): State<ApiState>,
) -> Result<Json<neko_domain::ZapretEngineSnapshot>, ApiErr> {
    Ok(Json(s.app.zapret_disable().await?))
}

/// Start a connectivity sweep over the catalog, from the named row down.
///
/// Answers with the operation's snapshot rather than a report, because the sweep is minutes long and
/// restarts the engine once per strategy: the caller watches `Event::OperationProgress` /
/// `Event::OperationFinished` and cancels through `cancel_operation` exactly as for a latency or
/// speed test. A second sweep while one is in flight is refused with `ErrorCode::TestBusy` by the
/// operation registry's scope, not by a check here — two sweeps would each be restarting the engine
/// underneath the other.
async fn zapret_test(
    State(s): State<ApiState>,
    Json(v): Json<ZapretTestRequest>,
) -> Result<Json<neko_domain::OperationSnapshot>, ApiErr> {
    Ok(Json(s.app.start_zapret_test_from(v.strategy).await?))
}

async fn events(
    State(s): State<ApiState>,
    headers: axum::http::HeaderMap,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let parsed = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_event_id);
    let current_instance = s.app.info().instance_id;
    let instance_mismatch = parsed
        .as_ref()
        .is_some_and(|(instance, _)| instance != &current_instance.to_string());
    let cursor = parsed.map_or(0, |(_, seq)| seq);
    let hub = s.app.events();
    let stream = async_stream::stream! {
        if instance_mismatch {
            let env = EventEnvelope { instance_id: current_instance, seq: 0, at_ms: 0, event: DomainEvent::ResyncRequired { reason: "backend instance changed".into() } };
            yield Ok(to_sse(&env));
        } else {
            match hub.replay(cursor).await {
                Replay::Events(items) => for env in items { yield Ok(to_sse(&env)); },
                Replay::Gap { latest: _ } => {
                    let env = EventEnvelope { instance_id: current_instance, seq: cursor, at_ms: 0, event: DomainEvent::ResyncRequired { reason: "event replay gap".into() } };
                    yield Ok(to_sse(&env));
                }
            }
        }
        let mut sub = hub.subscribe().await.receiver;
        loop {
            match sub.recv().await {
                Ok(env) => yield Ok(to_sse(&env)),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let env = EventEnvelope { instance_id: current_instance, seq: 0, at_ms: 0, event: DomainEvent::ResyncRequired { reason: "client event lag".into() } };
                    yield Ok(to_sse(&env));
                }
                Err(_) => break,
            }
        }
    };
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("heartbeat"),
    )
}
fn to_sse(env: &EventEnvelope) -> SseEvent {
    SseEvent::default()
        .id(format!("{}:{}", env.instance_id, env.seq))
        .event("message")
        .json_data(env)
        .unwrap_or_else(|_| {
            SseEvent::default()
                .event("error")
                .data("serialization failed")
        })
}
fn parse_event_id(v: &str) -> Option<(String, u64)> {
    let (a, b) = v.rsplit_once(':')?;
    Some((a.to_string(), b.parse().ok()?))
}

#[derive(Debug)]
struct ApiErr(PublicError);
impl From<PublicError> for ApiErr {
    fn from(v: PublicError) -> Self {
        Self(v)
    }
}
impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        let status = match self.0.code {
            ErrorCode::InvalidArgument | ErrorCode::ParseFailed => StatusCode::BAD_REQUEST,
            ErrorCode::AuthRequired => StatusCode::UNAUTHORIZED,
            ErrorCode::PermissionDenied | ErrorCode::TunAuthorizationRequired => {
                StatusCode::FORBIDDEN
            }
            ErrorCode::NotFound => StatusCode::NOT_FOUND,
            ErrorCode::StaleRevision
            | ErrorCode::Conflict
            | ErrorCode::RuntimeConflict
            | ErrorCode::RuntimeBusy
            | ErrorCode::PortBusy
            | ErrorCode::TestBusy => StatusCode::CONFLICT,
            ErrorCode::ImportExpired => StatusCode::GONE,
            ErrorCode::UnsupportedProtocol
            | ErrorCode::UnsupportedEnvironment
            | ErrorCode::SingBoxIncompatible
            | ErrorCode::SingBoxCheckFailed
            | ErrorCode::ZapretIncompatibleField => StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCode::Timeout => StatusCode::REQUEST_TIMEOUT,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(self.0)).into_response()
    }
}

mod neko_store_wire {
    use serde::{Deserialize, Serialize};
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub(super) struct SubscriptionResult {
        pub inserted: usize,
        pub updated: usize,
        pub removed: usize,
        pub revision: u64,
    }
}
