use crate::awg::AwgSpec;
use crate::event::ServerPatch;
use crate::warp_node::{MasqueWarpSpec, WgWarpSpec};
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
    /// Hysteria v1 (`hysteria://`), a different wire protocol from Hysteria2.
    ///
    /// Stock sing-box builds it (`type: "hysteria"`); the pinned Xray has Hysteria2 only through
    /// its `hysteria` outbound `version: 2`, and the two share no credential or obfuscation shape.
    Hysteria,
    Hysteria2,
    Tuic,
    Socks,
    /// A plain HTTP/HTTPS forward proxy (`http://`, `https://`), built by stock sing-box as
    /// `type: "http"`.
    ///
    /// This is a proxy, not a web URL. A cleartext `http://` node has no encryption layer and wears
    /// the `!` badge; `https://` is a TLS proxy.
    Http,
    /// `NaiveProxy` over HTTP/2 (or HTTP/3 when `quic` is set), built by the pinned sing-box.
    ///
    /// A first-class node kind rather than a variant of Trojan or HTTP: the credential shape and
    /// the transport are `NaiveProxy`'s own, and the pinned sing-box outbound is `type: "naive"`.
    Naive,
    /// `AnyTLS`, built by the pinned sing-box as `type: "anytls"`.
    ///
    /// `AnyTLS` is a TLS-only, multiplexed proxy whose share links put one password in the userinfo.
    /// It is not a Trojan variant even though both are "password over TLS": the wire protocol, the
    /// padding scheme and the UDP-over-TCP treatment are `AnyTLS`'s own.
    AnyTls,
    /// Cloudflare WARP over `WireGuard`, built by the `xray` sidecar (`ADR-0113`).
    ///
    /// A **node kind**, not a subsystem's private state: a node of this kind can live in any group,
    /// exactly as a `Vless` one can, and the group it happens to be in is not what makes it what it
    /// is. The protocol label is `WG`; the badge's `x` is the engine suffix every Xray-backed node
    /// gets, not part of the protocol name.
    ///
    /// `wgx` is the pre-iteration-88 serialized spelling; it is read as an alias so a stored summary
    /// or backup from an older build is not rejected.
    #[serde(rename = "wg", alias = "wgx")]
    Wg,
    /// `AmneziaWG` 2.0/3.x, built by the `sing-box-lx` sidecar (`ADR-0209`).
    ///
    /// `WireGuard` plus packet reshaping; a plain `wireguard` outbound cannot carry it. The badge is
    /// `AWGlx` — the protocol name plus the engine suffix the product uses for the lx binary.
    Awg,
    /// Cloudflare WARP over MASQUE, rendered by the `xray` sidecar (`ADR-0203`).
    ///
    /// The protocol label is `MASQUE`; the badge's `x` is the engine suffix every Xray-backed node
    /// gets, so a MASQUE row reads `MASQUEx`. Serialized as `masque`: the pre-iteration-88
    /// spellings `mx` and `mu` are read as aliases so a stored row or backup from an older build is
    /// not rejected (`ADR-0236`).
    #[serde(rename = "masque", alias = "mx", alias = "mu")]
    Masque,
    /// The `mieru` protocol, carried by the `mieru` sidecar (`ADR-0251`).
    ///
    /// A protocol label, not a tunnel kind: a `mieru` node is an ordinary row whose plan entry is a
    /// loopback SOCKS5 bridge, exactly like a WARP node. The badge is `MIERU` with no engine suffix
    /// because the protocol and the engine share the name.
    Mieru,
}

impl fmt::Display for ProtocolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Vless => "VLESS",
            Self::Vmess => "VMESS",
            Self::Shadowsocks => "SS",
            Self::Trojan => "TROJAN",
            Self::Hysteria => "HY1",
            Self::Hysteria2 => "HY2",
            Self::Tuic => "TUIC",
            Self::Socks => "SOCKS",
            Self::Http => "HTTP",
            Self::Naive => "NAIVE",
            Self::AnyTls => "ANYTLS",
            Self::Wg => "WG",
            Self::Awg => "AWG",
            Self::Masque => "MASQUE",
            Self::Mieru => "MIERU",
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
    /// The `sing-box-lx` build (`ADR-0209`): stock sing-box plus the downstream features this
    /// product needs where stock sing-box and Xray both cannot go (`AmneziaWG` today).
    ///
    /// A backend of its own rather than a flag on [`Self::SingBox`] because the badge and the binary
    /// resolution both ask "which engine", and a node that needs the fork must say so in the stored
    /// summary — the TUI never sees the spec.
    SingBoxLx,
    /// The `mieru` sidecar (`ADR-0251`): a loopback SOCKS5 process speaking `mieru`'s own protocol.
    ///
    /// Its own value rather than `SingBoxLx` because the engine is a different binary with a
    /// different configuration language, and the stored column is what the resolver reads.
    Mieru,
}

impl fmt::Display for RequiredBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SingBox => "sing-box",
            Self::Xray => "xray",
            Self::SingBoxLx => "sing-box-lx",
            Self::Mieru => "mieru",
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
    /// Whether the row's **last** measurement ran through an applied chain (`CD-14`, `ADR-0133`).
    ///
    /// One bit and nothing more: not a chain id, not a topology, not a timestamp. It is `true` only
    /// when a probe actually ran with a chain hop in its config, so a row that has never been measured
    /// — or whose last write was a status-only update — reads `false`, which is what a user who has
    /// never used chain mode should see. `serde(default)` keeps every snapshot written before the
    /// column existed readable, and the migration's `DEFAULT 0` is the same answer on the SQL side.
    #[serde(default)]
    pub measured_via_chain: bool,
    /// Whether the node's own configuration has **no encryption layer at all** (`ADR-0214`).
    ///
    /// The table marks such a row with `!` so a user can see at a glance that the traffic is not
    /// protected: plain VLESS, a bare SOCKS proxy, a VMess/Shadowsocks outbound with its crypto
    /// switched off. It is a derived bit, stored beside `required_backend` for the same reason the
    /// engine is: the table never sees the spec, and the compact summary query must not start
    /// carrying it (`DB-perf` §"summary columns"). `false` is the default so an old snapshot shows no
    /// warning it cannot justify.
    #[serde(default)]
    pub unencrypted: bool,
    /// What the node's **own tunnel** carried on its last speed test (`ADR-0215`).
    ///
    /// The same degree the zapret strategy table renders (`D+G+y+c`), measured through this row's
    /// WARP sidecar rather than through a DPI strategy. It answers "can this endpoint reach the
    /// services the product exists for", which is not the same question as `test_status`: a WARP
    /// node can be reachable and still be pinned to a colo that cuts `YouTube`.
    ///
    /// `None` means never measured, and is kept apart from a `0/9` degree, which is a measurement
    /// that says nothing answered. `serde(default)` keeps every snapshot written before the column
    /// existed readable.
    #[serde(default)]
    pub test_degree: Option<crate::ZapretTestDegree>,
    /// The Cloudflare colo the node's endpoint last exited through (`colo=ARN`), when measured.
    ///
    /// A WARP-only fact, stored on the row for the same reason the service degree is: the table has
    /// no access to the spec or the probe, and a value that vanished on restart would make a row
    /// unreadable for the reader who sorts by it. `None` means never measured; an empty string is
    /// not used, so a row that predates the column and a row measured with no colo answer both read
    /// as "no observation" (ADR-0217).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colo: Option<Arc<str>>,
}

