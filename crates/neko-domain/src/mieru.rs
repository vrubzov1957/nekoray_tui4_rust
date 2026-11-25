//! The `mieru` client profile (`ADR-0251`).
//!
//! # What this is, and what it is not
//!
//! A `mieru` node is a **profile**, not a single server: the upstream client keeps one
//! `ClientProfile` with a user, an ordered list of `ServerEndpoint`s (each with one or more
//! port/protocol bindings), and optional protocol knobs (`mtu`, multiplexing, handshake mode and a
//! traffic pattern). The profile is carried whole because every one of those values is part of the
//! tunnel the upstream implementation builds — the product does not implement the wire protocol, it
//! starts `mieru` as a sidecar and hands it this profile.
//!
//! # Why the JSON spellings are explicit
//!
//! `mieru` decodes its configuration with `protojson` and `DiscardUnknown:false`: an unknown field,
//! or an enum written in the wrong spelling, is a **fatal** start-up error. The domain enums
//! therefore carry `#[serde(rename = …)]` values that are the protobuf enum names, not a Rust case
//! conversion. A `MULTIPLEXING_LOW` written as `low` would start a process that immediately dies.
//!
//! # What is deliberately absent
//!
//! `socks5Port`, `rpcPort`, `socks5ListenLAN`, `httpProxyPort` and `socks5Authentication` are local
//! listener settings, not properties of the node. They are chosen by the sidecar renderer for every
//! run and are never stored in a profile: a share link that carries them must not be able to open a
//! LAN proxy or bind a port the user did not choose (`ADR-0251` decision 4).

use crate::SecretString;
use serde::{Deserialize, Serialize};
use std::fmt;

/// A `mieru` client profile.
#[derive(Clone, Serialize, Deserialize)]
pub struct MieruSpec {
    pub profile_name: String,
    pub user: MieruUser,
    pub servers: Vec<MieruServer>,
    /// The address and port the catalogue columns show, kept as a field because
    /// `ServerSpec::endpoint` borrows. It is the first server's host and first port and nothing else;
    /// [`Self::refresh_endpoint`] is the one writer, called after an import or a normalisation.
    pub endpoint: crate::Endpoint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtu: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiplexing: Option<MieruMultiplexing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handshake_mode: Option<MieruHandshakeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traffic_pattern: Option<MieruTrafficPattern>,
    pub source: crate::SourceMeta,
}

// `source` is deliberately absent: a `Debug` line is a log line, and the import provenance is
// already printed by the row that owns it. The credential-bearing fields are the ones this impl is
// for — everything else is ordinary data.
#[allow(clippy::missing_fields_in_debug)]
impl fmt::Debug for MieruSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MieruSpec")
            .field("profile_name", &self.profile_name)
            .field("user", &self.user)
            .field("servers", &self.servers)
            .field("endpoint", &self.endpoint)
            .field("mtu", &self.mtu)
            .field("multiplexing", &self.multiplexing)
            .field("handshake_mode", &self.handshake_mode)
            .field("traffic_pattern", &self.traffic_pattern)
            .finish()
    }
}

/// One `mieru` account. The password is a [`SecretString`]: it is the node's credential and must not
/// appear in a `Debug` line or a log.
#[derive(Clone, Serialize, Deserialize)]
pub struct MieruUser {
    pub name: String,
    pub password: SecretString,
}

impl fmt::Debug for MieruUser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MieruUser")
            .field("name", &self.name)
            .field("password", &self.password)
            .finish()
    }
}

/// Where one server is named: an IP literal or a domain.
///
/// The two are one choice, not two optional fields. `mieru` gives `domainName` precedence and
/// ignores `ipAddress` when both are present, so storing both would create a second, invisible
/// answer. The TUN exclusion also depends on the difference: only an IP literal can become a route
/// exclusion, while a domain is protected by `process_path` alone (`ADR-0251` decision 5).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum MieruHost {
    Ip(String),
    Domain(String),
}

impl MieruHost {
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Ip(value) | Self::Domain(value) => value,
        }
    }

    #[must_use]
    pub const fn is_ip(&self) -> bool {
        matches!(self, Self::Ip(_))
    }
}

impl fmt::Debug for MieruHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ip(value) | Self::Domain(value) => f.write_str(value),
        }
    }
}

/// One server of a profile.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MieruServer {
    pub host: MieruHost,
    pub port_bindings: Vec<MieruPortBinding>,
}

