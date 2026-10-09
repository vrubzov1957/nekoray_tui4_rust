//! The self-contained WARP node: credentials live **inside** the spec (`ADR-0117`).
//!
//! Iteration 39's rollback: a WARP node is an ordinary server row whose `spec_json` carries
//! everything the runtime needs to build the tunnel — the same rule a VLESS row follows with its
//! uuid. Nothing points at a profile catalogue, nothing points at a `0600` file; a row copied to
//! another machine through `ConfigBackupV1` tunnels when it gets there.
//!
//! The three data types this module owns were written by the registrar and the importer (which stay
//! in `neko-runtime`); they moved here because `neko-domain` cannot depend on `neko-runtime` and the
//! spec embeds them. Their serde shapes are unchanged — `account.json` and `profiles/<id>.json`
//! written by an earlier build still round-trip through [`MasqueAccount`] and [`WarpSecretsFile`],
//! which is what the one-shot data fold reads.

use crate::server::{Endpoint, SecretString, SourceMeta};
use crate::{ErrorCode, PublicError};
use serde::{Deserialize, Serialize};

/// The name the group a WARP node is acquired into is created with.
///
/// A **default**, not an identity: since `ADR-0117` a WARP group is an ordinary `groups` row carrying
/// the `warp_label` flag, and the flag — never the name — is what makes `a` open the acquire modal
/// and what pins the group to the front of the walk. The name is what the user sees, and it is only
/// used when this product creates the group itself; a user who renames it keeps the behaviour.
pub const WARP_GROUP_NAME: &str = "WARP";

/// The protocol a WARP node's tunnel speaks.
///
/// The transport is a property of the **registration** (Cloudflare stores one key type per device),
/// and it decides which engine renders the tunnel: WireGuard rides the xray sidecar that already
/// carries xhttp, MASQUE rides `usque` (`ADR-0099`).
///
/// It is a *request* type as well as a stored one: the acquire modal's second row picks it, and
/// `WarpAcquireRequest::Generate` carries it to the registrar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpTunnelKind {
    /// WireGuard, with the node's decoy chain rendered as Xray `finalmask` noise.
    ///
    /// Spelled out rather than derived: `rename_all = "snake_case"` renders `WireGuard` as
    /// `wire_guard`, and the wire name is a value stored on the node — it is not a display string to
    /// be prettified.
    #[serde(rename = "wireguard")]
    WireGuard,
    /// MASQUE (HTTP/3 or HTTP/2), `usque`'s protocol.
    Masque,
}

impl WarpTunnelKind {
    /// The stable string this transport is stored and rendered as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WireGuard => "wireguard",
            Self::Masque => "masque",
        }
    }
}

/// A MASQUE device, as `usque` v4.2.1's `config.Config` names the fields (`ADR-0078` decision 1).
///
/// Two fields are secrets ([`SecretString`]); the other eight are what a diagnostic may show. The
/// type was `WarpAccount` in `neko-runtime` before it moved here; the serde names are the file
/// format's names and did not change with the move.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasqueAccount {
    /// `private_key` — the MASQUE signing key, SEC1 DER in standard base64. A secret.
    #[serde(rename = "private_key")]
    pub private_key: SecretString,
    /// `id` — the device identifier. Not a secret: it is a name the API and `doctor` both display.
    #[serde(rename = "id")]
    pub device_id: String,
    /// `access_token` — the device token. A secret.
    #[serde(rename = "access_token")]
    pub access_token: SecretString,
    /// `endpoint_pub_key` — the PEM the endpoint is pinned against. Public by definition.
    #[serde(rename = "endpoint_pub_key")]
    pub endpoint_pub_key: String,
    /// `endpoint_v4` — the address used for the HTTP/3 (QUIC) transport.
    #[serde(rename = "endpoint_v4")]
    pub endpoint_v4: String,
    /// `endpoint_v6` — the `IPv6` counterpart of `endpoint_v4`; empty on a host that cannot use it.
    #[serde(rename = "endpoint_v6")]
    pub endpoint_v6: String,
    /// `endpoint_h2_v4` — the address used for the HTTP/2 (TCP) transport.
    #[serde(rename = "endpoint_h2_v4")]
    pub endpoint_h2_v4: String,
    /// `endpoint_h2_v6` — the `IPv6` counterpart of `endpoint_h2_v4`.
    #[serde(rename = "endpoint_h2_v6")]
    pub endpoint_h2_v6: String,
    /// `ipv4` — the address assigned to this device inside the tunnel.
    #[serde(rename = "ipv4")]
    pub ipv4: String,
    /// `ipv6` — the `IPv6` address assigned inside the tunnel.
    #[serde(rename = "ipv6")]
    pub ipv6: String,
    /// When this product wrote the record, in Unix milliseconds.
    #[serde(default)]
    pub created_at_ms: i64,
}

