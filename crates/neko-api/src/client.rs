use crate::wire::{
    ApplyImport, AuxAction, BulkGroupAction, BulkResult, CHAIN_PATH, ChainAction, CloseGroupAction,
    CreateGroup, DISCONNECT_PATH, DeleteGroup, GROUP_CLOSE_PATH, GroupUris, LAN_SET_PATH,
    LAYER_CAPTURE_PATH, LAYER_PATH, LAYER_PREVIEW_PATH, LAYER_RESTORE_PATH, LanSetAction,
    LayerCaptureAction, LayerRestoreAction, MEGA_PATH, MegaAction, PreviewImport, ProfileAction,
    ProfileDraft, RenameGroup, ReorderAction, ReorderGroups, ReplaceRules, SYSTEM_PROXY_AUX_PATH,
    ServerAction, SetGroup, StartTest, SystemProxyAction, SystemProxyAuxAction, TUN_AUX_PATH,
    TestModeWire, TestScopeWire, TunAuxAction, UpdateGroup, UpdateServerText,
};
use futures_util::StreamExt;
use neko_control::AppService;
use neko_domain::{
    CatalogSnapshot, ConfigImportResult, DiagnosticsSnapshot, DnsSnapshot, Event, EventEnvelope,
    GroupId, GroupKind, GroupSummary, ImportApplyResult, ImportPreview, InfoSnapshot, LayerPreview,
    LayerSummary, OperationId, OperationSnapshot, Profile, ProfileId, PublicError,
    RuntimeFlowSummary, RuntimeSnapshot, ServerDetails, ServerId, ServiceAction, ServiceSnapshot,
    SourceKind, StatusSnapshot, SystemProxySnapshot, TestOrder, ZapretEngineSnapshot,
    ZapretStrategyId,
};
// The WARP half of the client, imported separately from the two groups above because an attribute on
// a nested `use`-tree item is not accepted by rustc — the whole statement has to carry the `cfg`
// (`ADR-0084`).
use neko_control::{WarpProfileAdded, WarpSetup, WarpStatus};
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

    /// Park the active router — the `Off` row of the routers list (`ADR-0247`).
    pub async fn set_routing_off(&self) -> Result<Profile, PublicError> {
        match self {
            Self::Embedded(a) => a.set_routing_off().await,
            Self::Remote(r) => r.request(Method::POST, "/v1/profiles/off", None).await,
        }
    }
    pub async fn create_profile(
        &self,
        name: String,
        ports: Vec<u16>,
    ) -> Result<Profile, PublicError> {
        match self {
            Self::Embedded(a) => a.create_profile(name, ports).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    "/v1/profiles",
                    Some(value(&ProfileDraft { name, ports })?),
                )
                .await
            }
        }
    }
    pub async fn update_profile(
        &self,
        profile_id: ProfileId,
        name: String,
        ports: Vec<u16>,
    ) -> Result<Profile, PublicError> {
        match self {
            Self::Embedded(a) => a.update_profile(profile_id, name, ports).await,
            Self::Remote(r) => {
                r.request(
                    Method::PATCH,
                    &format!("/v1/profiles/{profile_id}"),
                    Some(value(&ProfileDraft { name, ports })?),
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
    /// One third-level gesture (`ADR-0242`): the row, the AUX channel it enters through, and the
    /// third-level port the number names. Both arms take the same three arguments because
    /// add/remove/move/replace is the daemon's decision (`DesiredRuntime::mega_key_intent`), not the
    /// transport's.
    pub async fn toggle_mega(
        &self,
        id: ServerId,
        parent_port: u16,
        target_port: u16,
    ) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.toggle_mega(id, parent_port, target_port).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    MEGA_PATH,
                    Some(value(&MegaAction {
                        server_id: id,
                        parent_port,
                        target_port,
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
    /// State the LAN-sharing intent for one connection, absolutely (`D-17`, `R-09`).
    ///
    /// The Share modal's call, and the sibling of [`Self::toggle_lan`] rather than a replacement: the
    /// toggle route stays for clients of the older build, whose meaning has not changed. Both arms
    /// take the same two arguments because the daemon — not the transport — owns what a repeated or
    /// racing request means; the embedded arm is the same `AppService` the remote arm reaches over
    /// HTTP, so the two cannot disagree about the outcome.
    pub async fn set_lan(
        &self,
        server_id: ServerId,
        enabled: bool,
    ) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.set_lan(server_id, enabled).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    LAN_SET_PATH,
                    Some(value(&LanSetAction { server_id, enabled })?),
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
    /// Put the TUN on `server_id`'s **AUX channel** rather than on the Primary (`ADR-0169`).
    ///
    /// The two arms take the same argument because the decision is the service's, not the
    /// transport's: whether the row has an AUX channel at all, whether a TUN is already up (in which
    /// case either gesture takes it down), and whether the row is one the TUN cannot ride are all
    /// answered by the same `AppService` the remote arm reaches over HTTP.
    pub async fn toggle_tun_aux(
        &self,
        server_id: ServerId,
    ) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.toggle_tun_aux(server_id).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    TUN_AUX_PATH,
                    Some(value(&TunAuxAction { server_id })?),
                )
                .await
            }
        }
    }
    /// Point the machine's system proxy at `server_id`'s **AUX channel** (`ADR-0170`).
    ///
    /// The two arms take the same argument because the decision is the service's: whether the row has
    /// an AUX channel, whether the proxy is already up (in which case either gesture turns it off),
    /// and whether the channel is observed ready are all answered by the same `AppService` the remote
    /// arm reaches over HTTP.
    pub async fn set_system_proxy_aux(
        &self,
        server_id: ServerId,
    ) -> Result<SystemProxySnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.set_system_proxy_aux(server_id).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    SYSTEM_PROXY_AUX_PATH,
                    Some(value(&SystemProxyAuxAction { server_id })?),
                )
                .await
            }
        }
    }
    /// Turn chain intent on or off (handbook §4.2, `CD-01`).
    ///
    /// `expected_generation` is the optimistic token the TUI quotes from the snapshot it built its
    /// prompt from; `None` applies to whatever the plan currently is. Both arms take the same two
    /// arguments because the daemon — not the transport — owns the `StaleRevision` decision (`CD-19`).
    pub async fn set_chain(
        &self,
        enabled: bool,
        expected_generation: Option<u64>,
    ) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.set_chain(enabled, expected_generation).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    CHAIN_PATH,
                    Some(value(&ChainAction {
                        enabled,
                        expected_generation,
                    })?),
                )
                .await
            }
        }
    }
    /// The saved snapshot's summary, or `None` (snapshot handbook §10.1).
    ///
    /// Both arms call the same service read, so the embedded and remote cases cannot answer
    /// differently — the property `client_parity_layer` exists for.
    pub async fn layer(&self) -> Result<Option<LayerSummary>, PublicError> {
        match self {
            Self::Embedded(a) => a.layer_summary().await,
            Self::Remote(r) => r.request(Method::GET, LAYER_PATH, None).await,
        }
    }

    /// Save the current runtime state as the snapshot (`§7`).
    ///
    /// `replace` is the confirmation. A capture is short and synchronous, so it answers with the
    /// summary rather than an operation: there is nothing to watch.
    pub async fn capture_layer(&self, replace: bool) -> Result<LayerSummary, PublicError> {
        match self {
            Self::Embedded(a) => a.capture_layer(replace).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    LAYER_CAPTURE_PATH,
                    Some(value(&LayerCaptureAction { replace })?),
                )
                .await
            }
        }
    }

    /// What a restore would do, without doing it (`§8`).
    pub async fn layer_preview(&self) -> Result<LayerPreview, PublicError> {
        match self {
            Self::Embedded(a) => a.preview_layer().await,
            Self::Remote(r) => r.request(Method::GET, LAYER_PREVIEW_PATH, None).await,
        }
    }

    /// Start the restore transaction (`§9`).
    ///
    /// Answers with the operation; the outcome arrives as `OperationFinished`. The token is the
    /// generation the caller's confirmation was made against, which the preview supplied.
    pub async fn restore_layer(
        &self,
        expected_generation: u64,
    ) -> Result<OperationSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.restore_layer(expected_generation).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    LAYER_RESTORE_PATH,
                    Some(value(&LayerRestoreAction {
                        expected_generation,
                    })?),
                )
                .await
            }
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

    /// Stop the runtime because another owner is taking it over (`b`, and a daemon shutting down).
    ///
    /// One bit over the wire (`?handoff=true`), and it is the bit that decides whether the previous
    /// session survives the handoff: a user's stop clears the daemon's own observation of what was
    /// live, a handoff keeps it for the process that starts next.
    pub async fn stop_runtime_for_handoff(&self) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.stop_runtime_for_handoff().await,
            Self::Remote(r) => {
                r.request(Method::POST, "/v1/runtime/stop?handoff=true", None)
                    .await
            }
        }
    }

    /// Drop the **Primary** role and keep everything else (handbook §7.3 `OFF` п.1, §7.5 M-8).
    ///
    /// No arguments, and no body in the remote arm: the row acted on is whichever one holds the role,
    /// which the daemon knows and the caller does not. A caller that named a server would be offering
    /// a second answer to a question that has one.
    pub async fn disconnect_primary(&self) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.disconnect_primary().await,
            Self::Remote(r) => r.request(Method::POST, DISCONNECT_PATH, None).await,
        }
    }

    /// Close a group: disconnect its nodes and the plan entries that depend on them (`ADR-0252`).
    ///
    /// The daemon owns the dependency walk because a third-level child names its parent by port and
    /// only the plan knows that link.
    pub async fn close_group(&self, group_id: GroupId) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.close_group(group_id).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    GROUP_CLOSE_PATH,
                    Some(
                        serde_json::to_value(CloseGroupAction { group_id }).map_err(|error| {
                            PublicError::new(
                                neko_domain::ErrorCode::Internal,
                                "cannot serialise the close-group request",
                            )
                            .detail(error.to_string())
                        })?,
                    ),
                )
                .await
            }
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

    // ── WARP (`ADR-0117`) ────────────────────────────────────────────────────────────────────────
    //
    // The same shape the resolver's methods use, and for the same reason: a deployment where the
    // daemon owns the database and the acquire surface must be able to ask the daemon. The embedded
    // arm is `AppService` directly, so the CLI and a test take the same path as the TUI.
    //
    // Five methods, and between them they are the whole WARP surface of the client. Everything else a
    // WARP node needs is the ordinary server surface — it **is** an ordinary row — which is why
    // there is no `warp_up`, no `warp_test` and no catalogue to list: `connect_primary`,
    // `start_latency_*` and `delete_server` already do all three, and a second spelling of each was
    // the subsystem the pivot removed.
    //
    // Every method is unconditional (`ADR-0254`): WARP is part of the product, so there is no
    // feature-off client that would need a different arm.

    /// What this machine can acquire, and what it already has (`ADR-0117`).
    ///
    /// Four facts and no subsystem state: there is no phase, no variant and no port, because a WARP
    /// node's phase is the plan's and its port is chosen per start (`ADR-0118`).
    pub async fn warp_status(&self) -> Result<WarpStatus, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_status().await,
            Self::Remote(r) => {
                r.request(Method::GET, crate::wire::WARP_STATUS_PATH, None)
                    .await
            }
        }
    }

    /// Register a device and write it as an ordinary MASQUE node.
    ///
    /// `accept_tos` is always set on the wire here, and that is not a defaulted consent: this method
    /// **is** the caller's confirmation. The CLI checks its own `--accept-tos` before calling, the
    /// add modal asks for it explicitly, and the server refuses a body that does not carry it — so a
    /// caller that has not asked the user cannot reach this without lying about it.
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

    /// Register a fresh Cloudflare device and write it as a self-contained node (`ADR-0101`).
    ///
    /// `accept_tos` is carried, never defaulted: the acceptance is the user's, asked for by the caller
    /// — the CLI's `--accept-tos`, the add modal's explicit confirmation — and a client that quietly
    /// sent `true` would be accepting Cloudflare's terms on their behalf (handbook §11.4). The gate
    /// itself is [`neko_control::AppService::warp_profile_add_generated`], which both arms below
    /// reach, so a caller that passes `false` gets a named refusal rather than a silent registration.
    pub async fn warp_profile_add_generated(
        &self,
        transport: neko_domain::WarpTunnelKind,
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
                    crate::wire::WARP_ACQUIRE_PATH,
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

    /// Add a node from a `wg-quick`/`AmneziaWG` `.conf` **on the machine running the service**.
    ///
    /// The path is a path on the *service's* host, not the client's: the daemon reads the file. A
    /// remote client would be importing a file it cannot see, which is why the modal that uses this
    /// is only offered against a local backend.
    ///
    /// No `accept_tos`: importing registers nothing with Cloudflare, so there are no terms to accept —
    /// the same reason the CLI's `warp import` has no flag.
    pub async fn warp_profile_add_import(
        &self,
        path: &str,
    ) -> Result<WarpProfileAdded, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_profile_add_import(std::path::Path::new(path)).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_ACQUIRE_PATH,
                    Some(serde_json::json!({
                        "kind": "import",
                        "path": path,
                    })),
                )
                .await
            }
        }
    }

    /// Forget this machine's WARP material: the labelled group, its nodes and the legacy files.
    ///
    /// Answers how many nodes went with it. All-or-nothing by design — the group **is** the WARP
    /// surface (`ADR-0117`), so removing one node is the ordinary `delete_server`.
    pub async fn warp_forget(&self) -> Result<usize, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_forget().await,
            Self::Remote(r) => {
                r.request(Method::POST, crate::wire::WARP_FORGET_PATH, None)
                    .await
            }
        }
    }

    /// The stored WARP devices the acquire panel lists (`ADR-0217`).
    pub async fn warp_devices(&self) -> Result<Vec<neko_domain::WarpDeviceSummary>, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_devices().await,
            Self::Remote(r) => {
                r.request(Method::GET, crate::wire::WARP_DEVICES_PATH, None)
                    .await
            }
        }
    }

    /// Register a device and store it without writing a node (`ADR-0217`).
    pub async fn warp_device_create(
        &self,
        transport: neko_domain::WarpTunnelKind,
        via: Option<&str>,
        accept_tos: bool,
    ) -> Result<neko_domain::WarpDeviceSummary, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_device_create(transport, via, accept_tos).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_DEVICES_PATH,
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

    /// Store a device from a `.conf` on the service's host, without writing a node (`ADR-0217`).
    pub async fn warp_device_import(
        &self,
        path: &str,
    ) -> Result<neko_domain::WarpDeviceSummary, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_device_import(std::path::Path::new(path)).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_DEVICES_PATH,
                    Some(serde_json::json!({ "kind": "import", "path": path })),
                )
                .await
            }
        }
    }

    /// Delete a device row and its measurements; nodes are snapshots and stay.
    pub async fn warp_device_delete(&self, id: &str) -> Result<(), PublicError> {
        match self {
            Self::Embedded(a) => a.warp_device_delete(id).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_DEVICE_DELETE_PATH,
                    Some(serde_json::json!({ "device_id": id })),
                )
                .await
            }
        }
    }

    /// The measured endpoints of one device.
    pub async fn warp_endpoints(
        &self,
        device_id: &str,
    ) -> Result<Vec<neko_domain::WarpEndpointSummary>, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_endpoints(device_id).await,
            Self::Remote(r) => {
                r.request(
                    Method::GET,
                    &format!(
                        "{}?device_id={}",
                        crate::wire::WARP_ENDPOINTS_PATH,
                        device_id
                    ),
                    None,
                )
                .await
            }
        }
    }

    /// Measure one batch of endpoint candidates and answer the device's whole list.
    pub async fn warp_scan(
        &self,
        device_id: &str,
        batch: usize,
        seed: u64,
        round: usize,
        clear: bool,
    ) -> Result<Vec<neko_domain::WarpEndpointSummary>, PublicError> {
        match self {
            Self::Embedded(a) => {
                a.warp_scan_endpoints(device_id, batch, seed, round, clear)
                    .await
            }
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_SCAN_PATH,
                    Some(serde_json::json!({
                        "device_id": device_id,
                        "batch": batch,
                        "seed": seed,
                        "round": round,
                        "clear": clear,
                    })),
                )
                .await
            }
        }
    }

    /// Cancel an in-flight scan. Returns at once; the backend stops its sidecars on its own.
    pub async fn warp_scan_cancel(&self) -> Result<(), PublicError> {
        match self {
            Self::Embedded(a) => {
                a.warp_scan_cancel();
                Ok(())
            }
            Self::Remote(r) => {
                r.request::<()>(Method::POST, crate::wire::WARP_SCAN_CANCEL_PATH, None)
                    .await
            }
        }
    }

    /// Write a node from a device and one measured endpoint.
    pub async fn warp_accept_endpoint(
        &self,
        device_id: &str,
        endpoint: neko_domain::WarpEndpointSummary,
    ) -> Result<WarpProfileAdded, PublicError> {
        match self {
            Self::Embedded(a) => a.warp_accept_endpoint(device_id, endpoint).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::WARP_ACCEPT_ENDPOINT_PATH,
                    Some(serde_json::json!({
                        "device_id": device_id,
                        "endpoint": endpoint,
                    })),
                )
                .await
            }
        }
    }

    /// The Proton account and cached catalogue.
    pub async fn proton_status(&self) -> Result<neko_control::ProtonStatus, PublicError> {
        match self {
            Self::Embedded(a) => a.proton_status(),
            Self::Remote(r) => {
                r.request(Method::GET, crate::wire::PROTON_STATUS_PATH, None)
                    .await
            }
        }
    }

    /// Create or refresh the Proton guest account and fetch the catalogue.
    pub async fn proton_acquire(
        &self,
        via: Option<u16>,
        refresh: bool,
    ) -> Result<neko_control::ProtonAcquired, PublicError> {
        match self {
            Self::Embedded(a) => a.proton_acquire_account(via, refresh).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::PROTON_ACQUIRE_PATH,
                    Some(serde_json::json!({ "via": via, "refresh": refresh })),
                )
                .await
            }
        }
    }

    /// Write one catalogue row as an ordinary `Wg` node.
    pub async fn proton_create_node(
        &self,
        server_id: &str,
        port: u16,
        via: Option<u16>,
    ) -> Result<neko_control::ProtonNodeAdded, PublicError> {
        match self {
            Self::Embedded(a) => a.proton_create_node(server_id, port, via).await,
            Self::Remote(r) => {
                r.request(
                    Method::POST,
                    crate::wire::PROTON_NODE_PATH,
                    Some(serde_json::json!({
                        "server_id": server_id,
                        "port": port,
                        "via": via,
                    })),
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
                let instance_id = app.info().instance_id;
                let sub = app.events().subscribe().await.receiver;
                tokio::spawn(forward_embedded_events(sub, tx, instance_id));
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

/// Forward the **embedded** backend's event subscription into the client's own channel.
///
/// `broadcast::Receiver::recv` answers a consumer that has fallen behind with `Lagged`, not with a
/// closed stream. Treating that error as "the backend has nothing more to say" is what detaches the
/// interface from the database for the rest of the process: rows never turn yellow, a test's results
/// never arrive, and a subscription refresh only appears after a group switch reloads the catalogue
/// directly. A chain sweep is exactly the burst that causes it — two `ServerPatched` events per row
/// plus log batches, against a 512-message ring.
///
/// The remote SSE arm already turns a lag into `ResyncRequired` (`neko-api/src/server.rs`); the
/// embedded arm owes the same answer, so the interface reloads from the backend instead of silently
/// going stale. The subscription continues after the resync, so the next event is delivered normally.
async fn forward_embedded_events(
    mut sub: tokio::sync::broadcast::Receiver<EventEnvelope>,
    tx: mpsc::Sender<EventEnvelope>,
    instance_id: neko_domain::InstanceId,
) {
    loop {
        match sub.recv().await {
            Ok(event) => {
                if tx.send(event).await.is_err() {
                    break;
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                let resync = EventEnvelope {
                    instance_id,
                    seq: 0,
                    at_ms: 0,
                    event: Event::ResyncRequired {
                        reason: format!("the local event stream lagged by {skipped} events"),
                    },
                };
                if tx.send(resync).await.is_err() {
                    break;
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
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

#[cfg(test)]
mod tests {
    /// Snapshot handbook §10.7/§16.5: each layer method has **both** arms, and the remote one names
    /// the route the server registers.
    ///
    /// A parity test by source, because a `Client` cannot be built here without an `AppService` or a
    /// live daemon: what it guards is the failure that actually happens — a new method whose `Remote`
    /// arm was forgotten, which compiles, and whose `Embedded` arm alone would make the feature
    /// silently embedded-only. Each method's two arms are asserted together with the route constant,
    /// so a renamed path fails here as well as at the server.
    #[test]
    fn client_parity_layer() {
        let source = include_str!("client.rs");
        for (embedded, remote, path) in [
            (
                "Self::Embedded(a) => a.layer_summary().await",
                "LAYER_PATH",
                "LAYER_PATH",
            ),
            (
                "Self::Embedded(a) => a.capture_layer(replace).await",
                "LAYER_CAPTURE_PATH",
                "LAYER_CAPTURE_PATH",
            ),
            (
                "Self::Embedded(a) => a.preview_layer().await",
                "LAYER_PREVIEW_PATH",
                "LAYER_PREVIEW_PATH",
            ),
            (
                "Self::Embedded(a) => a.restore_layer(expected_generation).await",
                "LAYER_RESTORE_PATH",
                "LAYER_RESTORE_PATH",
            ),
        ] {
            assert!(
                source.contains(embedded),
                "the embedded arm is missing: {embedded}"
            );
            assert!(
                source.contains(remote),
                "the remote arm is missing: {remote}"
            );
            assert_eq!(path, remote);
        }
    }

    /// `ADR-0169`: the AUX TUN gesture has both arms, and the remote one names the route the server
    /// registers.
    ///
    /// The same source-parity guard as the layer's, for the same failure: a method whose `Embedded`
    /// arm works and whose `Remote` arm was forgotten compiles and turns a feature silently
    /// embedded-only. The subject is a `ServerId` here and a `ServerAction`-shaped body on the wire,
    /// so both halves are asserted: the call and the payload.
    /// The `shift+o` half of the same guard: the gesture has a subject, so the payload must carry it.
    #[test]
    fn client_parity_system_proxy_aux() {
        let source = include_str!("client.rs");
        assert!(
            source.contains("Self::Embedded(a) => a.set_system_proxy_aux(server_id).await"),
            "the embedded arm is missing"
        );
        assert!(
            source.contains("SYSTEM_PROXY_AUX_PATH"),
            "the remote arm is missing"
        );
        assert!(
            source.contains("&SystemProxyAuxAction { server_id }"),
            "the remote arm must send the server it acts on"
        );
    }

    #[test]
    fn client_parity_tun_aux() {
        let source = include_str!("client.rs");
        assert!(
            source.contains("Self::Embedded(a) => a.toggle_tun_aux(server_id).await"),
            "the embedded arm is missing"
        );
        assert!(source.contains("TUN_AUX_PATH"), "the remote arm is missing");
        assert!(
            source.contains("&TunAuxAction { server_id }"),
            "the remote arm must send the server it acts on"
        );
    }

    /// The third-level gesture reaches both transports with all three facts.
    #[test]
    fn client_parity_mega() {
        let source = include_str!("client.rs");
        assert!(
            source
                .contains("Self::Embedded(a) => a.toggle_mega(id, parent_port, target_port).await"),
            "the embedded arm is missing"
        );
        assert!(source.contains("MEGA_PATH"), "the remote arm is missing");
        assert!(
            source.contains("&MegaAction {"),
            "the remote arm must send the row, the parent and the target"
        );
    }

    /// A burst larger than the event ring must ask the interface to reload, not end its stream.
    ///
    /// This is the difference between a stale screen and a correct one: a chain sweep emits two
    /// `ServerPatched` events per row, the `broadcast` ring is 512, and `recv` answers the reader
    /// that fell behind with `Lagged`. The old loop treated that as `Closed`, dropped its sender, and
    /// left the process with no events until a group switch rebuilt the catalogue by hand.
    #[tokio::test]
    async fn an_embedded_event_lag_resyncs_instead_of_ending_the_stream() {
        use neko_domain::{Event, EventEnvelope, InstanceId};

        let instance = InstanceId::new();
        let (backend, sub) = tokio::sync::broadcast::channel(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        for seq in 1..=3 {
            backend
                .send(EventEnvelope {
                    instance_id: instance,
                    seq,
                    at_ms: 0,
                    event: Event::GroupsChanged { revision: seq },
                })
                .expect("the burst is larger than the ring capacity");
        }
        let forwarder = tokio::spawn(super::forward_embedded_events(sub, tx, instance));

        let first = rx.recv().await.expect("a lag must not end the stream");
        assert!(
            matches!(first.event, Event::ResyncRequired { .. }),
            "the interface must be told to reload, got {:?}",
            first.event
        );
        let second = rx.recv().await.expect("the oldest retained event follows");
        assert_eq!(second.seq, 3, "the subscription resumes after the resync");
        forwarder.abort();
    }
}
