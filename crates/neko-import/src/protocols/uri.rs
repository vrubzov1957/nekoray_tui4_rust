use crate::{canonical::dedupe_key_v1, export::canonical_uri, normalize::normalize_name};
use base64::{Engine as _, engine::general_purpose};
use neko_domain::{
    Endpoint, Hysteria2Spec, ImportFormat, RealityOptions, RuntimeCompatibility, SecretString,
    ServerDraft, ServerSpec, ShadowsocksSpec, SocksSpec, SocksVersion, SourceMeta, TlsMode,
    TlsOptions, Transport, TrojanSpec, TuicSpec, VlessSpec, VmessSpec,
};
use serde_json::Value;
use std::collections::HashMap;
use url::Url;

pub fn parse_uri(input: &str, source: SourceMeta) -> Result<ServerDraft, String> {
    let trimmed = input.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("vmess://") {
        return parse_vmess_payload(trimmed, source);
    }
    if lower.starts_with("ss://") {
        return parse_ss(trimmed, source);
    }
    let url = Url::parse(trimmed).map_err(|e| format!("invalid URI: {e}"))?;
    let scheme = url.scheme().to_ascii_lowercase();
    let name = fragment_name(&url);
    let spec = match scheme.as_str() {
        "vless" => ServerSpec::Vless(parse_vless(&url, source)?),
        "trojan" => ServerSpec::Trojan(parse_trojan(&url, source)?),
        "hy2" | "hysteria2" | "hysteria" => ServerSpec::Hysteria2(parse_hysteria2(&url, source)?),
        "tuic" => ServerSpec::Tuic(parse_tuic(&url, source)?),
        "socks" | "socks5" => ServerSpec::Socks(parse_socks(&url, source)?),
        _ => return Err(format!("unsupported URI scheme: {scheme}")),
    };
    finish(name, spec)
}

fn finish(name: String, spec: ServerSpec) -> Result<ServerDraft, String> {
    validate_endpoint(spec.endpoint())?;
    validate_tls_semantics(&spec)?;
    let dedupe_key = dedupe_key_v1(&spec);
    let canonical = canonical_uri(&spec, &name).ok();
    Ok(ServerDraft {
        name: normalize_name(&name),
        spec,
        compatibility: RuntimeCompatibility::Supported,
        canonical_uri: canonical,
        dedupe_key,
    })
}

fn parse_vless(url: &Url, source: SourceMeta) -> Result<VlessSpec, String> {
    let endpoint = endpoint(url)?;
    let uuid = user(url)?;
    let q = query(url);
    let transport = parse_transport(&q);
    let tls = parse_tls(&q);
    let flow = nonempty(q.get("flow").cloned());
    if let Some(flow) = flow.as_deref() {
        if flow != "xtls-rprx-vision" {
            return Err(format!("unsupported VLESS flow: {flow}"));
        }
    }
    Ok(VlessSpec {
        endpoint,
        uuid: SecretString::new(uuid),
        flow,
        transport,
        tls,
        packet_encoding: q
            .get("packetEncoding")
            .or_else(|| q.get("packet_encoding"))
            .cloned(),
        source,
    })
}

fn parse_trojan(url: &Url, source: SourceMeta) -> Result<TrojanSpec, String> {
    let q = query(url);
    Ok(TrojanSpec {
        endpoint: endpoint(url)?,
        password: SecretString::new(user(url)?),
        transport: parse_transport(&q),
        tls: parse_tls(&q),
        source,
    })
}

fn parse_hysteria2(url: &Url, source: SourceMeta) -> Result<Hysteria2Spec, String> {
    let q = query(url);
    let mut tls = parse_tls(&q);
    if tls.mode == TlsMode::Disabled {
        tls.mode = TlsMode::Tls;
    }
    Ok(Hysteria2Spec {
        endpoint: endpoint(url)?,
        password: SecretString::new(user(url)?),
        tls,
        obfs: q.get("obfs").cloned(),
        obfs_password: q
            .get("obfs-password")
            .or_else(|| q.get("obfs_password"))
            .cloned()
            .map(SecretString::new),
        up_mbps: q
            .get("upmbps")
            .or_else(|| q.get("up"))
            .and_then(|v| v.parse().ok()),
        down_mbps: q
            .get("downmbps")
            .or_else(|| q.get("down"))
            .and_then(|v| v.parse().ok()),
        source,
    })
}

