#![allow(clippy::doc_markdown)]

//! Reading a `wg-quick` / AmneziaWG `.conf` into this workspace's vocabulary.
//!
//! # What a `.conf` is, and why it is not "a WireGuard config"
//!
//! The files this was built against are AmneziaWG: a `wg-quick` file plus obfuscation parameters —
//! `S1…S4` (header protection), `H1…H4` (header types), `Jc/Jmin/Jmax` (junk) and `I1…I5` (the decoy
//! chain), with AmneziaWG 3.x adding `HeaderProtectionKey`, `ContentPaddingAddition` and a set of
//! timing ranges. The acquisition path and the smart importer both read them, and they must read
//! them the same way: this module is the one grammar.
//!
//! # Two answers, one grammar
//!
//! A `.conf` is one of two node kinds, and [`parse_wireguard`] says which ([`WgConf`]):
//!
//! * A profile that is **vanilla WireGuard** to the wire — Cloudflare's WARP peer, or any server
//!   whose `S` is zero and whose `H` is `1..4`. Its `Jc/Jmin/Jmax`/`I1…I5` are the `finalmask`
//!   *decoy* Xray's WireGuard outbound renders, and it becomes a [`WgImport`].
//! * A profile that needs AmneziaWG's packet reshaping — any `S ≠ 0`, an `H` off `1..4`, or any 3.x
//!   field. Xray's outbound has no field for that, so it becomes an [`AwgImport`] and runs on the
//!   `sing-box-lx` sidecar (`ADR-0209`).
//!
//! The WARP **acquisition** path is stricter on purpose ([`parse`]): a node it writes into the WARP
//! group must be a Cloudflare device, so an AWG profile is refused there by name rather than
//! imported into a group whose engine cannot run it.
//!
//! # Why the split is by field and not by `Jc`
//!
//! `Jc/Jmin/Jmax` are present in *both* kinds: WARP itself answers `Jc = 4`-shaped junk packets, and
//! that is exactly the decoy a WARP node needs. Treating junk as proof of AmneziaWG would migrate
//! the working WARP path onto a different engine; treating `S`/`H`/3.x as the proof is what the two
//! engines actually disagree about.

use crate::{
    AwgObfuscation, DEFAULT_WG_MTU, DecoyPart, Endpoint, ErrorCode, PublicError, SecretString,
    SourceMeta, WARP_PEER_PUBLIC_KEY, WarpDecoy, WgAccount, WgRange,
};

/// The WireGuard endpoint host names that are **not** dialable and must be replaced by an address.
///
/// `engage.cloudflareclient.com` is the name Cloudflare's own client dials. Measured: on the network
/// this was built for it is blocked (an endpoint spelled with it answered 0 of 1, while the same
/// profile with the address form answered 6 of 6 — iteration 35, `warp-w0-findings.md` §12). It is
/// never used as an endpoint; it is recognised so the replacement can be *reported* rather than
/// happening silently.
pub const UNDIALLABLE_ENDPOINT_HOSTS: &[&str] = &[
    "engage.cloudflareclient.com",
    "engage.cloudflareclient.com.",
];

/// What an imported `.conf` produced, plus what a human should be told about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgImport {
    pub account: WgAccount,
    pub decoy: WarpDecoy,
    /// The endpoint the file named, as written. `None` when the file named none.
    pub endpoint: Option<String>,
    /// Observations that are not failures: a replaced host name, a mask that could not be carried.
    /// Empty for a file that needed no comment.
    pub notes: Vec<String>,
}

/// What a `.conf` turned out to be, once its obfuscation has been read.
///
/// The two arms are the two engines, and the difference is a fact about the file — not a choice a
/// caller makes (`ADR-0209`).
#[derive(Debug, Clone, PartialEq, Eq)]
// A two-variant parser result: exactly one of these exists per call and it is consumed
// immediately, so boxing the larger one would add an allocation and a deref to every ordinary
// `.conf` import for no benefit. The enum is a return type, not a stored field (`ADR-0209`).
#[allow(clippy::large_enum_variant)]
pub enum WgConf {
    /// Vanilla WireGuard: a WARP profile or a plain server. Rendered by Xray's `wireguard`
    /// outbound plus its `finalmask` decoy.
    Wireguard(WgImport),
    /// AmneziaWG: the packet format itself is reshaped. Rendered by the `sing-box-lx` sidecar.
    Amnezia(AwgImport),
}

