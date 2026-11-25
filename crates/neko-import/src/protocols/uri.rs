use crate::normalize::{finish_draft, normalize_name};
use base64::{Engine as _, engine::general_purpose};
use neko_domain::{
    AnyTlsSpec, DEFAULT_WG_MTU, EchConfig, Endpoint, HttpProxySpec, Hysteria2Spec, HysteriaSpec,
    ImportFormat, ImportWarning, NaiveSpec, RealityOptions, SecretString, ServerDraft, ServerSpec,
    ShadowsocksSpec, SocksSpec, SocksVersion, SourceMeta, TlsMode, TlsOptions, Transport,
    TrojanSpec, TuicSpec, VlessSpec, VmessSpec, WarpDecoy, WgAccount, WgWarpSpec, XhttpMode,
};
use serde_json::Value;
use std::collections::HashMap;
use url::Url;

#[derive(Debug, Clone)]
pub struct ParsedDraft {
    pub draft: ServerDraft,
    pub warnings: Vec<ImportWarning>,
}

pub fn parse_uri(input: &str, source: SourceMeta) -> Result<ServerDraft, String> {
    parse_uri_with_warnings(input, source).map(|v| v.draft)
}

const EMAIL_PROTECTION_PLACEHOLDER_MESSAGE: &str = "invalid URI: the credential and address were replaced by Cloudflare's email-protection \
     placeholder, so the link no longer names a server";

/// Cloudflare's email-protection feature rewrites anything that looks like an email address into
/// the literal placeholder `[email protected]`, with a non-breaking space between the two words.
/// Applied to a share link it replaces the whole `credential@address` pair, so the credential and
/// the address are both gone: the entry is a third-party *redaction*, not a provider mangling, and
/// nothing on the line can restore either half.
///
/// This is worth detecting because the failure is otherwise reported as `invalid IPv6 address`
/// from the URL parser, which describes the stray `[` and not the reason it is there. Measured on a
/// real 4,784-entry subscription: 67 entries carried the placeholder, and a signature match against
/// the healthy entries is not a sound recovery — 87 healthy lines shared the exact port/transport/
/// path/host/sni tuple of a single placeholder line while naming 87 different servers, so the
/// signature identifies a provider profile, not a node.
fn is_email_protection_placeholder(input: &str) -> bool {
    let mut compact = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch == ' ' || ch == '\u{a0}' {
            continue;
        }
        compact.extend(ch.to_lowercase());
    }
    compact.contains("[emailprotected]")
}

fn invalid_uri_message(input: &str, error: url::ParseError) -> String {
    if is_email_protection_placeholder(input) {
        EMAIL_PROTECTION_PLACEHOLDER_MESSAGE.to_owned()
    } else {
        format!("invalid URI: {error}")
    }
}

pub fn parse_uri_with_warnings(input: &str, source: SourceMeta) -> Result<ParsedDraft, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("empty proxy URI".into());
    }
    // `mieru` has two grammars that are not `url::Url` shapes: `mieru://` is opaque base64 of a
    // protobuf `ClientConfig`, and `mierus://` is untouched by the generic credential repair below
    // (its own parser reads the whole profile). Both leave before `prepare_opaque_base64_vless`,
    // which would otherwise try to decode a protobuf as a VLESS payload (`ADR-0251`).
    // Byte-prefix checks, not `raw[..n]`: the input is arbitrary user text, and a line that begins
    // with a multi-byte character can put byte 8 or 9 **inside** that character. Slicing there
    // panics the importer on a subscription line rather than reporting it invalid.
    if crate::detector::starts_with_ascii_case_insensitive(raw, "mieru://") {
        return crate::protocols::mieru::parse_mieru(raw, source);
    }
    if crate::detector::starts_with_ascii_case_insensitive(raw, "mierus://") {
        return crate::protocols::mieru::parse_mierus(raw, source);
    }

    let (control_safe, stripped_controls) = strip_uri_controls(raw);
    let (entity_safe, decoded_entities) = decode_html_entities(&control_safe);
    let (scheme_safe, repaired_scheme) = repair_mislabeled_scheme(&entity_safe);
    let (percent_safe, repaired_percent) = repair_malformed_percent_escapes(&scheme_safe);
    let (prepared, opaque_vless) = prepare_opaque_base64_vless(&percent_safe)?;
    let (prepared, repaired_credentials) = prepare_hierarchical_credentials(&prepared)?;
    let lower = prepared.to_ascii_lowercase();
    let mut repaired_xtls = false;
    let mut ignored_final_mask = false;

    let mut parsed = if lower.starts_with("vmess://") {
        parse_vmess_payload(&prepared, source)?
    } else if lower.starts_with("ss://") {
        parse_ss(&prepared, source)?
    } else {
        let url = Url::parse(&prepared).map_err(|e| invalid_uri_message(&prepared, e))?;
        let scheme = url.scheme().to_ascii_lowercase();
        let query = query(&url);
        repaired_xtls = lookup(&query, &["security"])
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("xtls"));
        ignored_final_mask =
            lookup(&query, &["fm", "finalmask"]).is_some_and(|value| !value.trim().is_empty());
        let name = fragment_name(&url);
        let spec = match scheme.as_str() {
            "vless" => ServerSpec::Vless(parse_vless(&url, source)?),
            "trojan" => ServerSpec::Trojan(parse_trojan(&url, source)?),
            "hy2" | "hysteria2" => ServerSpec::Hysteria2(parse_hysteria2(&url, source)?),
            // Hysteria v1 and Hysteria2 are different wire protocols with different share-link
            // fields. Both are implemented: stock sing-box builds v1 as `type: "hysteria"`.
            "hysteria" => ServerSpec::Hysteria(parse_hysteria(&url, source)?),
            "tuic" => ServerSpec::Tuic(parse_tuic(&url, source)?),
            "socks" | "socks5" | "socks4" | "socks4a" => {
                ServerSpec::Socks(parse_socks(&url, source)?)
            }
            // A forward proxy, not a web page: the parser requires an explicit port, and the
            // detector only treats `http(s)://` as a proxy when that port is present.
            "http" | "https" => ServerSpec::Http(parse_http_proxy(&url, source)?),
            // NaiveProxy spells its two transports in the scheme. `naive://` is accepted as the
            // HTTP/2 form because clients in the wild emit it, but the canonical export uses the
            // explicit `naive+https://`.
            "naive" | "naive+https" => ServerSpec::Naive(parse_naive(&url, false, source)?),
            "naive+quic" => ServerSpec::Naive(parse_naive(&url, true, source)?),
            "anytls" => ServerSpec::AnyTls(parse_anytls(&url, source)?),
            "juicity" => return Err(unsupported_protocol_message("Juicity", "juicity")),
            "ssr" => return Err(unsupported_protocol_message("ShadowsocksR", "ssr")),
            "tg" => return Err(unsupported_protocol_message("Telegram MTProto", "tg")),
            "wireguard" => ServerSpec::Wg(parse_wireguard(&url, source)?),
            _ => return Err(format!("unsupported URI scheme: {scheme}")),
        };
        finish(&name, spec)?
    };

    if stripped_controls {
        parsed.warnings.push(repair_warning(
            "repair_uri_controls",
            "removed control characters from proxy URI before parsing",
        ));
    }
    if decoded_entities {
        parsed.warnings.push(repair_warning(
            "repair_html_entities",
            "unescaped HTML entities in proxy URI before parsing",
        ));
    }
    if repaired_scheme {
        parsed.warnings.push(repair_warning(
            "repair_scheme_mislabel",
            "share link used a Shadowsocks or VMess scheme but carries VLESS fields; reparsed as VLESS",
        ));
    }
    if repaired_percent {
        parsed.warnings.push(repair_warning(
            "repair_uri_percent",
            "escaped malformed percent sequence in proxy URI",
        ));
    }
    if opaque_vless {
        parsed.warnings.push(repair_warning(
            "repair_vless_opaque_base64",
            "decoded non-standard opaque Base64 VLESS payload",
        ));
    }
    if repaired_credentials {
        parsed.warnings.push(repair_warning(
            "repair_uri_credentials",
            "escaped non-standard URI credentials before parsing",
        ));
    }
    if repaired_xtls {
        parsed.warnings.push(repair_warning(
            "repair_security_xtls",
            "mapped security=xtls to sing-box TLS",
        ));
    }
    if ignored_final_mask {
        parsed.warnings.push(repair_warning(
            "warn_finalmask_unsupported",
            "share link FinalMask/fm extension has no stock sing-box equivalent and is ignored",
        ));
    }
    Ok(parsed)
}

fn repair_warning(code: &str, message: &str) -> ImportWarning {
    ImportWarning {
        code: code.into(),
        message: message.into(),
    }
}

/// Subscription aggregators routinely round-trip share links through HTML, which turns the query
/// separator into `&amp;`. Left alone, every parameter after the first would be keyed `amp;<name>`
/// and silently dropped — which is how a link that does carry `pbk=` still reports a missing
/// Reality public key.
fn decode_html_entities(value: &str) -> (String, bool) {
    if !value.contains('&') {
        return (value.to_owned(), false);
    }
    // `to_ascii_lowercase` only rewrites ASCII letters, so byte offsets stay valid in both strings.
    let lower = value.to_ascii_lowercase();
    let mut out = String::with_capacity(value.len());
    let mut changed = false;
    let mut index = 0usize;
    while index < value.len() {
        let entity_len = ["&amp;", "&#38;", "&#x26;"]
            .into_iter()
            .find(|entity| lower[index..].starts_with(entity))
            .map(str::len);
        if let Some(len) = entity_len {
            out.push('&');
            changed = true;
            index += len;
            continue;
        }
        let Some(ch) = value[index..].chars().next() else {
            break;
        };
        out.push(ch);
        index += ch.len_utf8();
    }
    (out, changed)
}

/// Some aggregators relabel a VLESS share link as `ss://` or `vmess://`, or glue a country/channel
/// tag onto the scheme (`germanyvmess://`, `ar-vless://`). The credential slot and the query are
/// still unmistakably VLESS, so recover the link instead of failing on a base64 decode of a UUID.
///
/// # Why the prefix repair is a table and not a suffix match
///
/// A blind suffix match turns the truncated `less://` into Shadowsocks (`…ss`). The base list is
/// explicit, names the one observed truncation, and requires a non-empty provider prefix made only
/// of scheme-safe characters. Anything it does not recognise stays untouched and is refused by its
/// own name later.
fn repair_mislabeled_scheme(value: &str) -> (String, bool) {
    let Some(scheme_end) = value.find("://") else {
        return (value.to_owned(), false);
    };
    let scheme = value[..scheme_end].trim().to_ascii_lowercase();
    let mut repaired = value.to_owned();
    let mut changed = false;

    if let Some(canonical) = prefixed_scheme(&scheme) {
        repaired = format!("{canonical}://{}", &value[scheme_end + 3..]);
        changed = true;
    }

    let Some(scheme_end) = repaired.find("://") else {
        return (repaired, changed);
    };
    let current = repaired[..scheme_end].trim().to_ascii_lowercase();
    if !matches!(current.as_str(), "ss" | "vmess") {
        return (repaired, changed);
    }
    let body = &repaired[scheme_end + 3..];
    let without_fragment = body.split_once('#').map_or(body, |(head, _)| head);
    let (authority, query_text) = without_fragment
        .split_once('?')
        .map_or((without_fragment, None), |(head, query)| {
            (head, Some(query))
        });
    let Some((userinfo, _)) = authority.rsplit_once('@') else {
        return (repaired, changed);
    };
    if uuid::Uuid::parse_str(percent_decode(userinfo).trim()).is_err() {
        return (repaired, changed);
    }
    // A UUID credential is not a Shadowsocks `method:password` pair and is not a VMess Base64
    // payload. The full Xray query is strong evidence but not required: 1,404 corpus links lost it
    // and still name a VLESS server.
    if let Some(query_text) = query_text {
        let has_transport = url::form_urlencoded::parse(query_text.as_bytes())
            .any(|(key, _)| key.eq_ignore_ascii_case("type"));
        let has_security = url::form_urlencoded::parse(query_text.as_bytes()).any(|(key, _)| {
            key.eq_ignore_ascii_case("security") || key.eq_ignore_ascii_case("encryption")
        });
        // A `?` that carries neither field is still a VLESS-shaped authority; only a `?` that
        // clearly belongs to a Shadowsocks plugin (`?plugin=`) is not.
        let looks_like_ss_plugin = url::form_urlencoded::parse(query_text.as_bytes())
            .any(|(key, _)| key.eq_ignore_ascii_case("plugin"));
        if looks_like_ss_plugin && !(has_transport || has_security) {
            return (repaired, changed);
        }
    }
    (format!("vless://{body}"), true)
}

