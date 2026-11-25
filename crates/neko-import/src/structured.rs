use crate::{
    normalize::finish_draft,
    protocols::uri::{
        ParsedDraft, TlsFields, parse_tls_fields, transport_from_parts,
        unsupported_protocol_message, unsupported_wireguard_message, wireguard_addresses,
    },
};
use base64::{Engine as _, engine::general_purpose};
use flate2::read::ZlibDecoder;
use neko_domain::{
    DEFAULT_WG_MTU, Endpoint, Hysteria2Spec, ImportWarning, NaiveSpec, RealityOptions,
    SecretString, ServerSpec, ShadowsocksSpec, SocksSpec, SocksVersion, SourceMeta, TlsMode,
    TlsOptions, TrojanSpec, TuicSpec, VlessSpec, VmessSpec, WarpDecoy, WgAccount, WgWarpSpec,
};
use serde_json::Value;
use std::io::Read;

/// The display name of a protocol the pinned runtimes do not implement.
///
/// The JSON `type` is lowercase, but the refusal is read by a person: `mieru` is a field value,
/// `Mieru` is the protocol.
fn unsupported_kind(kind: &str) -> String {
    match kind {
        "mieru" => unsupported_protocol_message("Mieru", "mieru"),
        "juicity" => unsupported_protocol_message("Juicity", "juicity"),
        "ssr" | "shadowsocksr" => unsupported_protocol_message("ShadowsocksR", "ssr"),
        "tg" => unsupported_protocol_message("Telegram MTProto", "tg"),
        "wireguard" => unsupported_wireguard_message(),
        other => unsupported_protocol_message(other, other),
    }
}

#[derive(Debug, Clone)]
/// One line's contribution to an import.
///
/// `#[allow(clippy::large_enum_variant)]` rather than a boxed `Server`: the enum is the return value of
/// a per-line parse and is matched immediately, so boxing would add one allocation to every imported
/// server to shrink a value that lives for one `match` (`iteration 66`).
#[allow(clippy::large_enum_variant)]
pub enum StructuredItem {
    Server(ParsedDraft),
    Warning(ImportWarning),
    Invalid(String),
}

/// A `mieru` `ClientConfig` JSON document (`ADR-0251`).
///
/// Recognised by `profiles` plus `activeProfile`, which is the exact root of upstream's
/// `describe config`/`export config` output. Every profile becomes a node: the product's model is
/// one profile per row, and dropping all but the first would be a silent loss.
pub fn parse_mieru_json(value: &Value, source: &SourceMeta) -> Option<Vec<StructuredItem>> {
    if value.get("profiles").is_none() || value.get("activeProfile").is_none() {
        return None;
    }
    let profiles = crate::protocols::mieru::from_json(value, source)?;
    let mut warnings = crate::protocols::mieru::json_warnings(value);
    let mut items = Vec::with_capacity(profiles.len() + warnings.len());
    for spec in profiles {
        let name = spec.profile_name.clone();
        match finish_draft(&name, ServerSpec::Mieru(spec)) {
            Ok((draft, extra)) => {
                if !extra.is_empty() {
                    warnings.extend(extra.clone());
                    for warning in extra {
                        items.push(StructuredItem::Warning(warning));
                    }
                }
                items.push(StructuredItem::Server(ParsedDraft {
                    draft,
                    warnings: Vec::new(),
                }));
            }
            Err(error) => items.push(StructuredItem::Invalid(error)),
        }
    }
    for warning in warnings {
        items.push(StructuredItem::Warning(warning));
    }
    Some(items)
}

/// Maps the stable JSON export shape used by the legacy Go `NekoTUI` into the Rust normalized
/// domain model. This is intentionally field-based instead of depending on legacy Go types so the
/// clean reimplementation boundary stays intact. The normalizer below performs the final repair
/// policy (aliases, TLS inference, Reality validation, terminal safety and compatibility flags).
pub fn parse_legacy_neko_server(item: &Value, source: &SourceMeta) -> Result<ParsedDraft, String> {
    let kind = str_field(item, &["type", "protocol"])
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if kind.is_empty() {
        return Err("legacy NekoTUI JSON server type is missing".into());
    }
    if matches!(
        kind.as_str(),
        "mieru" | "juicity" | "ssr" | "shadowsocksr" | "tg" | "wireguard"
    ) {
        return Err(unsupported_kind(&kind));
    }
    let host = str_field(item, &["address", "server", "host"])
        .ok_or("legacy NekoTUI JSON server address is missing")?;
    let tls_hint = str_field(item, &["security", "tls"]);
    // Legacy and third-party exports are frequently inconsistent: security may be omitted while
    // SNI/fingerprint/Reality fields clearly imply TLS. Use the same conservative inference as
    // the URI mapper so a missing VLESS/VMess port becomes 443 rather than an unsafe 80 guess.
    let tls_enabled = tls_hint.as_deref().is_some_and(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "" | "none" | "false" | "0"
        )
    }) || str_field(
        item,
        &[
            "public_key",
            "pbk",
            "sni",
            "servername",
            "server_name",
            "fingerprint",
            "fp",
        ],
    )
    .is_some()
        || item.get("alpn").is_some()
        || bool_field(
            item,
            &["allow_insecure", "allowInsecure", "skip-cert-verify"],
        )
        .unwrap_or(false);
    let port = u16_field(item, &["port", "server_port"])
        .or(default_port(&kind, tls_enabled))
        .ok_or("legacy NekoTUI JSON server port is missing")?;
    let endpoint = Endpoint { host, port };
    let name = str_field(item, &["name", "tag"]).unwrap_or_else(|| "noname".into());
    let network =
        str_field(item, &["network", "type_transport", "net"]).unwrap_or_else(|| "tcp".into());
    let path = str_field(item, &["path"]);
    let transport_host = str_field(item, &["host"]);
    let service = str_field(item, &["service_name", "serviceName"]);
    let transport = transport_from_parts(
        &network,
        path.as_deref(),
        transport_host.as_deref(),
        service.as_deref(),
        str_field(item, &["mode"]).as_deref(),
    )?;
    let alpn = item
        .get("alpn")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
    let tls = parse_tls_fields(TlsFields {
        security: tls_hint.as_deref(),
        sni: str_field(item, &["sni", "servername", "server_name"]).as_deref(),
        fingerprint: str_field(item, &["fingerprint", "fp"]).as_deref(),
        alpn,
        insecure: bool_field(
            item,
            &["allow_insecure", "allowInsecure", "skip-cert-verify"],
        )
        .unwrap_or(false),
        public_key: str_field(item, &["public_key", "pbk"]).as_deref(),
        short_id: str_field(item, &["short_id", "sid"]).as_deref(),
        pin: str_field(item, &["pin_sha256", "pinSHA256"]).as_deref(),
        ..TlsFields::default()
    });
    let spec = match kind.as_str() {
        "vless" => ServerSpec::Vless(VlessSpec {
            endpoint,
            uuid: SecretString::new(
                str_field(item, &["uuid", "id"]).ok_or("legacy VLESS uuid is missing")?,
            ),
            flow: str_field(item, &["flow"]),
            encryption: str_field(item, &["encryption"]),
            transport,
            tls,
            packet_encoding: str_field(item, &["packet_encoding", "packetEncoding"]),
            source: source.clone(),
        }),
        "vmess" => ServerSpec::Vmess(VmessSpec {
            endpoint,
            uuid: SecretString::new(
                str_field(item, &["uuid", "id"]).ok_or("legacy VMess uuid is missing")?,
            ),
            alter_id: u32_field(item, &["alter_id", "alterId"]).unwrap_or(0),
            security: str_field(item, &["cipher", "vmess_security"]).or_else(|| {
                str_field(item, &["security"]).filter(|v| !matches!(v.as_str(), "tls" | "reality"))
            }),
            transport,
            tls,
            source: source.clone(),
        }),
        "ss" | "shadowsocks" => ServerSpec::Shadowsocks(ShadowsocksSpec {
            endpoint,
            method: str_field(item, &["method", "cipher"])
                .ok_or("legacy Shadowsocks method is missing")?,
            password: SecretString::new(
                str_field(item, &["password"]).ok_or("legacy Shadowsocks password is missing")?,
            ),
            plugin: str_field(item, &["plugin"]),
            plugin_opts: str_field(item, &["plugin_opts", "plugin-opts"]),
            source: source.clone(),
        }),
        "trojan" => ServerSpec::Trojan(TrojanSpec {
            endpoint,
            password: SecretString::new(
                str_field(item, &["password", "uuid"])
                    .ok_or("legacy Trojan password is missing")?,
            ),
            transport,
            tls: ensure_tls(tls),
            source: source.clone(),
        }),
        "hysteria2" | "hy2" | "hysteria" => ServerSpec::Hysteria2(Hysteria2Spec {
            endpoint,
            password: SecretString::new(
                str_field(item, &["password", "auth"])
                    .ok_or("legacy Hysteria2 password is missing")?,
            ),
            tls: ensure_tls(tls),
            obfs: str_field(item, &["obfs"]),
            obfs_password: str_field(item, &["obfs_password", "obfs-password"])
                .map(SecretString::new),
            up_mbps: u32_field(item, &["up_mbps", "up"]),
            down_mbps: u32_field(item, &["down_mbps", "down"]),
            server_ports: structured_server_ports(item),
            hop_interval: str_field(item, &["hop_interval", "hopinterval"]),
            source: source.clone(),
        }),
        "tuic" => ServerSpec::Tuic(TuicSpec {
            endpoint,
            uuid: SecretString::new(
                str_field(item, &["uuid", "id"]).ok_or("legacy TUIC uuid is missing")?,
            ),
            password: SecretString::new(
                str_field(item, &["password"]).ok_or("legacy TUIC password is missing")?,
            ),
            tls: ensure_tls(tls),
            congestion_control: str_field(
                item,
                &[
                    "congestion_control",
                    "congestion-control",
                    "congestion-controller",
                ],
            ),
            udp_relay_mode: str_field(item, &["udp_relay_mode", "udp-relay-mode"]),
            udp_over_stream: bool_field(item, &["udp_over_stream", "udp-over-stream"])
                .unwrap_or(false),
            source: source.clone(),
        }),
        "socks" | "socks5" | "socks4" | "socks4a" => ServerSpec::Socks(SocksSpec {
            endpoint,
            version: match str_field(item, &["version"])
                .unwrap_or_else(|| kind.clone())
                .to_ascii_lowercase()
                .as_str()
            {
                "4" | "socks4" => SocksVersion::V4,
                "4a" | "socks4a" => SocksVersion::V4a,
                _ => SocksVersion::V5,
            },
            username: str_field(item, &["username", "user"]).map(SecretString::new),
            password: str_field(item, &["password", "pass"]).map(SecretString::new),
            source: source.clone(),
        }),
        "naive" => ServerSpec::Naive(NaiveSpec {
            endpoint,
            username: str_field(item, &["username", "user"]).map(SecretString::new),
            password: str_field(item, &["password", "pass"]).map(SecretString::new),
            quic: bool_field(item, &["quic"]).unwrap_or(false),
            tls: ensure_tls(tls),
            source: source.clone(),
        }),
        "anytls" => ServerSpec::AnyTls(neko_domain::AnyTlsSpec {
            endpoint,
            password: SecretString::new(
                str_field(item, &["password", "pass"]).ok_or("AnyTLS password is missing")?,
            ),
            tls: ensure_tls(tls),
            source: source.clone(),
        }),
        other => return Err(format!("unsupported legacy NekoTUI server type: {other}")),
    };
    let (draft, mut warnings) = finish_draft(&name, spec)?;
    warnings.insert(
        0,
        ImportWarning {
            code: "legacy_nekotui_json_mapped".into(),
            message:
                "mapped legacy NekoTUI JSON server fields into the normalized Rust/sing-box model"
                    .into(),
        },
    );
    Ok(ParsedDraft { draft, warnings })
}

