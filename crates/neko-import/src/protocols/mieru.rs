//! The two `mieru` share-link forms (`ADR-0251`).
//!
//! # `mierus://` — the readable form
//!
//! `user:password@host` plus repeated `port`/`protocol` pairs and optional `profile`, `mtu`,
//! `multiplexing`, `handshake-mode`, `traffic-pattern`. It is a normal hierarchical URL and is parsed
//! natively.
//!
//! # `mieru://` — the protobuf form
//!
//! `mieru://` followed by **standard** base64 of a marshalled `ClientConfig` (the payload may
//! contain `+`, `/` and `=`; it is not URL-safe and must not be URL-decoded). A URL parser cannot
//! read it as an authority, so it is decoded before anything else.
//!
//! The decoder below is a deliberately small wire-format reader for the six message shapes this
//! feature needs, not a generated protobuf binding: the upstream schema is pinned to `mieru 3.40.0`,
//! the fields are stable, and avoiding a build-time `protoc` keeps the workspace's toolchain story
//! unchanged. Unknown fields are skipped by wire type, which is what forward compatibility means for
//! a reader that only wants the fields it knows.
//!
//! # What is sanitised
//!
//! A `mieru://` link carries the sender's **local** listener settings. They are not properties of
//! the node, and importing them would let a link open a LAN proxy or bind a chosen port. The spec
//! keeps none of them: `socks5Port` is chosen at start, `rpcPort` is always `0`, `socks5ListenLAN`
//! is always false, and `httpProxyPort`/`socks5Authentication`/`dialer` are dropped.

use crate::normalize::finish_draft;
use crate::protocols::uri::ParsedDraft;
use base64::Engine as _;
use neko_domain::{
    Endpoint, ImportWarning, MieruHandshakeMode, MieruHost, MieruLowEntropyMode,
    MieruLowEntropyPattern, MieruMaskRotation, MieruMultiplexing, MieruMultiplexingLevel,
    MieruNoncePattern, MieruNonceType, MieruPaddingPattern, MieruPortBinding, MieruServer,
    MieruSpec, MieruTcpFragment, MieruTrafficPattern, MieruTransport, MieruUser, SecretString,
    ServerSpec, SourceMeta,
};
use percent_encoding::percent_decode_str;
use url::Url;

