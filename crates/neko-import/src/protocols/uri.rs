use crate::normalize::{finish_draft, normalize_name};
use base64::{Engine as _, engine::general_purpose};
use neko_domain::{
    Endpoint, Hysteria2Spec, ImportFormat, ImportWarning, RealityOptions, SecretString,
    ServerDraft, ServerSpec, ShadowsocksSpec, SocksSpec, SocksVersion, SourceMeta, TlsMode,
    TlsOptions, Transport, TrojanSpec, TuicSpec, VlessSpec, VmessSpec,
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

pub fn parse_uri_with_warnings(input: &str, source: SourceMeta) -> Result<ParsedDraft, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("empty proxy URI".into());
    }

    let (control_safe, stripped_controls) = strip_uri_controls(raw);
    let (percent_safe, repaired_percent) = repair_malformed_percent_escapes(&control_safe);
    let (prepared, opaque_vless) = prepare_opaque_base64_vless(&percent_safe)?;
    let (prepared, repaired_credentials) = prepare_hierarchical_credentials(&prepared)?;
    let lower = prepared.to_ascii_lowercase();
    let mut repaired_xray_tcp_http = false;
    let mut repaired_xtls = false;
    let mut ignored_final_mask = false;

    let mut parsed = if lower.starts_with("vmess://") {
        parse_vmess_payload(&prepared, source)?
    } else if lower.starts_with("ss://") {
        parse_ss(&prepared, source)?
    } else {
        let url = Url::parse(&prepared).map_err(|e| format!("invalid URI: {e}"))?;
        let scheme = url.scheme().to_ascii_lowercase();
        let query = query(&url);
        repaired_xray_tcp_http = xray_tcp_http_header(&query);
        repaired_xtls = lookup(&query, &["security"])
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("xtls"));
        ignored_final_mask =
            lookup(&query, &["fm", "finalmask"]).is_some_and(|value| !value.trim().is_empty());
        let name = fragment_name(&url);
        let spec = match scheme.as_str() {
            "vless" => ServerSpec::Vless(parse_vless(&url, source)?),
            "trojan" => ServerSpec::Trojan(parse_trojan(&url, source)?),
            "hy2" | "hysteria2" | "hysteria" => {
                ServerSpec::Hysteria2(parse_hysteria2(&url, source)?)
            }
            "tuic" => ServerSpec::Tuic(parse_tuic(&url, source)?),
            "socks" | "socks5" | "socks4" | "socks4a" => {
                ServerSpec::Socks(parse_socks(&url, source)?)
            }
            _ => return Err(format!("unsupported URI scheme: {scheme}")),
        };
        finish(name, spec)?
    };

    if stripped_controls {
        parsed.warnings.push(ImportWarning {
            code: "repair_uri_controls".into(),
            message: "removed control characters from proxy URI before parsing".into(),
        });
    }
    if repaired_percent {
        parsed.warnings.push(ImportWarning {
            code: "repair_uri_percent".into(),
            message: "escaped malformed percent sequence in proxy URI".into(),
        });
    }
    if opaque_vless {
        parsed.warnings.push(ImportWarning {
            code: "repair_vless_opaque_base64".into(),
            message: "decoded non-standard opaque Base64 VLESS payload".into(),
        });
    }
    if repaired_credentials {
        parsed.warnings.push(ImportWarning {
            code: "repair_uri_credentials".into(),
            message: "escaped non-standard URI credentials before parsing".into(),
        });
    }
    if repaired_xray_tcp_http {
        parsed.warnings.push(ImportWarning {
            code: "repair_xray_tcp_http".into(),
            message: "mapped Xray TCP HTTP-header transport to sing-box HTTP transport".into(),
        });
    }
    if repaired_xtls {
        parsed.warnings.push(ImportWarning {
            code: "repair_security_xtls".into(),
            message: "mapped security=xtls to sing-box TLS".into(),
        });
    }
    if ignored_final_mask {
        parsed.warnings.push(ImportWarning {
            code: "warn_finalmask_unsupported".into(),
            message:
                "share link FinalMask/fm extension has no stock sing-box equivalent and is ignored"
                    .into(),
        });
    }
    Ok(parsed)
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
    let main_end = rest
        .find(|ch| matches!(ch, '?' | '#'))
        .unwrap_or(rest.len());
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
        "tuic" | "socks" | "socks5" | "socks4" | "socks4a"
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