impl ServerSummary {
    /// Apply one [`ServerPatch`] to this row, and report whether it was applied.
    ///
    /// # Why the applier lives on the type and not at each call site
    ///
    /// A row is cached in two places that must agree field for field: the daemon's active catalogue
    /// (`neko_control::catalog`) and the interface's own copy. They did not agree. `measured_via_chain`
    /// was applied by one and dropped by the other, so a row whose measurement really did run through a
    /// chain showed no mark until something re-installed the whole catalogue — a group switch — and a
    /// user reasonably concluded the measurements were leaving directly. The lesson is not "remember
    /// the new field": it is that a hand-written copy of the mapping is a second, disagreeing answer
    /// to the same question. The mapping is stated once, here, on the type it is about.
    ///
    /// The mark's shape was revisited in iteration 88: `[C]` was replaced by a suffix `⇉` after a
    /// leading `↠` was tried and reverted (the result cell already carries `↓`/`↑`, so a third arrow
    /// read as another dash). `table::chain_marker` records the experiment, the current glyph and the
    /// font-coverage caveat.
    ///
    /// # The tri-state, and why `None` is not `false`
    ///
    /// `measured_via_chain` is `Option<bool>` (`CD-14`, `ADR-0133`), and this is the reason: a `Running`
    /// status, a cancelled probe restoring a previous verdict and a compatibility pre-check that never
    /// probed anything all write a patch with **no** mark, and reading the absent field as `false` would
    /// silently un-chain a row the user is looking at.
    ///
    /// # Returns
    ///
    /// `false` when `update_rev` is older than the row's — a patch that lost a race on the wire must not
    /// overwrite a newer one — and `true` otherwise. Callers use it to skip a repaint they do not need.
    #[must_use]
    pub fn apply_patch(&mut self, update_rev: u64, patch: &ServerPatch) -> bool {
        if update_rev < self.update_rev {
            return false;
        }
        if let Some(value) = patch.test_status {
            self.test_status = value;
        }
        if let Some(value) = patch.latency_ms {
            self.latency_ms = value;
        }
        if let Some(value) = patch.speed_down_mbps {
            self.speed_down_mbps = value;
        }
        if let Some(value) = patch.speed_up_mbps {
            self.speed_up_mbps = value;
        }
        if let Some(value) = patch.geo_country_code.as_ref() {
            self.geo_country_code = value.as_deref().map(Arc::from);
        }
        if let Some(value) = patch.geo_city.as_ref() {
            self.geo_city = value.as_deref().map(Arc::from);
        }
        if let Some(value) = patch.traffic_up_total {
            self.traffic_up_total = value;
        }
        if let Some(value) = patch.traffic_down_total {
            self.traffic_down_total = value;
        }
        if let Some(value) = patch.measured_via_chain {
            self.measured_via_chain = value;
        }
        if let Some(value) = patch.test_degree.as_ref() {
            self.test_degree.clone_from(value);
        }
        if let Some(value) = patch.colo.as_ref() {
            self.colo = value.as_deref().map(Arc::from);
        }
        self.update_rev = update_rev;
        true
    }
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
        /// The raw Xray `extra` object, preserved for export and for the `sing-box-lx` fields it
        /// can express. `None` is the engine's documented default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        extra: Option<String>,
    },
    /// Xray's HTTP camouflage over raw TCP (`tcpSettings.header.type = http`).
    ///
    /// This is **not** HTTP/2: the connection is a raw TCP stream whose first bytes are an HTTP
    /// request. Stock sing-box has no such transport and the pinned `sing-box-lx` does not either,
    /// so the node is rendered by Xray — and Xray refuses it for VLESS without TLS or another
    /// encryption layer.
    TcpHttpHeader {
        path: Option<String>,
        host: Option<String>,
    },
    /// Xray's mKCP transport. Stock sing-box and `sing-box-lx` have no equivalent.
    Mkcp {
        header_type: Option<String>,
        seed: Option<String>,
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

/// Encrypted Client Hello, as a share link or a config states it.
///
/// `config_list` is the raw `ECHConfigList` the link carried, still Base64. The engines spell the
/// same bytes differently — sing-box wants an `ECH CONFIGS` PEM block, Xray wants the Base64 value —
/// so the model keeps the bytes and the renderer chooses the envelope. `None` means the link said
/// `ech=true`: ECH is enabled and the config is resolved through DNS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EchConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_list: Option<String>,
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
    /// Encrypted Client Hello. `None` is "the link said nothing".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ech: Option<EchConfig>,
    /// sing-box's `tls.disable_sni`; TUIC links carry it and Xray has no equivalent field.
    #[serde(default)]
    pub disable_sni: bool,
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
            ech: None,
            disable_sni: false,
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
    /// An `AmneziaWG`/`wg-quick` `.conf` file: a `[Interface]`/`[Peer]` file, recognised by its
    /// structure rather than by a scheme. The smart importer turns it into a `Wg` node; any peer
    /// key is accepted, and the `S`/`H` parameters are refused because the Xray `WireGuard` outbound
    /// cannot render `AmneziaWG`'s obfuscation.
    AmneziaWg,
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
    /// VLESS's own security layer (`mlkem768x25519plus…`). Separate from TLS: `security=none` with
    /// this field set is encrypted at the VLESS layer. `None` and the literal `none` both mean "no
    /// layer"; the importer stores only a real layer and drops junk spellings with a warning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption: Option<String>,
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
            .field("encryption", &self.encryption)
            .field("transport", &self.transport)
            .field("tls", &self.tls)
            .field("packet_encoding", &self.packet_encoding)
            .field("source", &self.source)
            .finish()
    }
}

impl VlessSpec {
    /// The VLESS encryption layer, if the link carried a real one.
    ///
    /// `none`, an empty value and the `VMess` cipher spellings that providers leak into VLESS links
    /// are **not** layers: the first two mean "no layer", and the last are junk the importer drops.
    #[must_use]
    pub fn encryption_layer(&self) -> Option<&str> {
        self.encryption.as_deref().filter(|value| {
            let value = value.trim();
            !value.is_empty() && !value.eq_ignore_ascii_case("none")
        })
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

/// The Shadowsocks cipher name stock `sing-box` accepts for `method`, if it accepts one.
///
/// # Why an alias table exists at all
///
/// `chacha20-poly1305` is IETF ChaCha20-Poly1305 in every implementation that ships it — that is the
/// name shadowsocks-libev used before the `-ietf-` spelling existed, and Xray still aliases it. Stock
/// sing-box accepts only `chacha20-ietf-poly1305`. Treating the alias as "a cipher sing-box cannot
/// run" sent ~10 live rows to the Xray sidecar for no reason: Xray renders the identical AEAD, so the
/// two spellings are one cipher and one backend (`ADR-0210`).
///
/// The *stored* method is never rewritten — a node's canonical URI, its dedupe key and its share link
/// keep the spelling they were imported with — so this is a rendering-time projection, and it is the
/// only place the two vocabularies meet.
///
/// Returns `None` for a method this build's sing-box does not support, so a caller can refuse instead
/// of writing a config that fails to start.
#[must_use]
pub fn sing_box_shadowsocks_method(method: &str) -> Option<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    let method = method.trim().to_ascii_lowercase();
    match method.as_str() {
        // The aliases, before the pass-through list: both name the same AEAD the `-ietf-` spellings do.
        "chacha20-poly1305" => Some(Cow::Borrowed("chacha20-ietf-poly1305")),
        "xchacha20-poly1305" => Some(Cow::Borrowed("xchacha20-ietf-poly1305")),
        "2022-blake3-aes-128-gcm"
        | "2022-blake3-aes-256-gcm"
        | "2022-blake3-chacha20-poly1305"
        | "none"
        | "aes-128-gcm"
        | "aes-192-gcm"
        | "aes-256-gcm"
        | "chacha20-ietf-poly1305"
        | "xchacha20-ietf-poly1305"
        | "aes-128-ctr"
        | "aes-192-ctr"
        | "aes-256-ctr"
        | "aes-128-cfb"
        | "aes-192-cfb"
        | "aes-256-cfb"
        | "rc4-md5"
        | "chacha20-ietf"
        | "xchacha20" => Some(Cow::Owned(method)),
        _ => None,
    }
}

/// Whether a Shadowsocks SIP003 plugin puts its own TLS layer beneath the cipher.
///
/// The plugin, not the cipher, decides this: `v2ray-plugin` can wrap the Shadowsocks stream in TLS,
/// while `obfs-local` only XORs it. That distinction matters for [`ServerSpec::is_encrypted`]: a
/// Shadowsocks node with method `none` is normally plaintext, but behind `v2ray-plugin;tls` the wire
/// is TLS and the row has no business wearing the `!` (`ADR-0214`).
///
/// `plugin_opts` is the SIP003 `;`-separated option list. The flag may be a bare `tls` token or an
/// explicit `tls=true`/`tls=1`; `tls=false` is an explicit refusal and is not counted. Unknown
/// plugins, and a missing plugin, add nothing.
#[must_use]
fn plugin_provides_tls(plugin: Option<&str>, opts: Option<&str>) -> bool {
    let Some(plugin) = plugin else {
        return false;
    };
    if !plugin.trim().eq_ignore_ascii_case("v2ray-plugin") {
        return false;
    }
    opts.unwrap_or_default().split(';').any(|option| {
        let option = option.trim();
        match option.split_once('=') {
            Some((key, value)) => {
                key.trim().eq_ignore_ascii_case("tls")
                    && matches!(
                        value.trim().to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes"
                    )
            }
            None => option.eq_ignore_ascii_case("tls"),
        }
    })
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
    /// Hysteria port hopping, translated from the link's `mport` to sing-box's `start:end` form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub server_ports: Vec<String>,
    /// The hop interval as a duration string (for example `30s`), when the link states one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hop_interval: Option<String>,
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
            .field("server_ports", &self.server_ports)
            .field("hop_interval", &self.hop_interval)
            .field("source", &self.source)
            .finish()
    }
}