/// An imported AmneziaWG profile, before the importer attaches its [`SourceMeta`].
///
/// A separate type from [`AwgSpec`] for one reason: the parser reads a file and does not know where
/// the file came from. [`AwgImport::into_spec`] is the one step that adds the provenance, and it is
/// the importer's call site, so a spec can never be built with an invented source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwgImport {
    /// The peer endpoint, already required to be a literal address (`ADR-0209`): a name would be
    /// resolved outside the tunnel, before the handshake exists.
    pub tunnel: Endpoint,
    /// The device facts WireGuard and AmneziaWG share.
    pub account: WgAccount,
    /// `PersistentKeepalive` as written — a number or, under 3.x, a `min-max` range.
    pub keepalive: Option<WgRange>,
    /// `AllowedIPs`, as written. Empty means the usual client route.
    pub allowed_ips: Vec<String>,
    /// The obfuscation parameters, every one of them.
    pub obfuscation: AwgObfuscation,
}

impl AwgImport {
    /// Attach where the profile came from, producing the node the runtime renders.
    #[must_use]
    pub fn into_spec(self, source: SourceMeta) -> crate::AwgSpec {
        crate::AwgSpec {
            tunnel: self.tunnel,
            account: self.account,
            keepalive: self.keepalive,
            allowed_ips: self.allowed_ips,
            obfuscation: self.obfuscation,
            source,
        }
    }
}

/// Parse a `wg-quick`/AmneziaWG file for the **WARP acquisition** path.
///
/// # Errors
///
/// [`ErrorCode::ParseFailed`] when the file is not a `wg-quick` file at all (no `PrivateKey`, no
/// `[Peer]`), and [`ErrorCode::WarpProfileImportRejected`] when it *is* one but cannot become a
/// WARP node — a different peer key, or AmneziaWG parameters the WARP group's engine does not
/// render. The two are different answers to the user: "this is not a config file" and "this is a
/// config for something this product runs elsewhere".
pub fn parse(text: &str) -> Result<WgImport, PublicError> {
    match parse_conf(text, true)? {
        WgConf::Wireguard(import) => Ok(import),
        // `warp_only` refuses before this point; reaching it means the classification and the
        // refusal disagree, which is a bug worth naming rather than a node to guess about.
        WgConf::Amnezia(_) => Err(PublicError::new(
            ErrorCode::WarpProfileImportRejected,
            "this is an AWG server profile and cannot join the WARP group",
        )
        .detail(
            "the profile carries AmneziaWG parameters; import it as an ordinary server instead, \
             where the `sing-box-lx` engine renders it",
        )),
    }
}

/// Parse a `wg-quick`/AmneziaWG file that may talk to any peer, not only Cloudflare.
///
/// The smart importer uses this: a plain `.conf` is the same node as a `wireguard://` link, and an
/// AmneziaWG file becomes the `Awg` node the lx sidecar renders. The answer says which of the two
/// the file is; the caller does not have to re-read the parameters to find out.
///
/// # Errors
///
/// The same two shapes as [`parse`], minus the WARP peer-key refusal, plus the AWG-specific ones: a
/// malformed obfuscation value, a missing `Endpoint` (an AWG node has no pool address to fall back
/// to), and an endpoint that is not a literal address.
pub fn parse_wireguard(text: &str) -> Result<WgConf, PublicError> {
    parse_conf(text, false)
}