impl MieruServer {
    /// The first port this server names: the first single port, otherwise the start of the first
    /// range. This is the number the catalogue's `port` column, the endpoint and the search key show;
    /// the full set stays in the spec and in the details panel.
    #[must_use]
    pub fn first_port(&self) -> u16 {
        self.port_bindings
            .first()
            .map_or(1, |binding| binding.first_port())
    }

    /// A one-line, human-readable port list (`TCP 20000-20010, UDP 20011`).
    #[must_use]
    pub fn ports_summary(&self) -> String {
        self.port_bindings
            .iter()
            .map(|binding| binding.summary())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl fmt::Debug for MieruServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MieruServer")
            .field("host", &self.host)
            .field("port_bindings", &self.port_bindings)
            .finish()
    }
}

/// A single port or a range, with the protocol it accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MieruPortBinding {
    Single {
        port: u16,
        protocol: MieruTransport,
    },
    Range {
        begin: u16,
        end: u16,
        protocol: MieruTransport,
    },
}

impl MieruPortBinding {
    #[must_use]
    pub const fn first_port(self) -> u16 {
        match self {
            Self::Single { port, .. } => port,
            Self::Range { begin, .. } => begin,
        }
    }

    #[must_use]
    pub const fn protocol(self) -> MieruTransport {
        match self {
            Self::Single { protocol, .. } | Self::Range { protocol, .. } => protocol,
        }
    }

    #[must_use]
    pub fn summary(self) -> String {
        match self {
            Self::Single { port, protocol } => format!("{protocol} {port}"),
            Self::Range {
                begin,
                end,
                protocol,
            } => format!("{protocol} {begin}-{end}"),
        }
    }

    /// The protobuf `PortBinding` value: a single port is `port`, a range is `portRange`.
    #[must_use]
    pub fn port_json(self) -> serde_json::Value {
        let mut value = serde_json::Map::new();
        match self {
            Self::Single { port, .. } => {
                value.insert("port".into(), serde_json::json!(port));
            }
            Self::Range { begin, end, .. } => {
                value.insert(
                    "portRange".into(),
                    serde_json::json!(format!("{begin}-{end}")),
                );
            }
        }
        value.insert(
            "protocol".into(),
            serde_json::json!(self.protocol().as_str()),
        );
        serde_json::Value::Object(value)
    }
}

/// The transport a port binding accepts. `mieru` spells the values `TCP` and `UDP`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum MieruTransport {
    Tcp,
    Udp,
}

impl MieruTransport {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "TCP",
            Self::Udp => "UDP",
        }
    }
}

impl fmt::Display for MieruTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `ClientProfile.multiplexing.level`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MieruMultiplexingLevel {
    #[serde(rename = "MULTIPLEXING_DEFAULT")]
    Default,
    #[serde(rename = "MULTIPLEXING_OFF")]
    Off,
    #[serde(rename = "MULTIPLEXING_LOW")]
    Low,
    #[serde(rename = "MULTIPLEXING_MIDDLE")]
    Middle,
    #[serde(rename = "MULTIPLEXING_HIGH")]
    High,
}

impl MieruMultiplexingLevel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "MULTIPLEXING_DEFAULT",
            Self::Off => "MULTIPLEXING_OFF",
            Self::Low => "MULTIPLEXING_LOW",
            Self::Middle => "MULTIPLEXING_MIDDLE",
            Self::High => "MULTIPLEXING_HIGH",
        }
    }

    #[must_use]
    pub fn from_proto(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Default),
            1 => Some(Self::Off),
            2 => Some(Self::Low),
            3 => Some(Self::Middle),
            4 => Some(Self::High),
            _ => None,
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_uppercase().as_str() {
            "MULTIPLEXING_DEFAULT" | "DEFAULT" => Some(Self::Default),
            "MULTIPLEXING_OFF" | "OFF" => Some(Self::Off),
            "MULTIPLEXING_LOW" | "LOW" => Some(Self::Low),
            "MULTIPLEXING_MIDDLE" | "MIDDLE" => Some(Self::Middle),
            "MULTIPLEXING_HIGH" | "HIGH" => Some(Self::High),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MieruMultiplexing {
    pub level: MieruMultiplexingLevel,
}

impl MieruMultiplexing {
    #[must_use]
    pub fn json(self) -> serde_json::Value {
        serde_json::json!({ "level": self.level.as_str() })
    }
}

/// `ClientProfile.handshakeMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MieruHandshakeMode {
    #[serde(rename = "HANDSHAKE_DEFAULT")]
    Default,
    #[serde(rename = "HANDSHAKE_STANDARD")]
    Standard,
    #[serde(rename = "HANDSHAKE_NO_WAIT")]
    NoWait,
}