fn prefixed_scheme(scheme: &str) -> Option<&'static str> {
    // Longest base first: `socks5` must win over `socks`, and `hysteria2` over `hysteria`.
    const BASES: &[&str] = &[
        "hysteria2",
        "hysteria",
        "wireguard",
        "httpupgrade",
        "anytls",
        "vmess",
        "vless",
        "trojan",
        "naive",
        "socks5",
        "socks4",
        "socks",
        "ssr",
        "https",
        "http",
        "hy2",
        "tuic",
        "ss",
    ];
    if scheme == "less" {
        return Some("vless");
    }
    // A canonical scheme must never be treated as another scheme plus a prefix: `hysteria2` ends in
    // `hysteria` and `socks5` ends in `socks`.
    if matches!(
        scheme,
        "vless"
            | "vmess"
            | "ss"
            | "ssr"
            | "trojan"
            | "hysteria"
            | "hysteria2"
            | "hy2"
            | "tuic"
            | "socks"
            | "socks4"
            | "socks4a"
            | "socks5"
            | "wireguard"
            | "anytls"
            | "naive"
            | "naive+https"
            | "naive+quic"
            | "http"
            | "https"
            | "mieru"
            | "juicity"
            | "tg"
    ) {
        return None;
    }
    // Longest base first: `socks5` must win over `socks`, and `hysteria2` over `hysteria`.
    for base in BASES {
        let Some(prefix) = scheme.strip_suffix(base) else {
            continue;
        };
        if prefix.is_empty() || prefix.len() > 96 {
            continue;
        }
        if prefix
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '+')
        {
            return Some(base);
        }
    }
    None
}

fn strip_uri_controls(value: &str) -> (String, bool) {
    let mut changed = false;
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        let bidi = matches!(ch as u32, 0x200e..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069);
        if ch.is_control() || bidi || ch == '\u{009b}' || ch == '\u{001b}' {
            changed = true;
            continue;
        }
        out.push(ch);
    }
    (out, changed)
}

fn repair_malformed_percent_escapes(value: &str) -> (String, bool) {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut changed = false;
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let valid = index + 2 < bytes.len()
                && bytes[index + 1].is_ascii_hexdigit()
                && bytes[index + 2].is_ascii_hexdigit();
            if valid {
                out.extend_from_slice(&bytes[index..index + 3]);
                index += 3;
                continue;
            }
            out.extend_from_slice(b"%25");
            changed = true;
            index += 1;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    // We only copy original UTF-8 bytes and add ASCII, so this conversion cannot fail.
    (
        String::from_utf8(out).unwrap_or_else(|_| value.to_owned()),
        changed,
    )
}

fn prepare_opaque_base64_vless(value: &str) -> Result<(String, bool), String> {
    let Some(body) = strip_prefix_ci(value, "vless://") else {
        return Ok((value.to_owned(), false));
    };
    let (payload, outer_fragment) = body
        .split_once('#')
        .map_or((body, None), |(left, right)| (left, Some(right)));
    let payload = payload.trim();
    if payload.is_empty() || payload.contains('@') || payload.contains('?') {
        return Ok((value.to_owned(), false));
    }
    // 16 KiB decoded payload matches the compatibility bound used by the reference implementation.
    if payload.len() > 24 * 1024 {
        return Err("opaque Base64 VLESS payload is too large".into());
    }
    let Ok(decoded) = decode_base64(payload) else {
        return Ok((value.to_owned(), false));
    };
    if decoded.len() > 16 * 1024 {
        return Err("opaque Base64 VLESS payload is too large".into());
    }
    let Ok(decoded) = String::from_utf8(decoded) else {
        return Ok((value.to_owned(), false));
    };
    let decoded = decoded.trim();
    if decoded.is_empty() {
        return Ok((value.to_owned(), false));
    }
    let lower = decoded.to_ascii_lowercase();
    let mut prepared = if lower.starts_with("vless://") {
        decoded.to_owned()
    } else if decoded.contains("://") {
        return Err("opaque Base64 VLESS payload contains a foreign URI scheme".into());
    } else {
        format!("vless://{decoded}")
    };
    if !prepared.contains('@') {
        return Ok((value.to_owned(), false));
    }
    if let Some(fragment) = outer_fragment {
        if let Some((before, _)) = prepared.split_once('#') {
            prepared = before.to_owned();
        }
        prepared.push('#');
        prepared.push_str(fragment);
    }
    Ok((prepared, true))
}

fn prepare_hierarchical_credentials(value: &str) -> Result<(String, bool), String> {
    let Some(scheme_end) = value.find("://") else {
        return Ok((value.to_owned(), false));
    };
    let scheme = value[..scheme_end].trim().to_ascii_lowercase();
    if matches!(scheme.as_str(), "vmess" | "ss") {
        return Ok((value.to_owned(), false));
    }

    let authority_start = scheme_end + 3;
    let rest = &value[authority_start..];
    let main_end = rest.find(['?', '#']).unwrap_or(rest.len());
    let main = &rest[..main_end];
    let Some(at) = main.rfind('@') else {
        return Ok((value.to_owned(), false));
    };
    let userinfo = &main[..at];
    if userinfo.is_empty() {
        return Ok((value.to_owned(), false));
    }

    let decoded = percent_encoding::percent_decode_str(userinfo)
        .decode_utf8()
        .map_err(|_| format!("decode {scheme} userinfo: invalid UTF-8"))?;
    let encoded = if matches!(
        scheme.as_str(),
        "tuic"
            | "socks"
            | "socks5"
            | "socks4"
            | "socks4a"
            | "naive"
            | "naive+https"
            | "naive+quic"
            | "http"
            | "https"
    ) {
        if let Some((username, password)) = decoded.split_once(':') {
            format!(
                "{}:{}",
                encode_userinfo_component(username),
                encode_userinfo_component(password)
            )
        } else {
            encode_userinfo_component(&decoded)
        }
    } else {
        encode_userinfo_component(&decoded)
    };

    if encoded == userinfo && main.matches('@').count() == 1 {
        return Ok((value.to_owned(), false));
    }

    let mut out = String::with_capacity(value.len() + 16);
    out.push_str(&value[..authority_start]);
    out.push_str(&encoded);
    out.push_str(&main[at..]);
    out.push_str(&rest[main_end..]);
    Ok((out, true))
}

fn encode_userinfo_component(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes().iter().copied() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

fn finish(name: &str, spec: ServerSpec) -> Result<ParsedDraft, String> {
    let (draft, warnings) = finish_draft(name, spec)?;
    Ok(ParsedDraft { draft, warnings })
}

fn parse_vless(url: &Url, source: SourceMeta) -> Result<VlessSpec, String> {
    let q = query(url);
    let tls = parse_tls(&q);
    let endpoint = endpoint_with_default(url, if tls_has_evidence(&tls) { 443 } else { 80 })?;
    let mut flow = nonempty(q.get("flow").cloned());
    if flow
        .as_ref()
        .is_some_and(|v| v.eq_ignore_ascii_case("none"))
    {
        flow = None;
    }
    Ok(VlessSpec {
        endpoint,
        uuid: SecretString::new(user(url)?),
        flow,
        encryption: lookup(&q, &["encryption"]).map(|value| value.trim().to_owned()),
        transport: parse_transport(&q)?,
        tls,
        packet_encoding: lookup(
            &q,
            &["packetEncoding", "packet_encoding", "packet-encoding"],
        ),
        source,
    })
}

fn parse_trojan(url: &Url, source: SourceMeta) -> Result<TrojanSpec, String> {
    let q = query(url);
    let mut tls = parse_tls(&q);
    if tls.mode == TlsMode::Disabled {
        tls.mode = TlsMode::Tls;
    }
    Ok(TrojanSpec {
        endpoint: endpoint_with_default(url, 443)?,
        password: SecretString::new(user(url)?),
        transport: parse_transport(&q)?,
        tls,
        source,
    })
}

fn parse_hysteria2(url: &Url, source: SourceMeta) -> Result<Hysteria2Spec, String> {
    let q = query(url);
    let mut tls = parse_tls(&q);
    if tls.mode == TlsMode::Disabled {
        tls.mode = TlsMode::Tls;
    }
    let password = if url.username().is_empty() {
        lookup(&q, &["auth", "password"]).unwrap_or_default()
    } else {
        percent_decode(url.username())
    };
    if password.is_empty() {
        return Err("Hysteria2 password/auth is missing".into());
    }
    Ok(Hysteria2Spec {
        endpoint: endpoint_with_default(url, 443)?,
        password: SecretString::new(password),
        tls,
        obfs: lookup(&q, &["obfs", "obfs-type"]),
        obfs_password: lookup(&q, &["obfs-password", "obfs_password", "obfsPassword"])
            .map(SecretString::new),
        up_mbps: lookup(&q, &["upmbps", "up", "up_mbps"]).and_then(|v| parse_rate_hint(&v)),
        down_mbps: lookup(&q, &["downmbps", "down", "down_mbps"]).and_then(|v| parse_rate_hint(&v)),
        server_ports: lookup(&q, &["mport", "ports", "server_ports"])
            .map(|value| parse_server_ports(&value))
            .transpose()?
            .unwrap_or_default(),
        hop_interval: lookup(&q, &["hopinterval", "hop_interval", "hop-interval"]),
        source,
    })
}

/// Parse Hysteria's `mport` / `server_ports` list into sing-box's `start:end` entries.
///
/// The link says `20000-40000,46160`; sing-box says `20000:40000` and `46160:46160`. A single port
/// is a one-port range for the same reason: the engine's array is the only shape it accepts.
fn parse_server_ports(value: &str) -> Result<Vec<String>, String> {
    let mut ports = Vec::new();
    for part in value.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let cleansed = part.trim_matches(|ch| ch == '(' || ch == ')' || ch == '[' || ch == ']');
        let (start, end) = cleansed
            .split_once('-')
            .or_else(|| cleansed.split_once(':'))
            .unwrap_or((cleansed, cleansed));
        let start: u16 = start
            .trim()
            .parse()
            .map_err(|_| format!("Hysteria server port is invalid: {part}"))?;
        let end: u16 = end
            .trim()
            .parse()
            .map_err(|_| format!("Hysteria server port is invalid: {part}"))?;
        if start == 0 || end == 0 {
            return Err("Hysteria server port must be greater than zero".into());
        }
        if start > end {
            return Err(format!("Hysteria server port range is reversed: {part}"));
        }
        ports.push(format!("{start}:{end}"));
    }
    Ok(ports)
}

/// A Hysteria v1 share link.
///
/// The link has no userinfo: the credential is `auth`, the TLS name is `peer`/`sni`, the rate hints
/// are `upmbps`/`downmbps`, and the obfuscation is `obfs=xplus` plus `obfsParam`. Stock sing-box's
/// outbound is `type: "hysteria"`; `auth_str` is the credential and `obfs` is the **password**.
fn parse_hysteria(url: &Url, source: SourceMeta) -> Result<HysteriaSpec, String> {
    let q = query(url);
    let mut tls = parse_tls(&q);
    if tls.mode == TlsMode::Disabled {
        tls.mode = TlsMode::Tls;
    }
    // Hysteria v1 names the certificate in `peer`, not in the generic `sni` key.
    if tls.server_name.is_none() {
        tls.server_name = lookup(&q, &["peer", "sni"]);
    }
    if tls.alpn.is_empty() {
        tls.alpn = lookup(&q, &["alpn"]).map_or_else(Vec::new, |value| {
            value.split(',').map(str::to_owned).collect()
        });
    }
    let auth = lookup(&q, &["auth", "auth_str", "auth-str", "password"]).unwrap_or_default();
    let obfs = lookup(&q, &["obfs"]).filter(|value| !value.trim().eq_ignore_ascii_case("none"));
    let obfs_password =
        lookup(&q, &["obfsParam", "obfs-param", "obfs_param"]).map(SecretString::new);
    Ok(HysteriaSpec {
        endpoint: endpoint_with_default(url, 443)?,
        auth: SecretString::new(auth),
        tls,
        obfs,
        obfs_password,
        up_mbps: lookup(&q, &["upmbps", "up", "up_mbps"]).and_then(|v| parse_rate_hint(&v)),
        down_mbps: lookup(&q, &["downmbps", "down", "down_mbps"]).and_then(|v| parse_rate_hint(&v)),
        server_ports: lookup(&q, &["mport", "ports", "server_ports"])
            .map(|value| parse_server_ports(&value))
            .transpose()?
            .unwrap_or_default(),
        hop_interval: lookup(&q, &["hopinterval", "hop_interval", "hop-interval"]),
        source,
    })
}