fn parse_conf(text: &str, warp_only: bool) -> Result<WgConf, PublicError> {
    let fields = parse_fields(text);
    let private_key = fields.get("PrivateKey").cloned().unwrap_or_default();
    if private_key.trim().is_empty() {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "the file is not a WireGuard configuration",
        )
        .detail("no `PrivateKey` line; a wg-quick file starts with an [Interface] section"));
    }
    let peer_public_key = fields.get("PublicKey").cloned().unwrap_or_default();
    if peer_public_key.trim().is_empty() {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "the file has no `[Peer]` public key",
        )
        .detail("a wg-quick file needs a [Peer] section with a PublicKey"));
    }
    if warp_only {
        classify_warp_peer(&peer_public_key)?;
        classify_obfuscation(&fields)?;
    }

    let mut notes = Vec::new();
    let (address_v4, address_v6) = split_addresses(fields.get("Address").map(String::as_str));
    if address_v4.is_empty() && address_v6.is_empty() {
        return Err(PublicError::new(
            ErrorCode::WarpProfileImportRejected,
            "the profile has no tunnel address",
        )
        .detail("the `Address` line carries neither an IPv4 nor an IPv6 address"));
    }

    let mtu = match fields.get("MTU") {
        Some(text) => text.trim().parse::<u16>().map_err(|_| {
            PublicError::new(
                ErrorCode::WarpProfileImportRejected,
                "the profile's `MTU` is not a number",
            )
            .detail(format!("MTU = {text}"))
        })?,
        None => DEFAULT_WG_MTU,
    };

    let endpoint = fields.get("Endpoint").map(|value| value.trim().to_owned());
    let mut endpoint = endpoint.filter(|value| !value.is_empty());

    let account = WgAccount {
        private_key: SecretString::new(private_key.trim()),
        address_v4,
        address_v6,
        peer_public_key: peer_public_key.trim().to_owned(),
        mtu,
        reserved: parse_reserved(&fields),
        pre_shared_key: fields
            .get("PresharedKey")
            .map(|value| SecretString::new(value.trim()))
            .filter(|value| !value.expose().is_empty()),
        keepalive: fields
            .get("PersistentKeepalive")
            .and_then(|value| value.trim().parse::<u16>().ok()),
        device_id: String::new(),
        access_token: SecretString::new(""),
        endpoint_ports: Vec::new(),
        created_at_ms: now_ms(),
    };

    // The one branch this module exists to make. A file with any AWG-only field is the lx engine's
    // node; everything else is the WireGuard node the product already had.
    if !warp_only && awg_specific_field(&fields).is_some() {
        let obfuscation = awg_obfuscation(&fields)?;
        let Some(tunnel) = endpoint
            .as_deref()
            .and_then(split_endpoint)
            .and_then(|(host, port)| {
                host.parse::<std::net::IpAddr>().ok().map(|ip| Endpoint {
                    host: ip.to_string(),
                    port,
                })
            })
        else {
            return Err(PublicError::new(
                ErrorCode::WarpProfileImportRejected,
                "the AmneziaWG profile's `Endpoint` is missing or is not a literal address",
            )
            .detail(
                "the sidecar dials the peer before any tunnel exists, so a host name would be \
                 resolved outside the tunnel — write the peer's IP address, as Amnezia's own \
                 export does",
            ));
        };
        return Ok(WgConf::Amnezia(AwgImport {
            tunnel,
            account,
            keepalive: parse_keepalive_range(&fields)?,
            allowed_ips: parse_allowed_ips(&fields),
            obfuscation,
        }));
    }

    let mut chain: Vec<DecoyPart> = Vec::new();
    for index in 1..=5u8 {
        let key = format!("I{index}");
        let Some(line) = fields.get(&key) else {
            continue;
        };
        let parts = WarpDecoy::parse_chain(line)?;
        chain.extend(parts);
    }
    let jc = parse_optional_u16(&fields, "Jc")?;
    let jmin = parse_optional_u16(&fields, "Jmin")?;
    let jmax = parse_optional_u16(&fields, "Jmax")?;
    let decoy = WarpDecoy::from_parts(chain, jc, jmin, jmax);

    // WireSock's masking (`Id`/`Ip`/`Ib`) is a third-party scheme with no equivalent here. Measured:
    // the corpus files that carry it (and no `I` chain) render as "junk only", which is a decoy — a
    // weak one. Saying so is the honest half of "import succeeded".
    if fields.contains_key("Id") || fields.contains_key("Ip") || fields.contains_key("Ib") {
        notes.push(
            "WireSock masking (Id/Ip/Ib) was not carried over: this engine has no equivalent"
                .to_owned(),
        );
    }

    if let Some(named) = &endpoint
        && let Some(host) = named.rsplit_once(':').map(|(host, _)| host)
        && UNDIALLABLE_ENDPOINT_HOSTS
            .iter()
            .any(|bad| host.eq_ignore_ascii_case(bad))
    {
        notes.push(format!(
            "the endpoint `{named}` names a host this network does not resolve; a WARP pool address \
             will be chosen"
        ));
        endpoint = None;
    }
    if decoy.is_effectively_empty() {
        notes.push(
            "the profile carries neither a decoy chain nor junk packets: a tunnel with it is \
             unlikely to come up"
                .to_owned(),
        );
    }

    Ok(WgConf::Wireguard(WgImport {
        account,
        decoy,
        endpoint,
        notes,
    }))
}

/// Refuse a profile whose peer is not Cloudflare's: the acquisition path's rule.
fn classify_warp_peer(peer_public_key: &str) -> Result<(), PublicError> {
    if peer_public_key.trim() == WARP_PEER_PUBLIC_KEY {
        return Ok(());
    }
    Err(PublicError::new(
        ErrorCode::WarpProfileImportRejected,
        "this is not a WARP profile: the peer key is not Cloudflare's",
    )
    .detail(format!(
        "the file's [Peer] PublicKey is not the WARP peer key; it is a profile for a WireGuard or \
         AmneziaWG server, which this product's WARP group does not run (peer key ends {:?})",
        peer_public_key
            .trim()
            .chars()
            .rev()
            .take(4)
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>()
    )))
}