#[must_use]
pub fn parse_singbox(value: &Value, source: &SourceMeta) -> Option<Vec<StructuredItem>> {
    let mut out = Vec::new();
    if let Some(outbounds) = value.get("outbounds").and_then(Value::as_array) {
        for item in outbounds {
            let kind = str_field(item, &["type"])
                .unwrap_or_default()
                .to_ascii_lowercase();
            if matches!(
                kind.as_str(),
                "direct" | "block" | "dns" | "selector" | "urltest"
            ) {
                continue;
            }
            out.push(match singbox_outbound(item, source.clone()) {
                Ok(v) => StructuredItem::Server(v),
                Err(e) => StructuredItem::Invalid(e),
            });
        }
    }
    // sing-box 1.11+ moved WireGuard out of `outbounds` and into `endpoints`. Ignoring that array
    // would silently drop a whole profile, which is the one failure mode an importer must not have.
    if let Some(endpoints) = value.get("endpoints").and_then(Value::as_array) {
        for item in endpoints {
            out.push(match singbox_endpoint(item, source.clone()) {
                Ok(v) => StructuredItem::Server(v),
                Err(e) => StructuredItem::Invalid(e),
            });
        }
    }
    if out.is_empty() {
        return None;
    }
    if !out.iter().any(|i| matches!(i, StructuredItem::Server(_))) {
        return None;
    }
    Some(out)
}

/// Map a sing-box `endpoints` entry. Only `WireGuard` is modelled, because it is the one endpoint the
/// product already runs (as `Wg`, badge `WGx`, through the Xray sidecar).
fn singbox_endpoint(item: &Value, source: SourceMeta) -> Result<ParsedDraft, String> {
    let kind = str_field(item, &["type"])
        .unwrap_or_default()
        .to_ascii_lowercase();
    if kind != "wireguard" {
        return Err(format!("unsupported sing-box endpoint type: {kind}"));
    }
    let name = str_field(item, &["tag", "name"]).unwrap_or_else(|| kind.clone());
    let private_key =
        str_field(item, &["private_key"]).ok_or("WireGuard endpoint private key is missing")?;
    let addresses = string_list(item.get("address"));
    if addresses.is_empty() {
        return Err("WireGuard endpoint address is missing".into());
    }
    let (address_v4, address_v6) = wireguard_addresses(&addresses.join(","))?;
    let peers = item
        .get("peers")
        .and_then(Value::as_array)
        .ok_or("WireGuard endpoint has no peers")?;
    if peers.len() != 1 {
        return Err("the WGx sidecar supports exactly one WireGuard peer".into());
    }
    let peer = &peers[0];
    let host = str_field(peer, &["address"]).ok_or("WireGuard peer address is missing")?;
    if host.parse::<std::net::IpAddr>().is_err() {
        return Err(format!(
            "WireGuard peer address {host:?} is a host name; the Xray sidecar needs a literal IP address"
        ));
    }
    let port = u16_field(peer, &["port"]).ok_or("WireGuard peer port is missing")?;
    let peer_public_key =
        str_field(peer, &["public_key"]).ok_or("WireGuard peer public key is missing")?;
    let pre_shared_key = str_field(peer, &["pre_shared_key"])
        .filter(|value| !value.trim().is_empty())
        .map(SecretString::new);
    let keepalive = u16_field(peer, &["persistent_keepalive_interval"]);
    let reserved = byte_list(peer.get("reserved"));
    let mtu = u16_field(item, &["mtu"]).unwrap_or(DEFAULT_WG_MTU);
    wireguard_draft(
        &name,
        host,
        port,
        private_key,
        address_v4,
        address_v6,
        peer_public_key,
        mtu,
        reserved,
        pre_shared_key,
        keepalive,
        WarpDecoy::none(),
        source,
    )
}

fn byte_list(value: Option<&Value>) -> Option<Vec<u8>> {
    value?
        .as_array()?
        .iter()
        .map(|value| u8::try_from(value.as_u64()?).ok())
        .collect()
}