impl MieruHandshakeMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "HANDSHAKE_DEFAULT",
            Self::Standard => "HANDSHAKE_STANDARD",
            Self::NoWait => "HANDSHAKE_NO_WAIT",
        }
    }

    #[must_use]
    pub fn from_proto(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Default),
            1 => Some(Self::Standard),
            2 => Some(Self::NoWait),
            _ => None,
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_uppercase().as_str() {
            "HANDSHAKE_DEFAULT" | "DEFAULT" => Some(Self::Default),
            "HANDSHAKE_STANDARD" | "STANDARD" => Some(Self::Standard),
            "HANDSHAKE_NO_WAIT" | "NO_WAIT" => Some(Self::NoWait),
            _ => None,
        }
    }
}

/// The upstream `TrafficPattern` message, kept typed so the renderer can never write a field the
/// pinned `mieru` does not know. Every optional field is omitted when absent: `EmitUnpopulated:false`
/// and `DiscardUnknown:false` together mean the shape, not just the values, has to match.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MieruTrafficPattern {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlock_all: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tcp_fragment: Option<MieruTcpFragment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<MieruNoncePattern>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<MieruPaddingPattern>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_entropy: Option<MieruLowEntropyPattern>,
}

impl MieruTrafficPattern {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.seed.is_none()
            && self.unlock_all.is_none()
            && self.tcp_fragment.is_none()
            && self.nonce.is_none()
            && self.padding.is_none()
            && self.low_entropy.is_none()
    }

    /// The protojson shape the sidecar's profile needs.
    ///
    /// Written by hand rather than through `serde_json::to_value(self)` because the Rust field names
    /// are snake case while `mieru` requires camelCase and its own enum spellings.
    #[must_use]
    pub fn json(&self) -> serde_json::Value {
        let mut value = serde_json::Map::new();
        if let Some(seed) = self.seed {
            value.insert("seed".into(), serde_json::json!(seed));
        }
        if let Some(unlock_all) = self.unlock_all {
            value.insert("unlockAll".into(), serde_json::json!(unlock_all));
        }
        if let Some(fragment) = &self.tcp_fragment {
            let mut item = serde_json::Map::new();
            if let Some(enable) = fragment.enable {
                item.insert("enable".into(), serde_json::json!(enable));
            }
            if let Some(max_sleep_ms) = fragment.max_sleep_ms {
                item.insert("maxSleepMs".into(), serde_json::json!(max_sleep_ms));
            }
            value.insert("tcpFragment".into(), serde_json::Value::Object(item));
        }
        if let Some(nonce) = &self.nonce {
            let mut item = serde_json::Map::new();
            if let Some(kind) = nonce.kind {
                item.insert("type".into(), serde_json::json!(kind.as_str()));
            }
            if let Some(apply) = nonce.apply_to_all_udp_packet {
                item.insert("applyToAllUDPPacket".into(), serde_json::json!(apply));
            }
            if let Some(min_len) = nonce.min_len {
                item.insert("minLen".into(), serde_json::json!(min_len));
            }
            if let Some(max_len) = nonce.max_len {
                item.insert("maxLen".into(), serde_json::json!(max_len));
            }
            if !nonce.custom_hex_strings.is_empty() {
                item.insert(
                    "customHexStrings".into(),
                    serde_json::json!(nonce.custom_hex_strings),
                );
            }
            value.insert("nonce".into(), serde_json::Value::Object(item));
        }
        if let Some(padding) = &self.padding {
            let mut item = serde_json::Map::new();
            if let Some(len) = padding.max_middle_padding_len {
                item.insert("maxMiddlePaddingLen".into(), serde_json::json!(len));
            }
            if let Some(len) = padding.max_end_padding_len {
                item.insert("maxEndPaddingLen".into(), serde_json::json!(len));
            }
            value.insert("padding".into(), serde_json::Value::Object(item));
        }
        if let Some(low) = &self.low_entropy {
            let mut item = serde_json::Map::new();
            if let Some(mode) = low.mode {
                item.insert("mode".into(), serde_json::json!(mode.as_str()));
            }
            if let Some(rotation) = low.mask_rotation {
                item.insert("maskRotation".into(), serde_json::json!(rotation.as_str()));
            }
            value.insert("lowEntropy".into(), serde_json::Value::Object(item));
        }
        serde_json::Value::Object(value)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MieruTcpFragment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_sleep_ms: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MieruNoncePattern {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MieruNonceType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply_to_all_udp_packet: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_len: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_len: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_hex_strings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MieruNonceType {
    #[serde(rename = "NONCE_TYPE_RANDOM")]
    Random,
    #[serde(rename = "NONCE_TYPE_PRINTABLE")]
    Printable,
    #[serde(rename = "NONCE_TYPE_PRINTABLE_SUBSET")]
    PrintableSubset,
    #[serde(rename = "NONCE_TYPE_FIXED")]
    Fixed,
}

impl MieruNonceType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Random => "NONCE_TYPE_RANDOM",
            Self::Printable => "NONCE_TYPE_PRINTABLE",
            Self::PrintableSubset => "NONCE_TYPE_PRINTABLE_SUBSET",
            Self::Fixed => "NONCE_TYPE_FIXED",
        }
    }

    #[must_use]
    pub fn from_proto(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Random),
            1 => Some(Self::Printable),
            2 => Some(Self::PrintableSubset),
            3 => Some(Self::Fixed),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MieruPaddingPattern {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_middle_padding_len: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_end_padding_len: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MieruLowEntropyPattern {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<MieruLowEntropyMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_rotation: Option<MieruMaskRotation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MieruLowEntropyMode {
    #[serde(rename = "LOW_ENTROPY_MODE_OFF")]
    Off,
    #[serde(rename = "LOW_ENTROPY_MODE_32")]
    Mode32,
    #[serde(rename = "LOW_ENTROPY_MODE_40")]
    Mode40,
    #[serde(rename = "LOW_ENTROPY_MODE_48")]
    Mode48,
    #[serde(rename = "LOW_ENTROPY_MODE_56")]
    Mode56,
}

impl MieruLowEntropyMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "LOW_ENTROPY_MODE_OFF",
            Self::Mode32 => "LOW_ENTROPY_MODE_32",
            Self::Mode40 => "LOW_ENTROPY_MODE_40",
            Self::Mode48 => "LOW_ENTROPY_MODE_48",
            Self::Mode56 => "LOW_ENTROPY_MODE_56",
        }
    }

    #[must_use]
    pub fn from_proto(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Off),
            1 => Some(Self::Mode32),
            2 => Some(Self::Mode40),
            3 => Some(Self::Mode48),
            4 => Some(Self::Mode56),
            _ => None,
        }
    }
}