/// A plain HTTP/HTTPS forward proxy.
///
/// The detector only sends `http(s)://` here when an explicit port is present, so an ordinary web
/// URL in a mixed paste is not mistaken for a node. `https://` is a TLS proxy and `http://` is
/// cleartext.
fn parse_http_proxy(url: &Url, source: SourceMeta) -> Result<HttpProxySpec, String> {
    if url.port().is_none() {
        return Err("HTTP proxy URI has no explicit port; a web URL is not a proxy node".into());
    }
    let q = query(url);
    let mut tls = parse_tls(&q);
    if url.scheme().eq_ignore_ascii_case("https") {
        tls.mode = TlsMode::Tls;
    } else if tls.mode != TlsMode::Disabled {
        // `http://` with `security=tls` is contradictory; the scheme is the transport the engine
        // dials, so the scheme wins.
        tls.mode = TlsMode::Disabled;
    }
    let username = {
        let value = percent_decode(url.username());
        (!value.is_empty()).then(|| SecretString::new(value))
    };
    let password = url.password().map(percent_decode).map(SecretString::new);
    Ok(HttpProxySpec {
        endpoint: endpoint_with_default(
            url,
            if tls.mode == TlsMode::Disabled {
                80
            } else {
                443
            },
        )?,
        username,
        password,
        tls,
        source,
    })
}

fn parse_tuic(url: &Url, source: SourceMeta) -> Result<TuicSpec, String> {
    let q = query(url);
    let username = user(url)?;
    let password = url
        .password()
        .map(percent_decode)
        .or_else(|| lookup(&q, &["password", "token"]))
        .ok_or("TUIC password is missing")?;
    let mut tls = parse_tls(&q);
    if tls.mode == TlsMode::Disabled {
        tls.mode = TlsMode::Tls;
    }
    Ok(TuicSpec {
        endpoint: endpoint_with_default(url, 443)?,
        uuid: SecretString::new(username),
        password: SecretString::new(password),
        tls,
        congestion_control: lookup(
            &q,
            &[
                "congestion_control",
                "congestion-controller",
                "congestion-control",
            ],
        ),
        udp_relay_mode: lookup(&q, &["udp_relay_mode", "udp-relay-mode"]),
        udp_over_stream: lookup(&q, &["udp_over_stream", "udp-over-stream"])
            .is_some_and(|v| boolish(&v)),
        source,
    })
}

/// The refusal shared by the URI and structured importers.
///
/// Mieru and Juicity are real protocols with real share links, and the pinned runtimes implement
/// neither (checked against sing-box `1.14.4` and Xray `26.10.31`). The honest outcome is a named
/// refusal: a profile that is accepted and packed into a config sing-box cannot parse would fail
/// later with a message about an unknown outbound type, which reads like a bug in the import.
pub(crate) fn unsupported_protocol_message(name: &str, scheme: &str) -> String {
    format!(
        "{name} ({scheme}://) is not supported by the pinned sing-box 1.14.4 or Xray 26.10.31 runtimes; the profile was refused instead of being packed into a config that cannot run"
    )
}

/// `WireGuard` is different from Mieru or Juicity: the pinned engines **do** implement it, and this
/// product already runs it through the Xray sidecar as the `Wg` node kind, whose badge is `WGx`
/// (`ADR-0117`, `ADR-0236`). The URI is therefore imported as `Wg`, not refused. This message is kept
/// for the structured importers that see a `WireGuard` *outbound* in a sing-box config, which the
/// pinned sing-box does not accept.
pub(crate) fn unsupported_wireguard_message() -> String {
    "WireGuard (wireguard://) is imported through the Xray sidecar as a WG node; a sing-box `wireguard` *outbound* is not supported because the pinned sing-box exposes WireGuard as an endpoint, not an outbound".into()
}

/// Parse a `wireguard://` share link into the existing `Wg` node kind.
///
/// The shape is the one clients emit:
/// `wireguard://<private-key>@<host>:<port>?publickey=...&address=...&mtu=...&reserved=...`.
/// Xray's `wireguard` outbound (which the `Wg` sidecar already renders) accepts exactly these
/// fields, so an imported node can live in any group, not only the WARP one.
fn parse_wireguard(url: &Url, source: SourceMeta) -> Result<WgWarpSpec, String> {
    let q = query(url);
    // AmneziaWG's noise is not the same recipe as the `finalmask` decoy the WGx sidecar renders.
    // Ignoring it would connect with no obfuscation, which is worse than refusing.
    if ["wnoise", "wnoisecount", "wnoisedelay", "wpayloadsize"]
        .iter()
        .any(|key| q.contains_key(*key))
    {
        return Err(
            "AmneziaWG noise parameters (wnoise/wnoisecount/wnoisedelay/wpayloadsize) are not representable by the Xray WireGuard outbound; the profile was refused instead of connecting without its obfuscation"
                .into(),
        );
    }
    // The current AmneziaWG field names, not only the legacy `wnoise*` ones. A `wireguard://` link
    // has no place for header types, header padding/encryption or the 3.x fields (`ADR-0209`), and
    // the sidecar that renders this link is Xray, whose outbound has no field for them either. If a
    // link carries one, it is an AmneziaWG profile in a shape that cannot preserve it: refusing and
    // naming the import that can (`.conf` or `vpn://`) is the honest answer. `Jc`/`Jmin`/`Jmax`
    // are deliberately absent from this list — they are the WARP decoy the `WGx` renderer knows.
    if let Some(key) = [
        "s1",
        "s2",
        "s3",
        "s4",
        "h1",
        "h2",
        "h3",
        "h4",
        "i1",
        "i2",
        "i3",
        "i4",
        "i5",
        "headerprotectionkey",
        "contentpaddingaddition",
        "rekeyaftertime",
        "rekeytimeout",
        "rejectaftertime",
        "keepalivetimeout",
        "maxhandshakeattempts",
        "randomtrailers",
        "disablecookies",
    ]
    .iter()
    .find(|key| q.contains_key(**key))
    {
        return Err(format!(
            "AmneziaWG parameter `{key}` cannot be represented by a `wireguard://` link, which this product renders as plain WireGuard on Xray; import the `.conf` file or the Amnezia `vpn://` export instead, so the profile runs on the `sing-box-lx` engine with its obfuscation intact"
        ));
    }
    let private_key = {
        let from_userinfo = percent_decode(url.username());
        if from_userinfo.is_empty() {
            url.password()
                .map(percent_decode)
                .or_else(|| wireguard_key(&q, &["privatekey", "private_key", "secretkey"]))
        } else {
            Some(from_userinfo)
        }
    }
    .filter(|value| !value.trim().is_empty())
    .ok_or("WireGuard private key is missing")?;
    let peer_public_key = wireguard_key(&q, &["publickey", "public_key"])
        .filter(|value| !value.trim().is_empty())
        .ok_or("WireGuard peer public key is missing")?;
    let address = lookup(&q, &["address"])
        .filter(|value| !value.trim().is_empty())
        .ok_or("WireGuard address is missing")?;
    let (address_v4, address_v6) = wireguard_addresses(&address)?;
    let mtu = match lookup(&q, &["mtu"]) {
        Some(value) => value
            .trim()
            .parse::<u16>()
            .map_err(|_| format!("WireGuard MTU is not a number: {value:?}"))?,
        None => DEFAULT_WG_MTU,
    };
    if mtu == 0 {
        return Err("WireGuard MTU must be greater than zero".into());
    }
    let keepalive = lookup(
        &q,
        &["keepalive", "persistentkeepalive", "persistent_keepalive"],
    )
    .map(|value| {
        value
            .trim()
            .parse::<u16>()
            .map_err(|_| format!("WireGuard keepalive is not a number: {value:?}"))
    })
    .transpose()?;
    let reserved = match lookup(&q, &["reserved"]) {
        Some(value) if !value.trim().is_empty() => {
            let bytes = value
                .split(',')
                .map(|part| {
                    part.trim()
                        .parse::<u8>()
                        .map_err(|_| format!("WireGuard reserved byte is not a number: {part:?}"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if bytes.len() != 3 {
                return Err(
                    "WireGuard reserved must be exactly three comma-separated bytes".into(),
                );
            }
            Some(bytes)
        }
        _ => None,
    };
    let host = url
        .host_str()
        .ok_or("WireGuard endpoint host is missing")?
        .trim()
        .to_owned();
    if host.parse::<std::net::IpAddr>().is_err() {
        return Err(format!(
            "WireGuard endpoint {host:?} is a host name; the Xray sidecar needs a literal IP address"
        ));
    }
    Ok(WgWarpSpec {
        tunnel: Endpoint {
            host,
            port: url.port().unwrap_or(51820),
        },
        account: WgAccount {
            private_key: SecretString::new(private_key),
            address_v4,
            address_v6,
            peer_public_key,
            mtu,
            reserved,
            pre_shared_key: wireguard_key(&q, &["presharedkey", "pre_shared_key", "psk"])
                .filter(|value| !value.trim().is_empty())
                .map(SecretString::new),
            keepalive,
            device_id: String::new(),
            access_token: SecretString::new(""),
            // One explicit port means "this is the endpoint", not a WARP registration's advertised
            // pool; `attempts_for` reads a one-entry list as pinned and never sweeps Cloudflare.
            endpoint_ports: vec![url.port().unwrap_or(51820)],
            created_at_ms: 0,
        },
        decoy: WarpDecoy::none(),
        source,
    })
}

/// A `WireGuard` key from the query, with the `+` repair.
///
/// `application/x-www-form-urlencoded` decodes a raw `+` as a space. Base64 never contains a space,
/// so a space in a key is a `+` the producer did not escape. `%2B` is decoded to `+` already.
fn wireguard_key(q: &HashMap<String, String>, names: &[&str]) -> Option<String> {
    lookup(q, names).map(|value| value.replace(' ', "+"))
}

/// Split the URI's `address` list into the one `IPv4` and one `IPv6` address `WgAccount` holds.
pub(crate) fn wireguard_addresses(raw: &str) -> Result<(String, String), String> {
    let mut v4 = None;
    let mut v6 = None;
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let address = part.split('/').next().unwrap_or(part).trim();
        match address.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(value)) => {
                if v4.replace(value.to_string()).is_some() {
                    return Err("WireGuard profile carries more than one IPv4 address".into());
                }
            }
            Ok(std::net::IpAddr::V6(value)) => {
                if v6.replace(value.to_string()).is_some() {
                    return Err("WireGuard profile carries more than one IPv6 address".into());
                }
            }
            Err(_) => {
                return Err(format!("WireGuard address {part:?} is not an IP address"));
            }
        }
    }
    if v4.is_none() && v6.is_none() {
        return Err("WireGuard profile has no tunnel address".into());
    }
    Ok((v4.unwrap_or_default(), v6.unwrap_or_default()))
}

fn parse_anytls(url: &Url, source: SourceMeta) -> Result<AnyTlsSpec, String> {
    let q = query(url);
    let mut tls = parse_tls(&q);
    // AnyTLS has no cleartext mode. Corpus links often say `security=none` while still carrying an
    // SNI; that is a client-side label, not an instruction to speak plaintext.
    if tls.mode == TlsMode::Disabled {
        tls.mode = TlsMode::Tls;
    }
    let password = {
        let from_userinfo = percent_decode(url.username());
        if from_userinfo.is_empty() {
            url.password()
                .map(percent_decode)
                .or_else(|| lookup(&q, &["password"]))
        } else {
            Some(from_userinfo)
        }
    }
    .filter(|value| !value.is_empty())
    .ok_or("AnyTLS password is missing")?;
    Ok(AnyTlsSpec {
        endpoint: endpoint_with_default(url, 443)?,
        password: SecretString::new(password),
        tls,
        source,
    })
}

fn parse_naive(url: &Url, quic_scheme: bool, source: SourceMeta) -> Result<NaiveSpec, String> {
    let q = query(url);
    let mut tls = parse_tls(&q);
    // NaiveProxy has no cleartext mode. A link that omitted `security` still means TLS, and the
    // normalizer records the repair rather than letting the compiler emit an impossible outbound.
    if tls.mode == TlsMode::Disabled {
        tls.mode = TlsMode::Tls;
    }
    let username = {
        let from_userinfo = percent_decode(url.username());
        if from_userinfo.is_empty() {
            lookup(&q, &["username", "user"])
        } else {
            Some(from_userinfo)
        }
    }
    .filter(|value| !value.trim().is_empty());
    let password = url
        .password()
        .map(percent_decode)
        .or_else(|| lookup(&q, &["password"]))
        .filter(|value| !value.is_empty());
    match (&username, &password) {
        (None, Some(_)) => {
            return Err("NaiveProxy password is present without a username".into());
        }
        (Some(_), None) => {
            return Err("NaiveProxy password is missing".into());
        }
        _ => {}
    }
    let quic = quic_scheme || lookup(&q, &["quic"]).is_some_and(|value| boolish(&value));
    Ok(NaiveSpec {
        endpoint: endpoint_with_default(url, 443)?,
        username: username.map(SecretString::new),
        password: password.map(SecretString::new),
        quic,
        tls,
        source,
    })
}

fn parse_socks(url: &Url, source: SourceMeta) -> Result<SocksSpec, String> {
    let version = match url.scheme().to_ascii_lowercase().as_str() {
        "socks4" => SocksVersion::V4,
        "socks4a" => SocksVersion::V4a,
        _ => SocksVersion::V5,
    };
    let username =
        (!url.username().is_empty()).then(|| SecretString::new(percent_decode(url.username())));
    let password = url.password().map(|v| SecretString::new(percent_decode(v)));
    Ok(SocksSpec {
        endpoint: endpoint_with_default(url, 1080)?,
        version,
        username,
        password,
        source,
    })
}

fn parse_ss(input: &str, source: SourceMeta) -> Result<ParsedDraft, String> {
    let body = strip_prefix_ci(input, "ss://").ok_or("invalid Shadowsocks URI")?;
    let (without_fragment, fragment) = body.split_once('#').map_or((body, ""), |(a, b)| (a, b));
    let name = percent_decode(fragment);
    let (authority, query_text) = without_fragment
        .split_once('?')
        .map_or((without_fragment, ""), |(a, b)| (a, b));
    let q = url::form_urlencoded::parse(query_text.as_bytes())
        .into_owned()
        .collect::<HashMap<_, _>>();

    // An `ss://` envelope whose payload is a complete VMess JSON profile is a relabelled VMess
    // link, not Shadowsocks. In the corpus the profile is Base64; a raw, percent-encoded JSON body
    // shows up too. A payload with `@` is a wrapped credentials@endpoint shape and belongs to the
    // branch below; the check itself is structural (address, id and port), not a guess.
    if !authority.contains('@') {
        let text = percent_decode(authority);
        let profile = decode_vmess_profile(&text).or_else(|| {
            decode_base64(&text).ok().and_then(|bytes| {
                String::from_utf8(bytes)
                    .ok()
                    .and_then(|decoded| decode_vmess_profile(&decoded))
            })
        });
        if let Some(mut value) = profile {
            give_profile_the_fragment_name(&mut value, fragment);
            let mut draft = parse_vmess_object(&value, source)?;
            draft.warnings.insert(
                0,
                repair_warning(
                    "repair_ss_vmess_payload",
                    "an ss:// envelope carried a complete VMess JSON profile; parsed it as VMess",
                ),
            );
            return Ok(draft);
        }
    }

    let (userinfo, hostport) = if let Some((left, right)) = authority.rsplit_once('@') {
        (decode_b64_or_plain(left)?, right.to_string())
    } else {
        let decoded = decode_b64_or_plain(authority)?;
        decoded
            .rsplit_once('@')
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .ok_or("Shadowsocks URI is missing endpoint")?
    };
    // The same relabel can put the Base64 profile in the credential slot and a redundant endpoint
    // after it (`ss://<base64-json>@host:port`). The profile's own address wins; the endpoint slot
    // is what the producer wrapped around it.
    if let Some(mut value) = decode_vmess_profile(&userinfo) {
        give_profile_the_fragment_name(&mut value, fragment);
        let mut draft = parse_vmess_object(&value, source)?;
        draft.warnings.insert(
            0,
            repair_warning(
                "repair_ss_vmess_payload",
                "an ss:// envelope carried a complete VMess JSON profile; parsed it as VMess",
            ),
        );
        return Ok(draft);
    }
    let (method, password) = userinfo
        .split_once(':')
        .ok_or("Shadowsocks credentials must be method:password")?;
    let endpoint = parse_host_port(&hostport, None)?;
    let plugin_value = q
        .get("plugin")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("none"))
        .map(str::to_owned);
    let (plugin, plugin_opts) = plugin_value.as_deref().map_or((None, None), |value| {
        let mut parts = value.splitn(2, ';');
        (
            parts.next().map(str::to_owned),
            parts.next().map(str::to_owned),
        )
    });
    finish(
        &name,
        ServerSpec::Shadowsocks(ShadowsocksSpec {
            endpoint,
            method: method.to_string(),
            password: SecretString::new(password),
            plugin,
            plugin_opts: q.get("plugin-opts").cloned().or(plugin_opts),
            source,
        }),
    )
}