fn clash_wg_reserved(value: Option<&Value>) -> Result<Option<Vec<u8>>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    if let Some(text) = value.as_str() {
        if text.trim().is_empty() {
            return Ok(None);
        }
        let bytes = text
            .split(',')
            .map(|part| {
                part.trim()
                    .parse::<u8>()
                    .map_err(|_| format!("Clash WireGuard reserved byte is not a number: {part:?}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(Some(bytes));
    }
    if let Some(array) = value.as_array() {
        let bytes = array
            .iter()
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|number| u8::try_from(number).ok())
                    .ok_or_else(|| "Clash WireGuard reserved must be a list of bytes".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(Some(bytes));
    }
    Err("Clash WireGuard reserved must be a list of bytes".into())
}

/// Build the one `Wg` shape every `WireGuard` importer shares.
#[allow(clippy::too_many_arguments)]
fn wireguard_draft(
    name: &str,
    host: String,
    port: u16,
    private_key: String,
    address_v4: String,
    address_v6: String,
    peer_public_key: String,
    mtu: u16,
    reserved: Option<Vec<u8>>,
    pre_shared_key: Option<SecretString>,
    keepalive: Option<u16>,
    decoy: WarpDecoy,
    source: SourceMeta,
) -> Result<ParsedDraft, String> {
    finish(
        name,
        ServerSpec::Wg(WgWarpSpec {
            tunnel: Endpoint { host, port },
            account: WgAccount {
                private_key: SecretString::new(private_key),
                address_v4,
                address_v6,
                peer_public_key,
                mtu,
                reserved,
                pre_shared_key,
                keepalive,
                device_id: String::new(),
                access_token: SecretString::new(""),
                // See `parse_wireguard`: one explicit port is the endpoint, not a WARP pool.
                endpoint_ports: vec![port],
                created_at_ms: 0,
            },
            decoy,
            source,
        }),
    )
}

fn singbox_outbound(item: &Value, source: SourceMeta) -> Result<ParsedDraft, String> {
    let kind = str_field(item, &["type"])
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        kind.as_str(),
        "mieru" | "juicity" | "ssr" | "shadowsocksr" | "tg" | "wireguard"
    ) {
        return Err(unsupported_kind(&kind));
    }
    let name = str_field(item, &["tag", "name"]).unwrap_or_else(|| kind.clone());
    let host = str_field(item, &["server", "address"])
        .ok_or_else(|| format!("{kind} server is missing"))?;
    let default_port = default_port(&kind, tls_from_singbox(item).mode != TlsMode::Disabled);
    let port = u16_field(item, &["server_port", "port"])
        .or(default_port)
        .ok_or_else(|| format!("{kind} port is missing"))?;
    let endpoint = Endpoint { host, port };
    let spec = match kind.as_str() {
        "vless" => ServerSpec::Vless(VlessSpec {
            endpoint,
            uuid: SecretString::new(
                str_field(item, &["uuid", "id"]).ok_or("vless uuid is missing")?,
            ),
            flow: str_field(item, &["flow"]),
            encryption: str_field(item, &["encryption"]),
            transport: transport_from_singbox(item)?,
            tls: tls_from_singbox(item),
            packet_encoding: str_field(item, &["packet_encoding", "packetEncoding"]),
            source,
        }),
        "vmess" => ServerSpec::Vmess(VmessSpec {
            endpoint,
            uuid: SecretString::new(
                str_field(item, &["uuid", "id"]).ok_or("vmess uuid is missing")?,
            ),
            alter_id: u32_field(item, &["alter_id", "alterId"]).unwrap_or(0),
            security: str_field(item, &["security"]),
            transport: transport_from_singbox(item)?,
            tls: tls_from_singbox(item),
            source,
        }),
        "shadowsocks" | "ss" => ServerSpec::Shadowsocks(ShadowsocksSpec {
            endpoint,
            method: str_field(item, &["method", "cipher"])
                .ok_or("shadowsocks method is missing")?,
            password: SecretString::new(
                str_field(item, &["password"]).ok_or("shadowsocks password is missing")?,
            ),
            plugin: str_field(item, &["plugin"]),
            plugin_opts: str_field(item, &["plugin_opts", "plugin-opts"]),
            source,
        }),
        "trojan" => ServerSpec::Trojan(TrojanSpec {
            endpoint,
            password: SecretString::new(
                str_field(item, &["password"]).ok_or("trojan password is missing")?,
            ),
            transport: transport_from_singbox(item)?,
            tls: ensure_tls(tls_from_singbox(item)),
            source,
        }),
        "hysteria2" | "hy2" => {
            let obfs = item.get("obfs");
            ServerSpec::Hysteria2(Hysteria2Spec {
                endpoint,
                password: SecretString::new(
                    str_field(item, &["password", "auth"])
                        .ok_or("hysteria2 password/auth is missing")?,
                ),
                tls: ensure_tls(tls_from_singbox(item)),
                obfs: obfs
                    .and_then(|v| str_field(v, &["type"]))
                    .or_else(|| str_field(item, &["obfs_type"])),
                obfs_password: obfs
                    .and_then(|v| str_field(v, &["password"]))
                    .or_else(|| str_field(item, &["obfs_password"]))
                    .map(SecretString::new),
                up_mbps: u32_field(item, &["up_mbps", "up"]),
                down_mbps: u32_field(item, &["down_mbps", "down"]),
                server_ports: structured_server_ports(item),
                hop_interval: str_field(item, &["hop_interval", "hopinterval"]),
                source,
            })
        }
        "tuic" => ServerSpec::Tuic(TuicSpec {
            endpoint,
            uuid: SecretString::new(
                str_field(item, &["uuid", "id"]).ok_or("tuic uuid is missing")?,
            ),
            password: SecretString::new(
                str_field(item, &["password"]).ok_or("tuic password is missing")?,
            ),
            tls: ensure_tls(tls_from_singbox(item)),
            congestion_control: str_field(item, &["congestion_control"]),
            udp_relay_mode: str_field(item, &["udp_relay_mode"]),
            udp_over_stream: bool_field(item, &["udp_over_stream"]).unwrap_or(false),
            source,
        }),
        "socks" | "socks5" => ServerSpec::Socks(SocksSpec {
            endpoint,
            version: match str_field(item, &["version"]).as_deref() {
                Some("4") => SocksVersion::V4,
                Some("4a") => SocksVersion::V4a,
                _ => SocksVersion::V5,
            },
            username: str_field(item, &["username"]).map(SecretString::new),
            password: str_field(item, &["password"]).map(SecretString::new),
            source,
        }),
        "naive" => ServerSpec::Naive(NaiveSpec {
            endpoint,
            username: str_field(item, &["username"]).map(SecretString::new),
            password: str_field(item, &["password"]).map(SecretString::new),
            quic: bool_field(item, &["quic"]).unwrap_or(false),
            tls: ensure_tls(tls_from_singbox(item)),
            source,
        }),
        "anytls" => ServerSpec::AnyTls(neko_domain::AnyTlsSpec {
            endpoint,
            password: SecretString::new(
                str_field(item, &["password"]).ok_or("AnyTLS password is missing")?,
            ),
            tls: ensure_tls(tls_from_singbox(item)),
            source,
        }),
        _ => return Err(format!("unsupported sing-box outbound type: {kind}")),
    };
    finish(&name, spec)
}

#[must_use]
pub fn parse_clash(value: &Value, source: &SourceMeta) -> Option<Vec<StructuredItem>> {
    let proxies = value.get("proxies")?.as_array()?;
    let mut out = Vec::new();
    for proxy in proxies {
        out.push(match clash_proxy(proxy, source.clone()) {
            Ok(v) => StructuredItem::Server(v),
            Err(e) => StructuredItem::Invalid(e),
        });
    }
    Some(out)
}

fn clash_proxy(v: &Value, source: SourceMeta) -> Result<ParsedDraft, String> {
    let kind = str_field(v, &["type"])
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        kind.as_str(),
        "mieru" | "juicity" | "ssr" | "shadowsocksr" | "tg"
    ) {
        return Err(unsupported_kind(&kind));
    }
    let name = str_field(v, &["name"]).unwrap_or_else(|| kind.clone());
    let host = str_field(v, &["server"]).ok_or("Clash proxy server is missing")?;
    let tls_on =
        bool_field(v, &["tls"]).unwrap_or(false) || str_field(v, &["servername", "sni"]).is_some();
    let port = u16_field(v, &["port"])
        .or(default_port(&kind, tls_on))
        .ok_or("Clash proxy port is missing")?;
    let endpoint = Endpoint { host, port };
    let tls = clash_tls(v);
    let transport = clash_transport(v)?;
    let spec = match kind.as_str() {
        "vless" => ServerSpec::Vless(VlessSpec {
            endpoint,
            uuid: SecretString::new(str_field(v, &["uuid"]).ok_or("Clash VLESS uuid is missing")?),
            flow: str_field(v, &["flow"]),
            encryption: str_field(v, &["encryption", "vless-encryption"]),
            transport,
            tls,
            packet_encoding: str_field(v, &["packet-encoding", "packet_encoding"]),
            source,
        }),
        "vmess" => ServerSpec::Vmess(VmessSpec {
            endpoint,
            uuid: SecretString::new(str_field(v, &["uuid"]).ok_or("Clash VMess uuid is missing")?),
            alter_id: u32_field(v, &["alterId", "alter-id"]).unwrap_or(0),
            security: str_field(v, &["cipher"]).or(Some("auto".into())),
            transport,
            tls,
            source,
        }),
        "ss" | "shadowsocks" => ServerSpec::Shadowsocks(ShadowsocksSpec {
            endpoint,
            method: str_field(v, &["cipher", "method"]).ok_or("Clash SS cipher is missing")?,
            password: SecretString::new(
                str_field(v, &["password"]).ok_or("Clash SS password is missing")?,
            ),
            plugin: str_field(v, &["plugin"]),
            plugin_opts: clash_shadowsocks_plugin_opts(v)?,
            source,
        }),
        "trojan" => ServerSpec::Trojan(TrojanSpec {
            endpoint,
            password: SecretString::new(
                str_field(v, &["password"]).ok_or("Clash Trojan password is missing")?,
            ),
            transport,
            tls: ensure_tls(tls),
            source,
        }),
        "hysteria2" | "hy2" => ServerSpec::Hysteria2(Hysteria2Spec {
            endpoint,
            password: SecretString::new(
                str_field(v, &["password", "auth"]).ok_or("Clash Hysteria2 password is missing")?,
            ),
            tls: ensure_tls(tls),
            obfs: str_field(v, &["obfs"]),
            obfs_password: str_field(v, &["obfs-password", "obfs_password"]).map(SecretString::new),
            up_mbps: u32_field(v, &["up", "up-mbps"]),
            down_mbps: u32_field(v, &["down", "down-mbps"]),
            server_ports: structured_server_ports(v),
            hop_interval: str_field(v, &["hop-interval", "hop_interval"]),
            source,
        }),
        "tuic" => ServerSpec::Tuic(TuicSpec {
            endpoint,
            uuid: SecretString::new(str_field(v, &["uuid"]).ok_or("Clash TUIC uuid is missing")?),
            password: SecretString::new(
                str_field(v, &["password"]).ok_or("Clash TUIC password is missing")?,
            ),
            tls: ensure_tls(tls),
            congestion_control: str_field(
                v,
                &[
                    "congestion-controller",
                    "congestion-control",
                    "congestion_control",
                ],
            ),
            udp_relay_mode: str_field(v, &["udp-relay-mode", "udp_relay_mode"]),
            udp_over_stream: bool_field(v, &["udp-over-stream", "udp_over_stream"])
                .unwrap_or(false),
            source,
        }),
        "socks5" | "socks" => ServerSpec::Socks(SocksSpec {
            endpoint,
            version: SocksVersion::V5,
            username: str_field(v, &["username"]).map(SecretString::new),
            password: str_field(v, &["password"]).map(SecretString::new),
            source,
        }),
        "naive" => ServerSpec::Naive(NaiveSpec {
            endpoint,
            username: str_field(v, &["username"]).map(SecretString::new),
            password: str_field(v, &["password"]).map(SecretString::new),
            quic: bool_field(v, &["quic"]).unwrap_or(false),
            tls: ensure_tls(tls),
            source,
        }),
        "anytls" => ServerSpec::AnyTls(neko_domain::AnyTlsSpec {
            endpoint,
            password: SecretString::new(
                str_field(v, &["password"]).ok_or("AnyTLS password is missing")?,
            ),
            tls: ensure_tls(tls),
            source,
        }),
        "wireguard" => {
            let private_key = str_field(v, &["private-key", "private_key"])
                .ok_or("Clash WireGuard private key is missing")?;
            let peer_public_key = str_field(v, &["public-key", "public_key"])
                .ok_or("Clash WireGuard peer public key is missing")?;
            let ip = str_field(v, &["ip"]).unwrap_or_default();
            let ipv6 = str_field(v, &["ipv6"]).unwrap_or_default();
            let (address_v4, address_v6) = wireguard_addresses(&format!("{ip},{ipv6}"))?;
            let reserved = clash_wg_reserved(v.get("reserved"))?;
            let mtu = u16_field(v, &["mtu"]).unwrap_or(DEFAULT_WG_MTU);
            let keepalive = u16_field(v, &["persistent-keepalive", "persistent_keepalive"]);
            let pre_shared_key = str_field(v, &["pre-shared-key", "pre_shared_key"])
                .filter(|value| !value.trim().is_empty())
                .map(SecretString::new);
            return wireguard_draft(
                &name,
                endpoint.host,
                endpoint.port,
                private_key,
                address_v4,
                address_v6,
                peer_public_key,
                mtu,
                reserved,
                pre_shared_key,
                keepalive,
                WarpDecoy::none(),
                source,
            );
        }
        _ => return Err(format!("unsupported Clash proxy type: {kind}")),
    };
    finish(&name, spec)
}

#[must_use]
pub fn parse_xray(value: &Value, source: &SourceMeta) -> Option<Vec<StructuredItem>> {
    let outbounds = value.get("outbounds")?.as_array()?;
    let mut out = Vec::new();
    for item in outbounds {
        let protocol = str_field(item, &["protocol", "type"])
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(protocol.as_str(), "freedom" | "blackhole" | "dns") {
            continue;
        }
        out.push(match xray_outbound(item, source.clone()) {
            Ok(v) => StructuredItem::Server(v),
            Err(e) => StructuredItem::Invalid(e),
        });
    }
    Some(out)
}

fn xray_outbound(item: &Value, source: SourceMeta) -> Result<ParsedDraft, String> {
    let protocol = str_field(item, &["protocol", "type"])
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = str_field(item, &["tag", "name"]).unwrap_or_else(|| protocol.clone());
    let settings = item.get("settings").unwrap_or(item);
    let stream = item
        .get("streamSettings")
        .or_else(|| item.get("stream_settings"));
    let (endpoint, auth) = match protocol.as_str() {
        "vless" | "vmess" => {
            let node = settings
                .get("vnext")
                .and_then(Value::as_array)
                .and_then(|v| v.first())
                .ok_or("Xray vnext[0] is missing")?;
            let user = node
                .get("users")
                .and_then(Value::as_array)
                .and_then(|v| v.first())
                .ok_or("Xray users[0] is missing")?;
            let host =
                str_field(node, &["address", "server"]).ok_or("Xray server address is missing")?;
            let tls = xray_tls(stream);
            let port = u16_field(node, &["port"]).unwrap_or(if tls.mode == TlsMode::Disabled {
                80
            } else {
                443
            });
            (Endpoint { host, port }, user.clone())
        }
        "trojan" | "shadowsocks" | "socks" => {
            let node = settings
                .get("servers")
                .and_then(Value::as_array)
                .and_then(|v| v.first())
                .ok_or("Xray servers[0] is missing")?;
            let host =
                str_field(node, &["address", "server"]).ok_or("Xray server address is missing")?;
            let port = u16_field(node, &["port"])
                .or(default_port(&protocol, true))
                .ok_or("Xray server port is missing")?;
            (Endpoint { host, port }, node.clone())
        }
        _ => return Err(format!("unsupported Xray outbound protocol: {protocol}")),
    };
    let tls = xray_tls(stream);
    let transport = xray_transport(stream)?;
    let spec = match protocol.as_str() {
        "vless" => ServerSpec::Vless(VlessSpec {
            endpoint,
            uuid: SecretString::new(
                str_field(&auth, &["id", "uuid"]).ok_or("Xray VLESS id is missing")?,
            ),
            flow: str_field(&auth, &["flow"]),
            encryption: str_field(&auth, &["encryption"]),
            transport,
            tls,
            packet_encoding: str_field(&auth, &["packetEncoding", "packet_encoding"]),
            source,
        }),
        "vmess" => ServerSpec::Vmess(VmessSpec {
            endpoint,
            uuid: SecretString::new(
                str_field(&auth, &["id", "uuid"]).ok_or("Xray VMess id is missing")?,
            ),
            alter_id: u32_field(&auth, &["alterId", "alter_id"]).unwrap_or(0),
            security: str_field(&auth, &["security"]),
            transport,
            tls,
            source,
        }),
        "trojan" => ServerSpec::Trojan(TrojanSpec {
            endpoint,
            password: SecretString::new(
                str_field(&auth, &["password"]).ok_or("Xray Trojan password is missing")?,
            ),
            transport,
            tls: ensure_tls(tls),
            source,
        }),
        "shadowsocks" => ServerSpec::Shadowsocks(ShadowsocksSpec {
            endpoint,
            method: str_field(&auth, &["method", "cipher"])
                .ok_or("Xray Shadowsocks method is missing")?,
            password: SecretString::new(
                str_field(&auth, &["password"]).ok_or("Xray Shadowsocks password is missing")?,
            ),
            plugin: None,
            plugin_opts: None,
            source,
        }),
        "socks" => ServerSpec::Socks(SocksSpec {
            endpoint,
            version: match str_field(&auth, &["version"]).as_deref() {
                Some("4") => SocksVersion::V4,
                Some("4a") => SocksVersion::V4a,
                _ => SocksVersion::V5,
            },
            username: str_field(&auth, &["user", "username"]).map(SecretString::new),
            password: str_field(&auth, &["pass", "password"]).map(SecretString::new),
            source,
        }),
        _ => unreachable!(),
    };
    let parsed = finish(&name, spec)?;
    Ok(parsed)
}

pub fn decode_amnezia(text: &str, source: &SourceMeta) -> Result<Vec<StructuredItem>, String> {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    let prefix_len = if lower.starts_with("vpn://") {
        "vpn://".len()
    } else if lower.starts_with("amnezia://") {
        "amnezia://".len()
    } else {
        return Err("Amnezia profile must start with vpn:// or amnezia://".into());
    };
    let payload = &trimmed[prefix_len..];
    if payload.is_empty() || payload.chars().any(char::is_whitespace) {
        return Err("invalid Amnezia payload".into());
    }
    if payload.len() > 16 * 1024 * 1024 {
        return Err("Amnezia encoded payload exceeds 16 MiB".into());
    }
    let raw = general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .or_else(|_| general_purpose::URL_SAFE.decode(payload))
        .map_err(|e| format!("decode Amnezia base64url payload: {e}"))?;
    if raw.len() < 5 {
        return Err("Amnezia payload is too short".into());
    }
    let declared = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
    if declared == 0 || declared > 10 * 1024 * 1024 {
        return Err("Amnezia decoded size is outside the allowed limit".into());
    }
    let mut decoder = ZlibDecoder::new(&raw[4..]);
    let mut payload = Vec::with_capacity(declared.min(1024 * 1024));
    decoder
        .by_ref()
        .take((10 * 1024 * 1024 + 1) as u64)
        .read_to_end(&mut payload)
        .map_err(|e| format!("decompress Amnezia payload: {e}"))?;
    if payload.len() != declared {
        return Err(format!(
            "Amnezia payload size mismatch: header={declared} actual={}",
            payload.len()
        ));
    }
    let cfg: Value =
        serde_json::from_slice(&payload).map_err(|e| format!("decode Amnezia JSON: {e}"))?;
    let containers = cfg
        .get("containers")
        .and_then(Value::as_array)
        .ok_or("Amnezia containers are missing")?;
    let preferred = str_field(&cfg, &["defaultContainer"]);
    let supports_client = |container: &&Value| {
        xray_last_config(container).is_some() || awg_last_config(container).is_some()
    };
    let selected = preferred
        .as_ref()
        .and_then(|want| {
            containers.iter().find(|c| {
                str_field(c, &["container"]).as_deref() == Some(want.as_str()) && supports_client(c)
            })
        })
        .or_else(|| {
            containers.iter().find(|c| {
                str_field(c, &["container"]).is_some_and(|v| v.eq_ignore_ascii_case("amnezia-xray"))
                    && xray_last_config(c).is_some()
            })
        })
        .or_else(|| {
            containers
                .iter()
                .find(|c| is_awg_container(c) && awg_last_config(c).is_some())
        })
        .or_else(|| containers.iter().find(supports_client))
        .ok_or_else(|| server_only_amnezia_message(containers))?;
    let base_name =
        str_field(&cfg, &["description", "hostName"]).unwrap_or_else(|| "Amnezia VPN".into());

    // An AWG container carries a complete `wg-quick` file in `last_config`; the same parser the
    // smart importer uses for a `.conf` reads it, so the two paths cannot disagree about what a
    // profile means.
    if let Some(last) = awg_last_config(selected) {
        let mut parsed = crate::protocols::wgconf::parse_amnezia_wg(&last, source)
            .map_err(|e| format!("Amnezia AWG container `{}`: {e}", container_name(selected)))?;
        parsed.draft.name = base_name;
        return Ok(vec![StructuredItem::Server(parsed)]);
    }

    let last = xray_last_config(selected).ok_or("Amnezia Xray last_config is empty")?;
    let xray: Value =
        serde_json::from_str(&last).map_err(|e| format!("parse Amnezia Xray last_config: {e}"))?;
    let mut items = parse_xray(&xray, source).ok_or("Amnezia Xray config contains no outbounds")?;
    let item_count = items.len();
    for (i, item) in items.iter_mut().enumerate() {
        if let StructuredItem::Server(parsed) = item {
            parsed.draft.name = if item_count == 1 {
                base_name.clone()
            } else {
                format!("{base_name} | {} #{}", parsed.draft.name, i + 1)
            };
        }
    }
    Ok(items)
}

/// The `last_config` of an `AmneziaWG` container, when the export carries a client configuration.
///
/// Amnezia has written this field in three shapes, and all are live:
///
/// * a `wg-quick` **text**, the form `amnezia_for_awg2.conf` also has;
/// * a **JSON object** whose `config` member is that same text, beside structured duplicates of
///   every field;
/// * a **JSON string** holding that same object (3.1 client exports), which is the shape
///   `amnezia_config2.vpn` has.
///
/// The `config` text is authoritative in every JSON shape: it is what the client itself writes into
/// `wg-quick`, so parsing it keeps one grammar for `.conf`, `vpn://` and the structured import.
///
/// A JSON object without `config` answers `None` rather than being reconstructed from the sibling
/// fields. Those fields are a presentation of the same data with no documented precedence, and a
/// partially-read obfuscation block is a tunnel that starts and never handshakes (`ADR-0209`).
fn awg_last_config(v: &Value) -> Option<String> {
    ["awg", "wireguard"]
        .iter()
        .filter_map(|key| v.get(key))
        .find_map(|inner| {
            let value = inner
                .get("last_config")
                .or_else(|| inner.get("lastConfig"))?;
            let text = match value {
                Value::String(text) => embedded_wg_quick(text),
                Value::Object(object) => object.get("config").and_then(Value::as_str)?.to_owned(),
                _ => return None,
            };
            Some(text)
        })
        .filter(|text| !text.trim().is_empty())
}

/// The `wg-quick` text inside a `last_config` **string**: the string itself, or — when it is a
/// JSON document — that document's `config` member. A JSON document without one returns the string
/// unchanged, which then fails the `wg-quick` parser with its own reason rather than being guessed.
fn embedded_wg_quick(text: &str) -> String {
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(text) else {
        return text.to_owned();
    };
    object
        .get("config")
        .and_then(Value::as_str)
        .map_or_else(|| text.to_owned(), str::to_owned)
}

/// Whether a container is the AWG side, by its name or by carrying an `awg` object.
fn is_awg_container(v: &Value) -> bool {
    v.get("awg").is_some() || container_name(v).to_ascii_lowercase().contains("awg")
}

/// The container's name, for a message that tells the user which container it looked at.
fn container_name(v: &Value) -> String {
    str_field(v, &["container"]).unwrap_or_else(|| "unnamed".into())
}

/// The refusal for an export that is a **server installation** token, not a client config.
///
/// Amnezia's server export carries `hostName`, SSH `userName`/`password` and container settings but
/// no `last_config`: there is no private key or peer key in it, and inventing one would be a node
/// that cannot connect. The names of the containers are included because that is what the user sees
/// in Amnezia when deciding which client to export.
fn server_only_amnezia_message(containers: &[Value]) -> String {
    let names = containers
        .iter()
        .map(container_name)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "the Amnezia export carries no client configuration (`last_config`) in any container: \
         containers are {names}. It is a server installation profile — server settings and SSH \
         host/login, with no WireGuard private key, peer key or address and no Xray UUID — so \
         nothing in it can authenticate a client. Export the connection from a client that already \
         connects to this server (the export that carries `last_config`) and import that file."
    )
}

