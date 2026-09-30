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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequiredBackend {
    #[default]
    SingBox,
    Xray,
}

impl fmt::Display for RequiredBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SingBox => "sing-box",
            Self::Xray => "xray",
        })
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
    #[serde(default)]
    pub required_backend: RequiredBackend,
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
    /// Project X's XHTTP transport (formerly `splithttp`). Stock sing-box has no equivalent, so a
    /// server carrying this transport is classified onto the auxiliary Xray backend.
    Xhttp {
        path: String,
        host: Option<String>,
        mode: XhttpMode,
    },
}

/// XHTTP transfer mode. Serialized with the exact kebab-case spelling Xray uses on the wire so the
/// canonical model and the rendered config cannot drift apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum XhttpMode {
    #[default]
    Auto,
    PacketUp,
    StreamUp,
    StreamOne,
}

impl XhttpMode {
    /// The wire spelling accepted by Xray's `xhttpSettings.mode`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::PacketUp => "packet-up",
            Self::StreamUp => "stream-up",
            Self::StreamOne => "stream-one",
        }
    }

    /// Parse a share-link / config spelling. `splithttp` sources predate the rename and never
    /// carried a mode, so an empty or unknown value falls back to the documented default.
    #[must_use]
    pub fn parse(value: Option<&str>) -> Option<Self> {
        let value = value?.trim().to_ascii_lowercase();
        match value.as_str() {
            "auto" => Some(Self::Auto),
            "packet-up" | "packet_up" | "packetup" => Some(Self::PacketUp),
            "stream-up" | "stream_up" | "streamup" => Some(Self::StreamUp),
            "stream-one" | "stream_one" | "streamone" => Some(Self::StreamOne),
            _ => None,
        }
    }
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
    /// A zapret-style DPI-bypass strategy (`zapret://` link or a winws `.bat` file) rather than a
    /// proxy node. The strategy pipeline is a separate track from the server importer (handbook
    /// §14.1), so this variant exists to let the shared detector classify the input and let the
    /// control layer route it — it never produces a `ServerDraft`.
    Zapret,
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

