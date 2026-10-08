use crate::wire::{
    ApplyImport, AuxAction, BulkGroupAction, BulkResult, CreateGroup, DeleteGroup, GroupUris,
    PreviewImport, ProfileAction, ProfileDraft, RenameGroup, ReorderAction, ReorderGroups,
    ReplaceRules, ServerAction, SetGroup, StartTest, SystemProxyAction, TestModeWire,
    TestScopeWire, UpdateGroup, UpdateServerText,
};
use futures_util::StreamExt;
use neko_control::AppService;
use neko_domain::{
    CatalogSnapshot, ConfigImportResult, DiagnosticsSnapshot, DnsSnapshot, Event, EventEnvelope,
    GroupId, GroupKind, GroupSummary, ImportApplyResult, ImportPreview, InfoSnapshot, OperationId,
    OperationSnapshot, Profile, ProfileId, PublicError, RuntimeFlowSummary, RuntimeSnapshot,
    ServerDetails, ServerId, ServiceAction, ServiceSnapshot, SourceKind, StatusSnapshot,
    SystemProxySnapshot, TestOrder, ZapretEngineSnapshot, ZapretStrategyId,
};
// The WARP half of the client, imported separately from the two groups above because an attribute on
// a nested `use`-tree item is not accepted by rustc — the whole statement has to carry the `cfg`
// (`ADR-0084`).
#[cfg(feature = "warp")]
use crate::wire::WarpEnsureResponse;
#[cfg(feature = "warp")]
use neko_control::{WarpDoctor, WarpProfileAdded, WarpSetup};
#[cfg(feature = "warp")]
use neko_domain::warp::{WarpProbeReport, WarpSnapshot};
use reqwest::Method;
use serde::{Serialize, de::DeserializeOwned};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Clone, Debug)]
pub enum Client {
    Embedded(AppService),
    Remote(RemoteClient),
}
#[derive(Clone, Debug)]
pub struct RemoteClient {
    base: String,
    token: String,
    http: reqwest::Client,
}
#[derive(Debug)]
pub struct EventStream {
    rx: mpsc::Receiver<EventEnvelope>,
}
impl EventStream {
    pub async fn recv(&mut self) -> Option<EventEnvelope> {
        self.rx.recv().await
    }
}

impl RemoteClient {
    pub fn new(base: String, token: String) -> Result<Self, PublicError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_millis(750))
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| {
                PublicError::new(
                    neko_domain::ErrorCode::Internal,
                    "daemon client initialization failed",
                )
                .detail(e.to_string())
            })?;
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            token,
            http,
        })
    }
    async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, PublicError> {
        let mut req = self
            .http
            .request(method, format!("{}{}", self.base, path))
            .bearer_auth(&self.token);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let res = req.send().await.map_err(net)?;
        if !res.status().is_success() {
            let status = res.status();
            return match res.json::<PublicError>().await {
                Ok(error) => Err(error),
                Err(_) => Err(PublicError::new(
                    neko_domain::ErrorCode::Internal,
                    format!("daemon API returned {status}"),
                )),
            };
        }
        res.json::<T>().await.map_err(|e| {
            PublicError::new(
                neko_domain::ErrorCode::Internal,
                "daemon response decode failed",
            )
            .detail(e.to_string())
        })
    }
    async fn request_text<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: String,
    ) -> Result<T, PublicError> {
        let res = self
            .http
            .request(method, format!("{}{}", self.base, path))
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            // Full restore validates and rewrites the catalog transactionally; large backups may
            // legitimately exceed the normal 15-second daemon request budget.
            .timeout(Duration::from_secs(120))
            .body(body)
            .send()
            .await
            .map_err(net)?;
        if !res.status().is_success() {
            let status = res.status();
            return match res.json::<PublicError>().await {
                Ok(error) => Err(error),
                Err(_) => Err(PublicError::new(
                    neko_domain::ErrorCode::Internal,
                    format!("daemon API returned {status}"),
                )),
            };
        }
        res.json::<T>().await.map_err(|error| {
            PublicError::new(
                neko_domain::ErrorCode::Internal,
                "daemon response decode failed",
            )
            .detail(error.to_string())
        })
    }

    async fn unit(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<(), PublicError> {
        let mut req = self
            .http
            .request(method, format!("{}{}", self.base, path))
            .bearer_auth(&self.token);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let res = req.send().await.map_err(net)?;
        if res.status().is_success() {
            Ok(())
        } else {
            Err(res.json::<PublicError>().await.unwrap_or_else(|_| {
                PublicError::new(
                    neko_domain::ErrorCode::Internal,
                    "daemon API request failed",
                )
            }))
        }
    }
}