pub fn decode_happ_payload(text: &str) -> Result<Option<String>, String> {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("happ://crypto")
        || lower.starts_with("happ://crypt4/")
        || lower.starts_with("happ://crypt5/")
    {
        return Err("encrypted Happ payload detected; it cannot be decoded without the Happ crypto key/spec".into());
    }
    if lower.starts_with("happ://routing/") {
        return Ok(None);
    }
    if lower.starts_with("happ://") {
        let payload = trimmed.split_once("://").map_or("", |(_, v)| v);
        for engine in [
            &general_purpose::STANDARD,
            &general_purpose::STANDARD_NO_PAD,
            &general_purpose::URL_SAFE,
            &general_purpose::URL_SAFE_NO_PAD,
        ] {
            if let Ok(bytes) = engine.decode(payload)
                && let Ok(s) = String::from_utf8(bytes)
            {
                return Ok(Some(s));
            }
        }
    }
    Ok(None)
}

#[must_use]
pub fn strip_happ_metadata(text: &str) -> (String, Vec<ImportWarning>) {
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    for line in text.lines() {
        let mut clean = line.trim();
        clean = clean.strip_prefix('#').unwrap_or(clean).trim();
        clean = clean.strip_prefix("//").unwrap_or(clean).trim();
        let Some((key, value)) = clean.split_once(':') else {
            out.push(line.to_owned());
            continue;
        };
        let key_l = key.trim().to_ascii_lowercase();
        if matches!(
            key_l.as_str(),
            "profile-title"
                | "profile-update-interval"
                | "subscription-userinfo"
                | "support-url"
                | "profile-web-page-url"
                | "profile-webpage-url"
                | "profile-url"
                | "announcement"
                | "announce"
        ) {
            if key_l == "profile-title" {
                warnings.push(ImportWarning {
                    code: "happ_metadata".into(),
                    message: format!("Happ profile title: {}", value.trim()),
                });
            }
            continue;
        }
        if key_l == "routing" {
            out.push(value.trim().to_owned());
            continue;
        }
        out.push(line.to_owned());
    }
    (out.join("\n"), warnings)
}