/// A Hysteria v1 node (`hysteria://`).
///
/// Hysteria v1 and Hysteria2 are different wire protocols. The v1 share link names its TLS peer in
/// `peer`, its authentication in `auth`, and its QUIC profile in `protocol`; stock sing-box builds
/// it as `type: "hysteria"`. The fields the pinned sing-box outbound cannot express (`protocol`,
/// and the `udp` flag) are preserved only where the model has them and are warned about otherwise.
#[derive(Clone, Serialize, Deserialize)]
pub struct HysteriaSpec {
    pub endpoint: Endpoint,
    pub auth: SecretString,
    pub tls: TlsOptions,
    /// The link's `obfs` type (`xplus`). Held for export; the engine's `obfs` field carries the
    /// password below.
    pub obfs: Option<String>,
    /// The link's `obfsParam`; this is what sing-box's Hysteria v1 `obfs` field expects.
    pub obfs_password: Option<SecretString>,
    pub up_mbps: Option<u32>,
    pub down_mbps: Option<u32>,
    /// Hysteria v1 `mport`, translated to sing-box's `start:end` form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub server_ports: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hop_interval: Option<String>,
    pub source: SourceMeta,
}
impl fmt::Debug for HysteriaSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HysteriaSpec")
            .field("endpoint", &self.endpoint)
            .field("auth", &self.auth)
            .field("tls", &self.tls)
            .field("obfs", &self.obfs)
            .field("obfs_password", &self.obfs_password)
            .field("up_mbps", &self.up_mbps)
            .field("down_mbps", &self.down_mbps)
            .field("server_ports", &self.server_ports)
            .field("hop_interval", &self.hop_interval)
            .field("source", &self.source)
            .finish()
    }
}

/// A plain HTTP/HTTPS forward proxy.
///
/// The pinned sing-box outbound is `type: "http"`, with Basic credentials and an optional TLS
/// block. A cleartext `http://` node has no encryption layer (`ADR-0214`).
#[derive(Clone, Serialize, Deserialize)]
pub struct HttpProxySpec {
    pub endpoint: Endpoint,
    pub username: Option<SecretString>,
    pub password: Option<SecretString>,
    pub tls: TlsOptions,
    pub source: SourceMeta,
}
impl fmt::Debug for HttpProxySpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpProxySpec")
            .field("endpoint", &self.endpoint)
            .field("username", &self.username)
            .field("password", &self.password)
            .field("tls", &self.tls)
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

/// A `NaiveProxy` node.
///
/// # Why `quic` is a bool and not a transport enum
///
/// `NaiveProxy` has exactly two transports: HTTP/2 over TLS, and HTTP/3 over QUIC. sing-box spells
/// the second as one boolean (`quic`), the share-link scheme spells it as `naive+quic://`, and
/// neither has a path, a host header or a service name. A `Transport` variant would have to carry
/// fields that do not exist, so the canonical model keeps the same one bit the runtime reads.
///
/// # The TLS block
///
/// `NaiveProxy` always runs over TLS, and sing-box's outbound accepts only `enabled`, `server_name`
/// and a custom certificate: it **rejects** `insecure`, `alpn`, uTLS, Reality, pins and version
/// bounds. Those fields are still carried by [`TlsOptions`] so an import round-trips, but the
/// normalizer marks such a server runtime-incompatible instead of dropping a security decision
/// silently. The compiler fails closed for the same reason.
#[derive(Clone, Serialize, Deserialize)]
pub struct NaiveSpec {
    pub endpoint: Endpoint,
    /// HTTP Basic username. `None` means the server accepts unauthenticated clients.
    pub username: Option<SecretString>,
    /// HTTP Basic password. Present exactly when `username` is.
    pub password: Option<SecretString>,
    /// HTTP/3 over QUIC instead of HTTP/2 over TCP.
    pub quic: bool,
    pub tls: TlsOptions,
    pub source: SourceMeta,
}
impl fmt::Debug for NaiveSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NaiveSpec")
            .field("endpoint", &self.endpoint)
            .field("username", &self.username)
            .field("password", &self.password)
            .field("quic", &self.quic)
            .field("tls", &self.tls)
            .field("source", &self.source)
            .finish()
    }
}

/// An `AnyTLS` node (`ADR-0153`).
///
/// One password and one TLS block. The password travels in the share link's userinfo and in
/// sing-box's `password` field; there is no separate username. TLS is mandatory, and unlike
/// `NaiveProxy` the pinned sing-box `AnyTLS` outbound accepts the full TLS container (including
/// uTLS and Reality), so no option is dropped.
#[derive(Clone, Serialize, Deserialize)]
pub struct AnyTlsSpec {
    pub endpoint: Endpoint,
    pub password: SecretString,
    pub tls: TlsOptions,
    pub source: SourceMeta,
}
impl fmt::Debug for AnyTlsSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnyTlsSpec")
            .field("endpoint", &self.endpoint)
            .field("password", &self.password)
            .field("tls", &self.tls)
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
    /// A Hysteria v1 node (`ADR-0235`).
    Hysteria(HysteriaSpec),
    Hysteria2(Hysteria2Spec),
    Tuic(TuicSpec),
    Socks(SocksSpec),
    /// A plain HTTP/HTTPS forward proxy (`ADR-0235`).
    Http(HttpProxySpec),
    /// A `NaiveProxy` node (`ADR-0152`).
    Naive(NaiveSpec),
    /// An `AnyTLS` node (`ADR-0153`).
    AnyTls(AnyTlsSpec),
    /// A Cloudflare WARP tunnel over `WireGuard` (`ADR-0117`).
    ///
    /// Two variants rather than one with a transport field, because the transport is what the user
    /// reads in the `proto` column and what the plan's own vocabulary is keyed on: `Wg` and `Masque`
    /// are the two things a node of this kind can be, and neither is a setting of the other. The
    /// spec is **self-contained** — keys in `spec_json` like every ordinary protocol, no profile
    /// catalogue, no secrets file, no stored sidecar port (`ADR-0117`).
    ///
    /// Serialized as `wg`; the pre-iteration-88 spelling `wgx` is an alias so an old `spec_json`
    /// still reads as this node kind.
    #[serde(rename = "wg", alias = "wgx")]
    Wg(WgWarpSpec),
    /// An `AmneziaWG` 2.0/3.x tunnel, built by the `sing-box-lx` sidecar (`ADR-0209`).
    ///
    /// Boxed because the obfuscation block makes this the largest variant by a wide margin (the
    /// parser's own `WgConf` is boxed for the same reason): a `ServerSpec` is cloned on every plan
    /// rebuild, and paying the largest node's size for every VLESS row is the cost the lint names.
    Awg(Box<AwgSpec>),
    /// A Cloudflare WARP tunnel over MASQUE rendered by Xray (`ADR-0203`).
    ///
    /// Serialized as `masque`; `mx` and `mu` are the pre-iteration-88 spellings and are read as
    /// aliases. `mu` was the usque label before `ADR-0203`; both run through the same Xray sidecar
    /// now, so one variant is the truth and the aliases only keep old rows readable. The protocol
    /// label is `MASQUE`, and the badge composes `MASQUEx` from it and the engine suffix.
    #[serde(rename = "masque", alias = "mx", alias = "mu")]
    Masque(MasqueWarpSpec),
    /// A `mieru` profile carried by the `mieru` sidecar (`ADR-0251`).
    ///
    /// The spec is the whole upstream `ClientProfile` — a user, an ordered server list and the
    /// protocol knobs — because the sidecar is handed that profile verbatim. Local listener
    /// settings (`socks5Port`, `rpcPort`, `socks5ListenLAN`) are **not** part of it: the renderer
    /// chooses them for each run.
    Mieru(crate::MieruSpec),
}