/// Parse one `mierus://` link.
pub fn parse_mierus(input: &str, source: SourceMeta) -> Result<ParsedDraft, String> {
    let url = Url::parse(input).map_err(|error| format!("invalid mierus URL: {error}"))?;
    if !url.scheme().eq_ignore_ascii_case("mierus") {
        return Err(format!("unrecognized mieru URL scheme: {}", url.scheme()));
    }
    // `Url::username()` and `Url::password()` return percent-encoded text, not the decoded
    // credential. A Mieru password is usually standard base64, which contains `/`, `+` and `=`;
    // using the encoded slice verbatim would authenticate with `%2F...` and fail.
    let user = percent_decode_str(url.username())
        .decode_utf8_lossy()
        .into_owned();
    let password = percent_decode_str(url.password().unwrap_or_default())
        .decode_utf8_lossy()
        .into_owned();
    if user.is_empty() {
        return Err("mierus URL has no user name".into());
    }
    if password.is_empty() {
        return Err("mierus URL has no password".into());
    }
    let host = url
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or("mierus URL has no host")?;
    let host = if host.starts_with('[') && host.ends_with(']') {
        host.trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned()
    } else {
        host.to_owned()
    };
    let host = if host.parse::<std::net::IpAddr>().is_ok() {
        MieruHost::Ip(host)
    } else {
        MieruHost::Domain(host)
    };

    let query = url.query_pairs().collect::<Vec<_>>();
    let get = |name: &str| {
        query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.to_string())
    };
    let profile_name = get("profile").ok_or("mierus URL has no profile name")?;

    // `port` and `protocol` are **parallel lists**, not a map: the repeated pairs name bindings in
    // order, and a length mismatch is the link's error rather than something to paper over.
    let ports = query
        .iter()
        .filter(|(key, _)| key == "port")
        .map(|(_, value)| value.to_string())
        .collect::<Vec<_>>();
    let protocols = query
        .iter()
        .filter(|(key, _)| key == "protocol")
        .map(|(_, value)| value.to_string())
        .collect::<Vec<_>>();
    if ports.is_empty() {
        return Err("mierus URL has no port binding".into());
    }
    if ports.len() != protocols.len() {
        return Err(format!(
            "mierus URL has {} port value(s) and {} protocol value(s)",
            ports.len(),
            protocols.len()
        ));
    }
    let mut port_bindings = Vec::with_capacity(ports.len());
    for (port, protocol) in ports.iter().zip(&protocols) {
        port_bindings.push(parse_binding(port, protocol)?);
    }

    let mtu = match get("mtu") {
        Some(value) => {
            let mtu: u16 = value
                .parse()
                .map_err(|_| format!("mierus URL has invalid mtu: {value}"))?;
            if !(1280..=1500).contains(&mtu) {
                return Err(format!(
                    "mieru mtu must be between 1280 and 1500, got {mtu}"
                ));
            }
            Some(mtu)
        }
        None => None,
    };
    let multiplexing = get("multiplexing").map(|value| {
        MieruMultiplexingLevel::parse(&value)
            .map(|level| MieruMultiplexing { level })
            .ok_or_else(|| format!("mierus URL has unknown multiplexing level: {value}"))
    });
    let multiplexing = multiplexing.transpose()?;
    let handshake_mode = match get("handshake-mode") {
        Some(value) => Some(
            MieruHandshakeMode::parse(&value)
                .ok_or_else(|| format!("mierus URL has unknown handshake mode: {value}"))?,
        ),
        None => None,
    };
    let traffic_pattern = match get("traffic-pattern") {
        Some(value) => Some(parse_traffic_pattern_base64(&value)?),
        None => None,
    };

    let mut spec = MieruSpec {
        profile_name: profile_name.clone(),
        user: MieruUser {
            name: user.to_owned(),
            password: SecretString::new(password.to_owned()),
        },
        servers: vec![MieruServer {
            host,
            port_bindings,
        }],
        endpoint: Endpoint {
            host: String::new(),
            port: 1,
        },
        mtu,
        multiplexing,
        handshake_mode,
        traffic_pattern,
        source: source.clone(),
    };
    spec.refresh_endpoint();
    finish(spec, profile_name, source)
}

/// Parse one `mieru://` link into one draft per profile it carries.
///
/// The format can hold several profiles. The product's model is one node per profile, so the list is
/// expanded rather than silently keeping the first: dropping a profile the link named would be a
/// quiet loss of a server the user asked to import.
pub fn parse_mieru_items(input: &str, source: &SourceMeta) -> Result<Vec<ParsedDraft>, String> {
    let payload = input
        .trim()
        .strip_prefix("mieru://")
        .or_else(|| input.trim().strip_prefix("MIERU://"))
        .ok_or("not a mieru URL")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .map_err(|error| format!("mieru URL payload is not standard base64: {error}"))?;
    let profiles = parse_client_config(&bytes)?;
    if profiles.is_empty() {
        return Err("mieru URL carries no profile".into());
    }
    let mut drafts = Vec::with_capacity(profiles.len());
    for spec in profiles {
        let name = spec.profile_name.clone();
        drafts.push(finish(spec, name, source.clone())?);
    }
    Ok(drafts)
}

/// Parse one `mieru://` link, keeping the first profile. The pipeline uses
/// [`parse_mieru_items`]; this is the shape the single-value URI entry point needs.
pub fn parse_mieru(input: &str, source: SourceMeta) -> Result<ParsedDraft, String> {
    parse_mieru_items(input, &source)?
        .into_iter()
        .next()
        .ok_or_else(|| "mieru URL carries no profile".to_owned())
}