impl std::fmt::Debug for MasqueAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MasqueAccount")
            .field("device_id", &self.device_id)
            .field("access_token", &"<redacted>")
            .field("private_key", &"<redacted>")
            .field("endpoint_pub_key", &self.endpoint_pub_key)
            .field("endpoint_v4", &self.endpoint_v4)
            .field("endpoint_v6", &self.endpoint_v6)
            .field("endpoint_h2_v4", &self.endpoint_h2_v4)
            .field("endpoint_h2_v6", &self.endpoint_h2_v6)
            .field("ipv4", &self.ipv4)
            .field("ipv6", &self.ipv6)
            .field("created_at_ms", &self.created_at_ms)
            .finish()
    }
}

impl std::fmt::Display for MasqueAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `Display` is what a `{}` in a log statement reaches for: a summary, never a value.
        write!(f, "warp device {} ({})", self.device_id, self.ipv4)
    }
}

impl MasqueAccount {
    /// Whether this account is usable: the identifiers the engine needs are present and the endpoint
    /// it will dial is an address.
    #[must_use]
    pub fn is_usable(&self) -> bool {
        self.unusable_because().is_none()
    }

    /// Why the account is unusable, in a sentence, or `None` when it is fine.
    ///
    /// Reported one problem at a time and in the order the engine would hit them, so the message is
    /// about the first thing that is actually wrong rather than a list.
    #[must_use]
    pub fn unusable_because(&self) -> Option<&'static str> {
        if self.device_id.trim().is_empty() {
            return Some("the account has no device id");
        }
        if self.access_token.expose().is_empty() {
            return Some("the account has no access token");
        }
        if self.private_key.expose().is_empty() {
            return Some("the account has no private key");
        }
        if self.endpoint_pub_key.trim().is_empty() {
            return Some("the account has no endpoint public key");
        }
        if self.endpoint_v4.parse::<std::net::IpAddr>().is_err() {
            return Some("the account's endpoint_v4 is not an IP address");
        }
        if self.endpoint_h2_v4.parse::<std::net::IpAddr>().is_err() {
            return Some("the account's endpoint_h2_v4 is not an IP address");
        }
        None
    }
}

/// A WireGuard device: everything the Xray renderer needs and nothing it does not.
///
/// Field names follow the *WireGuard* vocabulary rather than Xray's, because the registrar and the
/// importer write this type and only the renderer reads it — one translation, in one place.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WgAccount {
    /// The device's private key, standard base64 of 32 raw bytes. A secret.
    pub private_key: SecretString,
    /// The IPv4 address assigned inside the tunnel, without a prefix length.
    #[serde(default)]
    pub address_v4: String,
    /// The IPv6 address inside the tunnel, without a prefix length. May be empty.
    #[serde(default)]
    pub address_v6: String,
    /// The peer's public key. Public by definition; equals [`WARP_PEER_PUBLIC_KEY`] for WARP.
    pub peer_public_key: String,
    /// The tunnel MTU. 1280 in every profile in the corpus.
    #[serde(default = "default_mtu")]
    pub mtu: u16,
    /// The WireGuard `client_id` — Xray's `reserved`. Three bytes when present.
    ///
    /// Present only on a profile this product registered (`config.client_id` in the API answer) or
    /// on one whose `.conf` carries a `Reserved` line. Its absence is ordinary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved: Option<Vec<u8>>,
    /// The Cloudflare device id. Empty for an imported profile — an import has no device here.
    #[serde(default)]
    pub device_id: String,
    /// The device token. A secret. Empty for an imported profile.
    #[serde(default = "empty_secret")]
    pub access_token: SecretString,
    /// The ports the registration advertised, in its order. Empty for an imported profile.
    #[serde(default)]
    pub endpoint_ports: Vec<u16>,
    /// When this product wrote the record, in Unix milliseconds.
    #[serde(default)]
    pub created_at_ms: i64,
}