pub fn parse_vmess_payload(input: &str, mut source: SourceMeta) -> Result<ParsedDraft, String> {
    source.original_format = ImportFormat::Uri;
    let encoded = strip_prefix_ci(input, "vmess://").ok_or("invalid VMess URI")?;
    // v2rayN appends the display name as a URI fragment (`vmess://<base64>#<name>`). The fragment
    // is not part of the Base64 payload, so it must be split off before decoding.
    let (payload, fragment) = encoded
        .split_once('#')
        .map_or((encoded, None), |(head, tail)| (head, Some(tail)));
    // Three envelope defects seen in the corpus, all outside the Base64 payload: a query appended
    // to it, a percent-encoded payload, and a display token separated by a space.
    let mut repaired = false;
    let mut candidate = payload.trim();
    if let Some((head, _)) = candidate.split_once('?') {
        candidate = head.trim();
        repaired = true;
    }
    if let Some(first) = candidate.split_whitespace().next()
        && first.len() != candidate.len()
    {
        candidate = first;
        repaired = true;
    }
    let raw = if let Ok(bytes) = decode_base64(candidate) {
        bytes
    } else {
        let decoded = percent_decode(candidate);
        let bytes =
            decode_base64(&decoded).map_err(|_| "VMess payload is not valid base64".to_string())?;
        repaired = true;
        bytes
    };
    let mut value: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("invalid VMess JSON: {e}"))?;
    // The payload's own `ps`/`name` wins; the fragment is only a fallback when the JSON carries no
    // name at all, which keeps the normalizer's single naming path authoritative.
    if value.get("ps").is_none() && value.get("name").is_none() {
        let from_fragment = fragment
            .map(|fragment| normalize_name(&percent_decode(fragment)))
            .filter(|name| !name.trim().is_empty());
        if let (Some(name), Some(object)) = (from_fragment, value.as_object_mut()) {
            object.insert("ps".into(), Value::String(name));
        }
    }
    let mut parsed = parse_vmess_object(&value, source)?;
    if repaired {
        parsed.warnings.push(repair_warning(
            "repair_vmess_payload_envelope",
            "stripped a query, percent-encoding or display token from the VMess payload",
        ));
    }
    Ok(parsed)
}

/// Recognise a complete `VMess` JSON profile inside an `ss://` envelope.
///
/// The test is structural and deliberately strict: an address, a credential and a port. A
/// Shadowsocks `method:password` string and a Base64 credential can never satisfy it.
fn decode_vmess_profile(text: &str) -> Option<Value> {
    let text = text.trim();
    if !text.starts_with('{') {
        return None;
    }
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let has_address = object.contains_key("add") || object.contains_key("address");
    let has_id = object.contains_key("id") || object.contains_key("uuid");
    let has_port = object.contains_key("port");
    (has_address && has_id && has_port).then_some(value)
}

fn give_profile_the_fragment_name(value: &mut Value, fragment: &str) {
    if value.get("ps").is_some() || value.get("name").is_some() {
        return;
    }
    let name = normalize_name(&percent_decode(fragment));
    if name.trim().is_empty() {
        return;
    }
    if let Some(object) = value.as_object_mut() {
        object.insert("ps".into(), Value::String(name));
    }
}