/// The first field that only an AmneziaWG profile carries, with its value.
///
/// `S1…S4`, an `H` off the `1..4` order, and every 3.x field. This is the classification the module
/// docs describe, and the one place it is written: the WARP refusal and the AWG branch read the same
/// function, so a profile cannot be "refused as AWG" by one and "imported as WireGuard" by the other.
fn awg_specific_field(
    fields: &std::collections::BTreeMap<String, String>,
) -> Option<(&'static str, String)> {
    for key in ["S1", "S2", "S3", "S4"] {
        if let Some(text) = fields.get(key) {
            let value = text.trim().trim_start_matches('0');
            if !value.is_empty() {
                return Some((key, text.trim().to_owned()));
            }
        }
    }
    for (key, expected) in [("H1", 1u16), ("H2", 2), ("H3", 3), ("H4", 4)] {
        if let Some(text) = fields.get(key) {
            let value = text.trim().parse::<u16>().unwrap_or(0);
            if value != 0 && value != expected {
                return Some((key, text.trim().to_owned()));
            }
        }
    }
    for key in [
        "HeaderProtectionKey",
        "ContentPaddingAddition",
        "RekeyAfterTime",
        "RekeyTimeout",
        "RejectAfterTime",
        "KeepaliveTimeout",
        "MaxHandshakeAttempts",
        "RandomTrailers",
        "DisableCookies",
    ] {
        if let Some(text) = fields.get(key)
            && !text.trim().is_empty()
        {
            return Some((key, text.trim().to_owned()));
        }
    }
    None
}

/// Refuse the WARP acquisition path's non-WARP parameters, naming the field.
fn classify_obfuscation(
    fields: &std::collections::BTreeMap<String, String>,
) -> Result<(), PublicError> {
    let Some((key, value)) = awg_specific_field(fields) else {
        return Ok(());
    };
    Err(PublicError::new(
        ErrorCode::WarpProfileImportRejected,
        format!("this is an AWG server profile: `{key} = {value}`"),
    )
    .detail(
        "Cloudflare's WARP peer is vanilla WireGuard, so header protection, non-default header \
         types and the 3.x fields must be absent or zero; a profile that sets them can only talk to \
         an AmneziaWG server, which is imported as an ordinary server and runs on the `sing-box-lx` \
         engine",
    ))
}