fn parse_tuic(url: &Url, source: SourceMeta) -> Result<TuicSpec, String> {
    let q = query(url);
    let user = user(url)?;
    let password = url
        .password()
        .ok_or_else(|| "TUIC password is missing".to_string())?
        .to_string();
    let mut tls = parse_tls(&q);
    if tls.mode == TlsMode::Disabled {
        tls.mode = TlsMode::Tls;
    }
    Ok(TuicSpec {
        endpoint: endpoint(url)?,
        uuid: SecretString::new(user),
        password: SecretString::new(password),
        tls,
        congestion_control: q
            .get("congestion_control")
            .or_else(|| q.get("congestion-controller"))
            .cloned(),
        udp_relay_mode: q.get("udp_relay_mode").cloned(),
        udp_over_stream: q
            .get("udp_over_stream")
            .is_some_and(|v| matches!(v.as_str(), "1" | "true")),
        source,
    })
}

fn parse_socks(url: &Url, source: SourceMeta) -> Result<SocksSpec, String> {
    Ok(SocksSpec {
        endpoint: endpoint(url)?,
        version: SocksVersion::V5,
        username: (!url.username().is_empty()).then(|| SecretString::new(url.username())),
        password: url.password().map(SecretString::new),
        source,
    })
}

fn parse_ss(input: &str, source: SourceMeta) -> Result<ServerDraft, String> {
    let body = input
        .strip_prefix("ss://")
        .or_else(|| input.strip_prefix("SS://"))
        .ok_or("invalid Shadowsocks URI")?;
    let (without_fragment, fragment) = body.split_once('#').map_or((body, ""), |(a, b)| (a, b));
    let name = percent_decode(fragment);
    let (authority, query_text) = without_fragment
        .split_once('?')
        .map_or((without_fragment, ""), |(a, b)| (a, b));
    let q = url::form_urlencoded::parse(query_text.as_bytes())
        .into_owned()
        .collect::<HashMap<_, _>>();

    let (userinfo, hostport) = if let Some((left, right)) = authority.rsplit_once('@') {
        let decoded = decode_b64_or_plain(left)?;
        (decoded, right.to_string())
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
    if method.eq_ignore_ascii_case("chacha20") {
        return Err("unsupported ambiguous Shadowsocks cipher chacha20".into());
    }
    let endpoint = parse_host_port(&hostport)?;
    let spec = ServerSpec::Shadowsocks(ShadowsocksSpec {
        endpoint,
        method: method.to_string(),
        password: SecretString::new(password),
        plugin: q.get("plugin").cloned(),
        plugin_opts: q.get("plugin-opts").cloned(),
        source,
    });
    finish(name, spec)
}

pub fn parse_vmess_payload(input: &str, mut source: SourceMeta) -> Result<ServerDraft, String> {
    source.original_format = ImportFormat::Uri;
    let encoded = input
        .strip_prefix("vmess://")
        .or_else(|| input.strip_prefix("VMESS://"))
        .ok_or("invalid VMess URI")?;
    let raw =
        decode_base64(encoded).map_err(|_| "VMess payload is not valid base64".to_string())?;
    let value: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("invalid VMess JSON: {e}"))?;
    let host = value
        .get("add")
        .and_then(Value::as_str)
        .ok_or("VMess add is missing")?
        .to_string();
    let port = value
        .get("port")
        .and_then(value_to_u16)
        .ok_or("VMess port is missing")?;
    let uuid = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or("VMess id is missing")?;
    let name = value
        .get("ps")
        .and_then(Value::as_str)
        .unwrap_or("noname")
        .to_string();
    let net = value.get("net").and_then(Value::as_str).unwrap_or("tcp");
    let transport = match net {
        "ws" | "websocket" => Transport::WebSocket {
            path: value
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("/")
                .to_string(),
            host: value
                .get("host")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
        },
        "grpc" => Transport::Grpc {
            service_name: value
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        },
        "h2" | "http" | "http2" => Transport::Http {
            path: value
                .get("path")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            host: value
                .get("host")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
        },
        _ => Transport::Tcp,
    };
    let tls_enabled = value
        .get("tls")
        .and_then(Value::as_str)
        .is_some_and(|v| v == "tls");
    let tls = TlsOptions {
        mode: if tls_enabled {
            TlsMode::Tls
        } else {
            TlsMode::Disabled
        },
        server_name: value
            .get("sni")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        ..TlsOptions::default()
    };
    finish(
        name,
        ServerSpec::Vmess(VmessSpec {
            endpoint: Endpoint { host, port },
            uuid: SecretString::new(uuid),
            alter_id: value.get("aid").and_then(value_to_u32).unwrap_or(0),
            security: value
                .get("scy")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            transport,
            tls,
            source,
        }),
    )
}