impl Client {
    pub async fn info(&self) -> Result<InfoSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => Ok(a.info()),
            Self::Remote(r) => r.request(Method::GET, "/v1/info", None).await,
        }
    }
    pub async fn bootstrap(&self) -> Result<neko_domain::BootstrapSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.bootstrap().await,
            Self::Remote(r) => r.request(Method::GET, "/v1/bootstrap", None).await,
        }
    }
    pub async fn status(&self) -> Result<StatusSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.status().await,
            Self::Remote(r) => r.request(Method::GET, "/v1/status", None).await,
        }
    }
    pub async fn groups(&self) -> Result<Vec<GroupSummary>, PublicError> {
        match self {
            Self::Embedded(a) => a.groups().await,
            Self::Remote(r) => r.request(Method::GET, "/v1/groups", None).await,
        }
    }
    pub async fn profiles(&self) -> Result<Vec<Profile>, PublicError> {
        match self {
            Self::Embedded(a) => a.profiles().await,
            Self::Remote(r) => r.request(Method::GET, "/v1/profiles", None).await,
        }
    }
    pub async fn set_active_profile(&self, profile_id: ProfileId) -> Result<Profile, PublicError> {
        match self {
            Self::Embedded(a) => a.set_active_profile(profile_id).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/profiles/active",
                    Some(value(&ProfileAction { profile_id })?),
                )
                .await
            }
        }
    }
    pub async fn create_profile(
        &self,
        name: String,
        mode: neko_domain::ProfileMode,
        final_outbound: neko_domain::RuleAction,
    ) -> Result<Profile, PublicError> {
        match self {
            Self::Embedded(a) => a.create_profile(name, mode, final_outbound).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/profiles",
                    Some(value(&ProfileDraft {
                        name,
                        mode,
                        final_outbound,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn update_profile(
        &self,
        profile_id: ProfileId,
        name: String,
        mode: neko_domain::ProfileMode,
        final_outbound: neko_domain::RuleAction,
    ) -> Result<Profile, PublicError> {
        match self {
            Self::Embedded(a) => {
                a.update_profile(profile_id, name, mode, final_outbound)
                    .await
            }
            Self::Remote(r) => {
                r.request(
                    Method::PATCH,
                    &format!("/v1/profiles/{profile_id}"),
                    Some(value(&ProfileDraft {
                        name,
                        mode,
                        final_outbound,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn delete_profile(&self, profile_id: ProfileId) -> Result<(), PublicError> {
        match self {
            Self::Embedded(a) => a.delete_profile(profile_id).await,
            Self::Remote(r) => {
                r.unit(Method::DELETE, &format!("/v1/profiles/{profile_id}"), None)
                    .await
            }
        }
    }
    pub async fn split_rules(
        &self,
        profile_id: ProfileId,
    ) -> Result<Vec<neko_domain::SplitRule>, PublicError> {
        match self {
            Self::Embedded(a) => a.split_rules(profile_id).await,
            Self::Remote(r) => {
                r.request(
                    Method::GET,
                    &format!("/v1/profiles/{profile_id}/rules"),
                    None,
                )
                .await
            }
        }
    }
    pub async fn replace_split_rules(
        &self,
        profile_id: ProfileId,
        rules: Vec<neko_domain::SplitRule>,
    ) -> Result<Vec<neko_domain::SplitRule>, PublicError> {
        match self {
            Self::Embedded(a) => a.replace_split_rules(profile_id, rules).await,
            Self::Remote(r) => {
                r.request(
                    Method::PUT,
                    &format!("/v1/profiles/{profile_id}/rules"),
                    Some(value(&ReplaceRules { rules })?),
                )
                .await
            }
        }
    }

    pub async fn create_group(
        &self,
        name: String,
        kind: GroupKind,
        subscription_url: Option<String>,
    ) -> Result<GroupSummary, PublicError> {
        match self {
            Self::Embedded(a) => a.create_group(name, kind, subscription_url).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/groups",
                    Some(value(&CreateGroup {
                        name,
                        kind,
                        subscription_url,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn rename_group(
        &self,
        group_id: GroupId,
        name: String,
        expected_revision: u64,
    ) -> Result<GroupSummary, PublicError> {
        match self {
            Self::Embedded(a) => a.rename_group(group_id, name, expected_revision).await,
            Self::Remote(r) => {
                r.request(
                    Method::PATCH,
                    &format!("/v1/groups/{group_id}"),
                    Some(value(&RenameGroup {
                        name,
                        expected_revision,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn update_group(
        &self,
        group_id: GroupId,
        name: String,
        kind: GroupKind,
        subscription_url: Option<String>,
        expected_revision: u64,
    ) -> Result<GroupSummary, PublicError> {
        match self {
            Self::Embedded(a) => {
                a.update_group(group_id, name, kind, subscription_url, expected_revision)
                    .await
            }
            Self::Remote(r) => {
                r.request(
                    Method::PATCH,
                    &format!("/v1/groups/{group_id}/settings"),
                    Some(value(&UpdateGroup {
                        name,
                        kind,
                        subscription_url,
                        expected_revision,
                    })?),
                )
                .await
            }
        }
    }

    pub async fn subscriptions(&self) -> Result<Vec<neko_domain::Subscription>, PublicError> {
        match self {
            Self::Embedded(a) => a.subscriptions().await,
            Self::Remote(r) => r.request(Method::GET, "/v1/subscriptions", None).await,
        }
    }

    pub async fn delete_group(
        &self,
        group_id: GroupId,
        expected_revision: u64,
    ) -> Result<(), PublicError> {
        match self {
            Self::Embedded(a) => a.delete_group(group_id, expected_revision).await,
            Self::Remote(r) => {
                r.unit(
                    Method::DELETE,
                    &format!("/v1/groups/{group_id}"),
                    Some(value(&DeleteGroup { expected_revision })?),
                )
                .await
            }
        }
    }
    pub async fn reorder_groups(&self, ordered_ids: Vec<GroupId>) -> Result<(), PublicError> {
        match self {
            Self::Embedded(a) => a.reorder_groups(ordered_ids).await,
            Self::Remote(r) => {
                r.unit(
                    Method::POST,
                    "/v1/groups/reorder",
                    Some(value(&ReorderGroups { ordered_ids })?),
                )
                .await
            }
        }
    }
    pub async fn set_current_group(&self, id: GroupId) -> Result<CatalogSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.set_current_group(id).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/group/current",
                    Some(value(&SetGroup { group_id: id })?),
                )
                .await
            }
        }
    }
    pub async fn catalog(&self, id: GroupId) -> Result<CatalogSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.catalog(id).await,
            Self::Remote(r) => {
                r.request(
                    Method::GET,
                    &format!("/v1/groups/{id}/servers?limit=100000"),
                    None,
                )
                .await
            }
        }
    }
    pub async fn server_details(&self, id: ServerId) -> Result<ServerDetails, PublicError> {
        match self {
            Self::Embedded(a) => a.server_details(id).await,
            Self::Remote(r) => {
                r.request(Method::GET, &format!("/v1/servers/{id}"), None)
                    .await
            }
        }
    }
    pub async fn update_server_from_text(
        &self,
        group_id: GroupId,
        id: ServerId,
        expected_revision: u64,
        text: String,
    ) -> Result<ServerDetails, PublicError> {
        match self {
            Self::Embedded(a) => {
                a.update_server_from_text(group_id, id, expected_revision, text)
                    .await
            }
            Self::Remote(r) => {
                r.request(
                    Method::PATCH,
                    &format!("/v1/servers/{id}"),
                    Some(value(&UpdateServerText {
                        group_id,
                        expected_revision,
                        text,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn delete_server(
        &self,
        group_id: GroupId,
        id: ServerId,
        expected_revision: u64,
    ) -> Result<u64, PublicError> {
        match self {
            Self::Embedded(a) => a.delete_server(group_id, id, expected_revision).await,
            Self::Remote(r) => {
                r.request(
                    Method::DELETE,
                    &format!(
                        "/v1/servers/{id}?group_id={group_id}&expected_revision={expected_revision}"
                    ),
                    None,
                )
                .await
            }
        }
    }
    pub async fn reorder_servers(
        &self,
        group_id: GroupId,
        expected_revision: u64,
        ordered_ids: Vec<ServerId>,
    ) -> Result<u64, PublicError> {
        match self {
            Self::Embedded(a) => {
                a.reorder_servers(group_id, ordered_ids, expected_revision)
                    .await
            }
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/servers/reorder",
                    Some(value(&ReorderAction {
                        group_id,
                        expected_revision,
                        ordered_ids,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn dedupe_group(
        &self,
        group_id: GroupId,
        expected_revision: u64,
    ) -> Result<BulkResult, PublicError> {
        match self {
            Self::Embedded(a) => {
                let (changed, revision) = a.dedupe_group(group_id, expected_revision).await?;
                Ok(BulkResult { changed, revision })
            }
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/groups/dedupe",
                    Some(value(&BulkGroupAction {
                        group_id,
                        expected_revision,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn drop_unavailable(
        &self,
        group_id: GroupId,
        expected_revision: u64,
    ) -> Result<BulkResult, PublicError> {
        match self {
            Self::Embedded(a) => {
                let (changed, revision) = a.drop_unavailable(group_id, expected_revision).await?;
                Ok(BulkResult { changed, revision })
            }
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/groups/drop-unavailable",
                    Some(value(&BulkGroupAction {
                        group_id,
                        expected_revision,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn dedupe_all(&self) -> Result<usize, PublicError> {
        match self {
            Self::Embedded(a) => a.dedupe_all().await,
            Self::Remote(r) => r.request(Method::POST, "/v1/groups/dedupe-all", None).await,
        }
    }
    pub async fn group_uris(&self, group_id: GroupId) -> Result<GroupUris, PublicError> {
        match self {
            Self::Embedded(a) => {
                let (text, skipped) = a.group_uris(group_id).await?;
                Ok(GroupUris { text, skipped })
            }
            Self::Remote(r) => {
                r.request(Method::GET, &format!("/v1/groups/{group_id}/uris"), None)
                    .await
            }
        }
    }
    pub async fn export_json_v1(&self) -> Result<String, PublicError> {
        match self {
            Self::Embedded(a) => a.export_json_v1().await,
            Self::Remote(r) => r.request(Method::GET, "/v1/export/json", None).await,
        }
    }

    pub async fn import_json_v1(&self, text: String) -> Result<ConfigImportResult, PublicError> {
        match self {
            Self::Embedded(a) => a.import_json_v1(&text).await,
            Self::Remote(r) => r.request_text(Method::POST, "/v1/import/json", text).await,
        }
    }

    pub async fn preview_import(
        &self,
        text: String,
        source_kind: SourceKind,
        source_name: Option<String>,
    ) -> Result<ImportPreview, PublicError> {
        match self {
            Self::Embedded(a) => a.preview_import(&text, source_kind, source_name).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/import/preview",
                    Some(value(&PreviewImport {
                        text,
                        source_kind,
                        source_name,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn apply_import(
        &self,
        group_id: GroupId,
        expected_revision: u64,
        token: String,
    ) -> Result<ImportApplyResult, PublicError> {
        match self {
            Self::Embedded(a) => a.apply_import(group_id, expected_revision, token).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/import/apply",
                    Some(value(&ApplyImport {
                        group_id,
                        expected_revision,
                        token,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn start_refresh_subscription(
        &self,
        id: GroupId,
    ) -> Result<OperationSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.start_refresh_subscription(id).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    &format!("/v1/subscriptions/groups/{id}/refresh/start"),
                    None,
                )
                .await
            }
        }
    }
    pub async fn start_refresh_all_subscriptions(&self) -> Result<OperationSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.start_refresh_all_subscriptions().await,
            Self::Remote(r) => {
                r.request(Method::POST, "/v1/subscriptions/refresh-all/start", None)
                    .await
            }
        }
    }

    pub async fn refresh_subscription(&self, id: GroupId) -> Result<(), PublicError> {
        match self {
            Self::Embedded(a) => a.refresh_subscription(id).await.map(|_| ()),
            Self::Remote(r) => {
                let _: serde_json::Value = r
                    .request(
                        Method::POST,
                        &format!("/v1/subscriptions/groups/{id}/refresh"),
                        None,
                    )
                    .await?;
                Ok(())
            }
        }
    }
    pub async fn refresh_all_subscriptions(&self) -> Result<usize, PublicError> {
        match self {
            Self::Embedded(a) => a.refresh_all_subscriptions().await,
            Self::Remote(r) => {
                r.request(Method::POST, "/v1/subscriptions/refresh-all", None)
                    .await
            }
        }
    }

    pub async fn select_server(&self, id: ServerId) -> Result<(), PublicError> {
        match self {
            Self::Embedded(a) => a.select_server(id).await,
            Self::Remote(r) => {
                r.unit(
                    Method::POST,
                    "/v1/selection/server",
                    Some(value(&ServerAction { server_id: id })?),
                )
                .await
            }
        }
    }
    pub async fn connect_primary(&self, id: ServerId) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.connect_primary(id).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/runtime/connect",
                    Some(value(&ServerAction { server_id: id })?),
                )
                .await
            }
        }
    }
    pub async fn toggle_aux(
        &self,
        id: ServerId,
        pinned_port: Option<u16>,
    ) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.toggle_aux(id, pinned_port).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/runtime/aux",
                    Some(value(&AuxAction {
                        server_id: id,
                        pinned_port,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn toggle_lan(&self, id: ServerId) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.toggle_lan(id).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/runtime/lan",
                    Some(value(&ServerAction { server_id: id })?),
                )
                .await
            }
        }
    }
    pub async fn toggle_tun(&self) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.toggle_tun().await,
            Self::Remote(r) => r.request(Method::POST, "/v1/runtime/tun", None).await,
        }
    }
    pub async fn set_system_proxy(
        &self,
        enabled: bool,
    ) -> Result<SystemProxySnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.set_system_proxy(enabled).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/system-proxy",
                    Some(value(&SystemProxyAction { enabled })?),
                )
                .await
            }
        }
    }
    pub async fn stop_runtime(&self) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.stop_runtime().await,
            Self::Remote(r) => r.request(Method::POST, "/v1/runtime/stop", None).await,
        }
    }

    /// The resolver's state, read on its own rather than out of a status refresh.
    ///
    /// `status()` already carries it, and a caller that has just refreshed should use that copy. This
    /// exists for the callers that want the resolver and nothing else — the CLI's `dns status` and a
    /// test — so that they do not have to pull a whole `StatusSnapshot` to read one field.
    pub async fn dns_status(&self) -> Result<DnsSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => Ok(a.dns_status().await),
            Self::Remote(r) => {
                let status: StatusSnapshot = r.request(Method::GET, "/v1/status", None).await?;
                Ok(status.dns)
            }
        }
    }

    /// Turn the resolver on, as a user action (§D7's nine-step transaction).
    ///
    /// The transaction is all-or-nothing from the caller's point of view: a failure at or after the
    /// apply puts the machine back exactly once before the error is returned, so there is no
    /// half-applied state to clean up here.
    pub async fn enable_dns(&self) -> Result<DnsSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.enable_dns().await,
            Self::Remote(r) => {
                r.request(Method::POST, crate::wire::DNS_ENABLE_PATH, None)
                    .await
            }
        }
    }

    /// Turn the resolver off, as a user action.
    pub async fn disable_dns(&self) -> Result<DnsSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.disable_dns().await,
            Self::Remote(r) => {
                r.request(Method::POST, crate::wire::DNS_DISABLE_PATH, None)
                    .await
            }
        }
    }

    /// What `nekotui dns doctor` reports: the runtime, the engine, and both canaries.
    ///
    /// Never fails, so it is a plain read on the wire too — there is no error to carry back.
    pub async fn dns_doctor(&self) -> Result<neko_control::DnsDoctor, PublicError> {
        match self {
            Self::Embedded(a) => Ok(a.dns_doctor().await),
            Self::Remote(r) => {
                r.request(Method::GET, crate::wire::DNS_DOCTOR_PATH, None)
                    .await
            }
        }
    }

    // ── WARP (handbook §13.5) ────────────────────────────────────────────────────────────────────
    //
    // The same shape the resolver's four use, and for the same reason: a deployment where the daemon
    // owns the runtime must be able to ask the daemon. The embedded arm is `AppService` directly, so
    // the CLI and a test take the same path as the TUI.
    //
    // Every method carries its own `cfg` (`ADR-0084`). The embedded arm is what forces it: with the
    // feature off, `AppService` has no `warp_status` to call, so there is no arm to write and no
    // remote arm worth keeping — a client that could still `POST /v1/warp/up` would be talking to a
    // route the server no longer registers.

    /// The WARP snapshot (handbook §6.2). A live process fact, so it has its own route.
    #[cfg(feature = "warp")]
    pub async fn warp_status(&self) -> Result<WarpSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => Ok(a.warp_status()),
            Self::Remote(r) => {
                r.request(Method::GET, crate::wire::WARP_STATUS_PATH, None)
                    .await
            }
        }
    }

    /// Register a device and write `account.json`. `accept_tos` is the caller's confirmation and is
    /// always set on the wire; the CLI and the modal are where it is asked for (§11.4).
    #[cfg(feature = "warp")]
    pub async fn warp_setup(&self, via: Option<&str>) -> Result<WarpSetup, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_setup(via).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_SETUP_PATH,
                    Some(serde_json::json!({ "via": via, "accept_tos": true })),
                )
                .await
            }
        }
    }

    /// Bring one node's tunnel up, optionally naming a transport.
    ///
    /// `profile` is `None` for the active profile (`ADR-0112`): the wire field is absent, which is
    /// what a caller that predates the pivot sends, so the meaning of a bare `warp up` is unchanged.
    #[cfg(feature = "warp")]
    pub async fn warp_up(
        &self,
        profile: Option<&str>,
        variant: Option<&str>,
    ) -> Result<WarpSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_up(profile, variant).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_UP_PATH,
                    Some(serde_json::json!({ "variant": variant, "profile": profile })),
                )
                .await
            }
        }
    }

    /// Bring one profile's `servers` row to its contract, and answer it (`ADR-0112`).
    ///
    /// `all` ensures every profile's row instead, which is the interface's case: a node was just
    /// added and the whole group should be listed.
    ///
    /// # Errors
    ///
    /// [`neko_domain::ErrorCode::WarpNotRegistered`] when the machine has no profile,
    /// [`neko_domain::ErrorCode::WarpProfileNotFound`] for an id that is not in the catalogue, and
    /// [`neko_domain::ErrorCode::ConnectionLimit`] when every WARP slot is taken.
    #[cfg(feature = "warp")]
    pub async fn warp_ensure(
        &self,
        profile: Option<&str>,
        all: bool,
    ) -> Result<WarpEnsureResponse, PublicError> {
        match self {
            Self::Embedded(a) => {
                if all {
                    let ensured = a.warp_ensure_rows().await?;
                    Ok(WarpEnsureResponse {
                        ensured,
                        ..WarpEnsureResponse::default()
                    })
                } else {
                    let ensured = a.warp_ensure(profile).await?;
                    Ok(WarpEnsureResponse {
                        server_id: Some(ensured.server_id),
                        slot: Some(ensured.slot),
                        port: Some(ensured.port),
                        ensured: 1,
                    })
                }
            }
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_ENSURE_PATH,
                    Some(serde_json::json!({ "profile": profile, "all": all })),
                )
                .await
            }
        }
    }

    /// Take the tunnel down, restoring the Primary first (§7.3 OFF).
    #[cfg(feature = "warp")]
    pub async fn warp_down(&self) -> Result<WarpSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_down().await,
            Self::Remote(r) => {
                r.request(Method::POST, crate::wire::WARP_DOWN_PATH, None)
                    .await
            }
        }
    }

    /// The `w` key (§7.3): the union of `warp_up` and `warp_down`.
    #[cfg(feature = "warp")]
    pub async fn warp_toggle(&self) -> Result<WarpSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_toggle().await,
            Self::Remote(r) => {
                r.request(Method::POST, crate::wire::WARP_TOGGLE_PATH, None)
                    .await
            }
        }
    }

    /// Probe every variant of one profile (`warp test`).
    #[cfg(feature = "warp")]
    pub async fn warp_test(
        &self,
        profile: Option<&str>,
    ) -> Result<Vec<WarpProbeReport>, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_test(profile).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_TEST_PATH,
                    Some(serde_json::json!({ "profile": profile })),
                )
                .await
            }
        }
    }

    /// What `nekotui warp doctor` reports: availability, or the first reason it is unavailable.
    #[cfg(feature = "warp")]
    pub async fn warp_doctor(&self) -> Result<WarpDoctor, PublicError> {
        match self {
            Self::Embedded(a) => Ok(a.warp_doctor().await),
            Self::Remote(r) => {
                r.request(Method::GET, crate::wire::WARP_DOCTOR_PATH, None)
                    .await
            }
        }
    }

    /// Forget the account. Does nothing when the Primary could not be restored (§11.2).
    #[cfg(feature = "warp")]
    pub async fn warp_forget(&self) -> Result<WarpSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_forget().await,
            Self::Remote(r) => {
                r.request(Method::POST, crate::wire::WARP_FORGET_PATH, None)
                    .await
            }
        }
    }

    /// The profile catalogue (`ADR-0100`).
    ///
    /// A separate read from [`Self::warp_status`] even though the snapshot carries the same rows: the
    /// snapshot is published on a transition, so a list that only moved with the tunnel would hide a
    /// profile the moment it was added.
    #[cfg(feature = "warp")]
    pub async fn warp_profiles(
        &self,
    ) -> Result<Vec<neko_domain::warp::WarpProfileSummary>, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_profile_list().await,
            Self::Remote(r) => {
                r.request(Method::GET, crate::wire::WARP_PROFILES_PATH, None)
                    .await
            }
        }
    }

    /// Register a fresh Cloudflare device and add it to the catalogue (`ADR-0101`).
    ///
    /// `accept_tos` is carried, never defaulted: the acceptance is the user's, asked for by the caller
    /// — the CLI's `--accept-tos`, the add modal's explicit confirmation — and a client that quietly
    /// sent `true` would be accepting Cloudflare's terms on their behalf (handbook §11.4). The gate
    /// itself is [`neko_control::AppService::warp_profile_add_generated`], which both arms below reach,
    /// so a caller that passes `false` gets a named refusal rather than a silent registration.
    #[cfg(feature = "warp")]
    pub async fn warp_profile_add_generated(
        &self,
        transport: neko_domain::warp::WarpTunnelKind,
        via: Option<&str>,
        accept_tos: bool,
    ) -> Result<WarpProfileAdded, PublicError> {
        match self {
            Self::Embedded(a) => {
                a.warp_profile_add_generated(transport, via, accept_tos)
                    .await
            }
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_PROFILES_PATH,
                    Some(serde_json::json!({
                        "kind": "generate",
                        "transport": transport,
                        "via": via,
                        "accept_tos": accept_tos,
                    })),
                )
                .await
            }
        }
    }

    /// Add a profile from a `wg-quick`/`AmneziaWG` `.conf` **on the machine running the service**.
    ///
    /// The path is a path on the *service's* host, not the client's: the daemon reads the file. A
    /// remote client would be importing a file it cannot see, which is why the modal that uses this
    /// is only offered against a local backend.
    ///
    /// No `accept_tos`: importing registers nothing with Cloudflare, so there are no terms to accept —
    /// the same reason the CLI's `warp profile import` has no flag.
    #[cfg(feature = "warp")]
    pub async fn warp_profile_add_import(
        &self,
        path: &str,
    ) -> Result<WarpProfileAdded, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_profile_add_import(std::path::Path::new(path)).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_PROFILES_PATH,
                    Some(serde_json::json!({
                        "kind": "import",
                        "path": path,
                    })),
                )
                .await
            }
        }
    }

    /// Choose the profile the next `warp up` will start.
    #[cfg(feature = "warp")]
    pub async fn warp_profile_use(&self, id: &str) -> Result<WarpSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_profile_use(id).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    &crate::wire::WARP_PROFILE_USE_PATH.replace("{id}", id),
                    None,
                )
                .await
            }
        }
    }

    /// Remove a profile and its secrets file.
    #[cfg(feature = "warp")]
    pub async fn warp_profile_remove(&self, id: &str) -> Result<WarpSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_profile_remove(id).await,
            Self::Remote(r) => {
                r.request(
                    Method::DELETE,
                    &crate::wire::WARP_PROFILE_PATH.replace("{id}", id),
                    None,
                )
                .await
            }
        }
    }

    /// Sweep a profile's variants. The service answers only for the **active** profile, so a
    /// non-active id comes back as `InvalidArgument` rather than as someone else's results.
    #[cfg(feature = "warp")]
    pub async fn warp_profile_test(&self, id: &str) -> Result<Vec<WarpProbeReport>, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_profile_test(Some(id)).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    &crate::wire::WARP_PROFILE_TEST_PATH.replace("{id}", id),
                    None,
                )
                .await
            }
        }
    }

    pub async fn start_latency_current(&self) -> Result<OperationSnapshot, PublicError> {
        self.start_latency_current_from(None, TestOrder::Original)
            .await
    }

    pub async fn start_latency_current_from(
        &self,
        start_server_id: Option<ServerId>,
        order: TestOrder,
    ) -> Result<OperationSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.start_latency_current_from(start_server_id, order).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/tests",
                    Some(value(&StartTest {
                        mode: TestModeWire::Latency,
                        scope: TestScopeWire::CurrentGroup,
                        server_id: start_server_id,
                        order,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn start_latency_all(&self) -> Result<OperationSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.start_latency_all().await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/tests",
                    Some(value(&StartTest {
                        mode: TestModeWire::Latency,
                        scope: TestScopeWire::AllGroups,
                        server_id: None,
                        order: TestOrder::Original,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn start_speed_current(&self) -> Result<OperationSnapshot, PublicError> {
        self.start_speed_current_from(None, TestOrder::Original)
            .await
    }

    pub async fn start_speed_current_from(
        &self,
        start_server_id: Option<ServerId>,
        order: TestOrder,
    ) -> Result<OperationSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.start_speed_current_from(start_server_id, order).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/tests",
                    Some(value(&StartTest {
                        mode: TestModeWire::Speed,
                        scope: TestScopeWire::CurrentGroup,
                        server_id: start_server_id,
                        order,
                    })?),
                )
                .await
            }
        }
    }

    pub async fn start_speed_all(&self) -> Result<OperationSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.start_speed_all().await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/tests",
                    Some(value(&StartTest {
                        mode: TestModeWire::Speed,
                        scope: TestScopeWire::AllGroups,
                        server_id: None,
                        order: TestOrder::Original,
                    })?),
                )
                .await
            }
        }
    }

    pub async fn start_speed_all_connected(&self) -> Result<OperationSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.start_speed_all_connected().await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/tests",
                    Some(value(&StartTest {
                        mode: TestModeWire::Speed,
                        scope: TestScopeWire::ActiveConnections,
                        server_id: None,
                        order: TestOrder::Original,
                    })?),
                )
                .await
            }
        }
    }
    pub async fn operation(&self, id: OperationId) -> Result<OperationSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.operation(id).await,
            Self::Remote(r) => {
                r.request(Method::GET, &format!("/v1/operations/{id}"), None)
                    .await
            }
        }
    }
    pub async fn cancel_operation(
        &self,
        id: OperationId,
    ) -> Result<OperationSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.cancel_operation(id).await,
            Self::Remote(r) => {
                r.request(Method::POST, &format!("/v1/operations/{id}/cancel"), None)
                    .await
            }
        }
    }

    pub async fn latency_current(&self) -> Result<usize, PublicError> {
        match self {
            Self::Embedded(a) => a.latency_current().await,
            Self::Remote(r) => {
                r.request(Method::POST, "/v1/tests/latency-current", None)
                    .await
            }
        }
    }
    pub async fn latency_all(&self) -> Result<usize, PublicError> {
        match self {
            Self::Embedded(a) => a.latency_all().await,
            Self::Remote(r) => r.request(Method::POST, "/v1/tests/latency-all", None).await,
        }
    }
    pub async fn speed_connected(&self, id: ServerId) -> Result<(), PublicError> {
        match self {
            Self::Embedded(a) => a.speed_connected(id).await,
            Self::Remote(r) => {
                r.unit(
                    Method::POST,
                    "/v1/tests/speed-connected",
                    Some(value(&ServerAction { server_id: id })?),
                )
                .await
            }
        }
    }
    pub async fn speed_all_connected(&self) -> Result<usize, PublicError> {
        match self {
            Self::Embedded(a) => a.speed_all_connected().await,
            Self::Remote(r) => {
                r.request(Method::POST, "/v1/tests/speed-all-connected", None)
                    .await
            }
        }
    }
    pub async fn runtime_flows(&self) -> Result<Vec<RuntimeFlowSummary>, PublicError> {
        match self {
            Self::Embedded(a) => a.runtime_flows().await,
            Self::Remote(r) => r.request(Method::GET, "/v1/runtime/flows", None).await,
        }
    }

    pub async fn service_status(&self) -> Result<ServiceSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.service_status().await,
            Self::Remote(r) => r.request(Method::GET, "/v1/service", None).await,
        }
    }
    pub async fn service_action(
        &self,
        action: ServiceAction,
    ) -> Result<ServiceSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.service_action(action).await,
            Self::Remote(r) => {
                r.request(Method::POST, "/v1/service/action", Some(value(&action)?))
                    .await
            }
        }
    }

    pub async fn diagnostics(&self) -> Result<DiagnosticsSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => Ok(a.diagnostics().await),
            Self::Remote(r) => r.request(Method::GET, "/v1/doctor/summary", None).await,
        }
    }

    /// Every zapret strategy in every group, with the active one marked.
    ///
    /// An empty catalog is the state a fresh install is in, not an error — the TUI renders it as an
    /// empty strategy list, which is what keeps "nothing is installed" distinguishable from "the
    /// subsystem is broken".
    pub async fn zapret_catalog(&self) -> Result<neko_control::ZapretCatalog, PublicError> {
        match self {
            Self::Embedded(a) => a.zapret_catalog().await,
            Self::Remote(r) => {
                r.request(Method::GET, crate::wire::ZAPRET_CATALOG_PATH, None)
                    .await
            }
        }
    }

    /// The raw-tier engine's own reported state.
    pub async fn zapret_engine(&self) -> Result<ZapretEngineSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.zapret_engine().await,
            Self::Remote(r) => {
                r.request(Method::GET, crate::wire::ZAPRET_ENGINE_PATH, None)
                    .await
            }
        }
    }

    /// Bring one strategy up, replacing whatever was active.
    ///
    /// One call rather than a stop followed by a start, so switching strategies has no window in
    /// which the machine is unprotected.
    pub async fn zapret_enable(
        &self,
        selector: &str,
    ) -> Result<neko_control::ZapretEnableOutcome, PublicError> {
        self.zapret_enable_at(selector, None).await
    }

    /// [`Self::zapret_enable`], with the exit published on `port` rather than on the first free one.
    ///
    /// `None` is not "no port" but "you choose": the two are different requests, and the pinned one
    /// exists because the TUI's `shift+<n>` names a slot rather than accepting whatever is free.
    pub async fn zapret_enable_at(
        &self,
        selector: &str,
        port: Option<u16>,
    ) -> Result<neko_control::ZapretEnableOutcome, PublicError> {
        match self {
            Self::Embedded(a) => a.zapret_enable_at(selector, port).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::ZAPRET_ENABLE_PATH,
                    Some(serde_json::json!({ "selector": selector, "port": port })),
                )
                .await
            }
        }
    }

    /// Enable the raw tier without choosing a strategy, after verifying its placement can serve.
    ///
    /// This is what "zapret mode" means under the container placement: the tier is on and no strategy
    /// is steering until one is started. Refuses when the container tier cannot serve, because a lit
    /// control whose placement is missing is worse than a refusal that names the missing piece.
    pub async fn zapret_arm(&self) -> Result<neko_control::ZapretArmOutcome, PublicError> {
        match self {
            Self::Embedded(a) => a.zapret_arm().await,
            Self::Remote(r) => {
                r.request(Method::POST, crate::wire::ZAPRET_ARM_PATH, None)
                    .await
            }
        }
    }

    /// The container exits, and whether this machine could start one.
    ///
    /// An empty list is a legitimate answer and not an error — it is the state of a machine that has
    /// never used the raw tier, and [`neko_control::ZapretExitStatus::guidance`] says what to install
    /// when the machine also cannot start one.
    pub async fn zapret_exits(&self) -> Result<neko_control::ZapretExitStatus, PublicError> {
        match self {
            Self::Embedded(a) => a.zapret_exits().await,
            Self::Remote(r) => {
                r.request(Method::GET, crate::wire::ZAPRET_EXIT_PATH, None)
                    .await
            }
        }
    }

    /// Stop the exits `target` names, and report which containers went.
    ///
    /// Separate from [`Self::zapret_disable`] on purpose: several exits can run at once, one per AUX
    /// channel, so turning one strategy off must not turn the others off with it.
    pub async fn zapret_exit_down(
        &self,
        target: &neko_control::ZapretExitTarget,
    ) -> Result<Vec<String>, PublicError> {
        match self {
            Self::Embedded(a) => a.zapret_exit_down(target).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::ZAPRET_EXIT_DOWN_PATH,
                    Some(serde_json::json!({ "target": target })),
                )
                .await
            }
        }
    }

    /// Turn an exit's LAN sharing on or off.
    ///
    /// Answers with the re-created exit, so a caller can read back the direction it now has without a
    /// second list call. Refuses when no exit runs the strategy — `shift+-` shares a running channel,
    /// it does not create one.
    pub async fn zapret_exit_lan(
        &self,
        selector: &str,
        lan: bool,
    ) -> Result<neko_control::ZapretExit, PublicError> {
        match self {
            Self::Embedded(a) => a.zapret_exit_lan(selector, lan).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::ZAPRET_EXIT_LAN_PATH,
                    Some(serde_json::json!({ "selector": selector, "lan": lan })),
                )
                .await
            }
        }
    }

    /// Take the raw tier down. Succeeds when nothing was running.
    pub async fn zapret_disable(&self) -> Result<ZapretEngineSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.zapret_disable().await,
            Self::Remote(r) => {
                r.request(Method::POST, crate::wire::ZAPRET_DISABLE_PATH, None)
                    .await
            }
        }
    }

    /// Start a connectivity sweep over the catalog, from `strategy` down to the last row.
    ///
    /// `strategy` is an id, not a name, because the catalog can legitimately hold two strategies
    /// with the same name and a sweep addressed by name would stop on the ambiguity partway through.
    /// `None` starts at the top.
    ///
    /// Returns as soon as the sweep is under way: it walks one strategy at a time, and each step
    /// restarts the engine, so the result arrives as a stream of `Event::ZapretStrategyChanged`
    /// patches plus `Event::OperationProgress`, ending in `Event::OperationFinished`. Cancel it
    /// through `cancel_operation` with the returned id, like any other test.
    pub async fn start_zapret_test_from(
        &self,
        strategy: Option<ZapretStrategyId>,
    ) -> Result<OperationSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.start_zapret_test_from(strategy).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::ZAPRET_TEST_PATH,
                    Some(serde_json::json!({ "strategy": strategy })),
                )
                .await
            }
        }
    }

    pub async fn events(&self) -> Result<EventStream, PublicError> {
        let (tx, rx) = mpsc::channel(512);
        match self {
            Self::Embedded(app) => {
                let mut sub = app.events().subscribe().await.receiver;
                tokio::spawn(async move {
                    while let Ok(env) = sub.recv().await {
                        if tx.send(env).await.is_err() {
                            break;
                        }
                    }
                });
            }
            Self::Remote(remote) => {
                let remote = remote.clone();
                tokio::spawn(async move {
                    let mut last_event_id: Option<String> = None;
                    let mut current_instance: Option<String> = None;
                    loop {
                        let mut req = remote
                            .http
                            .get(format!("{}/v1/events", remote.base))
                            .bearer_auth(&remote.token);
                        if let Some(id) = last_event_id.as_deref() {
                            req = req.header(
                                reqwest::header::HeaderName::from_static("last-event-id"),
                                id,
                            );
                        }
                        let res = match req.send().await {
                            Ok(res) if res.status().is_success() => res,
                            _ => {
                                tokio::time::sleep(Duration::from_millis(500)).await;
                                continue;
                            }
                        };
                        let mut stream = res.bytes_stream();
                        let mut buffer = String::new();
                        while let Some(chunk) = stream.next().await {
                            let chunk = match chunk {
                                Ok(value) => value,
                                Err(_) => break,
                            };
                            buffer.push_str(&String::from_utf8_lossy(&chunk));
                            while let Some(pos) = buffer.find("\n\n") {
                                let frame = buffer[..pos].to_string();
                                buffer.drain(..pos + 2);
                                for line in frame.lines() {
                                    if let Some(data) = line
                                        .strip_prefix("data: ")
                                        .or_else(|| line.strip_prefix("data:"))
                                        && let Ok(env) =
                                            serde_json::from_str::<EventEnvelope>(data.trim())
                                    {
                                        let instance = env.instance_id.to_string();
                                        if current_instance
                                            .as_ref()
                                            .is_some_and(|known| known != &instance)
                                        {
                                            let resync = EventEnvelope {
                                                instance_id: env.instance_id,
                                                seq: env.seq,
                                                at_ms: env.at_ms,
                                                event: Event::ResyncRequired {
                                                    reason: "backend instance changed".into(),
                                                },
                                            };
                                            if tx.send(resync).await.is_err() {
                                                return;
                                            }
                                        }
                                        current_instance = Some(instance.clone());
                                        last_event_id = Some(format!("{instance}:{}", env.seq));
                                        if tx.send(env).await.is_err() {
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                        if tx.is_closed() {
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                });
            }
        }
        Ok(EventStream { rx })
    }
}

fn value<T: Serialize>(value: &T) -> Result<serde_json::Value, PublicError> {
    serde_json::to_value(value).map_err(|e| {
        PublicError::new(
            neko_domain::ErrorCode::Internal,
            "request serialization failed",
        )
        .detail(e.to_string())
    })
}
fn net(e: reqwest::Error) -> PublicError {
    PublicError::new(neko_domain::ErrorCode::Timeout, "daemon request failed")
        .detail(e.to_string())
        .retryable(true)
}
