use crate::wire::*;
use futures_util::StreamExt;
use neko_control::AppService;
use neko_domain::{
    CatalogSnapshot, DiagnosticsSnapshot, EventEnvelope, GroupId, GroupKind, GroupSummary,
    ImportApplyResult, ImportPreview, InfoSnapshot, Profile, PublicError, RuntimeSnapshot,
    ServerDetails, ServerId, SourceKind, StatusSnapshot,
};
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
                Ok(e) => Err(e),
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
    pub async fn stop_runtime(&self) -> Result<RuntimeSnapshot, PublicError> {
        match self {
            Self::Embedded(a) => a.stop_runtime().await,
            Self::Remote(r) => r.request(Method::POST, "/v1/runtime/stop", None).await,
        }
    }
    pub async fn latency_current(&self) -> Result<(), PublicError> {
        match self {
            Self::Embedded(a) => a.latency_current().await,
            Self::Remote(r) => {
                r.unit(Method::POST, "/v1/tests/latency-current", None)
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
    pub async fn events(&self) -> Result<EventStream, PublicError> {
        let (tx, rx) = mpsc::channel(512);
        match self {
            Self::Embedded(a) => {
                let mut sub = a.events().subscribe().await.receiver;
                tokio::spawn(async move {
                    while let Ok(env) = sub.recv().await {
                        if tx.send(env).await.is_err() {
                            break;
                        }
                    }
                });
            }
            Self::Remote(r) => {
                let r = r.clone();
                tokio::spawn(async move {
                    let mut last_event_id: Option<String> = None;
                    loop {
                        let mut req = r
                            .http
                            .get(format!("{}/v1/events", r.base))
                            .bearer_auth(&r.token);
                        if let Some(id) = last_event_id.as_deref() {
                            req = req.header(
                                reqwest::header::HeaderName::from_static("last-event-id"),
                                id,
                            );
                        }
                        let res = match req.send().await {
                            Ok(res) if res.status().is_success() => res,
                            Ok(_) | Err(_) => {
                                tokio::time::sleep(Duration::from_millis(500)).await;
                                continue;
                            }
                        };
                        let mut stream = res.bytes_stream();
                        let mut buffer = String::new();
                        let mut disconnected = false;
                        while let Some(chunk) = stream.next().await {
                            let chunk = match chunk {
                                Ok(v) => v,
                                Err(_) => {
                                    disconnected = true;
                                    break;
                                }
                            };
                            buffer.push_str(&String::from_utf8_lossy(&chunk));
                            while let Some(pos) = buffer.find("\n\n") {
                                let frame = buffer[..pos].to_string();
                                buffer.drain(..pos + 2);
                                for line in frame.lines() {
                                    if let Some(data) = line
                                        .strip_prefix("data: ")
                                        .or_else(|| line.strip_prefix("data:"))
                                    {
                                        if let Ok(env) =
                                            serde_json::from_str::<EventEnvelope>(data.trim())
                                        {
                                            last_event_id =
                                                Some(format!("{}:{}", env.instance_id, env.seq));
                                            if tx.send(env).await.is_err() {
                                                return;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if !disconnected && tx.is_closed() {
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
fn value<T: Serialize>(v: &T) -> Result<serde_json::Value, PublicError> {
    serde_json::to_value(v).map_err(|e| {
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