impl fmt::Debug for ServerSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vless(v) => v.fmt(f),
            Self::Vmess(v) => v.fmt(f),
            Self::Shadowsocks(v) => v.fmt(f),
            Self::Trojan(v) => v.fmt(f),
            Self::Hysteria(v) => v.fmt(f),
            Self::Hysteria2(v) => v.fmt(f),
            Self::Tuic(v) => v.fmt(f),
            Self::Socks(v) => v.fmt(f),
            Self::Http(v) => v.fmt(f),
            Self::Naive(v) => v.fmt(f),
            Self::AnyTls(v) => v.fmt(f),
            Self::Wg(v) => v.fmt(f),
            Self::Awg(v) => v.fmt(f),
            Self::Masque(v) => v.fmt(f),
            Self::Mieru(v) => f
                .debug_struct("MieruSpec")
                .field("profile_name", &v.profile_name)
                .field("user", &v.user)
                .field("servers", &v.servers)
                .field("endpoint", &v.endpoint)
                .field("mtu", &v.mtu)
                .field("multiplexing", &v.multiplexing)
                .field("handshake_mode", &v.handshake_mode)
                .finish(),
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
            Self::Hysteria(_) => ProtocolKind::Hysteria,
            Self::Hysteria2(_) => ProtocolKind::Hysteria2,
            Self::Tuic(_) => ProtocolKind::Tuic,
            Self::Socks(_) => ProtocolKind::Socks,
            Self::Http(_) => ProtocolKind::Http,
            Self::Naive(_) => ProtocolKind::Naive,
            Self::AnyTls(_) => ProtocolKind::AnyTls,
            Self::Wg(_) => ProtocolKind::Wg,
            Self::Awg(_) => ProtocolKind::Awg,
            Self::Masque(_) => ProtocolKind::Masque,
            Self::Mieru(_) => ProtocolKind::Mieru,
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

        // XHTTP is a Project X transport with no stock sing-box equivalent. It used to select the
        // auxiliary Xray sidecar (`ADR-0015` decision 10); since `ADR-0212` it selects the
        // `sing-box-lx` sidecar instead, because Xray 26 refuses the one shape the catalogues are
        // full of — VLESS without TLS — and lx accepts every mode over TLS, REALITY and h2c. Xray
        // now answers only for the features lx cannot express (it has no `unsafe`,
        // `randomizednoalpn` or `hello*` ClientHello).
        fn transport_is_xhttp(transport: &Transport) -> bool {
            matches!(transport, Transport::Xhttp { .. })
        }

        fn transport_is_xray_only(transport: &Transport) -> bool {
            matches!(
                transport,
                Transport::TcpHttpHeader { .. } | Transport::Mkcp { .. }
            )
        }

        fn transport_of(spec: &ServerSpec) -> Option<&Transport> {
            match spec {
                ServerSpec::Vless(v) => Some(&v.transport),
                ServerSpec::Vmess(v) => Some(&v.transport),
                ServerSpec::Trojan(v) => Some(&v.transport),
                _ => None,
            }
        }

        // `AmneziaWG` is the one construct neither stock sing-box nor Xray can render (`ADR-0209`).
        // Asked before the table below because it is not a "needs an auxiliary Xray" fact: it needs a
        // different sing-box build, which is a third answer.
        if matches!(self, Self::Awg(_)) {
            return RequiredBackend::SingBoxLx;
        }

        // `mieru` is a fourth engine, not a stock outbound: the pinned sing-box and Xray have no
        // `mieru` outbound at all, so the question is answered before the TLS/transport table
        // (`ADR-0251`).
        if matches!(self, Self::Mieru(_)) {
            return RequiredBackend::Mieru;
        }

        // A transport only Xray speaks is an engine fact, not a per-protocol one. Asked before the
        // TLS/fingerprint table because it does not matter which of the other Xray-only features is
        // present: none of them can turn this transport into one stock sing-box or lx can start.
        if transport_of(self).is_some_and(transport_is_xray_only) {
            return RequiredBackend::Xray;
        }

        if match self {
            Self::Vless(v) => {
                v.flow
                    .as_deref()
                    .is_some_and(|flow| flow.trim().eq_ignore_ascii_case("xtls-rprx-vision-udp443"))
                    || tls_requires_xray(&v.tls)
            }
            Self::Vmess(v) => tls_requires_xray(&v.tls),
            Self::Trojan(v) => tls_requires_xray(&v.tls),
            // Keep ordinary Hysteria v1/Hysteria2 on sing-box, matching the Go reference. Xray
            // becomes necessary for HY2 only when backend-specific canonical semantics (notably a
            // valid FinalMask) are preserved by the domain model. Routing every HY2 node through
            // Xray merely because Xray can speak the protocol would violate the auxiliary-fallback
            // boundary recorded in ADR-0015.
            //
            // Tuic, Socks and the plain HTTP proxy share that answer: the current model preserves
            // no Xray-only feature for them, so they stay on sing-box. NaiveProxy and AnyTLS are
            // the same case again — both are built by the pinned sing-box (`ADR-0152`,
            // `ADR-0153`) and the pinned Xray has neither.
            //
            // A WARP node is a SOCKS listener from the plan's point of view (`ADR-0117`, as
            // `ADR-0113` decided): the plan's outbound dials the sidecar on loopback, and the
            // sidecar — not `xray`'s *plan* builder — is what speaks WireGuard or MASQUE. So the
            // required backend is sing-box, and the node's own label says which sidecar it needs.
            // This is also what keeps `protocol_badge` honest without a special case: it appends
            // `x` for the `Xray` backend only, and `WGx`/`MASQUEx` are already complete names.
            //
            // One arm, because the answer is one answer: many different reasons above, all
            // `sing-box`. Shadowsocks is here for a different reason worth naming: the
            // `chacha20-poly1305`/`xchacha20-poly1305` spellings used to select Xray because
            // sing-box only accepts the `-ietf-` names; they are the same AEADs, so the compiler
            // projects the spelling instead (`ADR-0210`).
            Self::Shadowsocks(_)
            | Self::Hysteria(_)
            | Self::Hysteria2(_)
            | Self::Tuic(_)
            | Self::Socks(_)
            | Self::Http(_)
            | Self::Naive(_)
            | Self::AnyTls(_)
            | Self::Wg(_)
            | Self::Awg(_)
            | Self::Masque(_)
            | Self::Mieru(_) => false,
        } {
            return RequiredBackend::Xray;
        }
        // VLESS encryption is a security layer stock sing-box does not parse (`ADR-0231`). Xray
        // accepts it too, but lx is the engine that already shares the stock outbound builder and
        // is selected for XHTTP; a node with an Xray-only fingerprint or transport has already
        // returned above. XHTTP on lx is the next rule, after this one.
        if matches!(self, Self::Vless(v) if v.encryption_layer().is_some()) {
            return RequiredBackend::SingBoxLx;
        }
        // XHTTP on lx, after the Xray-only features above have had their say (`ADR-0212`): a
        // `vision-udp443` or `unsafe` node keeps Xray whatever its transport, and every other XHTTP
        // node gets the engine that can actually start it.
        if transport_of(self).is_some_and(transport_is_xhttp) {
            return RequiredBackend::SingBoxLx;
        }
        RequiredBackend::SingBox
    }

    /// Whether the pinned Xray can start this node at all.
    ///
    /// This is the migration predicate, not the classifier: a row whose **stored** engine is
    /// [`RequiredBackend::Xray`] is only moved when this answers `false`. The single measured refusal
    /// of Xray 26.10.31 is VLESS without TLS or another encryption layer —
    ///
    /// ```text
    /// vless without TLS or other encryption is prohibited unless the server address is a private
    /// IP or domain
    /// ```
    ///
    /// — reproduced with `xray run -test` on a minimal outbound (`tmp/iter79/x1.json`), while the same
    /// config on `VMess` validates. It is an engine property, so it holds for every transport: the
    /// no-TLS VLESS rows in the live catalogue are XHTTP, but a no-TLS `tcp`/`ws` VLESS row written by
    /// an older build would fail the same way, and this predicate catches both.
    #[must_use]
    pub fn xray_can_render(&self) -> bool {
        match self {
            Self::Vless(v) => v.tls.mode != TlsMode::Disabled || v.encryption_layer().is_some(),
            _ => true,
        }
    }

    /// Whether the outbound has **no encryption of any kind** (`ADR-0214`).
    ///
    /// This is the question the table's `!` mark answers, so it is deliberately about the wire, not
    /// about authentication: a SOCKS username/password proves who is dialling and protects nothing.
    /// The answer is `false` (the row is marked) for:
    ///
    /// * **VLESS without TLS/REALITY and without a VLESS encryption layer.** VLESS itself has no
    ///   cipher; TLS/REALITY and the `mlkem768x25519plus…` layer are the two things that protect it
    ///   (`ADR-0231`), so neither means the payload is plain once it leaves the transport.
    /// * **SOCKS, always.** The model has no TLS layer for it, and SOCKS5 auth is cleartext.
    /// * **`VMess` with `security = none`/`zero` and no TLS.** Its header is authenticated but the
    ///   payload is not encrypted, which is exactly the "no encryption at all" case.
    /// * **Shadowsocks with method `none` and no TLS.** The AEAD is the encryption; `none` removes it.
    ///   The exception is a SIP003 plugin that supplies TLS itself, such as `v2ray-plugin;tls`.
    /// * **Trojan/Hysteria2/TUIC/Naive/AnyTLS with TLS disabled.** None of them has a second cipher;
    ///   such a row is also one the engine will refuse, but the badge should not claim protection.
    ///
    /// WireGuard/AmneziaWG (Noise), MASQUE (TLS), Shadowsocks' AEAD and `VMess`'s default crypto are
    /// encrypted by construction, so they never carry the mark.
    #[must_use]
    pub fn is_encrypted(&self) -> bool {
        fn tls(tls: &TlsOptions) -> bool {
            tls.mode != TlsMode::Disabled
        }
        match self {
            Self::Vless(v) => tls(&v.tls) || v.encryption_layer().is_some(),
            Self::Vmess(v) => {
                let security = v
                    .security
                    .as_deref()
                    .unwrap_or("auto")
                    .trim()
                    .to_ascii_lowercase();
                tls(&v.tls) || !matches!(security.as_str(), "none" | "zero")
            }
            // The AEAD *is* the encryption. A SIP003 plugin can add one more layer on top, and the
            // one plugin in the catalogue that can do so is `v2ray-plugin` with its `tls` flag; a
            // Shadowsocks-`none` row behind that plugin is encrypted on the wire and must not wear
            // the `!` (`ADR-0214`).
            Self::Shadowsocks(v) => {
                !v.method.trim().eq_ignore_ascii_case("none")
                    || plugin_provides_tls(v.plugin.as_deref(), v.plugin_opts.as_deref())
            }
            Self::Trojan(v) => tls(&v.tls),
            Self::Hysteria(v) => tls(&v.tls),
            Self::Hysteria2(v) => tls(&v.tls),
            Self::Tuic(v) => tls(&v.tls),
            Self::Http(v) => tls(&v.tls),
            Self::Naive(v) => tls(&v.tls),
            Self::AnyTls(v) => tls(&v.tls),
            // A SOCKS row has no TLS layer in the model, and its auth is cleartext; a WARP tunnel is
            // Noise (WireGuard) or TLS (MASQUE) by construction.
            Self::Socks(_) => false,
            // `mieru` has its own authenticated, encrypted transport; the WARP pair are Noise
            // (WireGuard) or TLS (MASQUE) by construction.
            Self::Wg(_) | Self::Awg(_) | Self::Masque(_) | Self::Mieru(_) => true,
        }
    }

    #[must_use]
    pub fn source(&self) -> &SourceMeta {
        match self {
            Self::Vless(v) => &v.source,
            Self::Vmess(v) => &v.source,
            Self::Shadowsocks(v) => &v.source,
            Self::Trojan(v) => &v.source,
            Self::Hysteria(v) => &v.source,
            Self::Hysteria2(v) => &v.source,
            Self::Tuic(v) => &v.source,
            Self::Socks(v) => &v.source,
            Self::Http(v) => &v.source,
            Self::Naive(v) => &v.source,
            Self::AnyTls(v) => &v.source,
            Self::Wg(v) => &v.source,
            Self::Awg(v) => &v.source,
            Self::Masque(v) => &v.source,
            Self::Mieru(v) => &v.source,
        }
    }

    /// The address the node is **about**.
    ///
    /// For a WARP node that is the tunnel's endpoint (`ADR-0113`, kept by `ADR-0117`), and this is
    /// the one place the choice is made: everything downstream — the summary's `address`/`port`, the
    /// `search_key`, the geo lookup, the table's `address` column — reads this function, so a reader
    /// sees `162.159.192.8:2408` for a node whose runtime nevertheless dials a loopback sidecar.
    #[must_use]
    pub fn endpoint(&self) -> &Endpoint {
        match self {
            Self::Vless(v) => &v.endpoint,
            Self::Vmess(v) => &v.endpoint,
            Self::Shadowsocks(v) => &v.endpoint,
            Self::Trojan(v) => &v.endpoint,
            Self::Hysteria(v) => &v.endpoint,
            Self::Hysteria2(v) => &v.endpoint,
            Self::Tuic(v) => &v.endpoint,
            Self::Socks(v) => &v.endpoint,
            Self::Http(v) => &v.endpoint,
            Self::Naive(v) => &v.endpoint,
            Self::AnyTls(v) => &v.endpoint,
            Self::Wg(v) => &v.tunnel,
            Self::Awg(v) => &v.tunnel,
            Self::Masque(v) => &v.tunnel,
            Self::Mieru(v) => v.endpoint(),
        }
    }

    /// The tunnel's endpoint, if this node **is** a tunnel of its own (`ADR-0120`).
    ///
    /// Distinct from [`Self::endpoint`], which every node answers: that one is the address a node is
    /// *about*, and for an ordinary protocol it is a remote server the plan reaches over whatever
    /// interface the kernel picks. This one answers the narrower question the capturing TUN has to
    /// ask — "does this node own a UDP tunnel whose packets must never enter the TUN?" — and it
    /// answers it for exactly the two WARP variants and nothing else.
    ///
    /// The distinction is load-bearing rather than cosmetic: an ordinary node's endpoint is reached
    /// *through* the TUN when the plan routes everything, which is the point; a WARP node's endpoint
    /// is the far side of the very tunnel the sidecar is carrying, and putting it inside the TUN's
    /// route turns the transport into a loop (measured — see `ADR-0120`).
    #[must_use]
    pub fn warp_tunnel(&self) -> Option<&Endpoint> {
        match self {
            Self::Wg(v) => Some(&v.tunnel),
            Self::Awg(v) => Some(&v.tunnel),
            Self::Masque(v) => Some(&v.tunnel),
            _ => None,
        }
    }

    /// Addresses a sidecar dials **outside** the tunnel it carries, for the TUN's route exclusion
    /// (`ADR-0251` decision 5).
    ///
    /// Distinct from [`Self::warp_tunnel`]: that one answers "this node *is* a tunnel whose far side
    /// must not enter the capture". A `mieru` node is a proxy, not a tunnel; its own server address
    /// still has to stay out of the TUN so the sidecar's dial does not re-enter the capture, and
    /// only IP literals can become `route_exclude_address` — a domain is protected by
    /// `process_path` alone.
    #[must_use]
    pub fn tun_bypass_endpoints(&self) -> Vec<Endpoint> {
        match self {
            Self::Wg(v) => vec![v.tunnel.clone()],
            Self::Awg(v) => vec![v.tunnel.clone()],
            Self::Masque(v) => vec![v.tunnel.clone()],
            Self::Mieru(v) => v.tun_bypass_endpoints(),
            _ => Vec::new(),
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
            encryption: None,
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

        // XHTTP has no stock sing-box equivalent. Since `ADR-0212` it selects `sing-box-lx`, which
        // renders every mode over TLS, REALITY and h2c — the engine that can start the no-TLS rows
        // Xray 26 refuses.
        let mut xhttp = ordinary.clone();
        let ServerSpec::Vless(vless) = &mut xhttp else {
            unreachable!()
        };
        vless.transport = Transport::Xhttp {
            path: "/assets/v1/sync".into(),
            host: None,
            mode: XhttpMode::Auto,
            extra: None,
        };
        assert_eq!(xhttp.required_backend(), RequiredBackend::SingBoxLx);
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
                extra: None,
            },
            tls: TlsOptions {
                mode: TlsMode::Tls,
                ..TlsOptions::default()
            },
            source: source(),
        });
        assert_eq!(vmess_xhttp.required_backend(), RequiredBackend::SingBoxLx);

        // An Xray-only feature outranks the transport: lx has no `vision-udp443` flow and no
        // `unsafe` ClientHello, so those rows keep Xray even when they also carry XHTTP.
        let mut vision = xhttp.clone();
        let ServerSpec::Vless(vless) = &mut vision else {
            unreachable!()
        };
        vless.flow = Some("xtls-rprx-vision-udp443".into());
        assert_eq!(vision.required_backend(), RequiredBackend::Xray);
        let mut unsafe_hello = xhttp.clone();
        let ServerSpec::Vless(vless) = &mut unsafe_hello else {
            unreachable!()
        };
        vless.tls.utls_fingerprint = Some("unsafe".into());
        assert_eq!(unsafe_hello.required_backend(), RequiredBackend::Xray);

        // The `chacha20-poly1305` spelling is the `-ietf-` AEAD under Xray's name for it, so a
        // Shadowsocks node never needs the Xray sidecar (`ADR-0210`).
        let chacha_ss = ServerSpec::Shadowsocks(ShadowsocksSpec {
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
        assert_eq!(chacha_ss.required_backend(), RequiredBackend::SingBox);
        assert_eq!(
            crate::sing_box_shadowsocks_method("chacha20-poly1305").as_deref(),
            Some("chacha20-ietf-poly1305")
        );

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
            server_ports: Vec::new(),
            hop_interval: None,
            source: source(),
        });
        assert_eq!(plain_hy2.required_backend(), RequiredBackend::SingBox);
    }

    /// The migration predicate is the engine's own refusal, not a second classifier (`ADR-0213`).
    ///
    /// Xray 26.10.31 refuses a VLESS outbound with no TLS layer; the same shape on `VMess` validates.
    /// A row's stored engine only changes when this answers `false`.
    #[test]
    fn xray_can_render_refuses_only_the_measured_vless_no_tls_case() {
        let vless = |mode: TlsMode| {
            ServerSpec::Vless(VlessSpec {
                endpoint: Endpoint {
                    host: "example.com".into(),
                    port: 443,
                },
                uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
                flow: None,
                encryption: None,
                transport: Transport::Xhttp {
                    path: "/".into(),
                    host: None,
                    mode: XhttpMode::Auto,
                    extra: None,
                },
                tls: TlsOptions {
                    mode,
                    ..TlsOptions::default()
                },
                packet_encoding: None,
                source: source(),
            })
        };
        assert!(!vless(TlsMode::Disabled).xray_can_render());
        assert!(vless(TlsMode::Tls).xray_can_render());
        assert!(vless(TlsMode::Reality).xray_can_render());

        let vmess_node = ServerSpec::Vmess(VmessSpec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            uuid: SecretString::new("00000000-0000-0000-0000-000000000002"),
            alter_id: 0,
            security: None,
            transport: Transport::Xhttp {
                path: "/".into(),
                host: None,
                mode: XhttpMode::Auto,
                extra: None,
            },
            tls: TlsOptions::default(),
            source: source(),
        });
        assert!(
            vmess_node.xray_can_render(),
            "VMess without TLS validates on Xray"
        );
    }
}