/// Read every obfuscation field into the engine-facing shape.
///
/// Zero is "unset" for the numeric and range fields, because that is what both the `.conf` grammar
/// and the engine mean by it; an explicit zero is therefore dropped rather than written back, so a
/// node never asks the engine for `h1: 0` when it meant "default".
fn awg_obfuscation(
    fields: &std::collections::BTreeMap<String, String>,
) -> Result<AwgObfuscation, PublicError> {
    let numeric = |key: &str| -> Result<Option<u16>, PublicError> {
        match parse_optional_u16(fields, key)? {
            0 => Ok(None),
            value => Ok(Some(value)),
        }
    };
    let range = |key: &str| -> Result<Option<WgRange>, PublicError> {
        let Some(text) = fields.get(key).map(|value| value.trim()) else {
            return Ok(None);
        };
        if text.is_empty() {
            return Ok(None);
        }
        let value = WgRange::parse(text).map_err(|reason| {
            PublicError::new(
                ErrorCode::WarpProfileImportRejected,
                format!("the profile's `{key}` is not a number or a `min-max` range"),
            )
            .detail(format!("{key} = {text}: {reason}"))
        })?;
        Ok((!value.is_zero()).then_some(value))
    };
    let raw = |key: &str| -> Option<String> {
        fields
            .get(key)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let flag = |key: &str| -> Result<Option<bool>, PublicError> {
        let Some(text) = fields.get(key).map(|value| value.trim()) else {
            return Ok(None);
        };
        parse_flag(text).map(Some).ok_or_else(|| {
            PublicError::new(
                ErrorCode::WarpProfileImportRejected,
                format!("the profile's `{key}` is not a boolean"),
            )
            .detail(format!("{key} = {text}: expected `on`/`off`"))
        })
    };

    let obfuscation = AwgObfuscation {
        jc: numeric("Jc")?,
        jmin: numeric("Jmin")?,
        jmax: numeric("Jmax")?,
        s1: numeric("S1")?,
        s2: numeric("S2")?,
        s3: numeric("S3")?,
        s4: numeric("S4")?,
        h1: range("H1")?,
        h2: range("H2")?,
        h3: range("H3")?,
        h4: range("H4")?,
        i1: raw("I1"),
        i2: raw("I2"),
        i3: raw("I3"),
        i4: raw("I4"),
        i5: raw("I5"),
        header_protection_key: fields
            .get("HeaderProtectionKey")
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(SecretString::new),
        content_padding_addition: range("ContentPaddingAddition")?,
        rekey_after_time: range("RekeyAfterTime")?,
        rekey_timeout: range("RekeyTimeout")?,
        reject_after_time: range("RejectAfterTime")?,
        keepalive_timeout: range("KeepaliveTimeout")?,
        max_handshake_attempts: range("MaxHandshakeAttempts")?,
        random_trailers: flag("RandomTrailers")?,
        disable_cookies: flag("DisableCookies")?,
    };
    obfuscation.validate().map_err(|reason| {
        PublicError::new(
            ErrorCode::WarpProfileImportRejected,
            "the profile's AmneziaWG parameters cannot be used",
        )
        .detail(reason)
    })?;
    Ok(obfuscation)
}

/// `PersistentKeepalive`, kept verbatim: 3.x writes a range there, and a `u16` field would truncate
/// it silently (which is why [`WgAccount::keepalive`] stays numeric-only).
fn parse_keepalive_range(
    fields: &std::collections::BTreeMap<String, String>,
) -> Result<Option<WgRange>, PublicError> {
    let Some(text) = fields.get("PersistentKeepalive").map(|value| value.trim()) else {
        return Ok(None);
    };
    if text.is_empty() {
        return Ok(None);
    }
    let value = WgRange::parse(text).map_err(|reason| {
        PublicError::new(
            ErrorCode::WarpProfileImportRejected,
            "the profile's `PersistentKeepalive` is not a number or a `min-max` range",
        )
        .detail(format!("PersistentKeepalive = {text}: {reason}"))
    })?;
    Ok((!value.is_zero()).then_some(value))
}

/// `AllowedIPs`, split the way the `.conf` writes it. Empty means the usual client route, which the
/// renderer supplies.
fn parse_allowed_ips(fields: &std::collections::BTreeMap<String, String>) -> Vec<String> {
    fields.get("AllowedIPs").map_or_default(|text| {
        text.split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .collect()
    })
}

/// A `.conf` boolean: Amnezia writes `on`/`off`, the WireGuard manual accepts the same words, and a
/// hand-edited file may write `true`/`1`.
fn parse_flag(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Some(true),
        "off" | "false" | "no" | "0" => Some(false),
        _ => None,
    }
}

/// `host:port` from an `Endpoint` line, keeping an IPv6 literal's brackets out of the host.
///
/// One function for both callers: the importer's `Wgx` draft and this module's AWG branch ask the
/// same question, and a second splitter is how the two would come to disagree about `[::1]:51820`.
#[must_use]
pub fn split_endpoint(raw: &str) -> Option<(String, u16)> {
    let raw = raw.trim();
    let (host, port) = raw.rsplit_once(':')?;
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() {
        return None;
    }
    let port = port.trim().parse::<u16>().ok().filter(|port| *port != 0)?;
    Some((host.to_owned(), port))
}

/// Split a `wg-quick` `Address` line into its IPv4 and IPv6 halves, without prefix lengths.
///
/// A `wg-quick` `Address` may repeat, may carry `/32` and `/128`, and may hold either family or both
/// — in either order. The renderer wants bare addresses, because it writes the prefix itself.
fn split_addresses(text: Option<&str>) -> (String, String) {
    let mut v4 = String::new();
    let mut v6 = String::new();
    for item in text.unwrap_or_default().split(',') {
        let bare = item.trim().split('/').next().unwrap_or_default().trim();
        if bare.is_empty() {
            continue;
        }
        if bare.parse::<std::net::Ipv4Addr>().is_ok() && v4.is_empty() {
            v4.push_str(bare);
        } else if bare.parse::<std::net::Ipv6Addr>().is_ok() && v6.is_empty() {
            v6.push_str(bare);
        }
    }
    (v4, v6)
}

/// A `Reserved = a,b,c` line, if present.
fn parse_reserved(fields: &std::collections::BTreeMap<String, String>) -> Option<Vec<u8>> {
    let text = fields.get("Reserved")?;
    let bytes: Vec<u8> = text
        .split(',')
        .filter_map(|part| part.trim().parse::<u8>().ok())
        .collect();
    (!bytes.is_empty()).then_some(bytes)
}