fn finish(mut spec: MieruSpec, name: String, source: SourceMeta) -> Result<ParsedDraft, String> {
    spec.source = source;
    spec.refresh_endpoint();
    let (draft, warnings) = finish_draft(&name, ServerSpec::Mieru(spec))?;
    Ok(ParsedDraft { draft, warnings })
}

fn parse_binding(port: &str, protocol: &str) -> Result<MieruPortBinding, String> {
    let protocol = match protocol.trim().to_ascii_uppercase().as_str() {
        "TCP" => MieruTransport::Tcp,
        "UDP" => MieruTransport::Udp,
        other => return Err(format!("mierus URL has unknown protocol: {other}")),
    };
    let port = port.trim();
    if let Some((begin, end)) = port.split_once('-') {
        let begin: u16 = begin
            .parse()
            .map_err(|_| format!("mierus URL has invalid port range: {port}"))?;
        let end: u16 = end
            .parse()
            .map_err(|_| format!("mierus URL has invalid port range: {port}"))?;
        if begin == 0 || begin > end {
            return Err(format!("mierus URL has invalid port range: {port}"));
        }
        Ok(MieruPortBinding::Range {
            begin,
            end,
            protocol,
        })
    } else {
        let port: u16 = port
            .parse()
            .map_err(|_| format!("mierus URL has invalid port: {port}"))?;
        if port == 0 {
            return Err("mierus URL has port 0".into());
        }
        Ok(MieruPortBinding::Single { port, protocol })
    }
}

fn parse_traffic_pattern_base64(value: &str) -> Result<MieruTrafficPattern, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .map_err(|error| format!("mieru traffic pattern is not standard base64: {error}"))?;
    parse_traffic_pattern(&bytes).ok_or_else(|| "mieru traffic pattern is malformed".to_owned())
}

// ---------------------------------------------------------------------------------------------
// Minimal protobuf wire reader
// ---------------------------------------------------------------------------------------------

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn done(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        let mut shift = 0;
        while self.pos < self.bytes.len() && shift < 64 {
            let byte = self.bytes[self.pos];
            self.pos += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
            shift += 7;
        }
        None
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let length = usize::try_from(self.varint()?).ok()?;
        let end = self.pos.checked_add(length)?;
        let value = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(value)
    }

    fn string(&mut self) -> Option<String> {
        String::from_utf8(self.bytes()?.to_vec()).ok()
    }

    /// Read one field key. Returns `(number, wire_type)`.
    fn key(&mut self) -> Option<(u32, u8)> {
        let key = self.varint()?;
        Some((
            u32::try_from(key >> 3).ok()?,
            u8::try_from(key & 0x07).ok()?,
        ))
    }

    /// Skip a value of `wire_type`, returning `false` for a malformed or unsupported wire type.
    fn skip(&mut self, wire_type: u8) -> bool {
        match wire_type {
            0 => self.varint().is_some(),
            1 => {
                self.pos = self.pos.saturating_add(8);
                self.pos <= self.bytes.len()
            }
            2 => self.bytes().is_some(),
            5 => {
                self.pos = self.pos.saturating_add(4);
                self.pos <= self.bytes.len()
            }
            _ => false,
        }
    }
}

fn parse_client_config(bytes: &[u8]) -> Result<Vec<MieruSpec>, String> {
    let mut reader = Reader::new(bytes);
    let mut profiles = Vec::new();
    while !reader.done() {
        let Some((field, wire)) = reader.key() else {
            return Err("mieru ClientConfig is malformed".into());
        };
        match (field, wire) {
            (1, 2) => {
                let payload = reader.bytes().ok_or("mieru profile is truncated")?;
                profiles.push(parse_profile(payload)?);
            }
            _ => {
                if !reader.skip(wire) {
                    return Err("mieru ClientConfig is malformed".into());
                }
            }
        }
    }
    Ok(profiles)
}