/// The WARP node kind (`ADR-0113`), pinned where the interface reads it.
///
/// Two things are asserted and they are the two the maintainer's report was about: the label a user
/// reads in the `proto` column, and **which address** [`ServerSpec::endpoint`] answers with. The
/// second is the one that matters: a node whose runtime dials `127.0.0.1:2096` must still describe
/// itself as `162.159.192.8:2408`, because the address column, the search key and the geo lookup all
/// read that one function — and reading the sidecar there is exactly the defect that made every
/// tunnel in the list look like a local SOCKS proxy.
#[cfg(test)]
mod warp_node_tests {
    use super::{
        AnyTlsSpec, AwgSpec, Endpoint, Hysteria2Spec, ImportFormat, MasqueWarpSpec, NaiveSpec,
        ProtocolKind, RequiredBackend, SecretString, ServerSpec, ShadowsocksSpec, SocksSpec,
        SocksVersion, SourceKind, SourceMeta, TlsMode, TlsOptions, Transport, TrojanSpec, TuicSpec,
        VlessSpec, VmessSpec, WgWarpSpec,
    };
    use crate::WarpDecoy;
    use crate::awg::{AwgObfuscation, WgRange};
    use crate::warp_node::{MasqueAccount, WgAccount};

    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::Uri,
        }
    }

    fn tunnel() -> Endpoint {
        Endpoint {
            host: "162.159.192.8".into(),
            port: 2408,
        }
    }

    /// The secrets are inside the spec; no field names a profile or a file.
    fn wg_node() -> WgWarpSpec {
        WgWarpSpec {
            tunnel: tunnel(),
            account: WgAccount {
                private_key: super::SecretString::new("c2VjcmV0LXdnLWtleQ=="),
                address_v4: "172.16.0.2".into(),
                address_v6: String::new(),
                peer_public_key: "cGVlcC1rZXk=".into(),
                mtu: 1280,
                reserved: Some(vec![1, 2, 3]),
                pre_shared_key: None,
                keepalive: None,
                device_id: "01J8Z0DEVICE".into(),
                access_token: super::SecretString::new("dG9rZW4="),
                endpoint_ports: vec![2408],
                created_at_ms: 0,
            },
            decoy: WarpDecoy::default_quic(),
            source: source(),
        }
    }

    fn awg_node() -> AwgSpec {
        AwgSpec {
            tunnel: tunnel(),
            account: WgAccount {
                private_key: super::SecretString::new("c2VjcmV0LWF3Zy1rZXk="),
                address_v4: "10.8.1.7".into(),
                address_v6: String::new(),
                peer_public_key: "cGVlci1rZXk=".into(),
                mtu: 1420,
                reserved: None,
                pre_shared_key: None,
                keepalive: Some(25),
                device_id: String::new(),
                access_token: super::SecretString::new(""),
                endpoint_ports: Vec::new(),
                created_at_ms: 0,
            },
            keepalive: Some(WgRange::parse("25-35").expect("range")),
            allowed_ips: vec!["0.0.0.0/0".into()],
            obfuscation: AwgObfuscation {
                jc: Some(4),
                ..AwgObfuscation::default()
            },
            source: source(),
        }
    }

    fn masque_node() -> MasqueWarpSpec {
        MasqueWarpSpec {
            tunnel: tunnel(),
            account: MasqueAccount {
                private_key: super::SecretString::new("c2VjcmV0LW1hc3F1ZS1rZXk="),
                device_id: "01J8Z0DEVICE".into(),
                access_token: super::SecretString::new("dG9rZW4="),
                endpoint_pub_key: "cGVlbS1rZXk=".into(),
                endpoint_v4: "162.159.192.8".into(),
                endpoint_v6: String::new(),
                endpoint_h2_v4: "162.159.198.2".into(),
                endpoint_h2_v6: String::new(),
                ipv4: "172.16.0.2".into(),
                ipv6: String::new(),
                created_at_ms: 0,
            },
            decoy: WarpDecoy::none(),
            masque_sni: None,
            source: source(),
        }
    }

    #[test]
    fn the_two_warp_protocol_labels_are_wg_and_masque() {
        assert_eq!(ServerSpec::Wg(wg_node()).protocol().to_string(), "WG");
        assert_eq!(
            ServerSpec::Masque(masque_node()).protocol().to_string(),
            "MASQUE"
        );
        // …and they are kinds, not one kind with a flag: the badge is the name, and a match on the
        // protocol has to be able to tell them apart. `MASQUE` is the protocol; `x` is the engine
        // suffix the badge composes (`ADR-0236`).
        assert_ne!(ProtocolKind::Wg, ProtocolKind::Masque);
    }

    /// The node describes itself as the tunnel, and **no accessor hands out a sidecar address or a
    /// profile id**: the dial address is a start-time decision over the ordinary AUX pool.
    #[test]
    fn the_node_describes_itself_as_the_tunnel_and_carries_its_own_secrets() {
        for spec in [ServerSpec::Wg(wg_node()), ServerSpec::Masque(masque_node())] {
            assert_eq!(&*spec.endpoint().host, "162.159.192.8");
            assert_eq!(spec.endpoint().port, 2408);
            // The Debug of either spec is redacted by the account types' own impls: a struct dump
            // must never carry a key.
            let dump = format!("{spec:?}");
            assert!(!dump.contains("c2VjcmV0"), "{dump}");
            assert!(!dump.contains("dG9rZW4="), "{dump}");
        }
    }

    /// Only a node that **is** a tunnel reports a tunnel (`ADR-0120`).
    ///
    /// The negative half is the whole point of the accessor and is why it is not just
    /// [`ServerSpec::endpoint`]: an ordinary node carries an endpoint too, and it is routinely the
    /// *same* address in a test like this one. Asking `endpoint()` would put every ordinary node's
    /// remote server into the TUN's `route_exclude_address` — which would silently un-route exactly
    /// the traffic the user turned the TUN on to capture.
    #[test]
    fn only_a_warp_node_reports_a_tunnel_of_its_own() {
        for spec in [ServerSpec::Wg(wg_node()), ServerSpec::Masque(masque_node())] {
            assert_eq!(spec.warp_tunnel(), Some(&tunnel()));
        }
        // Same address, same port — and still `None`, because this node is a *client* of that
        // address rather than the endpoint of a tunnel it carries itself.
        let ordinary = ServerSpec::Socks(SocksSpec {
            endpoint: tunnel(),
            version: SocksVersion::V5,
            username: None,
            password: None,
            source: source(),
        });
        assert_eq!(ordinary.endpoint(), &tunnel());
        assert_eq!(ordinary.warp_tunnel(), None);
    }

    /// The plan's outbound for a WARP node is a plain SOCKS dial, so the required backend is
    /// sing-box — and `protocol_badge` adds the engine suffix by name, which is what keeps `WGx` and
    /// `MASQUEx` from reading as a stored backend the row does not have.
    #[test]
    fn a_warp_node_runs_on_sing_box_and_its_label_is_complete() {
        for spec in [ServerSpec::Wg(wg_node()), ServerSpec::Masque(masque_node())] {
            assert_eq!(spec.required_backend(), RequiredBackend::SingBox);
        }
    }

    /// The table's `!` mark answers one question — is there any encryption at all — and it must not
    /// mistake authentication, a protocol's AEAD or a tunnel's Noise handshake for a TLS layer
    /// (`ADR-0214`).
    #[test]
    fn only_a_node_with_no_encryption_is_marked() {
        let vless = |mode: TlsMode| {
            ServerSpec::Vless(VlessSpec {
                endpoint: Endpoint {
                    host: "example.com".into(),
                    port: 443,
                },
                uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
                flow: None,
                encryption: None,
                transport: Transport::Tcp,
                tls: TlsOptions {
                    mode,
                    ..TlsOptions::default()
                },
                packet_encoding: None,
                source: source(),
            })
        };
        assert!(!vless(TlsMode::Disabled).is_encrypted(), "plain VLESS");
        assert!(vless(TlsMode::Tls).is_encrypted());
        assert!(vless(TlsMode::Reality).is_encrypted());

        let vmess_node = |security: Option<&str>, mode: TlsMode| {
            ServerSpec::Vmess(VmessSpec {
                endpoint: Endpoint {
                    host: "example.com".into(),
                    port: 443,
                },
                uuid: SecretString::new("00000000-0000-0000-0000-000000000002"),
                alter_id: 0,
                security: security.map(str::to_owned),
                transport: Transport::Tcp,
                tls: TlsOptions {
                    mode,
                    ..TlsOptions::default()
                },
                source: source(),
            })
        };
        assert!(
            vmess_node(None, TlsMode::Disabled).is_encrypted(),
            "VMess auto"
        );
        assert!(!vmess_node(Some("none"), TlsMode::Disabled).is_encrypted());
        assert!(vmess_node(Some("none"), TlsMode::Tls).is_encrypted());

        let ss = |method: &str, plugin: Option<&str>, plugin_opts: Option<&str>| {
            ServerSpec::Shadowsocks(ShadowsocksSpec {
                endpoint: Endpoint {
                    host: "example.com".into(),
                    port: 8388,
                },
                method: method.into(),
                password: SecretString::new("secret"),
                plugin: plugin.map(str::to_owned),
                plugin_opts: plugin_opts.map(str::to_owned),
                source: source(),
            })
        };
        assert!(ss("chacha20-poly1305", None, None).is_encrypted());
        assert!(!ss("none", None, None).is_encrypted());
        // `v2ray-plugin;tls` is a real TLS layer, so an otherwise-plain Shadowsocks node is
        // protected on the wire and must not wear the `!`. The flag can be bare or explicit.
        for opts in [
            "tls",
            "tls;host=example.com",
            "mode=websocket;tls",
            "tls=true",
            "tls=1",
        ] {
            assert!(
                ss("none", Some("v2ray-plugin"), Some(opts)).is_encrypted(),
                "{opts}"
            );
        }
        // Obfuscation is not encryption, and an explicit `tls=false` claims nothing.
        assert!(!ss("none", Some("obfs-local"), Some("obfs=http")).is_encrypted());
        assert!(!ss("none", Some("v2ray-plugin"), Some("tls=false")).is_encrypted());
        // A plugin can never subtract the cipher: a normal method stays encrypted.
        assert!(ss("aes-256-gcm", Some("obfs-local"), Some("obfs=http")).is_encrypted());

        // None of these five has a second cipher, so disabling TLS leaves the payload bare. TLS and
        // REALITY both protect it. The importer repairs some of these, but the predicate must not
        // assume it did: a stored row is what the table renders.
        let troop = |mode: TlsMode| {
            let tls = TlsOptions {
                mode,
                ..TlsOptions::default()
            };
            let endpoint = Endpoint {
                host: "example.com".into(),
                port: 443,
            };
            let password = SecretString::new("secret");
            [
                ServerSpec::Trojan(TrojanSpec {
                    endpoint: endpoint.clone(),
                    password: password.clone(),
                    transport: Transport::Tcp,
                    tls: tls.clone(),
                    source: source(),
                }),
                ServerSpec::Hysteria2(Hysteria2Spec {
                    endpoint: endpoint.clone(),
                    password: password.clone(),
                    tls: tls.clone(),
                    obfs: Some("salamander".into()),
                    obfs_password: Some(password.clone()),
                    up_mbps: None,
                    down_mbps: None,
                    server_ports: Vec::new(),
                    hop_interval: None,
                    source: source(),
                }),
                ServerSpec::Tuic(TuicSpec {
                    endpoint: endpoint.clone(),
                    uuid: SecretString::new("00000000-0000-0000-0000-000000000003"),
                    password: password.clone(),
                    tls: tls.clone(),
                    congestion_control: None,
                    udp_relay_mode: None,
                    udp_over_stream: false,
                    source: source(),
                }),
                ServerSpec::Naive(NaiveSpec {
                    endpoint: endpoint.clone(),
                    username: Some(SecretString::new("user")),
                    password: Some(password.clone()),
                    quic: false,
                    tls: tls.clone(),
                    source: source(),
                }),
                ServerSpec::AnyTls(AnyTlsSpec {
                    endpoint,
                    password,
                    tls,
                    source: source(),
                }),
            ]
        };
        for spec in troop(TlsMode::Disabled) {
            assert!(
                !spec.is_encrypted(),
                "{:?} without TLS is unencrypted",
                spec.protocol()
            );
        }
        for mode in [TlsMode::Tls, TlsMode::Reality] {
            for spec in troop(mode) {
                assert!(
                    spec.is_encrypted(),
                    "{:?} with {mode:?} is encrypted",
                    spec.protocol()
                );
            }
        }

        let socks = ServerSpec::Socks(SocksSpec {
            endpoint: Endpoint {
                host: "127.0.0.1".into(),
                port: 1080,
            },
            version: SocksVersion::V5,
            username: Some(SecretString::new("user")),
            password: Some(SecretString::new("pass")),
            source: source(),
        });
        assert!(!socks.is_encrypted(), "SOCKS auth is not encryption");

        // A tunnel's own handshake is the encryption; it never carries the mark.
        for spec in [
            ServerSpec::Wg(wg_node()),
            ServerSpec::Awg(Box::new(awg_node())),
            ServerSpec::Masque(masque_node()),
        ] {
            assert!(spec.is_encrypted(), "{:?}", spec.protocol());
        }
    }

    /// The old `mx`/`mu` spellings are read forever: a saved row or a backup written by an older
    /// build must load as the one MASQUE kind, never be rejected (`ADR-0236`).
    #[test]
    fn a_legacy_mx_or_mu_spec_still_reads_as_masque() {
        let spec = serde_json::to_value(masque_node()).expect("a MASQUE spec serializes");
        for tag in ["mx", "mu"] {
            let json = serde_json::json!({"protocol": tag, "spec": spec});
            let back: ServerSpec = serde_json::from_value(json).expect("a legacy tag reads");
            assert!(matches!(back, ServerSpec::Masque(_)), "{tag}");
        }
    }

    ///
    /// Internally-tagged serde flattens **struct** variants only, so a new variant is worth a real
    /// serialization rather than a `matches!`: a variant that failed to serialize would compile,
    /// pass an in-process test and fail on the first write to the database.
    #[test]
    fn the_node_round_trips_through_its_wire_form() {
        for (spec, tag) in [
            (ServerSpec::Wg(wg_node()), "wg"),
            (ServerSpec::Masque(masque_node()), "masque"),
        ] {
            let json = serde_json::to_string(&spec).expect("a WARP node serializes");
            assert!(json.contains(&format!("\"protocol\":\"{tag}\"")), "{json}");
            let back: ServerSpec = serde_json::from_str(&json).expect("and reads back");
            assert_eq!(back.protocol(), spec.protocol());
            assert_eq!(back.endpoint(), spec.endpoint());
            // The secrets survive: the round-tripped node is launchable without anything else.
            assert!(
                match &back {
                    ServerSpec::Wg(v) => v.account.is_usable(),
                    ServerSpec::Masque(v) => v.account.is_usable(),
                    _ => false,
                },
                "the round-tripped node carries a usable account: {json}"
            );
        }
    }
}