/// The SIP003 plugin name a share link used, translated to the name this product's runtime knows.
///
/// # Why a translation and not an allowlist
///
/// SIP003's plugin is named by its **executable**, and the ecosystem has two names for the same
/// executable. `obfs-local` is the binary shipped by the *simple-obfs* project, so share links
/// written by different clients say `obfs-local`, `simple-obfs` (the project) or `obfs` (Clash's
/// spelling). All three are one plugin, and sing-box's `plugin` field accepts `obfs-local`. Treating
/// the aliases as unknown made an ordinary server report
/// `sing-box • unsupported • shadowsocks_sip003_plugin`, which is a claim about the *runtime* that
/// was really a claim about the spelling.
///
/// # Why it lives here
///
/// Two crates have to agree on it: `neko-import`'s normalizer, which decides whether a server is
/// marked runtime-incompatible, and `neko-runtime`'s sing-box compiler, which refuses to emit a
/// plugin it cannot name. A second copy of the mapping is a second answer to the same question, and
/// the failure mode of the two drifting is a server the importer accepts and the compiler rejects —
/// or the reverse, which is worse because it is silent.
///
/// Returns `None` for a plugin this build genuinely cannot run. The caller keeps the original name in
/// that case, because the message it reports has to quote what the link said.
///
/// # Examples
///
/// ```
/// use neko_domain::canonical_sip003_plugin;
/// assert_eq!(canonical_sip003_plugin("simple-obfs"), Some("obfs-local"));
/// assert_eq!(canonical_sip003_plugin("Obfs-Local"), Some("obfs-local"));
/// assert_eq!(canonical_sip003_plugin("v2ray-plugin"), Some("v2ray-plugin"));
/// assert_eq!(canonical_sip003_plugin("kcptun"), None);
/// ```
#[must_use]
pub fn canonical_sip003_plugin(plugin: &str) -> Option<&'static str> {
    match plugin.trim().to_ascii_lowercase().as_str() {
        // One plugin, three spellings in the wild.
        "obfs-local" | "simple-obfs" | "obfs" => Some("obfs-local"),
        "v2ray-plugin" => Some("v2ray-plugin"),
        _ => None,
    }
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
    pub fn required_backend(&self) -> RequiredBackend {
        fn tls_requires_xray(tls: &TlsOptions) -> bool {
            if tls.mode == TlsMode::Disabled {
                return false;
            }
            let Some(fp) = tls.utls_fingerprint.as_deref() else {
                return false;
            };
            let fp = fp.trim().to_ascii_lowercase();
            fp == "unsafe" || fp == "randomizednoalpn" || fp.starts_with("hello")
        }

        // XHTTP is a Project X transport with no stock sing-box equivalent, so any protocol that
        // carries it must run through the auxiliary Xray sidecar (ADR-0015 decision 10).
        fn transport_requires_xray(transport: &Transport) -> bool {
            matches!(transport, Transport::Xhttp { .. })
        }

        if match self {
            Self::Vless(v) => {
                v.flow
                    .as_deref()
                    .is_some_and(|flow| flow.trim().eq_ignore_ascii_case("xtls-rprx-vision-udp443"))
                    || tls_requires_xray(&v.tls)
                    || transport_requires_xray(&v.transport)
            }
            Self::Vmess(v) => tls_requires_xray(&v.tls) || transport_requires_xray(&v.transport),
            Self::Shadowsocks(v) => matches!(
                v.method.trim().to_ascii_lowercase().as_str(),
                "chacha20-poly1305" | "xchacha20-poly1305"
            ),
            Self::Trojan(v) => tls_requires_xray(&v.tls) || transport_requires_xray(&v.transport),
            // Keep ordinary Hysteria2 on sing-box, matching the Go reference. Xray becomes
            // necessary for HY2 only when backend-specific canonical semantics (notably a valid
            // FinalMask) are preserved by the domain model. Routing every HY2 node through Xray
            // merely because Xray can speak the protocol would violate the auxiliary-fallback
            // boundary recorded in ADR-0015.
            //
            // Tuic and Socks share that answer: the current model preserves no Xray-only feature
            // for either, so they stay on sing-box for the same reason.
            Self::Hysteria2(_) | Self::Tuic(_) | Self::Socks(_) => false,
        } {
            RequiredBackend::Xray
        } else {
            RequiredBackend::SingBox
        }
    }

    #[must_use]
    pub fn source(&self) -> &SourceMeta {
        match self {
            Self::Vless(v) => &v.source,
            Self::Vmess(v) => &v.source,
            Self::Shadowsocks(v) => &v.source,
            Self::Trojan(v) => &v.source,
            Self::Hysteria2(v) => &v.source,
            Self::Tuic(v) => &v.source,
            Self::Socks(v) => &v.source,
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
    use super::{
        Endpoint, Hysteria2Spec, ImportFormat, RequiredBackend, SecretString, ServerSpec,
        ShadowsocksSpec, SourceKind, SourceMeta, TestStatus, TlsMode, TlsOptions, Transport,
        VlessSpec, VmessSpec, XhttpMode,
    };

    #[test]
    fn reachable_is_a_first_class_non_destructive_status() {
        assert!(!TestStatus::Reachable.is_definitively_unavailable());
        assert!(!TestStatus::Error.is_definitively_unavailable());
        assert!(TestStatus::Unavailable.is_definitively_unavailable());
    }

    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::Uri,
        }
    }

    #[test]
    fn xray_classifier_is_semantic_and_defaults_to_sing_box() {
        let ordinary = ServerSpec::Vless(VlessSpec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
            flow: Some("xtls-rprx-vision".into()),
            transport: Transport::Tcp,
            tls: TlsOptions {
                mode: TlsMode::Reality,
                ..TlsOptions::default()
            },
            packet_encoding: None,
            source: source(),
        });
        assert_eq!(ordinary.required_backend(), RequiredBackend::SingBox);

        let mut xray = ordinary.clone();
        let ServerSpec::Vless(vless) = &mut xray else {
            unreachable!()
        };
        vless.flow = Some("xtls-rprx-vision-udp443".into());
        assert_eq!(xray.required_backend(), RequiredBackend::Xray);

        // XHTTP has no stock sing-box equivalent, so it must classify onto the Xray sidecar even
        // with an otherwise ordinary TLS/flow configuration.
        let mut xhttp = ordinary.clone();
        let ServerSpec::Vless(vless) = &mut xhttp else {
            unreachable!()
        };
        vless.transport = Transport::Xhttp {
            path: "/assets/v1/sync".into(),
            host: None,
            mode: XhttpMode::Auto,
        };
        assert_eq!(xhttp.required_backend(), RequiredBackend::Xray);
        // The classifier keys off the transport, not off the protocol, so a VMess or Trojan node
        // carrying XHTTP is routed the same way.
        let vmess_xhttp = ServerSpec::Vmess(VmessSpec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            uuid: SecretString::new("00000000-0000-0000-0000-000000000002"),
            alter_id: 0,
            security: None,
            transport: Transport::Xhttp {
                path: "/".into(),
                host: Some("cdn.example.com".into()),
                mode: XhttpMode::StreamOne,
            },
            tls: TlsOptions {
                mode: TlsMode::Tls,
                ..TlsOptions::default()
            },
            source: source(),
        });
        assert_eq!(vmess_xhttp.required_backend(), RequiredBackend::Xray);

        let xray_ss = ServerSpec::Shadowsocks(ShadowsocksSpec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 8388,
            },
            method: "chacha20-poly1305".into(),
            password: SecretString::new("secret"),
            plugin: None,
            plugin_opts: None,
            source: source(),
        });
        assert_eq!(xray_ss.required_backend(), RequiredBackend::Xray);

        let plain_hy2 = ServerSpec::Hysteria2(Hysteria2Spec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            password: SecretString::new("secret"),
            tls: TlsOptions {
                mode: TlsMode::Tls,
                utls_fingerprint: Some("unsafe".into()),
                ..TlsOptions::default()
            },
            obfs: None,
            obfs_password: None,
            up_mbps: None,
            down_mbps: None,
            source: source(),
        });
        assert_eq!(plain_hy2.required_backend(), RequiredBackend::SingBox);
    }
}