fn parse_profile(bytes: &[u8]) -> Result<MieruSpec, String> {
    let mut reader = Reader::new(bytes);
    let mut profile_name = String::new();
    let mut user_name = String::new();
    let mut user_password = String::new();
    let mut servers = Vec::new();
    let mut mtu = None;
    let mut multiplexing = None;
    let mut handshake_mode = None;
    let mut traffic_pattern = None;
    while !reader.done() {
        let Some((field, wire)) = reader.key() else {
            return Err("mieru profile is malformed".into());
        };
        match (field, wire) {
            (1, 2) => profile_name = reader.string().ok_or("profileName is not UTF-8")?,
            (2, 2) => {
                let payload = reader.bytes().ok_or("mieru user is truncated")?;
                let (name, password) = parse_user(payload)?;
                user_name = name;
                user_password = password;
            }
            (3, 2) => {
                let payload = reader.bytes().ok_or("mieru server is truncated")?;
                servers.push(parse_server(payload)?);
            }
            (4, 0) => {
                let value = reader.varint().ok_or("mtu is truncated")?;
                mtu = u16::try_from(value).ok().filter(|value| *value > 0);
            }
            (5, 2) => {
                let payload = reader.bytes().ok_or("multiplexing is truncated")?;
                multiplexing = parse_multiplexing(payload);
            }
            (6, 0) => {
                let value = reader.varint().ok_or("handshakeMode is truncated")?;
                handshake_mode = MieruHandshakeMode::from_proto(i32::try_from(value).unwrap_or(0));
            }
            (7, 2) => {
                let payload = reader.bytes().ok_or("trafficPattern is truncated")?;
                traffic_pattern = parse_traffic_pattern(payload);
            }
            _ => {
                if !reader.skip(wire) {
                    return Err("mieru profile is malformed".into());
                }
            }
        }
    }
    if profile_name.is_empty() {
        return Err("mieru profile has no profileName".into());
    }
    if user_name.is_empty() {
        return Err("mieru profile has no user name".into());
    }
    if user_password.is_empty() {
        return Err("mieru profile has no password".into());
    }
    if servers.is_empty() {
        return Err("mieru profile has no server".into());
    }
    let mut spec = MieruSpec {
        profile_name,
        user: MieruUser {
            name: user_name,
            password: SecretString::new(user_password),
        },
        servers,
        endpoint: Endpoint {
            host: String::new(),
            port: 1,
        },
        mtu,
        multiplexing,
        handshake_mode,
        traffic_pattern,
        source: SourceMeta {
            source_kind: neko_domain::SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: neko_domain::ImportFormat::Uri,
        },
    };
    spec.refresh_endpoint();
    Ok(spec)
}

fn parse_user(bytes: &[u8]) -> Result<(String, String), String> {
    let mut reader = Reader::new(bytes);
    let mut name = String::new();
    let mut password = String::new();
    while !reader.done() {
        let Some((field, wire)) = reader.key() else {
            return Err("mieru user is malformed".into());
        };
        match (field, wire) {
            (1, 2) => name = reader.string().ok_or("user name is not UTF-8")?,
            (2, 2) => password = reader.string().ok_or("user password is not UTF-8")?,
            // `hashedPassword` (field 3) is not a credential this model can use: keeping it would
            // mean handing the sidecar a hash where it expects the raw password or a valid hash
            // field. It is skipped and the profile is refused if no raw password is present.
            _ => {
                if !reader.skip(wire) {
                    return Err("mieru user is malformed".into());
                }
            }
        }
    }
    Ok((name, password))
}

fn parse_server(bytes: &[u8]) -> Result<MieruServer, String> {
    let mut reader = Reader::new(bytes);
    let mut ip = None;
    let mut domain = None;
    let mut bindings = Vec::new();
    while !reader.done() {
        let Some((field, wire)) = reader.key() else {
            return Err("mieru server is malformed".into());
        };
        match (field, wire) {
            (1, 2) => ip = Some(reader.string().ok_or("ipAddress is not UTF-8")?),
            (2, 2) => domain = Some(reader.string().ok_or("domainName is not UTF-8")?),
            (3, 2) => {
                let payload = reader.bytes().ok_or("port binding is truncated")?;
                bindings.push(parse_port_binding(payload)?);
            }
            _ => {
                if !reader.skip(wire) {
                    return Err("mieru server is malformed".into());
                }
            }
        }
    }
    // `mieru` gives `domainName` precedence and ignores `ipAddress` when both are present.
    let host = match (domain.filter(|value| !value.is_empty()), ip) {
        (Some(domain), _) => MieruHost::Domain(domain),
        (None, Some(ip)) if !ip.is_empty() => MieruHost::Ip(ip),
        _ => return Err("mieru server has neither ipAddress nor domainName".into()),
    };
    if bindings.is_empty() {
        return Err("mieru server has no port binding".into());
    }
    Ok(MieruServer {
        host,
        port_bindings: bindings,
    })
}