/// `ServerSummary::apply_patch` is the **one** applier of a `ServerPatch` onto a cached row, shared
/// by the daemon's active catalogue and the interface's own copy. These tests pin the two properties
/// that make it worth having one: the tri-state of `measured_via_chain` (`CD-14`), and the staleness
/// guard — both of which were got wrong by exactly one of the two hand-written copies it replaces.
#[cfg(test)]
mod server_patch_tests {
    use super::{GroupId, ProtocolKind, RequiredBackend, ServerId, ServerSummary, TestStatus};
    use crate::event::ServerPatch;
    use std::sync::Arc;

    fn row(update_rev: u64) -> ServerSummary {
        ServerSummary {
            id: ServerId::new(),
            group_id: GroupId::new(),
            protocol: ProtocolKind::Socks,
            required_backend: RequiredBackend::SingBox,
            address: Arc::from("127.0.0.1"),
            port: 1080,
            name: Arc::from("node"),
            geo_country_code: None,
            geo_city: None,
            test_status: TestStatus::Unknown,
            latency_ms: None,
            speed_down_mbps: None,
            speed_up_mbps: None,
            traffic_up_total: 0,
            traffic_down_total: 0,
            sort_order: 0,
            search_key: Arc::from("node 127.0.0.1"),
            update_rev,
            measured_via_chain: false,
            unencrypted: false,
            test_degree: None,
            colo: None,
        }
    }