fn endpoint(url: &Url) -> Result<Endpoint, String> {
    let host = url
        .host_str()
        .ok_or("endpoint host is missing")?
        .to_string();
    let port = url
        .port()
        .or_else(|| url.port_or_known_default())
        .ok_or("endpoint port is missing")?;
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

fn parse_transport(q: &HashMap<String, String>) -> Transport {
    let kind = q
        .get("type")
        .or_else(|| q.get("network"))
        .map(|v| v.to_ascii_lowercase())
        .unwrap_or_else(|| "tcp".into());
    match kind.as_str() {
        "ws" | "websocket" => Transport::WebSocket {
            path: q.get("path").cloned().unwrap_or_else(|| "/".into()),
            host: q.get("host").cloned(),
        },
        "grpc" => Transport::Grpc {
            service_name: q
                .get("serviceName")
                .or_else(|| q.get("service_name"))
                .cloned()
                .unwrap_or_default(),
        },
        "h2" | "http" | "http2" => Transport::Http {
            path: q.get("path").cloned(),
            host: q.get("host").cloned(),
        },
        "httpupgrade" | "http_upgrade" => Transport::HttpUpgrade {
            path: q.get("path").cloned().unwrap_or_else(|| "/".into()),
            host: q.get("host").cloned(),
        },
        _ => Transport::Tcp,
    }
}

fn parse_tls(q: &HashMap<String, String>) -> TlsOptions {
    let security = q
        .get("security")
        .or_else(|| q.get("tls"))
        .map(|v| v.to_ascii_lowercase())
        .unwrap_or_default();
    let mode = match security.as_str() {
        "reality" => TlsMode::Reality,
        "tls" | "1" | "true" => TlsMode::Tls,
        _ => TlsMode::Disabled,
    };
    let reality = (mode == TlsMode::Reality).then(|| RealityOptions {
        public_key: q
            .get("pbk")
            .or_else(|| q.get("public_key"))
            .cloned()
            .unwrap_or_default(),
        short_id: q.get("sid").or_else(|| q.get("short_id")).cloned(),
    });
    TlsOptions {
        mode,
        server_name: q.get("sni").or_else(|| q.get("server_name")).cloned(),
        alpn: q
            .get("alpn")
            .map(|v| v.split(',').map(str::to_string).collect())
            .unwrap_or_default(),
        allow_insecure: q
            .get("allowInsecure")
            .or_else(|| q.get("insecure"))
            .is_some_and(|v| matches!(v.as_str(), "1" | "true")),
        utls_fingerprint: q.get("fp").or_else(|| q.get("fingerprint")).cloned(),
        certificate_pin_sha256: q.get("pinSHA256").cloned(),
        reality,
    }
}

fn validate_tls_semantics(spec: &ServerSpec) -> Result<(), String> {
    let tls = match spec {
        ServerSpec::Vless(v) => Some(&v.tls),
        ServerSpec::Vmess(v) => Some(&v.tls),
        ServerSpec::Trojan(v) => Some(&v.tls),
        ServerSpec::Hysteria2(v) => Some(&v.tls),
        ServerSpec::Tuic(v) => Some(&v.tls),
        ServerSpec::Shadowsocks(_) | ServerSpec::Socks(_) => None,
    };
    let Some(tls) = tls else {
        return Ok(());
    };
    if tls.mode != TlsMode::Reality {
        return Ok(());
    }
    let reality = tls.reality.as_ref().ok_or("Reality options are missing")?;
    if reality.public_key.trim().is_empty() {
        return Err("Reality public key is missing".into());
    }
    if let Some(short_id) = reality.short_id.as_deref().filter(|v| !v.is_empty()) {
        if short_id.len() > 16
            || short_id.len() % 2 != 0
            || !short_id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("invalid Reality short ID".into());
        }
    }
    Ok(())
}

fn validate_endpoint(endpoint: &Endpoint) -> Result<(), String> {
    if endpoint.host.trim().is_empty() {
        return Err("endpoint host is empty".into());
    }
    if endpoint.port == 0 {
        return Err("endpoint port is zero".into());
    }
    Ok(())
}

fn parse_host_port(value: &str) -> Result<Endpoint, String> {
    if let Some(rest) = value.strip_prefix('[') {
        let (host, port) = rest.split_once("]:").ok_or("invalid IPv6 endpoint")?;
        return Ok(Endpoint {
            host: host.to_string(),
            port: port.parse().map_err(|_| "invalid port")?,
        });
    }
    let (host, port) = value.rsplit_once(':').ok_or("endpoint port is missing")?;
    Ok(Endpoint {
        host: host.to_string(),
        port: port.parse().map_err(|_| "invalid port")?,
    })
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
    general_purpose::STANDARD
        .decode(value)
        .or_else(|_| general_purpose::URL_SAFE_NO_PAD.decode(value))
}

fn value_to_u16(value: &Value) -> Option<u16> {
    value
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .or_else(|| value.as_str()?.parse().ok())
}
fn value_to_u32(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .or_else(|| value.as_str()?.parse().ok())
}
fn nonempty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}