fn parse_port_binding(bytes: &[u8]) -> Result<MieruPortBinding, String> {
    let mut reader = Reader::new(bytes);
    let mut port = None;
    let mut protocol = None;
    let mut range = None;
    while !reader.done() {
        let Some((field, wire)) = reader.key() else {
            return Err("mieru port binding is malformed".into());
        };
        match (field, wire) {
            (1, 0) => {
                let value = reader.varint().ok_or("port is truncated")?;
                port = u16::try_from(value).ok().filter(|value| *value > 0);
            }
            (2, 0) => {
                let value = reader.varint().ok_or("protocol is truncated")?;
                // `TransportProtocol`: UDP = 1, TCP = 2.
                protocol = match value {
                    1 => Some(MieruTransport::Udp),
                    2 => Some(MieruTransport::Tcp),
                    _ => None,
                };
            }
            (3, 2) => range = Some(reader.string().ok_or("portRange is not UTF-8")?),
            _ => {
                if !reader.skip(wire) {
                    return Err("mieru port binding is malformed".into());
                }
            }
        }
    }
    let protocol = protocol.ok_or("mieru port binding has no protocol")?;
    if let Some(range) = range.filter(|value| !value.is_empty()) {
        let (begin, end) = range
            .split_once('-')
            .ok_or_else(|| format!("mieru port range is malformed: {range}"))?;
        let begin: u16 = begin
            .parse()
            .map_err(|_| format!("mieru port range is malformed: {range}"))?;
        let end: u16 = end
            .parse()
            .map_err(|_| format!("mieru port range is malformed: {range}"))?;
        if begin == 0 || begin > end {
            return Err(format!("mieru port range is malformed: {range}"));
        }
        return Ok(MieruPortBinding::Range {
            begin,
            end,
            protocol,
        });
    }
    let port = port.ok_or("mieru port binding has neither port nor portRange")?;
    Ok(MieruPortBinding::Single { port, protocol })
}

fn parse_multiplexing(bytes: &[u8]) -> Option<MieruMultiplexing> {
    let mut reader = Reader::new(bytes);
    while !reader.done() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 0) => {
                let value = i32::try_from(reader.varint()?).ok()?;
                return MieruMultiplexingLevel::from_proto(value)
                    .map(|level| MieruMultiplexing { level });
            }
            _ => {
                if !reader.skip(wire) {
                    return None;
                }
            }
        }
    }
    None
}

fn parse_traffic_pattern(bytes: &[u8]) -> Option<MieruTrafficPattern> {
    let mut reader = Reader::new(bytes);
    let mut pattern = MieruTrafficPattern::default();
    while !reader.done() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 0) => {
                pattern.seed = Some(i32::try_from(reader.varint()?).ok()?);
            }
            (2, 0) => {
                pattern.unlock_all = Some(reader.varint()? != 0);
            }
            (3, 2) => {
                let payload = reader.bytes()?;
                pattern.tcp_fragment = Some(parse_tcp_fragment(payload)?);
            }
            (4, 2) => {
                let payload = reader.bytes()?;
                pattern.nonce = Some(parse_nonce(payload)?);
            }
            (5, 2) => {
                let payload = reader.bytes()?;
                pattern.padding = Some(parse_padding(payload)?);
            }
            (6, 2) => {
                let payload = reader.bytes()?;
                pattern.low_entropy = Some(parse_low_entropy(payload)?);
            }
            _ => {
                if !reader.skip(wire) {
                    return None;
                }
            }
        }
    }
    Some(pattern)
}