/// The mask rotation's protobuf encoding is not a plain ordinal: `1..=15` are right rotations and
/// `16, 32, …, 240` are the left ones. A Rust enum with 32 variants would be a transcription of the
/// table, so the three genuine states are modelled and the spelling is composed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MieruMaskRotation {
    None,
    Right(u8),
    Left(u8),
}

impl MieruMaskRotation {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        const RIGHT: [&str; 16] = [
            "LOW_ENTROPY_MASK_NO_ROTATION",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_1",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_2",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_3",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_4",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_5",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_6",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_7",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_8",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_9",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_10",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_11",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_12",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_13",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_14",
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_15",
        ];
        const LEFT: [&str; 16] = [
            "LOW_ENTROPY_MASK_NO_ROTATION",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_1",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_2",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_3",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_4",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_5",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_6",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_7",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_8",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_9",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_10",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_11",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_12",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_13",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_14",
            "LOW_ENTROPY_MASK_ROTATE_LEFT_15",
        ];
        match self {
            Self::None => RIGHT[0],
            Self::Right(n) => RIGHT[usize::from(n.min(15))],
            Self::Left(n) => LEFT[usize::from(n.min(15))],
        }
    }

    #[must_use]
    pub const fn from_proto(value: i32) -> Option<Self> {
        if value == 0 {
            return Some(Self::None);
        }
        if value > 0 && value < 16 {
            // The branch bounds the value to `1..=15`, which is representable; `try_from` is not
            // const-callable on this toolchain, so the cast is the only form a `const fn` accepts.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            return Some(Self::Right(value as u8));
        }
        if value >= 16 && value % 16 == 0 && value <= 240 {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            return Some(Self::Left((value / 16) as u8));
        }
        None
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_uppercase();
        if value == "LOW_ENTROPY_MASK_NO_ROTATION" {
            return Some(Self::None);
        }
        let rest = value
            .strip_prefix("LOW_ENTROPY_MASK_ROTATE_RIGHT_")
            .map(|n| (true, n))
            .or_else(|| {
                value
                    .strip_prefix("LOW_ENTROPY_MASK_ROTATE_LEFT_")
                    .map(|n| (false, n))
            })?;
        let n: u8 = rest.1.parse().ok()?;
        if !(1..=15).contains(&n) {
            return None;
        }
        Some(if rest.0 {
            Self::Right(n)
        } else {
            Self::Left(n)
        })
    }
}