/// Read a key that may be absent, defaulting to zero, and refuse a non-number.
fn parse_optional_u16(
    fields: &std::collections::BTreeMap<String, String>,
    key: &str,
) -> Result<u16, PublicError> {
    match fields.get(key) {
        None => Ok(0),
        Some(text) => text.trim().parse::<u16>().map_err(|_| {
            PublicError::new(
                ErrorCode::WarpProfileImportRejected,
                format!("`{key}` is not a number"),
            )
            .detail(format!("{key} = {text}"))
        }),
    }
}

/// `Key = value` lines, with `#` comments and blank lines dropped.
///
/// Repeated keys keep the **first** value, except `Address`, which accumulates — the only key
/// `wg-quick` itself treats as repeatable in the corpus.
fn parse_fields(text: &str) -> std::collections::BTreeMap<String, String> {
    let mut out: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim().to_owned(), value.trim().to_owned());
        if key == "Address"
            && let Some(existing) = out.get(&key)
        {
            out.insert(key, format!("{existing}, {value}"));
            continue;
        }
        out.entry(key).or_insert(value);
    }
    out
}

/// The current time in Unix milliseconds, or zero if the clock is before the epoch.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real `WARP4501618.conf`, with the private key replaced by a placeholder.
    ///
    /// The corpus carries live keys (`warp-w0-findings.md` §1.2), so no fixture in this repository
    /// may hold one — and the placeholder is deliberately *not* a valid key, so a test that started
    /// passing because it had become real would fail instead.
    const FIXTURE: &str = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 10.99.0.2, fd00:1234:5678:9abc::2