fn parse_tcp_fragment(bytes: &[u8]) -> Option<MieruTcpFragment> {
    let mut reader = Reader::new(bytes);
    let mut value = MieruTcpFragment::default();
    while !reader.done() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 0) => value.enable = Some(reader.varint()? != 0),
            (2, 0) => value.max_sleep_ms = Some(i32::try_from(reader.varint()?).ok()?),
            _ => {
                if !reader.skip(wire) {
                    return None;
                }
            }
        }
    }
    Some(value)
}

fn parse_nonce(bytes: &[u8]) -> Option<MieruNoncePattern> {
    let mut reader = Reader::new(bytes);
    let mut value = MieruNoncePattern::default();
    while !reader.done() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 0) => {
                value.kind = MieruNonceType::from_proto(i32::try_from(reader.varint()?).ok()?);
            }
            (2, 0) => value.apply_to_all_udp_packet = Some(reader.varint()? != 0),
            (3, 0) => value.min_len = Some(i32::try_from(reader.varint()?).ok()?),
            (4, 0) => value.max_len = Some(i32::try_from(reader.varint()?).ok()?),
            (5, 2) => value.custom_hex_strings.push(reader.string()?),
            _ => {
                if !reader.skip(wire) {
                    return None;
                }
            }
        }
    }
    Some(value)
}

fn parse_padding(bytes: &[u8]) -> Option<MieruPaddingPattern> {
    let mut reader = Reader::new(bytes);
    let mut value = MieruPaddingPattern::default();
    while !reader.done() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 0) => value.max_middle_padding_len = Some(i32::try_from(reader.varint()?).ok()?),
            (2, 0) => value.max_end_padding_len = Some(i32::try_from(reader.varint()?).ok()?),
            _ => {
                if !reader.skip(wire) {
                    return None;
                }
            }
        }
    }
    Some(value)
}

fn parse_low_entropy(bytes: &[u8]) -> Option<MieruLowEntropyPattern> {
    let mut reader = Reader::new(bytes);
    let mut value = MieruLowEntropyPattern::default();
    while !reader.done() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 0) => {
                value.mode = MieruLowEntropyMode::from_proto(i32::try_from(reader.varint()?).ok()?);
            }
            (2, 0) => {
                value.mask_rotation =
                    MieruMaskRotation::from_proto(i32::try_from(reader.varint()?).ok()?);
            }
            _ => {
                if !reader.skip(wire) {
                    return None;
                }
            }
        }
    }
    Some(value)
}