impl Serialize for MieruMaskRotation {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MieruMaskRotation {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).ok_or_else(|| serde::de::Error::custom("invalid mieru mask rotation"))
    }
}

impl MieruTrafficPattern {
    /// The protobuf bytes of the message, for the `traffic-pattern` query parameter of a
    /// `mierus://` link. Hand-written for the same reason the reader is: six small messages and a
    /// pinned schema beat a build-time `protoc`.
    #[must_use]
    pub fn to_proto_bytes(&self) -> Vec<u8> {
        // The low seven bits of each byte are the payload; the truncation is the wire format.
        #[allow(clippy::cast_possible_truncation)]
        fn varint(out: &mut Vec<u8>, mut value: u64) {
            while value >= 0x80 {
                out.push((value as u8) | 0x80);
                value >>= 7;
            }
            out.push(value as u8);
        }
        fn key(out: &mut Vec<u8>, field: u32, wire: u8) {
            varint(out, (u64::from(field) << 3) | u64::from(wire));
        }
        fn bytes(out: &mut Vec<u8>, field: u32, value: &[u8]) {
            key(out, field, 2);
            varint(out, value.len() as u64);
            out.extend_from_slice(value);
        }
        fn int(out: &mut Vec<u8>, field: u32, value: i32) {
            key(out, field, 0);
            varint(out, u64::from(value.cast_unsigned()));
        }
        fn boolean(out: &mut Vec<u8>, field: u32, value: bool) {
            key(out, field, 0);
            varint(out, u64::from(value));
        }
        let mut out = Vec::new();
        if let Some(seed) = self.seed {
            int(&mut out, 1, seed);
        }
        if let Some(unlock_all) = self.unlock_all {
            boolean(&mut out, 2, unlock_all);
        }
        if let Some(fragment) = &self.tcp_fragment {
            let mut item = Vec::new();
            if let Some(enable) = fragment.enable {
                boolean(&mut item, 1, enable);
            }
            if let Some(max_sleep_ms) = fragment.max_sleep_ms {
                int(&mut item, 2, max_sleep_ms);
            }
            bytes(&mut out, 3, &item);
        }
        if let Some(nonce) = &self.nonce {
            let mut item = Vec::new();
            if let Some(kind) = nonce.kind {
                int(&mut item, 1, nonce_type_value(kind));
            }
            if let Some(apply) = nonce.apply_to_all_udp_packet {
                boolean(&mut item, 2, apply);
            }
            if let Some(min_len) = nonce.min_len {
                int(&mut item, 3, min_len);
            }
            if let Some(max_len) = nonce.max_len {
                int(&mut item, 4, max_len);
            }
            for value in &nonce.custom_hex_strings {
                bytes(&mut item, 5, value.as_bytes());
            }
            bytes(&mut out, 4, &item);
        }
        if let Some(padding) = &self.padding {
            let mut item = Vec::new();
            if let Some(len) = padding.max_middle_padding_len {
                int(&mut item, 1, len);
            }
            if let Some(len) = padding.max_end_padding_len {
                int(&mut item, 2, len);
            }
            bytes(&mut out, 5, &item);
        }
        if let Some(low) = &self.low_entropy {
            let mut item = Vec::new();
            if let Some(mode) = low.mode {
                int(&mut item, 1, low_entropy_mode_value(mode));
            }
            if let Some(rotation) = low.mask_rotation {
                int(&mut item, 2, mask_rotation_value(rotation));
            }
            bytes(&mut out, 6, &item);
        }
        out
    }
}