/// The MTU every profile in the corpus uses; also Xray's own default for the WireGuard outbound.
fn default_mtu() -> u16 {
    1280
}

/// An absent secret, for a field an imported profile legitimately does not carry.
///
/// A named function rather than `SecretString::default()` because `SecretString` deliberately has
/// no `Default`: an empty secret should be written out where it is meant, not conjured by a derive.
fn empty_secret() -> SecretString {
    SecretString::new("")
}

/// The peer public key every WARP WireGuard profile dials: Cloudflare's stable gateway key.
pub const WARP_PEER_PUBLIC_KEY: &str = "bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=";

impl std::fmt::Debug for WgAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WgAccount")
            .field("private_key", &"<redacted>")
            .field("address_v4", &self.address_v4)
            .field("address_v6", &self.address_v6)
            .field("peer_public_key", &self.peer_public_key)
            .field("mtu", &self.mtu)
            .field("reserved", &self.reserved.as_ref().map(Vec::len))
            .field("device_id", &self.device_id)
            .field("access_token", &"<redacted>")
            .field("endpoint_ports", &self.endpoint_ports)
            .field("created_at_ms", &self.created_at_ms)
            .finish()
    }
}

impl WgAccount {
    /// A redacted one-line description for `doctor` and the details panel.
    #[must_use]
    pub fn describe(&self) -> String {
        format!(
            "wireguard device {} ({}{})",
            if self.device_id.is_empty() {
                "imported"
            } else {
                &self.device_id
            },
            self.address_v4,
            if self.address_v6.is_empty() {
                String::new()
            } else {
                format!(", {}", self.address_v6)
            }
        )
    }

    /// Whether the renderer has what it needs: a key, a peer key, and at least one address family.
    #[must_use]
    pub fn is_usable(&self) -> bool {
        self.unusable_because().is_none()
    }

    /// Why this account cannot be launched, in a sentence, or `None`.
    #[must_use]
    pub fn unusable_because(&self) -> Option<&'static str> {
        if self.private_key.expose().is_empty() {
            return Some("the profile has no private key");
        }
        if self.peer_public_key.trim().is_empty() {
            return Some("the profile has no peer public key");
        }
        if self.address_v4.trim().is_empty() && self.address_v6.trim().is_empty() {
            return Some("the profile has no tunnel address");
        }
        None
    }
}

/// One part of a decoy chain, before it becomes bytes.
///
/// `Serialize`/`Deserialize` because a node's decoy is part of its `spec_json`: the recipe is a
/// property of the tunnel (`ADR-0089`'s rule applied to WARP), and losing it after a restore is the
/// 0-of-6 case measured in iteration 35. The representation is externally tagged — `{"bytes":[…]}`
/// and `{"random":N}` — because internally-tagged serde flattens *struct* variants only and a
/// newtype over a primitive fails at serialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecoyPart {
    /// `<b 0x…>` — literal bytes.
    Bytes(Vec<u8>),
    /// `<r N>` — `N` bytes drawn at connect time.
    Random(u16),
}

impl DecoyPart {
    /// How many bytes this part contributes at minimum, for the "is this chain plausible" check.
    #[must_use]
    pub fn min_len(&self) -> usize {
        match self {
            Self::Bytes(bytes) => bytes.len(),
            Self::Random(count) => usize::from(*count),
        }
    }
}