fn finish(name: &str, spec: ServerSpec) -> Result<ParsedDraft, String> {
    let (draft, warnings) = finish_draft(name, spec)?;
    Ok(ParsedDraft { draft, warnings })
}

fn transport_from_singbox(v: &Value) -> Result<neko_domain::Transport, String> {
    let t = v.get("transport");
    let Some(t) = t else {
        return Ok(neko_domain::Transport::Tcp);
    };
    let kind = str_field(t, &["type"]).unwrap_or_else(|| "tcp".into());
    let host = t
        .get("headers")
        .and_then(|h| str_field(h, &["Host", "host"]));
    transport_from_parts(
        &kind,
        str_field(t, &["path"]).as_deref(),
        host.as_deref(),
        str_field(t, &["service_name"]).as_deref(),
        str_field(t, &["mode"]).as_deref(),
    )
}

fn tls_from_singbox(v: &Value) -> TlsOptions {
    let Some(tls) = v.get("tls") else {
        return TlsOptions::default();
    };
    if tls.as_bool() == Some(false) {
        return TlsOptions::default();
    }
    let reality = tls.get("reality");
    let reality_enabled = reality
        .and_then(|r| bool_field(r, &["enabled"]))
        .unwrap_or(false)
        || reality
            .and_then(|r| str_field(r, &["public_key"]))
            .is_some();
    let mode = if reality_enabled {
        TlsMode::Reality
    } else if bool_field(tls, &["enabled"]).unwrap_or(true) {
        TlsMode::Tls
    } else {
        TlsMode::Disabled
    };
    TlsOptions {
        mode,
        server_name: str_field(tls, &["server_name", "serverName"]),
        alpn: string_list(tls.get("alpn")),
        allow_insecure: bool_field(tls, &["insecure", "allow_insecure"]).unwrap_or(false),
        utls_fingerprint: tls
            .get("utls")
            .and_then(|u| str_field(u, &["fingerprint"]))
            .or_else(|| str_field(tls, &["fingerprint"])),
        certificate_pin_sha256: str_field(tls, &["certificate_pin_sha256", "pinSHA256"]),
        reality: reality_enabled.then(|| RealityOptions {
            public_key: reality
                .and_then(|r| str_field(r, &["public_key"]))
                .unwrap_or_default(),
            short_id: reality.and_then(|r| str_field(r, &["short_id"])),
        }),
        ech: ech_from_singbox(tls),
        disable_sni: bool_field(tls, &["disable_sni", "disable-sni"]).unwrap_or(false),
    }
}

/// Read sing-box's `tls.ech` object back into the raw list the model keeps.
fn ech_from_singbox(tls: &Value) -> Option<neko_domain::EchConfig> {
    let ech = tls.get("ech")?;
    if !bool_field(ech, &["enabled"]).unwrap_or(true) {
        return None;
    }
    let config = ech
        .get("config")
        .and_then(Value::as_array)
        .and_then(|values| values.first())
        .and_then(Value::as_str)
        .map(|pem| {
            pem.lines()
                .filter(|line| !line.starts_with("-----"))
                .map(str::trim)
                .collect::<String>()
        })
        .filter(|value| !value.is_empty());
    Some(neko_domain::EchConfig {
        config_list: config,
    })
}

fn clash_tls(v: &Value) -> TlsOptions {
    let reality = v.get("reality-opts").or_else(|| v.get("reality_opts"));
    parse_tls_fields(TlsFields {
        security: reality
            .map(|_| "reality")
            .or_else(|| bool_field(v, &["tls"]).filter(|x| *x).map(|_| "tls")),
        sni: str_field(v, &["servername", "sni"]).as_deref(),
        fingerprint: str_field(v, &["client-fingerprint", "fingerprint"]).as_deref(),
        alpn: string_list(v.get("alpn")),
        insecure: bool_field(v, &["skip-cert-verify", "skip_cert_verify", "insecure"])
            .unwrap_or(false),
        public_key: reality
            .and_then(|r| str_field(r, &["public-key", "public_key"]))
            .as_deref(),
        short_id: reality
            .and_then(|r| str_field(r, &["short-id", "short_id"]))
            .as_deref(),
        pin: str_field(v, &["certificate-pin", "pinSHA256"]).as_deref(),
        ech: str_field(v, &["ech"]).as_deref(),
        disable_sni: bool_field(v, &["disable-sni", "disable_sni"]).unwrap_or(false),
    })
}

fn clash_transport(v: &Value) -> Result<neko_domain::Transport, String> {
    let kind = str_field(v, &["network"]).unwrap_or_else(|| "tcp".into());
    let (path, host, service, mode) = match kind.to_ascii_lowercase().as_str() {
        "ws" | "websocket" => {
            let opts = v.get("ws-opts").or_else(|| v.get("ws_opts"));
            (
                opts.and_then(|o| str_field(o, &["path"])),
                opts.and_then(|o| o.get("headers"))
                    .and_then(|h| str_field(h, &["Host", "host"])),
                None,
                None,
            )
        }
        "grpc" => {
            let opts = v.get("grpc-opts").or_else(|| v.get("grpc_opts"));
            (
                None,
                None,
                opts.and_then(|o| {
                    str_field(o, &["grpc-service-name", "service_name", "service-name"])
                }),
                None,
            )
        }
        "h2" | "http" | "http2" => {
            let opts = v.get("h2-opts").or_else(|| v.get("http-opts"));
            (
                opts.and_then(|o| str_field(o, &["path"])),
                opts.and_then(|o| o.get("host"))
                    .and_then(|x| string_list(Some(x)).first().cloned()),
                None,
                None,
            )
        }
        "xhttp" | "splithttp" => {
            let opts = v
                .get("xhttp-opts")
                .or_else(|| v.get("xhttp_opts"))
                .or_else(|| v.get("splithttp-opts"));
            (
                opts.and_then(|o| str_field(o, &["path"])),
                opts.and_then(|o| o.get("host"))
                    .and_then(|x| string_list(Some(x)).first().cloned()),
                None,
                opts.and_then(|o| str_field(o, &["mode"])),
            )
        }
        _ => (
            str_field(v, &["path"]),
            str_field(v, &["host"]),
            str_field(v, &["serviceName"]),
            str_field(v, &["mode"]),
        ),
    };
    transport_from_parts(
        &kind,
        path.as_deref(),
        host.as_deref(),
        service.as_deref(),
        mode.as_deref(),
    )
}

