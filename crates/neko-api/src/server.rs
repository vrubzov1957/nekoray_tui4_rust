use crate::{auth::require_local_auth, wire::*};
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
        let router = Router::new()
            .route("/v1/info", get(info))
            .route("/v1/bootstrap", get(bootstrap))
            .route("/v1/status", get(status))
            .route("/v1/groups", get(groups).post(create_group))
            .route("/v1/profiles", get(profiles))
            .route("/v1/group/current", post(set_group))
            .route("/v1/groups/{id}/servers", get(catalog))
            .route(
                "/v1/servers/{id}",
                get(server_details).delete(delete_server),
            )
            .route("/v1/import/preview", post(import_preview))
            .route("/v1/import/apply", post(import_apply))
            .route(
                "/v1/subscriptions/groups/{id}/refresh",
                post(refresh_subscription),
            )
            .route("/v1/selection/server", post(select_server))
            .route("/v1/runtime/connect", post(connect_primary))
            .route("/v1/runtime/aux", post(toggle_aux))
            .route("/v1/runtime/lan", post(toggle_lan))
            .route("/v1/runtime/stop", post(stop_runtime))
            .route("/v1/tests/latency-current", post(latency_current))
            .route("/v1/logs", get(logs))
            .route("/v1/doctor/summary", get(diagnostics))
            .route("/v1/events", get(events))
            .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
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
async fn stop_runtime(
    State(s): State<ApiState>,
) -> Result<Json<neko_domain::RuntimeSnapshot>, ApiErr> {
    Ok(Json(s.app.stop_runtime().await?))
}
async fn latency_current(State(s): State<ApiState>) -> Result<StatusCode, ApiErr> {
    s.app.latency_current().await?;
    Ok(StatusCode::ACCEPTED)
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
    let stream = async_stream::stream! {if instance_mismatch{let env=EventEnvelope{instance_id:current_instance,seq:0,at_ms:0,event:DomainEvent::ResyncRequired{reason:"backend instance changed".into()}};yield Ok(to_sse(&env));}else{match hub.replay(cursor).await{Replay::Events(items)=>for env in items{yield Ok(to_sse(&env));},Replay::Gap{latest:_}=>{let env=EventEnvelope{instance_id:current_instance,seq:cursor,at_ms:0,event:DomainEvent::ResyncRequired{reason:"event replay gap".into()}};yield Ok(to_sse(&env));}}}let mut sub=hub.subscribe().await.receiver;loop{match sub.recv().await{Ok(env)=>yield Ok(to_sse(&env)),Err(tokio::sync::broadcast::error::RecvError::Lagged(_))=>{let env=EventEnvelope{instance_id:current_instance,seq:0,at_ms:0,event:DomainEvent::ResyncRequired{reason:"client event lag".into()}};yield Ok(to_sse(&env));},Err(_)=>break}}};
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
            ErrorCode::PermissionDenied => StatusCode::FORBIDDEN,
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
            | ErrorCode::SingBoxCheckFailed => StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCode::Timeout => StatusCode::REQUEST_TIMEOUT,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(self.0)).into_response()
    }
}
mod neko_store_wire {
    use serde::{Deserialize, Serialize};
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct SubscriptionResult {
        pub inserted: usize,
        pub updated: usize,
        pub removed: usize,
        pub revision: u64,
    }
}