/// The built-in QUIC-masquerade `I1` chain, as hex, for a node this product generates.
///
/// The bytes are the long-header QUIC Initial from the `XrayWARP_11.json` that measured 8 of 8 on
/// the blocked egress (iteration 35). A generated node needs *some* chain — measured, one without
/// tunnels as badly as one with no `finalmask` at all — so the default is a measured one rather
/// than a constructed guess. A node may replace it with an imported or custom chain.
pub const DEFAULT_QUIC_CHAIN: &str = "c70000000101ee00004052dce5fd8b7962ba5c6a03d50565ac10d5cf625b0504d3dd5fc9d3e1e620bb4fd278dd951bb491a144244d01fd9decd226554690447e87773fb6e5212d09e8a5aa2cd9a2a3e25325b5b81264b0a2c315594e05";

/// The junk count and range every generated node starts with: `Jc × rand(40–70)`, the pair measured
/// alongside the chain (iteration 35). Isolated from the chain because the two are one recipe and
/// the measurement is that neither half works reliably alone.
pub const DEFAULT_JC: u16 = 4;
pub const DEFAULT_JMIN: u16 = 40;
pub const DEFAULT_JMAX: u16 = 70;

/// A node's decoy: the `I` chain plus the junk parameters.
///
/// `Serialize`/`Deserialize` for the same reason as [`DecoyPart`]: the recipe is part of the spec,
/// and a node that forgot its recipe after a restore is the 0-of-6 case measured in iteration 35.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WarpDecoy {
    /// The chain parts, in the order the node declares them (`I1`, then `I2`, …).
    pub chain: Vec<DecoyPart>,
    /// `Jc` — how many junk packets follow the chain.
    pub jc: u16,
    /// `Jmin`/`Jmax` — the junk size range, inclusive.
    pub jmin: u16,
    pub jmax: u16,
}

impl WarpDecoy {
    /// A node with no decoy at all.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// The built-in QUIC-masquerade recipe a generated node starts with.
    ///
    /// Falls back to [`Self::none`] only if the constant above stopped parsing, which a test pins;
    /// the fallback is written out rather than an `expect` so a corrupted constant cannot panic a
    /// launcher.
    #[must_use]
    pub fn default_quic() -> Self {
        match Self::parse_chain(&format!("<b 0x{DEFAULT_QUIC_CHAIN}>")) {
            Ok(chain) => Self::from_parts(chain, DEFAULT_JC, DEFAULT_JMIN, DEFAULT_JMAX),
            Err(_) => Self::none(),
        }
    }

    /// Whether this decoy would render an empty `noise` array — which is **not** the same as "no
    /// decoy": measured, an empty `noise` list tunnels exactly as badly as no `finalmask` at all
    /// (0 of 8 both ways). The renderer treats this as a refusal rather than as a silent no-op.
    #[must_use]
    pub fn is_effectively_empty(&self) -> bool {
        self.chain.is_empty() && self.jc == 0
    }

    /// Total minimum bytes the chain contributes, for `doctor` and for the label heuristic.
    #[must_use]
    pub fn chain_len(&self) -> usize {
        self.chain.iter().map(DecoyPart::min_len).sum()
    }