fn xray_tls(stream: Option<&Value>) -> TlsOptions {
    let Some(stream) = stream else {
        return TlsOptions::default();
    };
    let security = str_field(stream, &["security"]).unwrap_or_default();
    if security.eq_ignore_ascii_case("reality") {
        let r = stream
            .get("realitySettings")
            .or_else(|| stream.get("reality_settings"));
        return parse_tls_fields(TlsFields {
            security: Some("reality"),
            sni: r
                .and_then(|v| str_field(v, &["serverName", "server_name"]))
                .as_deref(),
            fingerprint: r.and_then(|v| str_field(v, &["fingerprint"])).as_deref(),
            public_key: r
                .and_then(|v| str_field(v, &["publicKey", "public_key"]))
                .as_deref(),
            short_id: r
                .and_then(|v| str_field(v, &["shortId", "short_id"]))
                .as_deref(),
            ..TlsFields::default()
        });
    }
    let t = stream
        .get("tlsSettings")
        .or_else(|| stream.get("tls_settings"));
    parse_tls_fields(TlsFields {
        security: Some(&security),
        sni: t
            .and_then(|v| str_field(v, &["serverName", "server_name"]))
            .as_deref(),
        fingerprint: t.and_then(|v| str_field(v, &["fingerprint"])).as_deref(),
        alpn: t.map(|v| string_list(v.get("alpn"))).unwrap_or_default(),
        insecure: t
            .and_then(|v| bool_field(v, &["allowInsecure", "insecure"]))
            .unwrap_or(false),
        ech: t
            .and_then(|v| str_field(v, &["echConfigList", "ech_config_list"]))
            .as_deref(),
        ..TlsFields::default()
    })
}

fn xray_transport(stream: Option<&Value>) -> Result<neko_domain::Transport, String> {
    let Some(stream) = stream else {
        return Ok(neko_domain::Transport::Tcp);
    };
    let network = str_field(stream, &["network"]).unwrap_or_else(|| "tcp".into());
    let normalized = network.trim().to_ascii_lowercase();
    if matches!(normalized.as_str(), "" | "tcp" | "raw" | "none") {
        let tcp = stream
            .get("tcpSettings")
            .or_else(|| stream.get("tcp_settings"))
            .or_else(|| stream.get("rawSettings"))
            .or_else(|| stream.get("raw_settings"));
        let header = tcp.and_then(|value| value.get("header"));
        let header_type = header
            .and_then(|value| str_field(value, &["type"]))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match header_type.as_str() {
            "" | "none" => return Ok(neko_domain::Transport::Tcp),
            "http" => {
                let request = header.and_then(|value| value.get("request"));
                let path = request
                    .and_then(|value| value.get("path"))
                    .and_then(|value| string_list(Some(value)).first().cloned());
                let host = request
                    .and_then(|value| value.get("headers"))
                    .and_then(|headers| headers.get("Host").or_else(|| headers.get("host")))
                    .and_then(|value| string_list(Some(value)).first().cloned());
                return Ok(neko_domain::Transport::TcpHttpHeader { path, host });
            }
            other => return Err(format!("unsupported Xray TCP header type: {other}")),
        }
    }
    if normalized == "kcp" {
        let settings = stream
            .get("kcpSettings")
            .or_else(|| stream.get("kcp_settings"));
        let header_type = settings
            .and_then(|value| value.get("header"))
            .and_then(|value| str_field(value, &["type"]))
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty() && value != "none");
        let seed = settings.and_then(|value| str_field(value, &["seed"]));
        return Ok(neko_domain::Transport::Mkcp { header_type, seed });
    }

    let key = match normalized.as_str() {
        "ws" | "websocket" => "wsSettings",
        "grpc" => "grpcSettings",
        "h2" | "http" | "http2" => "httpSettings",
        "httpupgrade" | "http-upgrade" => "httpupgradeSettings",
        "xhttp" => "xhttpSettings",
        "splithttp" | "split-http" | "split_http" => "splithttpSettings",
        _ => "",
    };
    let opts = if key.is_empty() {
        None
    } else {
        stream.get(key)
    };
    let path = opts.and_then(|o| str_field(o, &["path"]));
    let host = opts
        .and_then(|o| o.get("headers"))
        .and_then(|h| str_field(h, &["Host", "host"]))
        .or_else(|| {
            opts.and_then(|o| o.get("host"))
                .and_then(|v| string_list(Some(v)).first().cloned())
        });
    let service = opts.and_then(|o| str_field(o, &["serviceName", "service_name"]));
    let mode = opts.and_then(|o| str_field(o, &["mode"]));
    let extra = opts
        .and_then(|o| o.get("extra"))
        .filter(|value| value.is_object())
        .and_then(|value| serde_json::to_string(value).ok());
    transport_from_parts(
        &network,
        path.as_deref(),
        host.as_deref(),
        service.as_deref(),
        mode.as_deref(),
    )
    .map(|transport| match transport {
        neko_domain::Transport::Xhttp {
            path, host, mode, ..
        } => neko_domain::Transport::Xhttp {
            path,
            host,
            mode,
            extra,
        },
        other => other,
    })
}