pub fn parse_vmess_object(value: &Value, source: SourceMeta) -> Result<ParsedDraft, String> {
    let host = value
        .get("add")
        .or_else(|| value.get("address"))
        .and_then(Value::as_str)
        .ok_or("VMess address is missing")?
        .trim()
        .to_string();
    let tls_text = value
        .get("tls")
        .or_else(|| value.get("security"))
        .and_then(value_to_string)
        .unwrap_or_default();
    let tls_enabled = matches!(
        tls_text.trim().to_ascii_lowercase().as_str(),
        "tls" | "xtls" | "true" | "1"
    );
    let port = value
        .get("port")
        .and_then(value_to_u16)
        .unwrap_or(if tls_enabled { 443 } else { 80 });
    let uuid = value
        .get("id")
        .or_else(|| value.get("uuid"))
        .and_then(Value::as_str)
        .ok_or("VMess id is missing")?;
    let name = value
        .get("ps")
        .or_else(|| value.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("noname")
        .to_string();
    let net = value
        .get("net")
        .or_else(|| value.get("network"))
        .and_then(Value::as_str)
        .unwrap_or("tcp");
    let transport = transport_from_parts(
        net,
        value.get("path").and_then(Value::as_str),
        value.get("host").and_then(Value::as_str),
        value
            .get("serviceName")
            .or_else(|| value.get("service_name"))
            .and_then(Value::as_str),
        value.get("mode").and_then(Value::as_str),
    )?;
    let mut tls = TlsOptions {
        mode: if tls_enabled {
            TlsMode::Tls
        } else {
            TlsMode::Disabled
        },
        server_name: value
            .get("sni")
            .or_else(|| value.get("serverName"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        alpn: value
            .get("alpn")
            .map(value_to_string_list)
            .unwrap_or_default(),
        allow_insecure: value
            .get("allowInsecure")
            .or_else(|| value.get("insecure"))
            .is_some_and(value_boolish),
        utls_fingerprint: value
            .get("fp")
            .or_else(|| value.get("fingerprint"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        certificate_pin_sha256: value
            .get("pinSHA256")
            .and_then(Value::as_str)
            .map(str::to_owned),
        reality: None,
        ..TlsOptions::default()
    };
    if tls.mode == TlsMode::Disabled
        && (tls.server_name.is_some() || tls.utls_fingerprint.is_some() || !tls.alpn.is_empty())
    {
        tls.mode = TlsMode::Tls;
    }
    finish(
        &name,
        ServerSpec::Vmess(VmessSpec {
            endpoint: Endpoint { host, port },
            uuid: SecretString::new(uuid),
            alter_id: value
                .get("aid")
                .or_else(|| value.get("alterId"))
                .and_then(value_to_u32)
                .unwrap_or(0),
            security: value
                .get("scy")
                .or_else(|| value.get("cipher"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            transport,
            tls,
            source,
        }),
    )
}

fn endpoint_with_default(url: &Url, default_port: u16) -> Result<Endpoint, String> {
    let host = url
        .host_str()
        .ok_or("endpoint host is missing")?
        .trim()
        .to_string();
    let port = url
        .port()
        .or_else(|| url.port_or_known_default())
        .unwrap_or(default_port);
    Ok(Endpoint { host, port })
}

fn user(url: &Url) -> Result<String, String> {
    let value = percent_decode(url.username());
    if value.is_empty() {
        Err("credential is missing".into())
    } else {
        Ok(value)
    }
}

fn query(url: &Url) -> HashMap<String, String> {
    url.query_pairs().into_owned().collect()
}
fn fragment_name(url: &Url) -> String {
    normalize_name(&percent_decode(url.fragment().unwrap_or("noname")))
}

/// A transport kind is a bare token, but providers routinely glue their channel tag onto the value
/// (`type=tcp#1@channel`, `type=tcp@channel`, `type=tcp,`, `type=tcp¬e=...`). Everything from the
/// first character outside `[A-Za-z0-9_-]` is provider noise, so drop it and keep the real token.
fn transport_kind_token(kind: &str) -> String {
    let trimmed = kind.trim();
    let end = trimmed
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))
        .unwrap_or(trimmed.len());
    trimmed[..end].to_ascii_lowercase()
}

/// Map a source format's transport fields onto the canonical transport. `mode` is only meaningful
/// for XHTTP, and `service` only for gRPC; every other kind ignores the fields that do not apply.
pub fn transport_from_parts(
    kind: &str,
    path: Option<&str>,
    host: Option<&str>,
    service: Option<&str>,
    mode: Option<&str>,
) -> Result<Transport, String> {
    match transport_kind_token(kind).as_str() {
        "" | "tcp" | "raw" | "none" => Ok(Transport::Tcp),
        "ws" | "websocket" => Ok(Transport::WebSocket {
            path: path.unwrap_or("/").to_string(),
            host: nonempty_str(host),
        }),
        "grpc" => Ok(Transport::Grpc {
            service_name: service.or(path).unwrap_or("").to_string(),
        }),
        "h2" | "http" | "http2" => Ok(Transport::Http {
            path: nonempty_str(path),
            host: nonempty_str(host),
        }),
        "httpupgrade" | "http_upgrade" | "http-upgrade" => Ok(Transport::HttpUpgrade {
            path: path.unwrap_or("/").to_string(),
            host: nonempty_str(host),
        }),
        // XHTTP (formerly `splithttp`) is a Project X transport with no stock sing-box equivalent.
        // It is preserved as a typed canonical transport so the server is classified onto the
        // auxiliary Xray sidecar rather than rejected or mistranslated (ADR-0015 decision 10).
        "xhttp" | "splithttp" | "split_http" | "split-http" => Ok(Transport::Xhttp {
            path: path.unwrap_or("/").to_string(),
            host: nonempty_str(host),
            mode: XhttpMode::parse(mode).unwrap_or_default(),
            extra: None,
        }),
        "kcp" => Ok(Transport::Mkcp {
            header_type: None,
            seed: None,
        }),
        other => Err(format!("unsupported sing-box transport: {other}")),
    }
}

fn parse_transport(q: &HashMap<String, String>) -> Result<Transport, String> {
    let kind = transport_kind_token(&lookup(q, &["type", "network", "net"]).unwrap_or_default());
    if matches!(kind.as_str(), "" | "tcp" | "raw" | "none") {
        let header_type =
            transport_kind_token(&lookup(q, &["headerType", "header_type"]).unwrap_or_default());
        match header_type.as_str() {
            "" | "none" => {}
            // Xray's camouflage over raw TCP is not HTTP/2. It is its own transport, rendered by
            // Xray; stock sing-box and lx have no equivalent (`ADR-0233`).
            "http" => {
                return Ok(Transport::TcpHttpHeader {
                    path: lookup(q, &["path"]),
                    host: lookup(q, &["host"]),
                });
            }
            other => return Err(format!("unsupported Xray TCP header type: {other}")),
        }
    }
    if kind == "kcp" {
        return Ok(Transport::Mkcp {
            header_type: lookup(q, &["headerType", "header_type"])
                .map(|value| transport_kind_token(&value))
                .filter(|value| !value.is_empty() && value != "none"),
            seed: lookup(q, &["seed"]),
        });
    }
    let mut transport = transport_from_parts(
        &kind,
        lookup(q, &["path"]).as_deref(),
        lookup(q, &["host"]).as_deref(),
        lookup(q, &["serviceName", "service_name", "service-name"]).as_deref(),
        lookup(q, &["mode"]).as_deref(),
    )?;
    // Xray's XHTTP `extra` object is richer than anything the canonical transport names, so it is
    // kept verbatim for export and for the flat fields `sing-box-lx` does expose (`ADR-0233`).
    if let Transport::Xhttp { extra, .. } = &mut transport {
        *extra = lookup(q, &["extra"]).filter(|value| !value.trim().is_empty());
    }
    Ok(transport)
}

/// The eight fields a link or an export can say about TLS.
///
/// A struct rather than eight positional arguments, five of which are `Option<&str>`: a call site that
/// passed `sni` where `pin` belongs compiled and said nothing, and the reviewer had to count
/// arguments to see it. Every field defaults to "the link said nothing", which is what an absent
/// field already meant (`iteration 66`).
#[derive(Debug, Default, Clone)]
pub struct TlsFields<'a> {
    /// `security=` — `tls`, `reality`, or an off-sentinel.
    pub security: Option<&'a str>,
    /// `sni=` — the name the certificate is checked against.
    pub sni: Option<&'a str>,
    /// `fp=` — the uTLS fingerprint the client should imitate.
    pub fingerprint: Option<&'a str>,
    /// `alpn=` — the protocols offered, already split.
    pub alpn: Vec<String>,
    /// `allowInsecure=`/`skip-cert-verify=` — verify nothing.
    pub insecure: bool,
    /// `pbk=` — the Reality public key.
    pub public_key: Option<&'a str>,
    /// `sid=` — the Reality short id.
    pub short_id: Option<&'a str>,
    /// `pinSHA256=` — a pinned certificate hash.
    pub pin: Option<&'a str>,
    /// `ech=` — an `ECHConfigList`, or the literal `true` when DNS supplies it.
    pub ech: Option<&'a str>,
    /// `disable_sni=` — TUIC's "omit the SNI extension".
    pub disable_sni: bool,
}

#[must_use]
pub fn parse_tls_fields(fields: TlsFields<'_>) -> TlsOptions {
    let TlsFields {
        security,
        sni,
        fingerprint,
        alpn,
        insecure,
        public_key,
        short_id,
        pin,
        ech,
        disable_sni,
    } = fields;
    let security = security.unwrap_or("").trim().to_ascii_lowercase();
    // The recognised off-sentinels are `none`, `false`, `0` and `""`; an unrecognised value is off
    // for the same reason rather than being an error, because `security` arrives from arbitrary
    // share links and failing to parse it would drop the whole server over one field.
    let mode = match security.as_str() {
        "reality" => TlsMode::Reality,
        "tls" | "xtls" | "1" | "true" => TlsMode::Tls,
        _ => TlsMode::Disabled,
    };
    let has_reality_fields = public_key.is_some_and(|v| !v.trim().is_empty())
        || short_id.is_some_and(|v| !v.trim().is_empty());
    TlsOptions {
        mode,
        server_name: nonempty_str(sni),
        alpn,
        allow_insecure: insecure,
        utls_fingerprint: nonempty_str(fingerprint),
        certificate_pin_sha256: nonempty_str(pin),
        // Keep Reality fields even when `security=reality` was omitted. The normalizer owns the
        // repair and emits the stable `repair_reality_inferred` warning instead of silently
        // changing semantics in the parser.
        reality: (mode == TlsMode::Reality || has_reality_fields).then(|| RealityOptions {
            public_key: public_key.unwrap_or("").trim().to_string(),
            short_id: nonempty_str(short_id),
        }),
        ech: ech.and_then(parse_ech),
        disable_sni,
    }
}

/// `ech=true` enables ECH with no list; anything else is a Base64 `ECHConfigList`.
fn parse_ech(value: &str) -> Option<EchConfig> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if matches!(value.to_ascii_lowercase().as_str(), "true" | "1") {
        return Some(EchConfig { config_list: None });
    }
    Some(EchConfig {
        config_list: Some(value.to_owned()),
    })
}

fn tls_has_evidence(tls: &TlsOptions) -> bool {
    tls.mode != TlsMode::Disabled
        || tls.server_name.is_some()
        || tls.utls_fingerprint.is_some()
        || !tls.alpn.is_empty()
        || tls.allow_insecure
        || tls
            .reality
            .as_ref()
            .is_some_and(|reality| !reality.public_key.trim().is_empty())
}

fn parse_tls(q: &HashMap<String, String>) -> TlsOptions {
    parse_tls_fields(TlsFields {
        security: lookup(q, &["security", "tls"]).as_deref(),
        sni: lookup(q, &["sni", "server_name", "servername"]).as_deref(),
        fingerprint: lookup(q, &["fp", "fingerprint", "client-fingerprint"]).as_deref(),
        alpn: lookup(q, &["alpn"])
            .map(|v| v.split(',').map(str::to_owned).collect())
            .unwrap_or_default(),
        insecure: lookup(
            q,
            &[
                "allowInsecure",
                "allow_insecure",
                "insecure",
                "skip-cert-verify",
            ],
        )
        .is_some_and(|v| boolish(&v)),
        public_key: lookup(q, &["pbk", "public_key", "public-key"]).as_deref(),
        short_id: lookup(q, &["sid", "short_id", "short-id"]).as_deref(),
        pin: lookup(q, &["pinSHA256", "pin_sha256"]).as_deref(),
        ech: lookup(q, &["ech"]).as_deref(),
        disable_sni: lookup(q, &["disable_sni", "disable-sni", "disableSni"])
            .is_some_and(|v| boolish(&v)),
    })
}

fn parse_host_port(value: &str, default_port: Option<u16>) -> Result<Endpoint, String> {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix('[') {
        if let Some((host, port)) = rest.split_once("]:") {
            return Ok(Endpoint {
                host: host.to_string(),
                port: port.parse().map_err(|_| "invalid port")?,
            });
        }
        if let Some(host) = rest.strip_suffix(']') {
            return default_port
                .map(|port| Endpoint {
                    host: host.to_string(),
                    port,
                })
                .ok_or("endpoint port is missing".into());
        }
    }
    if let Some((host, port)) = value.rsplit_once(':') {
        // A port is a maximal digit run. When a wrapped share link loses its query delimiter the
        // separator lands on the port (`82.38.31.7:80808?`), so take the digits and ignore the tail
        // rather than falling through to "port is missing".
        let digits: String = port.chars().take_while(char::is_ascii_digit).collect();
        if !host.is_empty() && !digits.is_empty() {
            return Ok(Endpoint {
                host: host.to_string(),
                port: digits.parse().map_err(|_| "invalid port")?,
            });
        }
    }
    default_port
        .map(|port| Endpoint {
            host: value.to_string(),
            port,
        })
        .ok_or("endpoint port is missing".into())
}

fn percent_decode(value: &str) -> String {
    percent_encoding::percent_decode_str(value)
        .decode_utf8_lossy()
        .into_owned()
}
fn decode_b64_or_plain(value: &str) -> Result<String, String> {
    // Percent-encoded padding (`...dWQ%3D`) is common in the wild and is not base64 alphabet, so
    // decode the escapes first and only then decide whether this is plain or wrapped credentials.
    let decoded = percent_decode(value);
    if decoded.contains(':') {
        return Ok(decoded);
    }
    let bytes = decode_base64(&decoded).map_err(|_| "invalid base64 credentials")?;
    String::from_utf8(bytes).map_err(|_| "credentials are not UTF-8".into())
}
fn decode_base64(value: &str) -> Result<Vec<u8>, base64::DecodeError> {
    let clean = value.trim();
    general_purpose::STANDARD
        .decode(clean)
        .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(clean))
        .or_else(|_| general_purpose::URL_SAFE.decode(clean))
        .or_else(|_| general_purpose::URL_SAFE_NO_PAD.decode(clean))
}
fn strip_prefix_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    value
        .get(..prefix.len())
        .filter(|p| p.eq_ignore_ascii_case(prefix))
        .map(|_| &value[prefix.len()..])
}
fn nonempty(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}
fn nonempty_str(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}
fn lookup(q: &HashMap<String, String>, names: &[&str]) -> Option<String> {
    for name in names {
        if let Some(v) = q.get(*name) {
            return Some(v.clone());
        }
        if let Some((_, v)) = q.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
            return Some(v.clone());
        }
    }
    None
}
fn boolish(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}
fn value_boolish(value: &Value) -> bool {
    value
        .as_bool()
        .unwrap_or_else(|| value.as_str().is_some_and(boolish))
        || value.as_i64().is_some_and(|v| v != 0)
}
fn value_to_u16(value: &Value) -> Option<u16> {
    value
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .or_else(|| value.as_str()?.trim().parse().ok())
}
fn value_to_u32(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .or_else(|| value.as_str()?.trim().parse().ok())
}
fn value_to_string(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_bool().map(|v| v.to_string()))
        .or_else(|| value.as_i64().map(|v| v.to_string()))
}
fn value_to_string_list(value: &Value) -> Vec<String> {
    if let Some(items) = value.as_array() {
        return items.iter().filter_map(value_to_string).collect();
    }
    value
        .as_str()
        .map(|v| v.split(',').map(str::to_owned).collect())
        .unwrap_or_default()
}
/// The advertised rate in Mb/s, if the link states one.
///
/// The value is clamped at zero before it is converted, so no sign can be lost, and the truncation
/// is the `round` the line above asked for — a link that says `10.5mbps` means ten and a half, and the
/// hint is whole. Both casts are allowed here, at the one place that converts a float, rather than at
/// the workspace level where they would hide a real truncation elsewhere (`iteration 66`).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn parse_rate_hint(value: &str) -> Option<u32> {
    let clean = value
        .trim()
        .to_ascii_lowercase()
        .replace("mbps", "")
        .replace("mb", "")
        .trim()
        .to_owned();
    clean.parse::<f32>().ok().map(|v| v.max(0.0).round() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: neko_domain::SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::Uri,
        }
    }
    #[test]
    fn repairs_missing_vless_tls_port() {
        let parsed = parse_uri_with_warnings(
            "vless://00000000-0000-0000-0000-000000000001@example.com?security=tls#x",
            source(),
        )
        .expect("parse");
        assert_eq!(parsed.draft.spec.endpoint().port, 443);
    }
    #[test]
    fn rejects_unknown_transport() {
        assert!(transport_from_parts("quic", None, None, None, None).is_err());
    }

    /// Cloudflare's email protection replaces `credential@address` with a literal placeholder. The
    /// URL parser then reports the stray `[` as an invalid `IPv6` address, which names the symptom
    /// rather than the cause.
    #[test]
    fn email_protection_placeholder_is_reported_with_its_actual_cause() {
        for placeholder in [
            "[email\u{a0}protected]",
            "[email protected]",
            "[emailprotected]",
        ] {
            let uri = format!("vless://{placeholder}:443?security=reality#node");
            let error = parse_uri_with_warnings(&uri, source()).expect_err("must be rejected");
            assert_eq!(
                error, EMAIL_PROTECTION_PLACEHOLDER_MESSAGE,
                "for {placeholder}"
            );
            assert!(!error.contains("IPv6"));
        }
    }

    /// The placeholder check must stay narrow: an unclosed `IPv6` bracket is the same parser failure
    /// shape it intercepts, and it must still carry the parser's own message.
    #[test]
    fn an_ordinary_invalid_authority_keeps_the_parser_message() {
        let error = parse_uri_with_warnings("vless://[2001:db8::1:443?security=tls#x", source())
            .expect_err("must be rejected");
        assert!(
            error.starts_with("invalid URI:") && error.contains("IPv6"),
            "unexpected message: {error}"
        );
        assert!(!error.contains("email-protection"));
    }

    #[test]
    fn transport_kind_token_drops_provider_noise() {
        assert_eq!(transport_kind_token("tcp#1\u{26d1}\u{fe0f}@channel"), "tcp");
        assert_eq!(transport_kind_token("tcp@channel"), "tcp");
        assert_eq!(transport_kind_token("tcp,"), "tcp");
        assert_eq!(transport_kind_token("tcp\u{ac}e=volt____network"), "tcp");
        assert_eq!(transport_kind_token("ws#\u{1f4ea}66@channel"), "ws");
        assert_eq!(transport_kind_token("  WebSocket  "), "websocket");
        assert_eq!(transport_kind_token("http_upgrade"), "http_upgrade");
        assert_eq!(transport_kind_token("#only-a-tag"), "");
    }

    #[test]
    fn xhttp_transport_is_preserved_as_a_typed_canonical_transport() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=reality&pbk=PublicKey&type=xhttp&path=%2Fassets%2Fv1%2Fsync&host=cdn.example.com&mode=packet-up",
            source(),
        )
        .expect("parse xhttp");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(
            spec.transport,
            Transport::Xhttp {
                path: "/assets/v1/sync".into(),
                host: Some("cdn.example.com".into()),
                mode: XhttpMode::PacketUp,
                extra: None,
            }
        );
        // XHTTP cannot run on stock sing-box; since `ADR-0212` it is the `sing-box-lx` sidecar.
        assert_eq!(
            parsed.draft.spec.required_backend(),
            neko_domain::RequiredBackend::SingBoxLx
        );
    }

    #[test]
    fn xhttp_extra_is_preserved_for_export_and_the_lx_fields() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=reality&pbk=PublicKey&type=xhttp&mode=stream-up&extra=%7B%22xPaddingBytes%22%3A100%7D",
            source(),
        )
        .expect("parse xhttp extra");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        let Transport::Xhttp { extra, .. } = &spec.transport else {
            panic!("expected XHTTP");
        };
        assert_eq!(extra.as_deref(), Some(r#"{"xPaddingBytes":100}"#));
    }

    #[test]
    fn xhttp_defaults_to_the_documented_auto_mode_and_root_path() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=reality&pbk=PublicKey&type=splithttp",
            source(),
        )
        .expect("parse splithttp alias");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(
            spec.transport,
            Transport::Xhttp {
                path: "/".into(),
                host: None,
                mode: XhttpMode::Auto,
                extra: None,
            }
        );
    }

    #[test]
    fn xhttp_mode_parses_the_wire_spellings() {
        assert_eq!(XhttpMode::parse(Some("auto")), Some(XhttpMode::Auto));
        assert_eq!(
            XhttpMode::parse(Some("packet-up")),
            Some(XhttpMode::PacketUp)
        );
        assert_eq!(
            XhttpMode::parse(Some("stream_up")),
            Some(XhttpMode::StreamUp)
        );
        assert_eq!(
            XhttpMode::parse(Some(" STREAM-ONE ")),
            Some(XhttpMode::StreamOne)
        );
        assert_eq!(XhttpMode::parse(Some("")), None);
        assert_eq!(XhttpMode::parse(None), None);
        assert_eq!(XhttpMode::parse(Some("bogus")), None);
        assert_eq!(XhttpMode::Auto.as_str(), "auto");
        assert_eq!(XhttpMode::PacketUp.as_str(), "packet-up");
        assert_eq!(XhttpMode::StreamUp.as_str(), "stream-up");
        assert_eq!(XhttpMode::StreamOne.as_str(), "stream-one");
    }

    #[test]
    fn html_entities_are_decoded_before_query_parsing() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=reality&amp;pbk=PublicKeyValue&amp;sid=0e&amp;type=tcp&amp;sni=example.com",
            source(),
        )
        .expect("parse html-escaped query");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(spec.tls.mode, TlsMode::Reality);
        assert_eq!(
            spec.tls.reality.as_ref().map(|r| r.public_key.as_str()),
            Some("PublicKeyValue")
        );
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_html_entities")
        );
    }

    #[test]
    fn a_plain_ampersand_does_not_trigger_the_entity_repair() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=tls&sni=example.com&type=ws&path=%2Fws",
            source(),
        )
        .expect("parse plain query");
        assert!(
            !parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_html_entities")
        );
    }

    #[test]
    fn shadowsocks_credentials_tolerate_percent_encoded_padding() {
        let parsed = parse_uri_with_warnings(
            "ss://Y2hhY2hhMjAtaWV0Zi1wb2x5MTMwNTpTeW50aGV0aWNQYXNzMQ%3D%3D@192.0.2.20:8388#NL",
            source(),
        )
        .expect("parse percent-padded ss credentials");
        let ServerSpec::Shadowsocks(spec) = &parsed.draft.spec else {
            panic!("expected Shadowsocks");
        };
        assert_eq!(spec.method, "chacha20-ietf-poly1305");
        assert_eq!(spec.password.expose(), "SyntheticPass1");
    }

    #[test]
    fn wrapped_shadowsocks_uri_tolerates_a_trailing_query_separator() {
        // The whole authority is base64 and the payload ends `:8080?` — the provider lost the
        // delimiter between the endpoint and the query.
        let parsed = parse_uri_with_warnings(
            "ss://Y2hhY2hhMjAtaWV0Zi1wb2x5MTMwNTpTeW50aGV0aWNQYXNzMlhAMTkyLjAuMi4zMDo4MDgwPw==#NL",
            source(),
        )
        .expect("parse wrapped ss credentials");
        let ServerSpec::Shadowsocks(spec) = &parsed.draft.spec else {
            panic!("expected Shadowsocks");
        };
        assert_eq!(spec.endpoint.host, "192.0.2.30");
        assert_eq!(spec.endpoint.port, 8080);
    }

    #[test]
    fn shadowsocks_scheme_carrying_vless_fields_is_reparsed() {
        let parsed = parse_uri_with_warnings(
            "ss://33333333-3333-4333-8333-333333333333@192.0.2.12:80?path=%2Fvless&security=none&encryption=none&host=cdn.example.com&type=ws#SE-1893",
            source(),
        )
        .expect("parse relabeled link");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS after relabel repair");
        };
        assert_eq!(spec.uuid.expose(), "33333333-3333-4333-8333-333333333333");
        assert_eq!(
            spec.transport,
            Transport::WebSocket {
                path: "/vless".into(),
                host: Some("cdn.example.com".into()),
            }
        );
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_scheme_mislabel")
        );
    }

    #[test]
    fn vmess_scheme_carrying_vless_fields_is_reparsed() {
        let parsed = parse_uri_with_warnings(
            "vmess://44444444-4444-4444-8444-444444444444@192.0.2.13:4433?encryption=auto&security=none&type=tcp%23tag@channel#RU",
            source(),
        )
        .expect("parse relabeled vmess link");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS after relabel repair");
        };
        assert_eq!(spec.transport, Transport::Tcp);
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_scheme_mislabel")
        );
    }

    #[test]
    fn genuine_shadowsocks_and_vmess_links_are_left_alone() {
        let ss = parse_uri_with_warnings(
            "ss://Y2hhY2hhMjAtaWV0Zi1wb2x5MTMwNTpTeW50aGV0aWNQYXNzMQ%3D%3D@192.0.2.20:8388#NL",
            source(),
        )
        .expect("parse genuine ss");
        assert!(matches!(ss.draft.spec, ServerSpec::Shadowsocks(_)));

        // A real VMess link is base64 JSON, so it can never look like a hierarchical VLESS URI.
        let vmess = parse_uri_with_warnings(
            "vmess://eyJ2IjoiMiIsInBzIjoibm9kZSIsImFkZCI6ImV4YW1wbGUuY29tIiwicG9ydCI6NDQzLCJpZCI6IjAwMDAwMDAwLTAwMDAtMDAwMC0wMDAwLTAwMDAwMDAwMDAwMSIsImFpZCI6MCwibmV0IjoidGNwIiwidHlwZSI6Im5vbmUiLCJ0bHMiOiIifQ==",
            source(),
        )
        .expect("parse genuine vmess");
        assert!(matches!(vmess.draft.spec, ServerSpec::Vmess(_)));
        assert!(
            !vmess
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_scheme_mislabel")
        );
    }

    #[test]
    fn vmess_fragment_is_not_part_of_the_base64_payload() {
        // v2rayN writes `vmess://<base64>#<name>`; decoding the fragment as payload used to fail
        // with "VMess payload is not valid base64".
        let object = serde_json::json!({
            "v": "2",
            "ps": "from-payload",
            "add": "example.com",
            "port": "443",
            "id": "00000000-0000-0000-0000-000000000001",
            "aid": "0",
            "net": "tcp"
        });
        let payload =
            general_purpose::STANDARD.encode(serde_json::to_vec(&object).expect("encode"));
        let parsed = parse_uri_with_warnings(&format!("vmess://{payload}#from-fragment"), source())
            .expect("parse vmess with fragment");
        assert_eq!(parsed.draft.name, "from-payload");
        let ServerSpec::Vmess(spec) = &parsed.draft.spec else {
            panic!("expected VMess");
        };
        assert_eq!(spec.endpoint.host, "example.com");
        assert_eq!(spec.endpoint.port, 443);
    }

    #[test]
    fn vmess_fragment_supplies_the_name_when_the_payload_has_none() {
        let object = serde_json::json!({
            "v": "2",
            "add": "example.com",
            "port": "443",
            "id": "00000000-0000-0000-0000-000000000001",
            "aid": "0",
            "net": "tcp"
        });
        let payload =
            general_purpose::STANDARD.encode(serde_json::to_vec(&object).expect("encode"));
        let parsed = parse_uri_with_warnings(&format!("vmess://{payload}#OnlyFragment"), source())
            .expect("parse vmess with fragment-only name");
        assert_eq!(parsed.draft.name, "OnlyFragment");
    }

    #[test]
    fn a_channel_handle_in_the_credential_slot_explains_what_was_expected() {
        let error = parse_uri_with_warnings(
            "vless://t.me.SomeChannel@192.0.2.18:443?security=tls&type=ws",
            source(),
        )
        .expect_err("a channel handle is not a VLESS credential");
        assert!(error.contains("must be a UUID"));
    }

    #[test]
    fn repairs_malformed_percent_escape() {
        let parsed = parse_uri_with_warnings(
            "trojan://secret@example.com:443?security=tls#bad%name",
            source(),
        )
        .expect("parse");
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_uri_percent")
        );
    }

    #[test]
    fn repairs_unescaped_hysteria_credentials_before_url_parsing() {
        let parsed = parse_uri_with_warnings(
            "hysteria2://pa/ss@example.com:443?sni=example.com#hy2",
            source(),
        )
        .expect("parse repaired hysteria2");
        let ServerSpec::Hysteria2(spec) = &parsed.draft.spec else {
            panic!("expected Hysteria2");
        };
        assert_eq!(spec.password.expose(), "pa/ss");
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_uri_credentials")
        );
    }

    #[test]
    fn xray_tcp_http_header_is_a_typed_transport_not_http2() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-1111-1111-111111111111@example.com:443?type=tcp&headerType=http&host=cdn.example.com&path=%2Fprobe&security=tls",
            source(),
        )
        .expect("parse xray tcp http transport");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(
            spec.transport,
            Transport::TcpHttpHeader {
                path: Some("/probe".into()),
                host: Some("cdn.example.com".into()),
            }
        );
        assert_eq!(
            parsed.draft.spec.required_backend(),
            neko_domain::RequiredBackend::Xray
        );
        assert!(
            !parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_xray_tcp_http")
        );
    }

    #[test]
    fn vless_packet_encoding_repairs_match_sing_box_semantics() {
        let disabled = parse_uri_with_warnings(
            "vless://11111111-1111-1111-1111-111111111111@example.com:443?security=tls&packetEncoding=none",
            source(),
        )
        .expect("parse packetEncoding=none");
        let ServerSpec::Vless(disabled) = &disabled.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(disabled.packet_encoding.as_deref(), Some(""));

        let packetaddr = parse_uri_with_warnings(
            "vless://11111111-1111-1111-1111-111111111111@example.com:443?security=tls&packetEncoding=packetaddr",
            source(),
        )
        .expect("parse packetEncoding=packetaddr");
        let ServerSpec::Vless(packetaddr) = &packetaddr.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(packetaddr.packet_encoding.as_deref(), Some("packetaddr"));
    }

    #[test]
    fn compact_uuid_is_preserved_for_identity_but_marked_for_runtime_repair() {
        let parsed = parse_uri_with_warnings(
            "vless://f23bb427c1f94373876c2f43e9f790f3@example.com:443?security=tls",
            source(),
        )
        .expect("parse compact uuid");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(spec.uuid.expose(), "f23bb427c1f94373876c2f43e9f790f3");
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_uuid_compact_runtime")
        );
    }

    #[test]
    fn reports_xtls_repair_and_unsupported_finalmask_extension() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-1111-1111-111111111111@example.com:443?security=xtls&fm=mask",
            source(),
        )
        .expect("parse mapper diagnostics");
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_security_xtls")
        );
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "warn_finalmask_unsupported")
        );
    }

    #[test]
    fn decodes_opaque_base64_vless_payload() {
        let payload = general_purpose::STANDARD_NO_PAD
            .encode("00000000-0000-0000-0000-000000000001@example.com:443?security=tls");
        let input = format!("vless://{payload}#opaque");
        let parsed = parse_uri_with_warnings(&input, source()).expect("parse");
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_vless_opaque_base64")
        );
        assert_eq!(parsed.draft.name, "opaque");
    }

    /// The credential is the part a colon-bearing userinfo can lose: the generic pre-pass treats
    /// the whole `user:password` as one component unless the scheme is known to carry both.
    #[test]
    fn naive_https_link_keeps_basic_credentials_tls_and_sni() {
        let parsed = parse_uri_with_warnings(
            "naive+https://alice:s3cr%3At@naive.example:8443?sni=cdn.example#Tokyo",
            source(),
        )
        .expect("parse naive link");
        let ServerSpec::Naive(spec) = &parsed.draft.spec else {
            panic!("expected Naive");
        };
        assert_eq!(spec.endpoint.host, "naive.example");
        assert_eq!(spec.endpoint.port, 8443);
        assert_eq!(
            spec.username.as_ref().map(SecretString::expose),
            Some("alice")
        );
        assert_eq!(
            spec.password.as_ref().map(SecretString::expose),
            Some("s3cr:t")
        );
        assert!(!spec.quic);
        assert_eq!(spec.tls.mode, TlsMode::Tls);
        assert_eq!(spec.tls.server_name.as_deref(), Some("cdn.example"));
        let canonical = parsed.draft.canonical_uri.expect("canonical uri");
        assert!(canonical.starts_with("naive+https://alice:s3cr%3At@naive.example:8443?"));
        assert!(canonical.ends_with("#Tokyo"));
    }

    #[test]
    fn naive_quic_scheme_sets_quic_and_the_default_port_is_443() {
        let parsed = parse_uri_with_warnings("naive+quic://bob:pw@naive.example#q", source())
            .expect("parse");
        let ServerSpec::Naive(spec) = &parsed.draft.spec else {
            panic!("expected Naive");
        };
        assert!(spec.quic);
        assert_eq!(spec.endpoint.port, 443);
        assert_eq!(spec.tls.mode, TlsMode::Tls);
        assert!(
            parsed
                .draft
                .canonical_uri
                .is_some_and(|uri| uri.starts_with("naive+quic://"))
        );
    }

    #[test]
    fn naive_credentials_must_be_a_pair() {
        let missing_password =
            parse_uri_with_warnings("naive+https://alice@naive.example", source())
                .expect_err("username without password");
        assert!(missing_password.contains("password is missing"));
        let missing_username =
            parse_uri_with_warnings("naive+https://:secret@naive.example", source())
                .expect_err("password without username");
        assert!(missing_username.contains("without a username"));
    }

    /// A profile the pinned runtimes cannot run is refused by name, not packed and failed later.
    /// `mieru` is no longer in this list: it is carried by its own sidecar (`ADR-0251`).
    #[test]
    fn juicity_is_refused_by_name() {
        let error = parse_uri_with_warnings("juicity://secret@example.com:443#x", source())
            .expect_err("must be refused");
        assert!(error.contains("Juicity"), "unexpected message: {error}");
        assert!(error.contains("not supported"));
    }

    #[test]
    fn anytls_link_keeps_password_and_forces_tls() {
        let parsed = parse_uri_with_warnings(
            "anytls://secret@anytls.example:8443?security=none&sni=cdn.example&allowInsecure=1&type=tcp&udp=1#Tokyo",
            source(),
        )
        .expect("parse anytls link");
        let ServerSpec::AnyTls(spec) = &parsed.draft.spec else {
            panic!("expected AnyTLS");
        };
        assert_eq!(spec.endpoint.host, "anytls.example");
        assert_eq!(spec.endpoint.port, 8443);
        assert_eq!(spec.password.expose(), "secret");
        assert_eq!(spec.tls.mode, TlsMode::Tls);
        assert_eq!(spec.tls.server_name.as_deref(), Some("cdn.example"));
        assert!(spec.tls.allow_insecure);
        let canonical = parsed.draft.canonical_uri.expect("canonical uri");
        assert!(canonical.starts_with("anytls://secret@anytls.example:8443?"));
        assert!(canonical.contains("security=tls"));
        assert!(canonical.contains("sni=cdn%2Eexample"));
        assert!(canonical.ends_with("#Tokyo"));
    }

    #[test]
    fn anytls_without_a_password_is_refused() {
        let error = parse_uri_with_warnings("anytls://anytls.example:443#x", source())
            .expect_err("password is required");
        assert!(error.contains("password is missing"), "{error}");
    }

    /// `WireGuard` is not refused: the product already runs it as `WGx` through the Xray sidecar.
    #[test]
    fn wireguard_link_maps_onto_the_existing_wgx_node() {
        let parsed = parse_uri_with_warnings(
            "wireguard://cHJpdmF0ZS1rZXktcGxhY2Vob2xkZXI=@162.159.195.6:908?address=172.16.0.2%2F32%2C2001%3Adb8%3A%3A1%2F128&presharedkey=cHNrLXBsYWNlaG9sZGVy&reserved=243%2C37%2C62&publickey=cHVibGljLWtleS1wbGFjZWhvbGRlcg%3D%3D&mtu=1280&keepalive=5#wg",
            source(),
        )
        .expect("parse wireguard link");
        let ServerSpec::Wg(spec) = &parsed.draft.spec else {
            panic!("expected WGx");
        };
        assert_eq!(spec.tunnel.host, "162.159.195.6");
        assert_eq!(spec.tunnel.port, 908);
        assert_eq!(
            spec.account.private_key.expose(),
            "cHJpdmF0ZS1rZXktcGxhY2Vob2xkZXI="
        );
        assert_eq!(
            spec.account.peer_public_key,
            "cHVibGljLWtleS1wbGFjZWhvbGRlcg=="
        );
        assert_eq!(spec.account.address_v4, "172.16.0.2");
        assert_eq!(spec.account.address_v6, "2001:db8::1");
        assert_eq!(
            spec.account
                .pre_shared_key
                .as_ref()
                .map(SecretString::expose),
            Some("cHNrLXBsYWNlaG9sZGVy")
        );
        assert_eq!(spec.account.reserved.as_deref(), Some(&[243, 37, 62][..]));
        assert_eq!(spec.account.keepalive, Some(5));
        assert_eq!(spec.account.mtu, 1280);
        assert_eq!(spec.account.endpoint_ports, vec![908]);
        assert!(spec.decoy.is_effectively_empty());
        let canonical = parsed.draft.canonical_uri.expect("canonical wireguard uri");
        assert!(canonical.starts_with("wireguard://"));
        assert!(canonical.contains("address=172%2E16%2E0%2E2%2F32%2C2001%3Adb8%3A%3A1%2F128"));
        assert!(canonical.contains("presharedkey=cHNrLXBsYWNlaG9sZGVy"));
        assert!(canonical.contains("keepalive=5"));
        assert!(canonical.ends_with("#wg"));
        // The canonical form is itself importable and keeps the device material.
        let again = parse_uri_with_warnings(&canonical, source()).expect("reparse canonical");
        let ServerSpec::Wg(again) = again.draft.spec else {
            panic!("expected WGx");
        };
        assert_eq!(
            again.account.private_key.expose(),
            spec.account.private_key.expose()
        );
        assert_eq!(again.account.peer_public_key, spec.account.peer_public_key);
    }

    /// Base64 keys contain `/`, `+` and `=`. The userinfo pre-pass must encode them without turning
    /// a raw `+` into a space, which is the classic share-link corruption.
    #[test]
    fn wireguard_private_key_with_base64_specials_round_trips() {
        let key = "wDjpZ65lv00Y/kR+UDYyu3VAadkD+Rtp2vvi5dJIcXI=";
        let uri = format!(
            "wireguard://{key}@162.159.195.6:908?address=172.16.0.2%2F32&publickey=cHVibGlj"
        );
        let parsed = parse_uri_with_warnings(&uri, source()).expect("parse special key");
        let ServerSpec::Wg(spec) = &parsed.draft.spec else {
            panic!("expected WGx");
        };
        assert_eq!(spec.account.private_key.expose(), key);
        let canonical = parsed.draft.canonical_uri.expect("canonical");
        let again = parse_uri_with_warnings(&canonical, source()).expect("reparse canonical");
        let ServerSpec::Wg(again) = again.draft.spec else {
            panic!("expected WGx");
        };
        assert_eq!(again.account.private_key.expose(), key);
    }

    #[test]
    fn amneziawg_noise_is_refused_instead_of_silently_dropped() {
        let error = parse_uri_with_warnings(
            "wireguard://cHJpdmF0ZQ==@162.159.195.6:908?address=172.16.0.2%2F32&publickey=cHVibGlj&wnoise=random&wnoisecount=5#wg",
            source(),
        )
        .expect_err("noise is not representable");
        assert!(error.contains("AmneziaWG"), "{error}");
    }

    /// The current AWG field names are refused too, and the message names the import that can carry
    /// them. Silently dropping `S1`/`H1` would connect as plain `WireGuard` and never handshake
    /// (`ADR-0209`).
    #[test]
    fn amneziawg_header_parameters_are_refused_in_a_wireguard_link() {
        for key in ["s1=105", "h1=7", "i1=dc", "headerprotectionkey=AAAA"] {
            let uri = format!(
                "wireguard://cHJpdmF0ZQ==@162.159.195.6:908?address=172.16.0.2%2F32&publickey=cHVibGlj&{key}#wg"
            );
            let error = parse_uri_with_warnings(&uri, source()).expect_err("not representable");
            assert!(error.contains("AmneziaWG"), "{key}: {error}");
            assert!(
                error.contains("vpn://") || error.contains(".conf"),
                "{key}: the refusal must name an import that works: {error}"
            );
        }
    }

    #[test]
    fn ssr_and_tg_are_refused_by_name() {
        for (uri, expected) in [
            (
                "ssr://MTE2LjE2Mi4xMjAuNTk6NTY2OmF1dGhfYWVzMTI4X21kNTpjaGFjaGEyMC1pZXRmOnBsYWluOmJXSnNZVzVyTVhCdmNuUT0vP2dyb3VwPQ==",
                "ShadowsocksR",
            ),
            (
                "tg://proxy?server=example.com&port=443&secret=secret",
                "Telegram MTProto",
            ),
        ] {
            let error = parse_uri_with_warnings(uri, source()).expect_err("must be refused");
            assert!(error.contains(expected), "{uri}: {error}");
        }
    }

    #[test]
    fn hysteria_v1_is_a_first_class_node() {
        let parsed = parse_uri_with_warnings(
            "hysteria://example.com:443?auth=secret&peer=example.com&insecure=1&upmbps=100&downmbps=100&alpn=h3&mport=6000-6100",
            source(),
        )
        .expect("parse hysteria v1");
        let ServerSpec::Hysteria(spec) = &parsed.draft.spec else {
            panic!("expected Hysteria v1");
        };
        assert_eq!(spec.auth.expose(), "secret");
        assert_eq!(spec.tls.mode, TlsMode::Tls);
        assert_eq!(spec.tls.server_name.as_deref(), Some("example.com"));
        assert_eq!(spec.server_ports, vec!["6000:6100"]);
        assert_eq!(spec.up_mbps, Some(100));
        assert_eq!(
            parsed.draft.spec.required_backend(),
            neko_domain::RequiredBackend::SingBox
        );
    }

    fn vmess_profile(ps: &str) -> String {
        let object = serde_json::json!({
            "v": "2",
            "ps": ps,
            "add": "vmess.example.com",
            "port": "443",
            "id": "00000000-0000-0000-0000-000000000001",
            "aid": "0",
            "net": "ws",
            "path": "/ws",
            "host": "cdn.example.com",
            "tls": "tls",
            "sni": "cdn.example.com"
        });
        general_purpose::STANDARD.encode(serde_json::to_vec(&object).expect("json"))
    }

    #[test]
    fn an_ss_envelope_carrying_a_vmess_profile_is_parsed_as_vmess() {
        let payload = vmess_profile("Channel @news");
        let parsed = parse_uri_with_warnings(&format!("ss://{payload}#NL"), source())
            .expect("parse ss-wrapped vmess");
        let ServerSpec::Vmess(spec) = &parsed.draft.spec else {
            panic!("expected VMess");
        };
        assert_eq!(spec.endpoint.host, "vmess.example.com");
        assert_eq!(spec.endpoint.port, 443);
        assert_eq!(spec.tls.mode, TlsMode::Tls);
        assert_eq!(
            spec.transport,
            Transport::WebSocket {
                path: "/ws".into(),
                host: Some("cdn.example.com".into()),
            }
        );
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_ss_vmess_payload")
        );
    }

    #[test]
    fn an_ss_envelope_carrying_a_vmess_profile_and_a_redundant_endpoint_is_still_vmess() {
        let payload = vmess_profile("Channel @news");
        let parsed =
            parse_uri_with_warnings(&format!("ss://{payload}@192.0.2.1:8388#NL"), source())
                .expect("parse wrapped vmess with endpoint");
        let ServerSpec::Vmess(spec) = &parsed.draft.spec else {
            panic!("expected VMess");
        };
        assert_eq!(spec.endpoint.host, "vmess.example.com");
    }

    #[test]
    fn an_ss_label_with_a_uuid_credential_is_a_vless_link_even_without_a_query() {
        let parsed = parse_uri_with_warnings(
            "ss://33333333-3333-4333-8333-333333333333@192.0.2.12:80#SE-1893",
            source(),
        )
        .expect("parse ss-labelled vless");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(spec.uuid.expose(), "33333333-3333-4333-8333-333333333333");
        assert_eq!(spec.transport, Transport::Tcp);
        assert_eq!(spec.tls.mode, TlsMode::Disabled);
    }

    #[test]
    fn provider_prefixes_are_repaired_through_the_explicit_table() {
        let payload = vmess_profile("prefixed");
        let vmess = parse_uri_with_warnings(&format!("germanyvmess://{payload}"), source())
            .expect("parse prefixed vmess");
        assert!(matches!(vmess.draft.spec, ServerSpec::Vmess(_)));

        let vless_link = parse_uri_with_warnings(
            "ar-vless://33333333-3333-4333-8333-333333333333@192.0.2.12:443?security=tls&type=ws&path=%2Fws",
            source(),
        )
        .expect("parse prefixed vless");
        assert!(matches!(vless_link.draft.spec, ServerSpec::Vless(_)));

        // A truncated `vless://` must not be mistaken for Shadowsocks because it ends in `ss`.
        let truncated = parse_uri_with_warnings(
            "less://33333333-3333-4333-8333-333333333333@192.0.2.12:443?security=tls&type=ws",
            source(),
        )
        .expect("parse truncated vless");
        assert!(matches!(truncated.draft.spec, ServerSpec::Vless(_)));
    }

    #[test]
    fn a_vmess_payload_survives_a_query_percent_encoding_and_a_display_token() {
        let payload = vmess_profile("envelope");
        for input in [
            format!("vmess://{payload}?remarks=hello"),
            format!("vmess://{}", payload.replace('=', "%3D")),
            format!("vmess://{payload} DisplayName"),
        ] {
            let parsed = parse_uri_with_warnings(&input, source()).expect("parse repaired vmess");
            assert!(matches!(parsed.draft.spec, ServerSpec::Vmess(_)), "{input}");
            assert!(
                parsed
                    .warnings
                    .iter()
                    .any(|warning| warning.code == "repair_vmess_payload_envelope"),
                "{input}"
            );
        }
    }

    #[test]
    fn vless_encryption_is_a_security_layer_and_routes_to_lx() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=none&type=tcp&encryption=mlkem768x25519plus.random.0rtt.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            source(),
        )
        .expect("parse encrypted vless");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(
            spec.encryption_layer(),
            Some("mlkem768x25519plus.random.0rtt.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
        );
        assert!(parsed.draft.spec.is_encrypted());
        assert_eq!(
            parsed.draft.spec.required_backend(),
            neko_domain::RequiredBackend::SingBoxLx
        );
    }

    #[test]
    fn provider_noise_after_encryption_none_is_dropped_instead_of_handed_to_lx() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=tls&encryption=none=%2F%40channel",
            source(),
        )
        .expect("parse noisy vless");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert!(spec.encryption_layer().is_none());
        assert_eq!(
            parsed.draft.spec.required_backend(),
            neko_domain::RequiredBackend::SingBox
        );
    }

    #[test]
    fn ech_is_preserved_and_tls_only() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=tls&ech=AHn%2BDQB1AA==",
            source(),
        )
        .expect("parse ech");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(
            spec.tls
                .ech
                .as_ref()
                .and_then(|ech| ech.config_list.as_deref()),
            Some("AHn+DQB1AA==")
        );

        let reality = parse_uri_with_warnings(
            "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=reality&pbk=PublicKey&ech=AHn%2BDQB1AA==",
            source(),
        )
        .expect("parse reality ech");
        let ServerSpec::Vless(spec) = &reality.draft.spec else {
            panic!("expected VLESS");
        };
        assert!(spec.tls.ech.is_none());
        assert!(
            reality
                .warnings
                .iter()
                .any(|warning| warning.code == "warn_ech_requires_tls")
        );
    }

    #[test]
    fn hysteria2_mport_becomes_server_ports() {
        let parsed = parse_uri_with_warnings(
            "hysteria2://secret@example.com:443?sni=example.com&mport=9000-20000,46160&hopinterval=30s",
            source(),
        )
        .expect("parse hysteria2 mport");
        let ServerSpec::Hysteria2(spec) = &parsed.draft.spec else {
            panic!("expected Hysteria2");
        };
        assert_eq!(spec.server_ports, vec!["9000:20000", "46160:46160"]);
        assert_eq!(spec.hop_interval.as_deref(), Some("30s"));
    }

    #[test]
    fn an_https_link_with_credentials_is_an_http_proxy() {
        for (scheme, tls) in [("http", TlsMode::Disabled), ("https", TlsMode::Tls)] {
            let parsed = parse_uri_with_warnings(
                &format!("{scheme}://alice:s3cr%3At@proxy.example:8443#proxy"),
                source(),
            )
            .expect("parse http proxy");
            let ServerSpec::Http(spec) = &parsed.draft.spec else {
                panic!("expected HTTP proxy");
            };
            assert_eq!(
                spec.username.as_ref().map(SecretString::expose),
                Some("alice")
            );
            assert_eq!(
                spec.password.as_ref().map(SecretString::expose),
                Some("s3cr:t")
            );
            assert_eq!(spec.tls.mode, tls);
            assert_eq!(
                parsed.draft.spec.is_encrypted(),
                tls != TlsMode::Disabled,
                "{scheme}"
            );
        }
    }

    /// The scheme probe is a byte compare, not a slice: an entry can begin with any character, and
    /// `raw[..9]` cuts through a multi-byte one. The live `All_Configs_Sub.txt` contains such a
    /// line, and the old probe panicked the importer on it instead of reporting the entry invalid.
    #[test]
    fn a_line_that_starts_with_a_multibyte_character_is_refused_not_panicked() {
        let error = parse_uri_with_warnings("👉❤❤not a link", source())
            .expect_err("no scheme is a parse error, not a panic");
        assert!(error.contains("URI"), "{error}");
    }

    #[test]
    fn a_web_url_without_a_port_is_not_an_http_proxy() {
        let error = parse_uri_with_warnings("https://example.com/path", source())
            .expect_err("a web URL is not a node");
        assert!(error.contains("explicit port"), "{error}");
    }

    /// Xray's rule, mirrored: a **private** endpoint (a private/loopback IP, `localhost`, or a
    /// dotless/private domain such as `myserver`) is accepted without transport security, so the node
    /// is an ordinary Xray row and must be measurable (`ADR-0233`, amended).
    ///
    /// The engine's private-domain matcher is the source
    /// (`Xray-core/common/geodata/consts.go`); `xray run -test` confirms each case below.
    #[test]
    fn an_xray_tcp_http_header_without_vless_security_runs_on_a_private_address() {
        let link = |host: &str| {
            format!(
                "vless://11111111-1111-4111-8111-111111111111@{host}:80?type=tcp&headerType=http&host=cdn.example.com"
            )
        };
        for host in [
            "10.0.0.5",
            "127.0.0.1",
            "localhost",
            "myserver",
            "foo.local",
        ] {
            let parsed =
                parse_uri_with_warnings(&link(host), source()).expect("the link is imported");
            assert!(matches!(
                parsed.draft.spec.required_backend(),
                neko_domain::RequiredBackend::Xray
            ));
            assert!(
                matches!(
                    parsed.draft.compatibility,
                    neko_domain::RuntimeCompatibility::Supported
                ),
                "{host} is in Xray's private set: {:?}",
                parsed.draft.compatibility
            );
        }
    }

    /// The subset no pinned engine can run: no TLS, no VLESS encryption, and an endpoint **outside**
    /// Xray's private set — a public IP or a normal provider domain. Xray refuses the config by policy
    /// and neither sing-box build has the transport, so the link is **dropped at import** with the
    /// reason rather than stored as a row that can only fail (`ADR-0244`).
    ///
    /// The domain half is measured, not read off the refusal message: `xray run -test` refuses
    /// `cdn.example.com` exactly as it refuses `203.0.113.10` (the message's wording, "private IP or
    /// domain", describes the matcher rather than every domain).
    #[test]
    fn an_xray_tcp_http_header_without_vless_security_outside_the_private_set_is_dropped() {
        let link = |host: &str| {
            format!(
                "vless://11111111-1111-4111-8111-111111111111@{host}:80?type=tcp&headerType=http&host=cdn.example.com"
            )
        };
        for host in ["203.0.113.10", "cdn.example.com", "a.b"] {
            let error = parse_uri_with_warnings(&link(host), source())
                .expect_err("no pinned engine can run this node");
            assert!(error.contains("Xray-only transport"), "{host}: {error}");
        }
    }

    #[test]
    fn mkcp_is_typed_and_routed_to_xray() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-4111-8111-111111111111@example.com:443?type=kcp&headerType=srtp&seed=seed&security=tls&sni=example.com",
            source(),
        )
        .expect("parse mkcp");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(
            spec.transport,
            Transport::Mkcp {
                header_type: Some("srtp".into()),
                seed: Some("seed".into()),
            }
        );
        assert_eq!(
            parsed.draft.spec.required_backend(),
            neko_domain::RequiredBackend::Xray
        );
    }

    #[test]
    fn a_truncated_fingerprint_and_a_duplicated_flow_suffix_are_repaired() {
        let parsed = parse_uri_with_warnings(
            "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=tls&fp=chr...&flow=xtls-rprx-vision-udp443-udp443",
            source(),
        )
        .expect("parse repaired values");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(spec.tls.utls_fingerprint.as_deref(), Some("chrome"));
        assert_eq!(spec.flow.as_deref(), Some("xtls-rprx-vision-udp443"));
    }

    #[test]
    fn a_vmess_security_the_engine_refuses_is_mapped_to_auto() {
        let payload = {
            let object = serde_json::json!({
                "v": "2", "ps": "x", "add": "example.com", "port": "443",
                "id": "00000000-0000-0000-0000-000000000001", "aid": "0",
                "net": "tcp", "scy": "null"
            });
            general_purpose::STANDARD.encode(serde_json::to_vec(&object).expect("json"))
        };
        let parsed =
            parse_uri_with_warnings(&format!("vmess://{payload}"), source()).expect("parse vmess");
        let ServerSpec::Vmess(spec) = &parsed.draft.spec else {
            panic!("expected VMess");
        };
        assert_eq!(spec.security.as_deref(), Some("auto"));
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_vmess_security")
        );
    }
}