    /// Parse one `I<n>` line into its parts.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ParseFailed`] on an unknown token, on a token that is not closed, or on hex
    /// that is not hex. Every one of those names the token in `detail`: a chain that renders short
    /// is a node that silently fails to tunnel, which is far more expensive to diagnose than a
    /// refusal at import time.
    pub fn parse_chain(line: &str) -> Result<Vec<DecoyPart>, PublicError> {
        let mut parts = Vec::new();
        let mut rest = line.trim();
        while !rest.is_empty() {
            let Some(open) = rest.find('<') else {
                // Text between tokens is not part of AmneziaWG's grammar; a chain that carries any
                // is one this compiler does not understand, and guessing would be a silent
                // shortfall.
                return Err(PublicError::new(
                    ErrorCode::ParseFailed,
                    "the decoy chain carries text outside its tokens",
                )
                .detail(format!("unexpected {:?}", truncate(rest))));
            };
            if open != 0 {
                return Err(PublicError::new(
                    ErrorCode::ParseFailed,
                    "the decoy chain carries text outside its tokens",
                )
                .detail(format!("unexpected {:?}", truncate(&rest[..open]))));
            }
            let after = &rest[open + 1..];
            let Some(close) = after.find('>') else {
                return Err(PublicError::new(
                    ErrorCode::ParseFailed,
                    "the decoy chain has an unclosed token",
                )
                .detail(format!("starts {:?}", truncate(&rest[open..]))));
            };
            let token = &after[..close];
            let (kind, argument) = match token.split_once(' ') {
                Some((kind, argument)) => (kind, argument.trim()),
                None => (token, ""),
            };
            match kind {
                "b" => {
                    let hex = argument
                        .strip_prefix("0x")
                        .or_else(|| argument.strip_prefix("0X"))
                        .unwrap_or(argument);
                    let bytes = decode_hex(hex).map_err(|reason| {
                        PublicError::new(
                            ErrorCode::ParseFailed,
                            "the decoy chain has a byte token that is not hex",
                        )
                        .detail(format!("<b …>: {reason}"))
                    })?;
                    if bytes.is_empty() {
                        return Err(PublicError::new(
                            ErrorCode::ParseFailed,
                            "the decoy chain has an empty byte token",
                        )
                        .detail("<b 0x> carries no bytes".to_owned()));
                    }
                    parts.push(DecoyPart::Bytes(bytes));
                }
                "r" => {
                    let count: u16 = argument.parse().map_err(|_| {
                        PublicError::new(
                            ErrorCode::ParseFailed,
                            "the decoy chain has a random token that is not a count",
                        )
                        .detail(format!("<r {argument}>"))
                    })?;
                    parts.push(DecoyPart::Random(count));
                }
                other => {
                    return Err(PublicError::new(
                        ErrorCode::ParseFailed,
                        format!("the decoy chain uses a token this build cannot render: <{other}>"),
                    )
                    .detail(
                        "AmneziaWG's `<t>` (timestamp) and `<c>` (counter) have no equivalent in \
                         Xray's `finalmask` noise, and rendering the chain without them would send \
                         a decoy that is not the one this node describes",
                    ));
                }
            }
            rest = after[close + 1..].trim_start();
        }
        Ok(parts)
    }

    /// Build a decoy from an already-parsed chain and the junk parameters.
    #[must_use]
    pub fn from_parts(chain: Vec<DecoyPart>, jc: u16, jmin: u16, jmax: u16) -> Self {
        Self {
            chain,
            jc,
            jmin,
            jmax,
        }
    }

    /// A short label for the UI — never the bytes.
    ///
    /// Three shapes are recognised because they are the three the corpus and the generator produce:
    /// a QUIC Initial (a long-header first byte with version 1), a SIP request (`INVITE `, the
    /// `WARPm3_49` mask), and everything else. The label is a **hint for a human**, not a
    /// classifier anything branches on.
    #[must_use]
    pub fn label(&self) -> &'static str {
        if self.is_effectively_empty() {
            return "none";
        }
        match self.chain.first() {
            Some(DecoyPart::Bytes(bytes)) if looks_like_quic_initial(bytes) => "quic",
            Some(DecoyPart::Bytes(bytes))
                if bytes.starts_with(b"INVITE ") || bytes.starts_with(b"SIP/") =>
            {
                "sip"
            }
            _ => "custom",
        }
    }
}

/// Whether `bytes` opens the way a QUIC Initial does: the long-header form bit, the fixed bit, and
/// version 1.
///
/// A three-bit test rather than a parse — this decides a display label, and a stricter test would
/// only turn a label into a refusal.
fn looks_like_quic_initial(bytes: &[u8]) -> bool {
    bytes.len() >= 5 && bytes[0] & 0x80 != 0 && bytes[0] & 0x40 != 0 && bytes[1..5] == [0, 0, 0, 1]
}