/// Parse a JSON `ClientConfig` (the shape `mieru describe/export config` prints and the shape the
/// renderer writes). Returns one profile per `profiles[]` entry.
#[must_use]
pub fn from_json(value: &serde_json::Value, source: &SourceMeta) -> Option<Vec<MieruSpec>> {
    let profiles = value.get("profiles")?.as_array()?;
    if profiles.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(profiles.len());
    for profile in profiles {
        let profile_name = profile.get("profileName")?.as_str()?.to_owned();
        let user = profile.get("user")?;
        let user_name = user.get("name")?.as_str()?.to_owned();
        // A `hashedPassword`-only profile is refused: the sidecar accepts either, but the model has
        // one password field and pretending a hash is that field would hand the engine the wrong
        // bytes.
        let password = user
            .get("password")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())?
            .to_owned();
        let mut servers = Vec::new();
        for server in profile.get("servers")?.as_array()? {
            let host = if let Some(domain) = server
                .get("domainName")
                .and_then(|value| value.as_str())
                .filter(|value| !value.is_empty())
            {
                MieruHost::Domain(domain.to_owned())
            } else {
                MieruHost::Ip(
                    server
                        .get("ipAddress")
                        .and_then(|value| value.as_str())
                        .filter(|value| !value.is_empty())?
                        .to_owned(),
                )
            };
            let mut bindings = Vec::new();
            for binding in server.get("portBindings")?.as_array()? {
                let protocol = match binding.get("protocol").and_then(|value| value.as_str()) {
                    Some("TCP") => MieruTransport::Tcp,
                    Some("UDP") => MieruTransport::Udp,
                    _ => return None,
                };
                if let Some(range) = binding.get("portRange").and_then(|value| value.as_str()) {
                    let (begin, end) = range.split_once('-')?;
                    bindings.push(MieruPortBinding::Range {
                        begin: begin.parse().ok()?,
                        end: end.parse().ok()?,
                        protocol,
                    });
                } else {
                    bindings.push(MieruPortBinding::Single {
                        port: u16::try_from(binding.get("port")?.as_u64()?).ok()?,
                        protocol,
                    });
                }
            }
            servers.push(MieruServer {
                host,
                port_bindings: bindings,
            });
        }
        let mtu = profile
            .get("mtu")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u16::try_from(value).ok())
            .filter(|value| (1280..=1500).contains(value));
        let multiplexing = profile
            .get("multiplexing")
            .and_then(|value| value.get("level"))
            .and_then(|value| value.as_str())
            .and_then(MieruMultiplexingLevel::parse)
            .map(|level| MieruMultiplexing { level });
        let handshake_mode = profile
            .get("handshakeMode")
            .and_then(|value| value.as_str())
            .and_then(MieruHandshakeMode::parse);
        let traffic_pattern = profile
            .get("trafficPattern")
            .and_then(|value| serde_json::to_vec(value).ok())
            .and_then(|bytes| parse_traffic_pattern(&bytes));
        let mut spec = MieruSpec {
            profile_name,
            user: MieruUser {
                name: user_name,
                password: SecretString::new(password),
            },
            servers,
            endpoint: Endpoint {
                host: String::new(),
                port: 1,
            },
            mtu,
            multiplexing,
            handshake_mode,
            traffic_pattern,
            source: source.clone(),
        };
        spec.refresh_endpoint();
        out.push(spec);
    }
    Some(out)
}