fn ensure_tls(mut tls: TlsOptions) -> TlsOptions {
    if tls.mode == TlsMode::Disabled {
        tls.mode = TlsMode::Tls;
    }
    tls
}
fn default_port(kind: &str, tls: bool) -> Option<u16> {
    match kind {
        "vless" | "vmess" => Some(if tls { 443 } else { 80 }),
        "trojan" | "hysteria2" | "hy2" | "tuic" | "naive" | "anytls" => Some(443),
        "wireguard" => Some(51820),
        "socks" | "socks5" => Some(1080),
        _ => None,
    }
}
fn xray_last_config(v: &Value) -> Option<String> {
    v.get("xray")?
        .get("last_config")
        .or_else(|| v.get("xray")?.get("lastConfig"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}
fn clash_shadowsocks_plugin_opts(v: &Value) -> Result<Option<String>, String> {
    let Some(raw) = v.get("plugin-opts").or_else(|| v.get("plugin_opts")) else {
        return Ok(None);
    };
    if let Some(value) = raw.as_str() {
        let value = value.trim();
        return Ok((!value.is_empty()).then(|| value.to_owned()));
    }
    let Some(options) = raw.as_object() else {
        return Err("Clash Shadowsocks plugin-opts must be a string or mapping".into());
    };
    let plugin = str_field(v, &["plugin"])
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let mut keys = options.keys().collect::<Vec<_>>();
    keys.sort();
    let mut encoded = Vec::with_capacity(keys.len());
    for key in keys {
        let mapped_key = match (plugin.as_str(), key.as_str()) {
            ("obfs-local", "mode") => "obfs",
            ("obfs-local", "host") => "obfs-host",
            _ => key.as_str(),
        };
        if mapped_key.contains(';') || mapped_key.contains('=') || mapped_key.trim().is_empty() {
            return Err(format!(
                "Clash Shadowsocks plugin option key cannot be encoded safely: {mapped_key:?}"
            ));
        }
        let Some(value) = options.get(key) else {
            continue;
        };
        match value {
            Value::Null | Value::Bool(false) => {}
            Value::Bool(true) => encoded.push(mapped_key.to_owned()),
            Value::String(value) => {
                if value.contains(';') || value.contains('\r') || value.contains('\n') {
                    return Err(format!(
                        "Clash Shadowsocks plugin option '{mapped_key}' contains an unsafe separator"
                    ));
                }
                encoded.push(format!("{mapped_key}={value}"));
            }
            Value::Number(value) => encoded.push(format!("{mapped_key}={value}")),
            Value::Array(_) | Value::Object(_) => {
                return Err(format!(
                    "Clash Shadowsocks plugin option '{mapped_key}' must be scalar"
                ));
            }
        }
    }
    Ok((!encoded.is_empty()).then(|| encoded.join(";")))
}

/// Read a structured `server_ports` array or a share-link-style `mport` string.
fn structured_server_ports(v: &Value) -> Vec<String> {
    if let Some(values) = v.get("server_ports").and_then(Value::as_array) {
        return values
            .iter()
            .filter_map(Value::as_str)
            .map(|value| value.trim().replace('-', ":"))
            .filter(|value| !value.is_empty())
            .collect();
    }
    str_field(v, &["mport", "ports"]).map_or_else(Vec::new, |value| {
        value
            .split(',')
            .filter_map(|part| {
                let part = part.trim();
                if part.is_empty() {
                    return None;
                }
                Some(
                    part.split_once('-')
                        .map_or_else(|| format!("{part}:{part}"), |(a, b)| format!("{a}:{b}")),
                )
            })
            .collect()
    })
}

fn str_field(v: &Value, names: &[&str]) -> Option<String> {
    for name in names {
        if let Some(x) = v.get(*name) {
            if let Some(s) = x.as_str() {
                let s = s.trim();
                if !s.is_empty() {
                    return Some(s.to_owned());
                }
            }
            if let Some(n) = x.as_i64() {
                return Some(n.to_string());
            }
        }
    }
    None
}
fn u16_field(v: &Value, names: &[&str]) -> Option<u16> {
    for name in names {
        if let Some(x) = v.get(*name) {
            if let Some(n) = x.as_u64().and_then(|n| u16::try_from(n).ok()) {
                return Some(n);
            }
            if let Some(n) = x.as_str().and_then(|s| s.trim().parse().ok()) {
                return Some(n);
            }
        }
    }
    None
}
fn u32_field(v: &Value, names: &[&str]) -> Option<u32> {
    for name in names {
        if let Some(x) = v.get(*name) {
            if let Some(n) = x.as_u64().and_then(|n| u32::try_from(n).ok()) {
                return Some(n);
            }
            if let Some(n) = x.as_str().and_then(|s| s.trim().parse().ok()) {
                return Some(n);
            }
        }
    }
    None
}
fn bool_field(v: &Value, names: &[&str]) -> Option<bool> {
    for name in names {
        if let Some(x) = v.get(*name) {
            if let Some(b) = x.as_bool() {
                return Some(b);
            }
            if let Some(s) = x.as_str() {
                return Some(matches!(
                    s.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                ));
            }
            if let Some(n) = x.as_i64() {
                return Some(n != 0);
            }
        }
    }
    None
}
fn string_list(v: Option<&Value>) -> Vec<String> {
    let Some(v) = v else { return Vec::new() };
    if let Some(a) = v.as_array() {
        return a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }
    v.as_str()
        .map(|s| s.split(',').map(str::to_owned).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: neko_domain::SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: neko_domain::ImportFormat::SingBoxJson,
        }
    }
    #[test]
    fn maps_singbox_vless() {
        let v = serde_json::json!({"outbounds":[{"type":"vless","tag":"x","server":"example.com","server_port":443,"uuid":"00000000-0000-0000-0000-000000000001","tls":{"enabled":true}}]});
        let items = parse_singbox(&v, &source()).expect("recognized");
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn xray_tcp_http_header_is_the_typed_transport() {
        let value = serde_json::json!({
            "protocol":"vless",
            "tag":"xray-http",
            "settings":{
                "vnext":[{
                    "address":"example.com",
                    "port":443,
                    "users":[{"id":"11111111-1111-1111-1111-111111111111"}]
                }]
            },
            "streamSettings":{
                "network":"tcp",
                "security":"tls",
                "tcpSettings":{
                    "header":{
                        "type":"http",
                        "request":{
                            "path":["/probe"],
                            "headers":{"Host":["cdn.example.com"]}
                        }
                    }
                }
            }
        });
        let parsed = xray_outbound(&value, source()).expect("xray mapping");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(
            spec.transport,
            neko_domain::Transport::TcpHttpHeader {
                path: Some("/probe".into()),
                host: Some("cdn.example.com".into()),
            }
        );
        assert!(
            !parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_xray_tcp_http")
        );
    }

    /// A VLESS + Reality outbound carries every client field in the Reality block. The export shape
    /// this was checked against (an Amnezia client config) keeps them all inside `streamSettings`.
    #[test]
    fn xray_reality_outbound_keeps_every_client_field() {
        let value = serde_json::json!({
            "protocol":"vless",
            "settings":{
                "vnext":[{
                    "address":"example.com",
                    "port":443,
                    "users":[{
                        "id":"00000000-0000-4000-8000-000000000001",
                        "flow":"xtls-rprx-vision",
                        "encryption":"none"
                    }]
                }]
            },
            "streamSettings":{
                "network":"tcp",
                "security":"reality",
                "realitySettings":{
                    "fingerprint":"chrome",
                    "publicKey":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                    "serverName":"example.com",
                    "shortId":"0123456789abcdef",
                    "spiderX":""
                }
            }
        });
        let parsed = xray_outbound(&value, source()).expect("xray mapping");
        let ServerSpec::Vless(spec) = &parsed.draft.spec else {
            panic!("expected VLESS");
        };
        assert_eq!(spec.tls.mode, neko_domain::TlsMode::Reality);
        assert_eq!(spec.tls.server_name.as_deref(), Some("example.com"));
        assert_eq!(spec.tls.utls_fingerprint.as_deref(), Some("chrome"));
        let reality = spec.tls.reality.as_ref().expect("reality options");
        assert_eq!(
            reality.public_key,
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
        );
        assert_eq!(reality.short_id.as_deref(), Some("0123456789abcdef"));
        assert_eq!(spec.flow.as_deref(), Some("xtls-rprx-vision"));
        assert_eq!(spec.transport, neko_domain::Transport::Tcp);
        assert_eq!(spec.endpoint.host, "example.com");
        assert_eq!(spec.endpoint.port, 443);
    }

    #[test]
    fn clash_obfs_plugin_options_map_to_sip003_syntax() {
        let value = serde_json::json!({
            "proxies":[{
                "name":"ss-obfs",
                "type":"ss",
                "server":"ss.example",
                "port":8388,
                "cipher":"aes-128-gcm",
                "password":"secret",
                "plugin":"obfs-local",
                "plugin-opts":{"mode":"http","host":"cdn.example"}
            }]
        });
        let items = parse_clash(&value, &source()).expect("recognized clash");
        let StructuredItem::Server(parsed) = &items[0] else {
            panic!("expected server");
        };
        let ServerSpec::Shadowsocks(spec) = &parsed.draft.spec else {
            panic!("expected Shadowsocks");
        };
        assert_eq!(spec.plugin.as_deref(), Some("obfs-local"));
        assert_eq!(
            spec.plugin_opts.as_deref(),
            Some("obfs-host=cdn.example;obfs=http")
        );
    }

    #[test]
    fn maps_singbox_naive_outbound() {
        let value = serde_json::json!({
            "type":"naive",
            "tag":"naive-1",
            "server":"naive.example",
            "server_port":8443,
            "username":"alice",
            "password":"secret",
            "quic":true,
            "tls":{"enabled":true,"server_name":"cdn.example"}
        });
        let parsed = singbox_outbound(&value, source()).expect("naive mapping");
        let ServerSpec::Naive(spec) = &parsed.draft.spec else {
            panic!("expected Naive");
        };
        assert_eq!(spec.endpoint.port, 8443);
        assert_eq!(
            spec.username.as_ref().map(SecretString::expose),
            Some("alice")
        );
        assert_eq!(
            spec.password.as_ref().map(SecretString::expose),
            Some("secret")
        );
        assert!(spec.quic);
        assert_eq!(spec.tls.mode, TlsMode::Tls);
        assert_eq!(spec.tls.server_name.as_deref(), Some("cdn.example"));
    }

    #[test]
    fn maps_singbox_anytls_outbound_and_forces_tls() {
        let value = serde_json::json!({
            "outbounds":[{
                "type":"anytls",
                "tag":"anytls-1",
                "server":"anytls.example",
                "server_port":8443,
                "password":"secret",
                "tls":{"enabled":true,"server_name":"cdn.example"}
            }]
        });
        let items = parse_singbox(&value, &source()).expect("recognized");
        let StructuredItem::Server(parsed) = &items[0] else {
            panic!("expected server");
        };
        let ServerSpec::AnyTls(spec) = &parsed.draft.spec else {
            panic!("expected AnyTLS");
        };
        assert_eq!(spec.password.expose(), "secret");
        assert_eq!(spec.tls.mode, TlsMode::Tls);
        assert_eq!(spec.tls.server_name.as_deref(), Some("cdn.example"));
    }

    #[test]
    fn maps_singbox_wireguard_endpoint_onto_wgx() {
        let value = serde_json::json!({
            "endpoints":[{
                "type":"wireguard",
                "tag":"wg-1",
                "address":["172.16.0.2/32","2001:db8::1/128"],
                "private_key":"cHJpdmF0ZQ==",
                "mtu":1280,
                "peers":[{
                    "address":"162.159.195.6",
                    "port":908,
                    "public_key":"cHVibGlj",
                    "pre_shared_key":"cHNr",
                    "persistent_keepalive_interval":5,
                    "reserved":[243,37,62]
                }]
            }]
        });
        let items = parse_singbox(&value, &source()).expect("recognized");
        let StructuredItem::Server(parsed) = &items[0] else {
            panic!("expected server");
        };
        let ServerSpec::Wg(spec) = &parsed.draft.spec else {
            panic!("expected WGx");
        };
        assert_eq!(spec.tunnel.host, "162.159.195.6");
        assert_eq!(spec.tunnel.port, 908);
        assert_eq!(spec.account.address_v4, "172.16.0.2");
        assert_eq!(spec.account.address_v6, "2001:db8::1");
        assert_eq!(spec.account.private_key.expose(), "cHJpdmF0ZQ==");
        assert_eq!(spec.account.peer_public_key, "cHVibGlj");
        assert_eq!(spec.account.keepalive, Some(5));
        assert_eq!(spec.account.reserved.as_deref(), Some(&[243, 37, 62][..]));
    }

    #[test]
    fn maps_clash_wireguard_proxy_onto_wgx() {
        let value = serde_json::json!({
            "proxies":[{
                "name":"wg-1",
                "type":"wireguard",
                "server":"162.159.195.6",
                "port":908,
                "private-key":"cHJpdmF0ZQ==",
                "public-key":"cHVibGlj",
                "ip":"172.16.0.2",
                "ipv6":"2001:db8::1",
                "pre-shared-key":"cHNr",
                "reserved":[243,37,62],
                "mtu":1280,
                "persistent-keepalive":5
            }]
        });
        let items = parse_clash(&value, &source()).expect("recognized");
        let StructuredItem::Server(parsed) = &items[0] else {
            panic!("expected server");
        };
        let ServerSpec::Wg(spec) = &parsed.draft.spec else {
            panic!("expected WGx");
        };
        assert_eq!(spec.account.address_v4, "172.16.0.2");
        assert_eq!(spec.account.address_v6, "2001:db8::1");
        assert_eq!(
            spec.account
                .pre_shared_key
                .as_ref()
                .map(SecretString::expose),
            Some("cHNr")
        );
        assert_eq!(spec.account.keepalive, Some(5));
    }

    #[test]
    fn ssr_is_refused_by_name_in_every_structured_parser() {
        let singbox = serde_json::json!({
            "type":"ssr","tag":"ssr","server":"example.com","server_port":443
        });
        let error = singbox_outbound(&singbox, source()).expect_err("must be refused");
        assert!(error.contains("ShadowsocksR"), "{error}");

        let clash = serde_json::json!({
            "proxies":[{"name":"ssr","type":"ssr","server":"example.com","port":443}]
        });
        let items = parse_clash(&clash, &source()).expect("recognized");
        let StructuredItem::Invalid(error) = &items[0] else {
            panic!("expected refusal");
        };
        assert!(error.contains("ShadowsocksR"), "{error}");
    }

    #[test]
    fn maps_clash_naive_proxy_and_forces_tls() {
        let value = serde_json::json!({
            "name":"naive-1",
            "type":"naive",
            "server":"naive.example",
            "port":443,
            "username":"alice",
            "password":"secret",
            "quic":true,
            "sni":"cdn.example"
        });
        let parsed = clash_proxy(&value, source()).expect("clash naive mapping");
        let ServerSpec::Naive(spec) = &parsed.draft.spec else {
            panic!("expected Naive");
        };
        assert!(spec.quic);
        assert_eq!(spec.tls.mode, TlsMode::Tls);
        assert_eq!(spec.tls.server_name.as_deref(), Some("cdn.example"));
    }

    #[test]
    fn mieru_and_juicity_structured_outbounds_are_refused_by_name() {
        for (kind, name) in [("mieru", "Mieru"), ("juicity", "Juicity")] {
            let value = serde_json::json!({
                "type":kind,
                "tag":kind,
                "server":"example.com",
                "server_port":443
            });
            let error = singbox_outbound(&value, source()).expect_err("must be refused");
            assert!(
                error.contains(name) && error.contains("not supported"),
                "{error}"
            );
            let clash = serde_json::json!({
                "name":kind,
                "type":kind,
                "server":"example.com",
                "port":443
            });
            let error = clash_proxy(&clash, source()).expect_err("must be refused");
            assert!(
                error.contains(name) && error.contains("not supported"),
                "{error}"
            );
        }
    }

    #[test]
    fn legacy_reality_without_port_infers_tls_default() {
        let value = serde_json::json!({
            "type":"vless",
            "address":"reality.example",
            "uuid":"00000000-0000-0000-0000-000000000001",
            "public_key":"0123456789abcdef0123456789abcdef0123456789a",
            "short_id":"A1B2"
        });
        let parsed = parse_legacy_neko_server(&value, &source()).expect("legacy mapping");
        assert_eq!(parsed.draft.spec.endpoint().port, 443);
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_reality_inferred")
        );
    }
}

/// The Amnezia inline (`vpn://`) container selection, including the AWG side and the honest refusal
/// for a server installation token.
#[cfg(test)]
mod amnezia_container_tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use neko_domain::{ImportFormat, ServerSpec, SourceKind};
    use std::io::Write as _;

    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: SourceKind::File,
            source_name: Some("amnezia_config.vpn".into()),
            imported_at_ms: 0,
            original_format: ImportFormat::Amnezia,
        }
    }

    /// The wire form Amnezia writes: `vpn://` + base64url(4-byte big-endian length + zlib JSON).
    fn payload(value: &Value) -> String {
        let text = serde_json::to_vec(value).expect("JSON");
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&text).expect("zlib");
        let compressed = encoder.finish().expect("zlib finish");
        let mut raw = u32::try_from(text.len())
            .expect("a small fixture")
            .to_be_bytes()
            .to_vec();
        raw.extend(compressed);
        format!("vpn://{}", general_purpose::URL_SAFE_NO_PAD.encode(raw))
    }

    const CONF: &str = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 172.16.0.2, fd00:1234:5678:9abc::2