DNS = 1.1.1.1, 1.0.0.1
MTU = 1280
S1 = 0
S2 = 0
Jc = 4
Jmin = 40
Jmax = 70
H1 = 1
H2 = 2
H3 = 3
H4 = 4
I1 = <b 0xc10000000114367096>

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.195.1:500
";

    #[test]
    fn a_warp_conf_becomes_an_account_and_a_decoy() {
        let import = parse(FIXTURE).expect("a WARP profile");
        assert_eq!(import.account.address_v4, "10.99.0.2");
        assert_eq!(import.account.address_v6, "fd00:1234:5678:9abc::2");
        assert_eq!(import.account.mtu, 1280);
        assert_eq!(import.account.peer_public_key, WARP_PEER_PUBLIC_KEY);
        assert_eq!(import.endpoint.as_deref(), Some("162.159.195.1:500"));
        assert_eq!(import.decoy.jc, 4);
        assert_eq!(import.decoy.chain.len(), 1);
        assert!(matches!(import.decoy.chain[0], DecoyPart::Bytes(_)));
        assert!(
            import.notes.is_empty(),
            "nothing to report: {:?}",
            import.notes
        );
        assert!(import.account.is_usable());
    }

    /// The fixture's key is a placeholder, so the test that a real key is *not* required is
    /// deliberate: `is_usable` checks presence, and the engine is what rejects a malformed key.
    #[test]
    fn the_fixture_key_is_a_placeholder_and_not_a_real_key() {
        let import = parse(FIXTURE).expect("parse");
        assert!(
            import.account.private_key.expose().contains("placeholder"),
            "a fixture must not carry a live key"
        );
    }

    /// The classification is the gate the supplement asks for, and each refusal names its field.
    #[test]
    fn a_non_warp_profile_is_refused_by_name() {
        // A different peer key: a WireGuard server profile.
        let other_peer = FIXTURE.replace(
            WARP_PEER_PUBLIC_KEY,
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        let error = parse(&other_peer).expect_err("not a WARP peer");
        assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
        assert!(error.message.contains("peer"), "{}", error.message);

        // Header protection set: an AmneziaWG server profile.
        let awg = FIXTURE.replace("S1 = 0", "S1 = 32");
        let error = parse(&awg).expect_err("S1 is set");
        assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
        assert!(error.message.contains("S1 = 32"), "{}", error.message);

        // A non-default header type.
        let headers = FIXTURE.replace("H2 = 2", "H2 = 9");
        let error = parse(&headers).expect_err("H2 is off");
        assert!(error.message.contains("H2 = 9"), "{}", error.message);
    }

    /// The absence of `S`/`H` is Cloudflare's own default, not a missing value to complain about.
    #[test]
    fn absent_obfuscation_parameters_are_the_defaults() {
        let bare = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.99.0.2/32, fd00:1234:5678:9abc::3/128
MTU = 1280
Jc = 4
Jmin = 40
Jmax = 70
I1 = <b 0x00ff>

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.192.6:955
";
        let import = parse(bare).expect("defaults are fine");
        assert_eq!(import.account.address_v4, "10.99.0.2", "the /32 is dropped");
        assert_eq!(import.account.address_v6, "fd00:1234:5678:9abc::3");
    }

    /// The measured trap: `engage.cloudflareclient.com` is not dialable, so it is dropped **and
    /// reported** — a silent substitution would hide the reason a profile suddenly uses another
    /// address.
    #[test]
    fn an_undiallable_endpoint_host_is_dropped_and_reported() {
        let named = FIXTURE.replace(
            "Endpoint = 162.159.195.1:500",
            "Endpoint = engage.cloudflareclient.com:8742",
        );
        let import = parse(&named).expect("parse");
        assert_eq!(import.endpoint, None, "the host name is not an endpoint");
        assert_eq!(
            import.notes.len(),
            1,
            "and the user is told: {:?}",
            import.notes
        );
        assert!(import.notes[0].contains("engage.cloudflareclient.com"));
    }

    /// WireSock's masking has no equivalent, and the import says so rather than pretending.
    #[test]
    fn wiresock_masking_is_reported_as_not_carried_over() {
        let wiresock = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.99.0.2, fd00:1234:5678:9abc::4
MTU = 1280
Jc = 4
Jmin = 40
Jmax = 70
Id = otr-online.ru
Ip = quic
Ib = curl

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.195.7:3581
";
        let import = parse(wiresock).expect("parse");
        assert!(
            import.notes.iter().any(|note| note.contains("WireSock")),
            "{:?}",
            import.notes
        );
        // This file still carries `Jc = 4`, so it *is* a decoy — a weak one. The missing-chain
        // warning is for a profile with neither half, and it is asserted separately below.
        assert_eq!(
            import.decoy.jc, 4,
            "the junk parameters survive an import that cannot carry the mask"
        );
        assert!(!import.decoy.is_effectively_empty());
        assert!(
            !import
                .notes
                .iter()
                .any(|note| note.contains("unlikely to come up")),
            "a junk-only decoy is weak, not absent: {:?}",
            import.notes
        );
    }

    /// A profile with neither an `I` chain nor junk gets the honest warning: this is the shape that
    /// measured 0 of 8.
    #[test]
    fn a_profile_with_no_decoy_at_all_is_reported_as_unlikely_to_connect() {
        let bare = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.99.0.2
MTU = 1280

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.192.5:891
";
        let import = parse(bare).expect("parse");
        assert!(import.decoy.is_effectively_empty());
        assert!(
            import
                .notes
                .iter()
                .any(|note| note.contains("unlikely to come up")),
            "{:?}",
            import.notes
        );
    }

    /// The 3.x shape, read through the smart importer's entry point: `WgConf` says which engine, and
    /// every obfuscation field is carried rather than dropped (`ADR-0209`).
    #[test]
    fn an_awg_profile_is_read_as_an_awg_import_with_every_field() {
        let awg = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.8.1.7/32
MTU = 1420
Jc = 6
Jmin = 10
Jmax = 50
S1 = 105
S2 = 23
S3 = 40
S4 = 12
H1 = 1
H2 = 2
H3 = 3
H4 = 4
HeaderProtectionKey = <placeholder-header-key>
ContentPaddingAddition = 10-100
RekeyTimeout = 3-7
RandomTrailers = on
DisableCookies = on

[Peer]
PublicKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.9:37330
PersistentKeepalive = 25-35
";
        let WgConf::Amnezia(import) = parse_wireguard(awg).expect("an AWG profile") else {
            panic!("the file carries AWG parameters");
        };
        assert_eq!(import.tunnel.host, "198.51.100.9");
        assert_eq!(import.tunnel.port, 37330);
        assert_eq!(import.account.mtu, 1420);
        assert_eq!(import.obfuscation.s1, Some(105));
        assert!(import.obfuscation.header_protection_key.is_some());
        assert_eq!(
            import
                .obfuscation
                .rekey_timeout
                .as_ref()
                .map(WgRange::as_str),
            Some("3-7")
        );
        assert!(import.obfuscation.validate().is_ok());
        let spec = import.into_spec(SourceMeta {
            source_kind: crate::SourceKind::File,
            source_name: Some("awg.conf".into()),
            imported_at_ms: 0,
            original_format: crate::ImportFormat::AmneziaWg,
        });
        assert_eq!(spec.source.source_name.as_deref(), Some("awg.conf"));
        // The export writes the obfuscation back, so a `.conf` survives a round trip.
        let exported = spec.to_awg_conf();
        assert!(exported.contains("S1 = 105"), "{exported}");
        assert!(exported.contains("HeaderProtectionKey = <placeholder-header-key>"));
        assert!(exported.contains("PersistentKeepalive = 25-35"));
    }

    /// The 3.x rule is enforced at import, where the reason is readable: with a header key, every `S`
    /// field carries the cipher's nonce and must be at least 12.
    #[test]
    fn a_header_key_with_a_short_nonce_carrier_is_refused() {
        let awg = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.8.1.7/32
S1 = 11
S2 = 23
S3 = 40
S4 = 12
HeaderProtectionKey = <placeholder-header-key>

[Peer]
PublicKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
Endpoint = 198.51.100.9:37330
";
        let error = parse_wireguard(awg).expect_err("S1 is too short");
        assert!(error.detail.unwrap_or_default().contains("S1 = 11"));
    }

    /// A missing endpoint is a **plain WireGuard** fact the acquisition path may fill from the WARP
    /// pool, but an AWG node has no pool: the peer address is the tunnel itself.
    #[test]
    fn an_awg_profile_without_an_endpoint_is_refused() {
        let awg = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.8.1.7/32
S1 = 105

[Peer]
PublicKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
";
        let error = parse_wireguard(awg).expect_err("no endpoint");
        assert!(
            error.message.contains("literal address"),
            "{}",
            error.message
        );
    }

    /// A file that is not a WireGuard config at all is a different error from one that is a
    /// WireGuard config for the wrong server: the two have different next steps.
    #[test]
    fn a_non_config_file_is_a_parse_failure_and_not_an_import_rejection() {
        let error = parse("hello\nworld\n").expect_err("not a config");
        assert_eq!(error.code, ErrorCode::ParseFailed);
        assert!(
            error.message.contains("WireGuard"),
            "the message says what it expected: {}",
            error.message
        );

        let no_peer = "[Interface]\nPrivateKey = <placeholder>\nAddress = 10.99.0.2\n";
        assert_eq!(
            parse(no_peer).expect_err("no peer").code,
            ErrorCode::ParseFailed
        );
    }

    /// A profile with neither family is refused: there is nothing to carry traffic.
    #[test]
    fn a_profile_without_an_address_is_refused() {
        let no_address =
            FIXTURE.replace("Address = 10.99.0.2, fd00:1234:5678:9abc::2", "Address = ");
        let error = parse(&no_address).expect_err("no address");
        assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
        assert!(error.message.contains("address"), "{}", error.message);
    }

    /// Repeated `Address` lines accumulate, and a `#` comment is not a field.
    #[test]
    fn repeated_address_lines_accumulate_and_comments_are_dropped() {
        let text = FIXTURE
            .replace(
                "Address = 10.99.0.2, fd00:1234:5678:9abc::2",
                "Address = 10.99.0.2\n# Address = fd00:1234:5678:9abc::2\nAddress = fd00:1234:5678:9abc::2",
            );
        let import = parse(&text).expect("parse");
        assert_eq!(import.account.address_v4, "10.99.0.2");
        assert_eq!(import.account.address_v6, "fd00:1234:5678:9abc::2");
    }

    /// Two `I` lines become two chain packets (`WARPm3_49` is the corpus's example).
    #[test]
    fn two_i_lines_are_both_carried_into_the_decoy() {
        let two = FIXTURE.replace(
            "I1 = <b 0xc10000000114367096>",
            "I1 = <b 0x494e5649544520>\nI2 = <b 0x5349502f322e30>",
        );
        let import = parse(&two).expect("parse");
        assert_eq!(import.decoy.chain.len(), 2);
        assert_eq!(import.decoy.label(), "sip");
    }

    /// A `Reserved` line is carried into `reserved`, because it is the same field Xray reads.
    #[test]
    fn a_reserved_line_becomes_the_client_id() {
        let reserved = FIXTURE.replace("MTU = 1280", "MTU = 1280\nReserved = 1,2,3");
        let import = parse(&reserved).expect("parse");
        assert_eq!(import.account.reserved, Some(vec![1, 2, 3]));
    }

    /// The two redaction surfaces: `describe` and `Debug` must not print either secret.
    #[test]
    fn neither_debug_nor_describe_prints_a_secret() {
        let import = parse(FIXTURE).expect("parse");
        let debug = format!("{:?}", import.account);
        let describe = import.account.describe();
        for text in [&debug, &describe] {
            assert!(!text.contains("placeholder"), "leaked the key: {text}");
            assert!(text.contains("redacted") || !text.contains("private_key"));
        }
        assert!(describe.contains("10.99.0.2"));
    }
}