    /// The mark rides the same patch as the number it qualifies, an unmarked write leaves it alone,
    /// and only an explicit `false` clears it. This is `CD-14` and it is the whole reason the field
    /// is `Option<bool>` rather than `bool`.
    #[test]
    fn the_chain_mark_is_tri_state() {
        let mut row = row(5);
        assert!(row.apply_patch(
            6,
            &ServerPatch {
                test_status: Some(TestStatus::Available),
                measured_via_chain: Some(true),
                ..ServerPatch::default()
            }
        ));
        assert!(row.measured_via_chain, "a chained measurement is marked");
        assert_eq!(row.test_status, TestStatus::Available);
        assert_eq!(row.update_rev, 6);

        // The `Running` write carries no mark, and must not clear one.
        let _ = row.apply_patch(
            7,
            &ServerPatch {
                test_status: Some(TestStatus::Running),
                ..ServerPatch::default()
            },
        );
        assert!(
            row.measured_via_chain,
            "an unmarked patch leaves the mark alone"
        );

        // The cancelled-probe restore is the one thing that clears it.
        let _ = row.apply_patch(
            8,
            &ServerPatch {
                measured_via_chain: Some(false),
                ..ServerPatch::default()
            },
        );
        assert!(!row.measured_via_chain);
    }

    /// A patch that lost a race on the wire is refused **and says so**, which is what lets a caller
    /// skip a repaint. The row is left byte-for-byte as it was.
    #[test]
    fn a_stale_patch_is_refused_and_changes_nothing() {
        let mut row = row(10);
        let applied = row.apply_patch(
            4,
            &ServerPatch {
                latency_ms: Some(Some(999)),
                measured_via_chain: Some(true),
                ..ServerPatch::default()
            },
        );
        assert!(!applied, "an older revision is not applied");
        assert_eq!(row.update_rev, 10);
        assert_eq!(row.latency_ms, None);
        assert!(!row.measured_via_chain);
    }