fn nonce_type_value(value: MieruNonceType) -> i32 {
    match value {
        MieruNonceType::Random => 0,
        MieruNonceType::Printable => 1,
        MieruNonceType::PrintableSubset => 2,
        MieruNonceType::Fixed => 3,
    }
}

fn low_entropy_mode_value(value: MieruLowEntropyMode) -> i32 {
    match value {
        MieruLowEntropyMode::Off => 0,
        MieruLowEntropyMode::Mode32 => 1,
        MieruLowEntropyMode::Mode40 => 2,
        MieruLowEntropyMode::Mode48 => 3,
        MieruLowEntropyMode::Mode56 => 4,
    }
}

fn mask_rotation_value(value: MieruMaskRotation) -> i32 {
    match value {
        MieruMaskRotation::None => 0,
        MieruMaskRotation::Right(n) => i32::from(n),
        MieruMaskRotation::Left(n) => i32::from(n) * 16,
    }
}

impl MieruSpec {
    /// Recompute [`Self::endpoint`] from the first server. The only writer of the cached endpoint.
    pub fn refresh_endpoint(&mut self) {
        self.endpoint = self.derive_endpoint();
    }

    fn derive_endpoint(&self) -> crate::Endpoint {
        self.servers.first().map_or_else(
            || crate::Endpoint {
                host: String::new(),
                port: 1,
            },
            |server| crate::Endpoint {
                host: server.host.as_str().to_owned(),
                port: server.first_port(),
            },
        )
    }

    /// The first server's first port. See [`ServerSpec::endpoint`](crate::ServerSpec::endpoint).
    #[must_use]
    pub fn first_server(&self) -> Option<&MieruServer> {
        self.servers.first()
    }

    /// The address and port the catalogue's columns show.
    #[must_use]
    pub fn endpoint(&self) -> &crate::Endpoint {
        &self.endpoint
    }

    /// The IP literals of every server, for `route_exclude_address` (`ADR-0251` decision 5).
    ///
    /// A domain is deliberately absent: the compiler refuses a non-literal route exclusion, and the
    /// only protection a domain has is `process_path`. The caller must therefore include this
    /// sidecar's own process path as well.
    #[must_use]
    pub fn tun_bypass_endpoints(&self) -> Vec<crate::Endpoint> {
        self.servers
            .iter()
            .filter(|server| server.host.is_ip())
            .map(|server| crate::Endpoint {
                host: server.host.as_str().to_owned(),
                port: server.first_port(),
            })
            .collect()
    }