/// Build warnings for a JSON import, so a user whose link contained local settings knows they were
/// dropped by design rather than by an accident.
#[must_use]
pub fn json_warnings(value: &serde_json::Value) -> Vec<ImportWarning> {
    let mut warnings = Vec::new();
    if value
        .get("socks5ListenLAN")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
        || value
            .get("httpProxyPort")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|port| port > 0)
        || value
            .get("socks5Authentication")
            .and_then(|value| value.as_array())
            .is_some_and(|auth| !auth.is_empty())
    {
        warnings.push(ImportWarning {
            code: "mieru_local_settings_dropped".into(),
            message: "the mieru link carried local listener settings (LAN, HTTP proxy or SOCKS \
                      authentication); they are not part of a node and were dropped"
                .into(),
        });
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{ImportFormat, SourceKind};

    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::Uri,
        }
    }

    /// The example measured against upstream `mieru export config simple`.
    const SIMPLE: &str = "mierus://u:p@example.com?handshake-mode=HANDSHAKE_STANDARD&mtu=1400&multiplexing=MULTIPLEXING_LOW&port=20000-20010&port=20011&profile=probe&protocol=TCP&protocol=UDP&traffic-pattern=CCoQARoECAEQCiIICAEQARgGIAgqBQhAEIABMgQIARAH";

    #[test]
    fn percent_encoded_credentials_are_decoded_once() {
        let link = "mierus://u:ab%2Fcd%3D%3D@example.com:24443?port=24443&profile=p&protocol=TCP#p";
        let parsed = parse_mierus(link, source()).expect("a profile");
        let ServerSpec::Mieru(spec) = &parsed.draft.spec else {
            panic!("a mieru spec");
        };
        assert_eq!(spec.user.password.expose(), "ab/cd==");
        assert!(
            !parsed
                .draft
                .canonical_uri
                .as_deref()
                .unwrap_or_default()
                .contains("%25"),
            "canonical URI double-encoded: {:?}",
            parsed.draft.canonical_uri
        );
    }

    #[test]
    fn the_readable_link_round_trips_ports_protocols_and_knobs() {
        let parsed = parse_mierus(SIMPLE, source()).expect("a profile");
        let ServerSpec::Mieru(spec) = &parsed.draft.spec else {
            panic!("a mieru spec");
        };
        assert_eq!(spec.profile_name, "probe");
        assert_eq!(spec.user.name, "u");
        assert_eq!(spec.user.password.expose(), "p");
        assert_eq!(spec.mtu, Some(1400));
        assert_eq!(
            spec.multiplexing.map(|value| value.level),
            Some(MieruMultiplexingLevel::Low)
        );
        assert_eq!(spec.handshake_mode, Some(MieruHandshakeMode::Standard));
        assert_eq!(spec.servers.len(), 1);
        assert_eq!(
            spec.servers[0].host,
            MieruHost::Domain("example.com".into())
        );
        assert_eq!(
            spec.servers[0].port_bindings,
            vec![
                MieruPortBinding::Range {
                    begin: 20000,
                    end: 20010,
                    protocol: MieruTransport::Tcp
                },
                MieruPortBinding::Single {
                    port: 20011,
                    protocol: MieruTransport::Udp
                }
            ]
        );
        let pattern = spec.traffic_pattern.as_ref().expect("a traffic pattern");
        assert_eq!(pattern.seed, Some(42));
        assert_eq!(pattern.unlock_all, Some(true));
        assert_eq!(
            pattern.tcp_fragment.as_ref().and_then(|f| f.enable),
            Some(true)
        );
        assert_eq!(
            pattern.nonce.as_ref().and_then(|n| n.kind),
            Some(MieruNonceType::Printable)
        );
        assert_eq!(
            pattern.low_entropy.as_ref().and_then(|l| l.mode),
            Some(MieruLowEntropyMode::Mode32)
        );
    }

    #[test]
    fn a_link_with_mismatched_port_lists_is_refused() {
        let error = parse_mierus(
            "mierus://u:p@example.com?profile=p&port=443&protocol=TCP&port=8443",
            source(),
        )
        .expect_err("mismatch");
        assert!(error.contains("protocol"), "{error}");
    }

    #[test]
    fn an_ipv6_host_is_an_ip_and_not_a_domain() {
        let parsed = parse_mierus(
            "mierus://u:p@[2001:db8::1]?profile=p&port=443&protocol=TCP",
            source(),
        )
        .expect("a profile");
        let ServerSpec::Mieru(spec) = &parsed.draft.spec else {
            panic!()
        };
        assert_eq!(spec.servers[0].host, MieruHost::Ip("2001:db8::1".into()));
    }

    /// The sample in the design brief, produced by upstream `export config`.
    const STANDARD: &str = "mieru://CiwKBXByb2JlEgYKAXUSAXAaEgoJMTI3LjAuMC4xGgUIj04QAiD4CioCCAIwARIFcHJvYmUYACCgjQEqBggBEgIyczAEOAA=";

    #[test]
    fn the_protobuf_link_is_decoded_without_running_the_binary() {
        let drafts = parse_mieru_items(STANDARD, &source()).expect("a profile");
        assert_eq!(drafts.len(), 1);
        let ServerSpec::Mieru(spec) = &drafts[0].draft.spec else {
            panic!("a mieru spec");
        };
        assert_eq!(spec.profile_name, "probe");
        assert_eq!(spec.user.name, "u");
        assert_eq!(spec.user.password.expose(), "p");
        assert_eq!(spec.servers[0].host, MieruHost::Ip("127.0.0.1".into()));
        assert_eq!(spec.servers[0].port_bindings.len(), 1);
        // Local listener settings from the link are not part of the node.
        assert_eq!(spec.endpoint.host, "127.0.0.1");
        assert_eq!(spec.endpoint.port, 9999);
    }

    #[test]
    fn a_malformed_payload_is_a_readable_error() {
        let error = parse_mieru_items("mieru://not base64!", &source()).expect_err("refused");
        assert!(error.contains("base64"), "{error}");
    }
}