MTU = 1280
S1 = 0
Jc = 4
Jmin = 40
Jmax = 70
H1 = 1
H2 = 2
H3 = 3
H4 = 4
I1 = <b 0xc0ffee00a1b2c3d4e5f6>

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.7:51820
";

    /// A container whose `last_config` is **vanilla** `WireGuard` is the node a `.conf` import
    /// produces: `S = 0` and `H = 1..4`, so it is a `Wg` on Xray, not an `Awg` on lx.
    #[test]
    fn a_vanilla_wireguard_container_carries_its_client_config_into_the_same_parser() {
        let text = payload(&serde_json::json!({
            "format_version": 1,
            "description": "host-knz",
            "defaultContainer": "amnezia-awg2",
            "containers": [{
                "container": "amnezia-awg2",
                "awg": { "port": "37330", "last_config": CONF }
            }]
        }));
        let items = decode_amnezia(&text, &source()).expect("a client config");
        assert_eq!(items.len(), 1);
        let StructuredItem::Server(parsed) = &items[0] else {
            panic!("one server");
        };
        assert_eq!(parsed.draft.name, "host-knz");
        let ServerSpec::Wg(node) = &parsed.draft.spec else {
            panic!("WGx");
        };
        assert_eq!(node.tunnel.host, "198.51.100.7");
        assert_eq!(node.tunnel.port, 51820);
        assert!(!node.decoy.is_effectively_empty());
    }

    const AWG_CONF: &str = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 10.8.1.7/32
MTU = 1376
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
HeaderProtectionKey = <placeholder-header-protection-key>
ContentPaddingAddition = 10-100
RekeyAfterTime = 100-120
RekeyTimeout = 3-7
RejectAfterTime = 150-180
KeepaliveTimeout = 5-15
MaxHandshakeAttempts = 15-20
RandomTrailers = on
DisableCookies = on

[Peer]
PublicKey = AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.9:37330
PersistentKeepalive = 25-35
";

    /// The 3.1 client export writes `last_config` as a **JSON string** holding an object whose
    /// `config` member is the `wg-quick` text beside structured duplicates. It must import as `Awg`
    /// on lx, not fail as "not a `WireGuard` configuration" (`ADR-0209`).
    #[test]
    fn a_json_string_last_config_reads_its_config_text_and_imports_as_awg() {
        let text = payload(&serde_json::json!({
            "format_version": 2,
            "description": "awg-3.1",
            "defaultContainer": "amnezia-awg2",
            "containers": [{
                "container": "amnezia-awg2",
                "awg": {
                    "port": "37330",
                    "S1": "105",
                    "last_config": serde_json::json!({
                        "client_ip": "10.8.1.7",
                        "hostName": "198.51.100.9",
                        "port": 37330,
                        "config": AWG_CONF
                    })
                    .to_string()
                }
            }]
        }));
        let items = decode_amnezia(&text, &source()).expect("an AWG client config");
        assert_eq!(items.len(), 1);
        let StructuredItem::Server(parsed) = &items[0] else {
            panic!("one server");
        };
        assert_eq!(parsed.draft.name, "awg-3.1");
        let ServerSpec::Awg(node) = &parsed.draft.spec else {
            panic!("AWG, not a de-obfuscated WGx");
        };
        assert_eq!(node.tunnel.host, "198.51.100.9");
        assert_eq!(node.tunnel.port, 37330);
        assert_eq!(node.obfuscation.s1, Some(105));
        assert_eq!(
            node.obfuscation
                .h1
                .as_ref()
                .map(neko_domain::WgRange::as_str),
            Some("1")
        );
    }

    /// The older shape — `last_config` already a `wg-quick` string — reaches the same parser.
    #[test]
    fn an_awg_container_with_a_wireguard_text_last_config_imports_as_awg() {
        let text = payload(&serde_json::json!({
            "format_version": 1,
            "defaultContainer": "amnezia-awg2",
            "containers": [{
                "container": "amnezia-awg2",
                "awg": { "port": "37330", "last_config": AWG_CONF }
            }]
        }));
        let items = decode_amnezia(&text, &source()).expect("an AWG client config");
        let StructuredItem::Server(parsed) = &items[0] else {
            panic!("one server");
        };
        assert!(matches!(parsed.draft.spec, ServerSpec::Awg(_)));
    }

    /// A JSON `last_config` with no `config` text is not silently de-obfuscated from its sibling
    /// fields: a partially-read obfuscation block would be a tunnel that never handshakes.
    #[test]
    fn a_json_last_config_without_config_is_refused_rather_than_partly_read() {
        let text = payload(&serde_json::json!({
            "format_version": 2,
            "defaultContainer": "amnezia-awg2",
            "containers": [{
                "container": "amnezia-awg2",
                "awg": {
                    "port": "37330",
                    "S1": "105",
                    "last_config": serde_json::json!({ "client_ip": "10.8.1.7" })
                }
            }]
        }));
        let error = decode_amnezia(&text, &source()).expect_err("no wg-quick text");
        assert!(error.contains("no client configuration"), "{error}");
    }

    /// The Xray path is unchanged: a container with an Xray `last_config` still becomes its
    /// outbounds, even when an AWG container is listed beside it.
    #[test]
    fn an_xray_container_still_wins_when_it_has_the_client_config() {
        let xray = serde_json::json!({
            "outbounds": [{
                "protocol": "vless",
                "settings": { "vnext": [{
                    "address": "example.com",
                    "port": 443,
                    "users": [{ "id": "00000000-0000-4000-8000-000000000001" }]
                }]},
                "streamSettings": { "network": "tcp" }
            }]
        });
        let text = payload(&serde_json::json!({
            "format_version": 1,
            "defaultContainer": "amnezia-xray",
            "containers": [
                { "container": "amnezia-awg2", "awg": { "port": "37330" } },
                { "container": "amnezia-xray", "xray": { "last_config": xray.to_string() } }
            ]
        }));
        let items = decode_amnezia(&text, &source()).expect("an Xray client config");
        assert_eq!(items.len(), 1);
        let StructuredItem::Server(parsed) = &items[0] else {
            panic!("one server");
        };
        assert!(matches!(parsed.draft.spec, ServerSpec::Vless(_)));
    }

    /// The maintainer's sample is a **server installation** token: no `last_config`, no keys. The
    /// refusal names the containers and the thing to export instead, rather than "nothing found".
    #[test]
    fn a_server_only_export_is_refused_with_the_reason_and_the_containers() {
        let text = payload(&serde_json::json!({
            "format_version": 1,
            "hostName": "203.0.113.9",
            "port": 22,
            "userName": "root",
            "password": "not-a-real-password",
            "defaultContainer": "amnezia-xray",
            "containers": [
                { "container": "amnezia-awg2", "awg": { "port": "37330", "Jc": "6" } },
                { "container": "amnezia-xray", "xray": { "port": "443", "xray_sni": "example.com" } }
            ]
        }));
        let error = decode_amnezia(&text, &source()).expect_err("no client config");
        assert!(error.contains("no client configuration"), "{error}");
        assert!(error.contains("amnezia-awg2"), "{error}");
        assert!(error.contains("amnezia-xray"), "{error}");
        assert!(
            error.contains("Export the connection from a client"),
            "{error}"
        );
    }
}
