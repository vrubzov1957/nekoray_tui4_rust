use crate::{GroupId, ServerId};
use serde::{Deserialize, Serialize};
use std::{fmt, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolKind {
    Vless,
    Vmess,
    Shadowsocks,
    Trojan,
    Hysteria2,
    Tuic,
    Socks,
}

impl fmt::Display for ProtocolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Vless => "VLESS",
            Self::Vmess => "VMESS",
            Self::Shadowsocks => "SS",
            Self::Trojan => "TROJAN",
            Self::Hysteria2 => "HY2",
            Self::Tuic => "TUIC",
            Self::Socks => "SOCKS",
        };
        f.write_str(label)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestStatus {
    Unknown,
    Running,
    Reachable,
    Available,
    Unavailable,
    Error,
}

impl TestStatus {
    /// True only when the strict test has positively established that the node is unavailable.
    /// Discovery-only failures and transient errors are deliberately not destructive evidence.
    #[must_use]
    pub const fn is_definitively_unavailable(self) -> bool {
        matches!(self, Self::Unavailable)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerSummary {
    pub id: ServerId,
    pub group_id: GroupId,
    pub protocol: ProtocolKind,
    pub address: Arc<str>,
    pub port: u16,
    pub name: Arc<str>,
    pub geo_country_code: Option<Arc<str>>,
    pub geo_city: Option<Arc<str>>,
    pub test_status: TestStatus,
    pub latency_ms: Option<u32>,
    pub speed_down_mbps: Option<f32>,
    pub speed_up_mbps: Option<f32>,
    pub traffic_up_total: u64,
    pub traffic_down_total: u64,
    pub sort_order: i64,
    pub search_key: Arc<str>,
    pub update_rev: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretString(String);

impl SecretString {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Transport {
    Tcp,
    WebSocket {
        path: String,
        host: Option<String>,
    },
    Grpc {
        service_name: String,
    },
    Http {
        path: Option<String>,
        host: Option<String>,
    },
    HttpUpgrade {
        path: String,
        host: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TlsMode {
    Disabled,
    Tls,
    Reality,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RealityOptions {
    pub public_key: String,
    pub short_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsOptions {
    pub mode: TlsMode,
    pub server_name: Option<String>,
    pub alpn: Vec<String>,
    pub allow_insecure: bool,
    pub utls_fingerprint: Option<String>,
    pub certificate_pin_sha256: Option<String>,
    pub reality: Option<RealityOptions>,
}

impl Default for TlsOptions {
    fn default() -> Self {
        Self {
            mode: TlsMode::Disabled,
            server_name: None,
            alpn: Vec::new(),
            allow_insecure: false,
            utls_fingerprint: None,
            certificate_pin_sha256: None,
            reality: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Manual,
    Clipboard,
    File,
    Url,
    Subscription,
    Migration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportFormat {
    Uri,
    Mixed,
    Base64,
    ClashYaml,
    SingBoxJson,
    XrayJson,
    Happ,
    Amnezia,
    NekoJson,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceMeta {
    pub source_kind: SourceKind,
    pub source_name: Option<String>,
    pub imported_at_ms: i64,
    pub original_format: ImportFormat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RuntimeCompatibility {
    Supported,
    Unsupported {
        reason_code: String,
        message: String,
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct VlessSpec {
    pub endpoint: Endpoint,
    pub uuid: SecretString,
    pub flow: Option<String>,
    pub transport: Transport,
    pub tls: TlsOptions,
    pub packet_encoding: Option<String>,
    pub source: SourceMeta,
}
impl fmt::Debug for VlessSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VlessSpec")
            .field("endpoint", &self.endpoint)
            .field("uuid", &self.uuid)
            .field("flow", &self.flow)
            .field("transport", &self.transport)
            .field("tls", &self.tls)
            .field("packet_encoding", &self.packet_encoding)
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct VmessSpec {
    pub endpoint: Endpoint,
    pub uuid: SecretString,
    pub alter_id: u32,
    pub security: Option<String>,
    pub transport: Transport,
    pub tls: TlsOptions,
    pub source: SourceMeta,
}
impl fmt::Debug for VmessSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VmessSpec")
            .field("endpoint", &self.endpoint)
            .field("uuid", &self.uuid)
            .field("alter_id", &self.alter_id)
            .field("security", &self.security)
            .field("transport", &self.transport)
            .field("tls", &self.tls)
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ShadowsocksSpec {
    pub endpoint: Endpoint,
    pub method: String,
    pub password: SecretString,
    pub plugin: Option<String>,
    pub plugin_opts: Option<String>,
    pub source: SourceMeta,
}
impl fmt::Debug for ShadowsocksSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShadowsocksSpec")
            .field("endpoint", &self.endpoint)
            .field("method", &self.method)
            .field("password", &self.password)
            .field("plugin", &self.plugin)
            .field("plugin_opts", &self.plugin_opts)
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TrojanSpec {
    pub endpoint: Endpoint,
    pub password: SecretString,
    pub transport: Transport,
    pub tls: TlsOptions,
    pub source: SourceMeta,
}
impl fmt::Debug for TrojanSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrojanSpec")
            .field("endpoint", &self.endpoint)
            .field("password", &self.password)
            .field("transport", &self.transport)
            .field("tls", &self.tls)
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Hysteria2Spec {
    pub endpoint: Endpoint,
    pub password: SecretString,
    pub tls: TlsOptions,
    pub obfs: Option<String>,
    pub obfs_password: Option<SecretString>,
    pub up_mbps: Option<u32>,
    pub down_mbps: Option<u32>,
    pub source: SourceMeta,
}
impl fmt::Debug for Hysteria2Spec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hysteria2Spec")
            .field("endpoint", &self.endpoint)
            .field("password", &self.password)
            .field("tls", &self.tls)
            .field("obfs", &self.obfs)
            .field("obfs_password", &self.obfs_password)
            .field("up_mbps", &self.up_mbps)
            .field("down_mbps", &self.down_mbps)
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TuicSpec {
    pub endpoint: Endpoint,
    pub uuid: SecretString,
    pub password: SecretString,
    pub tls: TlsOptions,
    pub congestion_control: Option<String>,
    pub udp_relay_mode: Option<String>,
    pub udp_over_stream: bool,
    pub source: SourceMeta,
}
impl fmt::Debug for TuicSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TuicSpec")
            .field("endpoint", &self.endpoint)
            .field("uuid", &self.uuid)
            .field("password", &self.password)
            .field("tls", &self.tls)
            .field("congestion_control", &self.congestion_control)
            .field("udp_relay_mode", &self.udp_relay_mode)
            .field("udp_over_stream", &self.udp_over_stream)
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocksVersion {
    V4,
    V4a,
    V5,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SocksSpec {
    pub endpoint: Endpoint,
    pub version: SocksVersion,
    pub username: Option<SecretString>,
    pub password: Option<SecretString>,
    pub source: SourceMeta,
}
impl fmt::Debug for SocksSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SocksSpec")
            .field("endpoint", &self.endpoint)
            .field("version", &self.version)
            .field("username", &self.username)
            .field("password", &self.password)
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "protocol", content = "spec", rename_all = "snake_case")]
pub enum ServerSpec {
    Vless(VlessSpec),
    Vmess(VmessSpec),
    Shadowsocks(ShadowsocksSpec),
    Trojan(TrojanSpec),
    Hysteria2(Hysteria2Spec),
    Tuic(TuicSpec),
    Socks(SocksSpec),
}

impl fmt::Debug for ServerSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vless(v) => v.fmt(f),
            Self::Vmess(v) => v.fmt(f),
            Self::Shadowsocks(v) => v.fmt(f),
            Self::Trojan(v) => v.fmt(f),
            Self::Hysteria2(v) => v.fmt(f),
            Self::Tuic(v) => v.fmt(f),
            Self::Socks(v) => v.fmt(f),
        }
    }
}

impl RuntimeCompatibility {
    #[must_use]
    pub const fn is_supported(&self) -> bool {
        matches!(self, Self::Supported)
    }
}

impl ServerSpec {
    #[must_use]
    pub const fn protocol(&self) -> ProtocolKind {
        match self {
            Self::Vless(_) => ProtocolKind::Vless,
            Self::Vmess(_) => ProtocolKind::Vmess,
            Self::Shadowsocks(_) => ProtocolKind::Shadowsocks,
            Self::Trojan(_) => ProtocolKind::Trojan,
            Self::Hysteria2(_) => ProtocolKind::Hysteria2,
            Self::Tuic(_) => ProtocolKind::Tuic,
            Self::Socks(_) => ProtocolKind::Socks,
        }
    }

    #[must_use]
    pub fn endpoint(&self) -> &Endpoint {
        match self {
            Self::Vless(v) => &v.endpoint,
            Self::Vmess(v) => &v.endpoint,
            Self::Shadowsocks(v) => &v.endpoint,
            Self::Trojan(v) => &v.endpoint,
            Self::Hysteria2(v) => &v.endpoint,
            Self::Tuic(v) => &v.endpoint,
            Self::Socks(v) => &v.endpoint,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerDraft {
    pub name: String,
    pub spec: ServerSpec,
    pub compatibility: RuntimeCompatibility,
    pub canonical_uri: Option<String>,
    pub dedupe_key: String,
}

#[cfg(test)]
mod test_status_tests {
    use super::TestStatus;

    #[test]
    fn reachable_is_a_first_class_non_destructive_status() {
        assert!(!TestStatus::Reachable.is_definitively_unavailable());
        assert!(!TestStatus::Error.is_definitively_unavailable());
        assert!(TestStatus::Unavailable.is_definitively_unavailable());
    }
}