    /// The geo fields are `Option<Option<String>>` on the wire and `Option<Arc<str>>` on the row, and
    /// the three states have to survive the conversion: absent leaves it, `Some(None)` clears it, and
    /// `Some(Some(..))` sets it.
    #[test]
    fn the_geo_fields_carry_all_three_states_across_the_arc_conversion() {
        let mut row = row(0);
        let _ = row.apply_patch(
            1,
            &ServerPatch {
                geo_country_code: Some(Some("DE".to_owned())),
                geo_city: Some(Some("Berlin".to_owned())),
                ..ServerPatch::default()
            },
        );
        assert_eq!(row.geo_country_code.as_deref(), Some("DE"));
        assert_eq!(row.geo_city.as_deref(), Some("Berlin"));

        // Absent: untouched.
        let _ = row.apply_patch(2, &ServerPatch::default());
        assert_eq!(row.geo_country_code.as_deref(), Some("DE"));

        // `Some(None)`: cleared.
        let _ = row.apply_patch(
            3,
            &ServerPatch {
                geo_country_code: Some(None),
                geo_city: Some(None),
                ..ServerPatch::default()
            },
        );
        assert!(row.geo_country_code.is_none());
        assert!(row.geo_city.is_none());
    }

    /// The degree is the same tri-state as the geo fields, and it needs it for a different reason:
    /// a patch that is not a service measurement (every speed/latency write) must leave the badge
    /// alone, and a deliberate clear must be expressible. `Some(None)` is that clear, `None` is
    /// "leave it", and the badge the table shows comes from this mapping, not from the store.
    #[test]
    fn the_service_degree_carries_all_three_states() {
        let mut row = row(0);
        let degree = crate::ZapretTestDegree {
            answered: 4,
            total: 9,
            clear_groups: vec!["Discord".to_owned()],
            partial_groups: vec!["YouTube".to_owned()],
        };
        let _ = row.apply_patch(
            1,
            &ServerPatch {
                test_degree: Some(Some(degree.clone())),
                ..ServerPatch::default()
            },
        );
        assert_eq!(row.test_degree, Some(degree));

        // Absent: untouched — this is every speed/latency patch, which carries no degree.
        let _ = row.apply_patch(
            2,
            &ServerPatch {
                test_status: Some(TestStatus::Available),
                ..ServerPatch::default()
            },
        );
        assert!(
            row.test_degree.is_some(),
            "a speed verdict leaves the badge alone"
        );

        // `Some(None)`: cleared.
        let _ = row.apply_patch(
            3,
            &ServerPatch {
                test_degree: Some(None),
                ..ServerPatch::default()
            },
        );
        assert!(row.test_degree.is_none());
    }
}