fn finish(name: String, spec: ServerSpec) -> Result<ParsedDraft, String> {
    let (draft, warnings) = finish_draft(&name, spec)?;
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
    let password = if !url.username().is_empty() {
        percent_decode(url.username())
    } else {
        lookup(&q, &["auth", "password"]).unwrap_or_default()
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

    let (userinfo, hostport) = if let Some((left, right)) = authority.rsplit_once('@') {
        (decode_b64_or_plain(left)?, right.to_string())
    } else {
        let decoded = decode_b64_or_plain(authority)?;
        decoded
            .rsplit_once('@')
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .ok_or("Shadowsocks URI is missing endpoint")?
    };
    let (method, password) = userinfo
        .split_once(':')
        .ok_or("Shadowsocks credentials must be method:password")?;
    let endpoint = parse_host_port(&hostport, None)?;
    let plugin_value = q.get("plugin").cloned();
    let (plugin, plugin_opts) = plugin_value.as_deref().map_or((None, None), |value| {
        let mut parts = value.splitn(2, ';');
        (
            parts.next().map(str::to_owned),
            parts.next().map(str::to_owned),
        )
    });
    finish(
        name,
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
    let raw =
        decode_base64(encoded).map_err(|_| "VMess payload is not valid base64".to_string())?;
    let value: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("invalid VMess JSON: {e}"))?;
    parse_vmess_object(&value, source)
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
    };
    if tls.mode == TlsMode::Disabled
        && (tls.server_name.is_some() || tls.utls_fingerprint.is_some() || !tls.alpn.is_empty())
    {
        tls.mode = TlsMode::Tls;
    }
    finish(
        name,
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

pub fn transport_from_parts(
    kind: &str,
    path: Option<&str>,
    host: Option<&str>,
    service: Option<&str>,
) -> Result<Transport, String> {
    match kind.trim().to_ascii_lowercase().as_str() {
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
        other => Err(format!("unsupported sing-box transport: {other}")),
    }
}

fn parse_transport(q: &HashMap<String, String>) -> Result<Transport, String> {
    let kind = lookup(q, &["type", "network", "net"]).unwrap_or_else(|| "tcp".into());
    if matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "" | "tcp" | "raw" | "none"
    ) {
        let header_type = lookup(q, &["headerType", "header_type"])
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match header_type.as_str() {
            "" | "none" => {}
            "http" => {
                return transport_from_parts(
                    "http",
                    lookup(q, &["path"]).as_deref(),
                    lookup(q, &["host"]).as_deref(),
                    None,
                );
            }
            other => return Err(format!("unsupported Xray TCP header type: {other}")),
        }
    }
    transport_from_parts(
        &kind,
        lookup(q, &["path"]).as_deref(),
        lookup(q, &["host"]).as_deref(),
        lookup(q, &["serviceName", "service_name", "service-name"]).as_deref(),
    )
}

fn xray_tcp_http_header(q: &HashMap<String, String>) -> bool {
    let kind = lookup(q, &["type", "network", "net"])
        .unwrap_or_else(|| "tcp".into())
        .trim()
        .to_ascii_lowercase();
    matches!(kind.as_str(), "" | "tcp" | "raw" | "none")
        && lookup(q, &["headerType", "header_type"])
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("http"))
}

pub fn parse_tls_fields(
    security: Option<&str>,
    sni: Option<&str>,
    fingerprint: Option<&str>,
    alpn: Vec<String>,
    insecure: bool,
    public_key: Option<&str>,
    short_id: Option<&str>,
    pin: Option<&str>,
) -> TlsOptions {
    let security = security.unwrap_or("").trim().to_ascii_lowercase();
    let mode = match security.as_str() {
        "reality" => TlsMode::Reality,
        "tls" | "xtls" | "1" | "true" => TlsMode::Tls,
        "none" | "false" | "0" | "" => TlsMode::Disabled,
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
    }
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
    parse_tls_fields(
        lookup(q, &["security", "tls"]).as_deref(),
        lookup(q, &["sni", "server_name", "servername"]).as_deref(),
        lookup(q, &["fp", "fingerprint", "client-fingerprint"]).as_deref(),
        lookup(q, &["alpn"])
            .map(|v| v.split(',').map(str::to_owned).collect())
            .unwrap_or_default(),
        lookup(
            q,
            &[
                "allowInsecure",
                "allow_insecure",
                "insecure",
                "skip-cert-verify",
            ],
        )
        .is_some_and(|v| boolish(&v)),
        lookup(q, &["pbk", "public_key", "public-key"]).as_deref(),
        lookup(q, &["sid", "short_id", "short-id"]).as_deref(),
        lookup(q, &["pinSHA256", "pin_sha256"]).as_deref(),
    )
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
        if !host.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
            return Ok(Endpoint {
                host: host.to_string(),
                port: port.parse().map_err(|_| "invalid port")?,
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
    if value.contains(':') {
        return Ok(percent_decode(value));
    }
    let bytes = decode_base64(value).map_err(|_| "invalid base64 credentials")?;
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
        assert!(transport_from_parts("quic", None, None, None).is_err());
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
    fn maps_xray_tcp_http_header_to_http_transport() {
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
            Transport::Http {
                path: Some("/probe".into()),
                host: Some("cdn.example.com".into()),
            }
        );
        assert!(
            parsed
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
}