/// Decode a hex string, with the reason on failure.
fn decode_hex(text: &str) -> Result<Vec<u8>, String> {
    if text.len() % 2 != 0 {
        return Err(format!("{text} carries an odd number of hex digits"));
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let bytes = text.as_bytes();
    for pair in bytes.chunks(2) {
        let hi = (pair[0] as char)
            .to_digit(16)
            .ok_or_else(|| format!("{:?} is not a hex digit", pair[0] as char))?;
        let lo = (pair[1] as char)
            .to_digit(16)
            .ok_or_else(|| format!("{:?} is not a hex digit", pair[1] as char))?;
        out.push(((hi << 4) | lo) as u8);
    }
    Ok(out)
}

/// Shorten a string for an error `detail`, keeping the head where the token starts.
fn truncate(text: &str) -> std::borrow::Cow<'_, str> {
    if text.len() <= 48 {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(format!("{}…", &text[..48]))
    }
}

/// A Cloudflare WARP tunnel over WireGuard, as a self-contained ordinary node (`ADR-0117`).
///
/// The node **is** the tunnel: `tunnel` is what [`crate::server::ServerSpec::endpoint`] answers and
/// what the table's `address` column, the search key and the geo lookup are all about. The
/// credentials ride in `account`, the measured recipe in `decoy`; there is no `profile_id`, and the
/// sidecar's loopback port is chosen from the ordinary AUX pool at start time and never stored.
#[derive(Clone, Serialize, Deserialize)]
pub struct WgWarpSpec {
    /// What the node is: the Cloudflare endpoint the tunnel is built to.
    pub tunnel: Endpoint,
    /// The WireGuard device: keys, addresses, MTU, `reserved`.
    pub account: WgAccount,
    /// The measured `finalmask` recipe. Part of the node, not of the engine: dropping it turns a
    /// working tunnel into a hard hang (iteration 35).
    pub decoy: WarpDecoy,
    pub source: SourceMeta,
}

impl std::fmt::Debug for WgWarpSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WgWarpSpec")
            .field("tunnel", &self.tunnel)
            .field("account", &self.account)
            .field("decoy", &self.decoy)
            .field("source", &self.source)
            .finish()
    }
}

/// A Cloudflare WARP tunnel over MASQUE, as a self-contained ordinary node (`ADR-0117`).
#[derive(Clone, Serialize, Deserialize)]
pub struct MasqueWarpSpec {
    /// What the node is: the Cloudflare endpoint the tunnel is built to.
    pub tunnel: Endpoint,
    /// The MASQUE device: the ten-field `usque` account.
    pub account: MasqueAccount,
    /// The measured `finalmask` recipe; same rule as the WireGuard side.
    pub decoy: WarpDecoy,
    pub source: SourceMeta,
}

impl std::fmt::Debug for MasqueWarpSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MasqueWarpSpec")
            .field("tunnel", &self.tunnel)
            .field("account", &self.account)
            .field("decoy", &self.decoy)
            .field("source", &self.source)
            .finish()
    }
}

/// The serde shape of the **file** a pre-39 build kept its secrets in (`profiles/<id>.json`).
///
/// The fold (iteration 39's one-shot migration) reads it; nothing else may. The variants' serde
/// names — `masque`, `wire_guard` — are the old `WarpSecrets` enum's `rename_all = "snake_case"`
/// spellings, and the fold depends on them byte-for-byte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpSecretsFile {
    /// A MASQUE profile — `usque`'s ten-field account.
    Masque(MasqueAccount),
    /// A WireGuard profile — an Xray `wireguard` outbound plus a decoy.
    WireGuard(WgMaterialFile),
}

/// The old `WireGuardMaterial`'s shape: account, decoy, and the chosen dial host.
///
/// The endpoint host moved into the node's `tunnel` endpoint; the fold carries it across.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WgMaterialFile {
    pub account: WgAccount,
    pub decoy: WarpDecoy,
    /// The address the profile dialled, **without** a port. Always a literal IPv4 from the pool.
    pub endpoint: String,
}