    /// Whether any server is named by a domain — the one fact that makes `process_path` the only TUN
    /// exclusion, and the condition the details panel warns about.
    #[must_use]
    pub fn has_domain_server(&self) -> bool {
        self.servers.iter().any(|server| !server.host.is_ip())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_port_binding_writes_either_a_port_or_a_range() {
        let single = MieruPortBinding::Single {
            port: 20011,
            protocol: MieruTransport::Udp,
        };
        assert_eq!(
            single.port_json(),
            serde_json::json!({"port": 20011, "protocol": "UDP"})
        );
        let range = MieruPortBinding::Range {
            begin: 20000,
            end: 20010,
            protocol: MieruTransport::Tcp,
        };
        assert_eq!(
            range.port_json(),
            serde_json::json!({"portRange": "20000-20010", "protocol": "TCP"})
        );
    }

    #[test]
    fn only_ip_servers_become_tun_exclusions() {
        let spec = MieruSpec {
            profile_name: "p".into(),
            user: MieruUser {
                name: "u".into(),
                password: SecretString::new("secret"),
            },
            servers: vec![
                MieruServer {
                    host: MieruHost::Ip("203.0.113.10".into()),
                    port_bindings: vec![MieruPortBinding::Single {
                        port: 443,
                        protocol: MieruTransport::Tcp,
                    }],
                },
                MieruServer {
                    host: MieruHost::Domain("example.com".into()),
                    port_bindings: vec![MieruPortBinding::Range {
                        begin: 20000,
                        end: 20010,
                        protocol: MieruTransport::Tcp,
                    }],
                },
            ],
            endpoint: crate::Endpoint {
                host: "203.0.113.10".into(),
                port: 443,
            },
            mtu: None,
            multiplexing: None,
            handshake_mode: None,
            traffic_pattern: None,
            source: crate::SourceMeta {
                source_kind: crate::SourceKind::Manual,
                source_name: None,
                imported_at_ms: 0,
                original_format: crate::ImportFormat::Uri,
            },
        };
        let exclusions = spec.tun_bypass_endpoints();
        assert_eq!(exclusions.len(), 1);
        assert_eq!(exclusions[0].host, "203.0.113.10");
        assert_eq!(exclusions[0].port, 443);
        assert!(spec.has_domain_server());
    }

    #[test]
    fn the_mask_rotation_is_the_protobuf_table_and_not_an_ordinal() {
        assert_eq!(
            MieruMaskRotation::from_proto(0),
            Some(MieruMaskRotation::None)
        );
        assert_eq!(
            MieruMaskRotation::from_proto(7),
            Some(MieruMaskRotation::Right(7))
        );
        assert_eq!(
            MieruMaskRotation::from_proto(112),
            Some(MieruMaskRotation::Left(7))
        );
        assert_eq!(MieruMaskRotation::from_proto(17), None);
        assert_eq!(
            MieruMaskRotation::Left(7).as_str(),
            "LOW_ENTROPY_MASK_ROTATE_LEFT_7"
        );
        assert_eq!(
            MieruMaskRotation::parse("LOW_ENTROPY_MASK_ROTATE_RIGHT_3"),
            Some(MieruMaskRotation::Right(3))
        );
    }

    #[test]
    fn the_traffic_pattern_encodes_back_to_the_same_protobuf_bytes() {
        let pattern = MieruTrafficPattern {
            seed: Some(1),
            unlock_all: Some(true),
            tcp_fragment: Some(MieruTcpFragment {
                enable: Some(true),
                max_sleep_ms: Some(10),
            }),
            nonce: Some(MieruNoncePattern {
                kind: Some(MieruNonceType::Printable),
                apply_to_all_udp_packet: Some(true),
                min_len: Some(6),
                max_len: Some(8),
                custom_hex_strings: Vec::new(),
            }),
            padding: Some(MieruPaddingPattern {
                max_middle_padding_len: Some(64),
                max_end_padding_len: Some(128),
            }),
            low_entropy: Some(MieruLowEntropyPattern {
                mode: Some(MieruLowEntropyMode::Mode32),
                mask_rotation: Some(MieruMaskRotation::Right(7)),
            }),
        };
        // The bytes upstream's `export config simple` produced for this exact pattern.
        let expected = [
            8, 1, 16, 1, 26, 4, 8, 1, 16, 10, 34, 8, 8, 1, 16, 1, 24, 6, 32, 8, 42, 5, 8, 64, 16,
            128, 1, 50, 4, 8, 1, 16, 7,
        ];
        assert_eq!(pattern.to_proto_bytes(), expected);
    }

    #[test]
    fn the_traffic_pattern_is_written_in_protojson_camel_case() {
        let pattern = MieruTrafficPattern {
            seed: Some(42),
            unlock_all: Some(true),
            tcp_fragment: Some(MieruTcpFragment {
                enable: Some(true),
                max_sleep_ms: Some(10),
            }),
            nonce: Some(MieruNoncePattern {
                kind: Some(MieruNonceType::Printable),
                apply_to_all_udp_packet: Some(true),
                min_len: Some(6),
                max_len: Some(8),
                custom_hex_strings: Vec::new(),
            }),
            padding: Some(MieruPaddingPattern {
                max_middle_padding_len: Some(64),
                max_end_padding_len: Some(128),
            }),
            low_entropy: Some(MieruLowEntropyPattern {
                mode: Some(MieruLowEntropyMode::Mode32),
                mask_rotation: Some(MieruMaskRotation::Right(7)),
            }),
        };
        let json = pattern.json();
        assert_eq!(json["seed"], 42);
        assert_eq!(json["unlockAll"], true);
        assert_eq!(json["tcpFragment"]["maxSleepMs"], 10);
        assert_eq!(json["nonce"]["type"], "NONCE_TYPE_PRINTABLE");
        assert_eq!(json["nonce"]["applyToAllUDPPacket"], true);
        assert_eq!(json["padding"]["maxMiddlePaddingLen"], 64);
        assert_eq!(json["lowEntropy"]["mode"], "LOW_ENTROPY_MODE_32");
        assert_eq!(
            json["lowEntropy"]["maskRotation"],
            "LOW_ENTROPY_MASK_ROTATE_RIGHT_7"
        );
        assert!(json.get("udp").is_none());
    }
}
