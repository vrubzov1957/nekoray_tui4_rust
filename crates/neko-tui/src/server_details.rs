use neko_domain::{
    RuntimeCompatibility, ServerDetails, ServerLive, ServerSpec, TestStatus, TlsOptions, Transport,
};

pub(crate) fn format(details: &ServerDetails, live: Option<&ServerLive>) -> String {
    let summary = &details.summary;
    let mut rows = vec![
        ("Name", summary.name.to_string()),
        ("ID", summary.id.to_string()),
        ("Protocol", summary.protocol.to_string()),
        (
            "Backend",
            compatibility_label(summary.required_backend, &details.compatibility),
        ),
        ("Address", format!("{}:{}", summary.address, summary.port)),
    ];
    // The row's persisted colo is a **measurement** of the configured endpoint; the live overlay
    // describes the session that is running now. Both are shown when both exist, because they can
    // name different edges — which is the whole defect this panel used to hide (`ADR-0219`).
    if let Some(colo) = summary.colo.as_deref() {
        rows.push(("Colo", colo.to_owned()));
    }
    if let Some(live) = live {
        rows.push(("Live via", live.via.clone()));
        if let Some(colo) = live.colo.as_deref() {
            rows.push(("Live colo", colo.to_owned()));
        }
    }

    append_protocol_fields(&mut rows, &details.spec);
    rows.push((
        "Test",
        test_label(
            summary.test_status,
            summary.latency_ms,
            summary.speed_down_mbps,
            summary.speed_up_mbps,
        ),
    ));
    rows.push((
        "Geo",
        match (&summary.geo_country_code, &summary.geo_city) {
            (Some(country), Some(city)) => format!("{country} · {city}"),
            (Some(country), None) => country.to_string(),
            (None, Some(city)) => city.to_string(),
            (None, None) => "-".to_owned(),
        },
    ));
    rows.push((
        "Traffic",
        format!(
            "↑{}  ↓{}",
            human_bytes(summary.traffic_up_total),
            human_bytes(summary.traffic_down_total)
        ),
    ));
    let source = details.spec.source();
    rows.push((
        "Source",
        format!(
            "{:?} · {:?}{}",
            source.source_kind,
            source.original_format,
            source
                .source_name
                .as_deref()
                .map_or(String::new(), |name| format!(" · {name}"))
        ),
    ));
    rows.push(("", String::new()));
    rows.push((
        "Raw URI",
        details
            .canonical_uri
            .as_deref()
            .unwrap_or("not losslessly representable as URI")
            .to_owned(),
    ));
    aligned_rows(&rows)
}

fn aligned_rows(rows: &[(&'static str, String)]) -> String {
    let label_width = rows
        .iter()
        .map(|(label, _)| label.chars().count())
        .max()
        .unwrap_or(0);
    rows.iter()
        .map(|(label, value)| {
            if label.is_empty() {
                String::new()
            } else {
                format!("{label:<label_width$} │ {value}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn append_protocol_fields(rows: &mut Vec<(&'static str, String)>, spec: &ServerSpec) {
    match spec {
        ServerSpec::Vless(value) => {
            rows.push(("Network", transport_label(&value.transport).to_owned()));
            rows.push(("Security", tls_label(&value.tls)));
            append_tls(rows, &value.tls);
            append_transport(rows, &value.transport);
            if let Some(flow) = value.flow.as_deref().filter(|value| !value.is_empty()) {
                rows.push(("Flow", flow.to_owned()));
            }
            if let Some(encryption) = value.encryption_layer() {
                rows.push(("VLESS encryption", encryption.to_owned()));
            }
            if let Some(packet) = value
                .packet_encoding
                .as_deref()
                .filter(|value| !value.is_empty())
            {
                rows.push(("Packet encoding", packet.to_owned()));
            }
        }
        ServerSpec::Vmess(value) => {
            rows.push(("Network", transport_label(&value.transport).to_owned()));
            rows.push((
                "Security",
                format!(
                    "{} · cipher {}",
                    tls_label(&value.tls),
                    value.security.as_deref().unwrap_or("auto")
                ),
            ));
            append_tls(rows, &value.tls);
            append_transport(rows, &value.transport);
        }
        ServerSpec::Shadowsocks(value) => {
            rows.push(("Network", "TCP/UDP".to_owned()));
            rows.push(("Security", value.method.clone()));
            if let Some(plugin) = value.plugin.as_deref().filter(|value| !value.is_empty()) {
                let options = value
                    .plugin_opts
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .map_or(String::new(), |options| format!(" · {options}"));
                rows.push(("Plugin", format!("{plugin}{options}")));
            }
        }
        ServerSpec::Trojan(value) => {
            rows.push(("Network", transport_label(&value.transport).to_owned()));
            rows.push(("Security", tls_label(&value.tls)));
            append_tls(rows, &value.tls);
            append_transport(rows, &value.transport);
        }
        ServerSpec::Hysteria2(value) => {
            rows.push(("Network", "QUIC/UDP".to_owned()));
            rows.push(("Security", tls_label(&value.tls)));
            append_tls(rows, &value.tls);
            if let Some(obfs) = value.obfs.as_deref().filter(|value| !value.is_empty()) {
                rows.push(("Obfs", obfs.to_owned()));
            }
            if !value.server_ports.is_empty() {
                rows.push(("Port hopping", value.server_ports.join(", ")));
            }
            if value.up_mbps.is_some() || value.down_mbps.is_some() {
                rows.push((
                    "Bandwidth hint",
                    format!(
                        "↑{} ↓{} Mbps",
                        value.up_mbps.map_or("-".to_owned(), |v| v.to_string()),
                        value.down_mbps.map_or("-".to_owned(), |v| v.to_string())
                    ),
                ));
            }
        }
        ServerSpec::Hysteria(value) => {
            rows.push(("Network", "QUIC/UDP (v1)".to_owned()));
            rows.push(("Security", tls_label(&value.tls)));
            append_tls(rows, &value.tls);
            if let Some(obfs) = value.obfs.as_deref().filter(|value| !value.is_empty()) {
                rows.push(("Obfs", obfs.to_owned()));
            }
            if !value.server_ports.is_empty() {
                rows.push(("Port hopping", value.server_ports.join(", ")));
            }
            if value.up_mbps.is_some() || value.down_mbps.is_some() {
                rows.push((
                    "Bandwidth hint",
                    format!(
                        "↑{} ↓{} Mbps",
                        value.up_mbps.map_or("-".to_owned(), |v| v.to_string()),
                        value.down_mbps.map_or("-".to_owned(), |v| v.to_string())
                    ),
                ));
            }
        }
        ServerSpec::Tuic(value) => {
            rows.push(("Network", "QUIC/UDP".to_owned()));
            rows.push(("Security", tls_label(&value.tls)));
            append_tls(rows, &value.tls);
            if let Some(cc) = value
                .congestion_control
                .as_deref()
                .filter(|value| !value.is_empty())
            {
                rows.push(("Congestion", cc.to_owned()));
            }
            if let Some(relay) = value
                .udp_relay_mode
                .as_deref()
                .filter(|value| !value.is_empty())
            {
                rows.push(("UDP relay", relay.to_owned()));
            }
        }
        ServerSpec::Socks(value) => {
            rows.push(("Network", "TCP".to_owned()));
            rows.push(("Security", format!("{:?}", value.version)));
            rows.push((
                "Authentication",
                if value.username.is_some() || value.password.is_some() {
                    "configured".to_owned()
                } else {
                    "none".to_owned()
                },
            ));
        }
        ServerSpec::Http(value) => {
            rows.push((
                "Network",
                if value.tls.mode == neko_domain::TlsMode::Disabled {
                    "HTTP (cleartext)"
                } else {
                    "HTTPS"
                }
                .to_owned(),
            ));
            rows.push(("Security", tls_label(&value.tls)));
            append_tls(rows, &value.tls);
            rows.push((
                "Authentication",
                if value.username.is_some() || value.password.is_some() {
                    "configured".to_owned()
                } else {
                    "none".to_owned()
                },
            ));
        }
        ServerSpec::Naive(value) => {
            rows.push((
                "Network",
                (if value.quic {
                    "HTTP/3 QUIC"
                } else {
                    "HTTP/2 TCP"
                })
                .to_owned(),
            ));
            rows.push(("Security", tls_label(&value.tls)));
            append_tls(rows, &value.tls);
            rows.push((
                "Authentication",
                if value.username.is_some() && value.password.is_some() {
                    "configured".to_owned()
                } else {
                    "none".to_owned()
                },
            ));
        }
        ServerSpec::AnyTls(value) => {
            rows.push(("Network", "TCP/UDP (multiplexed)".to_owned()));
            rows.push(("Security", tls_label(&value.tls)));
            append_tls(rows, &value.tls);
            rows.push(("Authentication", "configured".to_owned()));
        }
        // A `WGx`/`MASQUEx` node is self-contained (`ADR-0117`): everything below is public to the row
        // that owns it — the **secrets** (`private_key`, `access_token`, `pre_shared_key`) are
        // deliberately absent, as on every other protocol. A `WGx` row can now also be an imported
        // plain WireGuard link, so the rows below describe the tunnel and only the WARP-specific
        // ones are conditional.
        ServerSpec::Wg(node) => {
            rows.push(("Network", "WireGuard/UDP".to_owned()));
            append_warp_tunnel(rows, &node.tunnel, &node.account.device_id);
            rows.push((
                "Interface",
                joined_interfaces(&node.account.address_v4, &node.account.address_v6),
            ));
            rows.push(("MTU", node.account.mtu.to_string()));
            rows.push((
                "Reserved",
                node.account.reserved.as_deref().map_or_else(
                    || "none".to_owned(),
                    |bytes| {
                        // A `fold` with `write!`, not `map(format!).collect()`: the latter allocates
                        // a `String` per byte (`clippy::format_collect`).
                        use std::fmt::Write as _;
                        bytes.iter().fold(String::new(), |mut out, byte| {
                            let _ = write!(out, "{byte:02x}");
                            out
                        })
                    },
                ),
            ));
            rows.push(("Peer", short_key(&node.account.peer_public_key)));
            if node
                .account
                .pre_shared_key
                .as_ref()
                .is_some_and(|key| !key.expose().is_empty())
            {
                rows.push(("Pre-shared key", "configured".to_owned()));
            }
            if let Some(keepalive) = node.account.keepalive {
                rows.push(("Keepalive", format!("{keepalive}s")));
            }
            append_decoy(rows, &node.decoy);
            if !node.account.endpoint_ports.is_empty() {
                rows.push((
                    if node.account.device_id.is_empty() {
                        // A plain `wireguard://` link names one port, not a registration's pool.
                        "Endpoint ports"
                    } else {
                        "Advertised ports"
                    },
                    node.account
                        .endpoint_ports
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                ));
            }
        }
        // AmneziaWG is a `WGx` device with a reshaped packet format (`ADR-0209`). The tunnel rows
        // are the same ones, so they are the same helpers; what is added is the obfuscation, shown as
        // groups rather than one row per field — twenty rows would bury the endpoint a reader is
        // looking for, and the `.conf` copy (`c`) still carries every value.
        ServerSpec::Awg(node) => {
            rows.push(("Network", "WireGuard/UDP (AmneziaWG)".to_owned()));
            rows.push(("Engine", "sing-box-lx (sidecar)".to_owned()));
            append_warp_tunnel(rows, &node.tunnel, &node.account.device_id);
            rows.push((
                "Interface",
                joined_interfaces(&node.account.address_v4, &node.account.address_v6),
            ));
            rows.push(("MTU", node.account.mtu.to_string()));
            rows.push(("Peer", short_key(&node.account.peer_public_key)));
            if node
                .account
                .pre_shared_key
                .as_ref()
                .is_some_and(|key| !key.expose().is_empty())
            {
                rows.push(("Pre-shared key", "configured".to_owned()));
            }
            if let Some(keepalive) = &node.keepalive {
                rows.push(("Keepalive", keepalive.to_string()));
            }
            let o = &node.obfuscation;
            let joined = |values: &[Option<String>]| {
                let present = values.iter().flatten().count();
                if present == 0 {
                    "default".to_owned()
                } else {
                    format!("{present} set")
                }
            };
            rows.push((
                "Junk",
                match (o.jc, o.jmin, o.jmax) {
                    (None, None, None) => "default".to_owned(),
                    (jc, jmin, jmax) => format!(
                        "Jc {} · Jmin {} · Jmax {}",
                        jc.map_or_else(|| "-".to_owned(), |v| v.to_string()),
                        jmin.map_or_else(|| "-".to_owned(), |v| v.to_string()),
                        jmax.map_or_else(|| "-".to_owned(), |v| v.to_string()),
                    ),
                },
            ));
            rows.push((
                "Magics",
                joined(&[
                    o.s1.map(|v| v.to_string()),
                    o.s2.map(|v| v.to_string()),
                    o.s3.map(|v| v.to_string()),
                    o.s4.map(|v| v.to_string()),
                ]),
            ));
            rows.push((
                "Headers",
                joined(&[
                    o.h1.as_ref().map(ToString::to_string),
                    o.h2.as_ref().map(ToString::to_string),
                    o.h3.as_ref().map(ToString::to_string),
                    o.h4.as_ref().map(ToString::to_string),
                ]),
            ));
            let special = [&o.i1, &o.i2, &o.i3, &o.i4, &o.i5]
                .iter()
                .filter(|value| value.is_some())
                .count();
            rows.push((
                "Special packets",
                if special == 0 {
                    "none".to_owned()
                } else {
                    format!("I1…I5 · {special} set")
                },
            ));
            rows.push((
                "Header protection",
                if o.header_protection_key.is_some() {
                    "configured".to_owned()
                } else {
                    "none".to_owned()
                },
            ));
        }
        ServerSpec::Masque(node) => {
            rows.push(("Network", "MASQUE/HTTP2+HTTP3".to_owned()));
            rows.push(("Engine", "Xray (MASQUE)".to_owned()));
            append_warp_tunnel(rows, &node.tunnel, &node.account.device_id);
            rows.push((
                "Interface",
                joined_interfaces(&node.account.ipv4, &node.account.ipv6),
            ));
            rows.push((
                "SNI",
                node.masque_sni
                    .clone()
                    .unwrap_or_else(|| "automatic (env → config → default)".to_owned()),
            ));
            append_decoy(rows, &node.decoy);
            if !node.account.endpoint_h2_v4.is_empty() {
                rows.push(("HTTP/2 endpoint", node.account.endpoint_h2_v4.clone()));
            }
        }
        // The profile, not a single endpoint: the first server is the catalogue's address, and the
        // whole list is here because a `mieru` profile may name several (`ADR-0251`).
        ServerSpec::Mieru(node) => {
            rows.push(("Engine", "mieru (sidecar)".to_owned()));
            rows.push(("Profile", node.profile_name.clone()));
            rows.push(("User", node.user.name.clone()));
            rows.push(("Servers", node.servers.len().to_string()));
            for (index, server) in node.servers.iter().enumerate() {
                rows.push((
                    if index == 0 { "#1" } else { "" },
                    format!("{} {}", server.host.as_str(), server.ports_summary()),
                ));
            }
            rows.push((
                "MTU",
                node.mtu
                    .map_or_else(|| "default (1400)".to_owned(), |value| value.to_string()),
            ));
            if let Some(multiplexing) = node.multiplexing {
                rows.push(("Multiplex", format!("{:?}", multiplexing.level)));
            }
            if let Some(handshake) = node.handshake_mode {
                rows.push(("Handshake", format!("{handshake:?}")));
            }
            if let Some(pattern) = &node.traffic_pattern {
                rows.push((
                    "Traffic pattern",
                    if pattern.is_empty() {
                        "none".to_owned()
                    } else {
                        format!(
                            "seed {} · unlockAll {}",
                            pattern
                                .seed
                                .map_or_else(|| "-".to_owned(), |v| v.to_string()),
                            pattern
                                .unlock_all
                                .map_or_else(|| "-".to_owned(), |v| v.to_string())
                        )
                    },
                ));
            }
            if node.has_domain_server() {
                rows.push((
                    "TUN note",
                    "a domain server is protected by process_path only; an IP literal also gets a route exclusion"
                        .to_owned(),
                ));
            }
        }
    }
}

/// The tunnel a `WGx`/`MASQUEx` node is about, plus the device it was registered for.
fn append_warp_tunnel(
    rows: &mut Vec<(&'static str, String)>,
    tunnel: &neko_domain::Endpoint,
    device_id: &str,
) {
    rows.push(("Endpoint", format!("{}:{}", tunnel.host, tunnel.port)));
    rows.push((
        "Device",
        if device_id.is_empty() {
            "imported".to_owned()
        } else {
            device_id.to_owned()
        },
    ));
}

/// The one or two interface addresses of a tunnel, comma-separated, with an empty family dropped.
fn joined_interfaces(v4: &str, v6: &str) -> String {
    match (v4.trim(), v6.trim()) {
        ("", "") => "-".to_owned(),
        ("", only) | (only, "") => only.to_owned(),
        (v4, v6) => format!("{v4}, {v6}"),
    }
}

/// The measured `finalmask` recipe, as its name and its part count — present on a working tunnel and
/// the first thing `doctor` would ask about on one that hangs (iteration 35).
fn append_decoy(rows: &mut Vec<(&'static str, String)>, decoy: &neko_domain::WarpDecoy) {
    rows.push((
        "Decoy",
        if decoy.is_effectively_empty() {
            "none".to_owned()
        } else {
            format!("{} · {} part(s)", decoy.label(), decoy.chain_len())
        },
    ));
}

/// A public key shortened for one row: full while it fits, otherwise the first twelve characters and
/// an ellipsis. A key is public and safe to show, but a 44-character base64 blob is not readable.
fn short_key(key: &str) -> String {
    if key.chars().count() <= 16 {
        key.to_owned()
    } else {
        let head: String = key.chars().take(12).collect();
        format!("{head}…")
    }
}

fn append_tls(rows: &mut Vec<(&'static str, String)>, tls: &TlsOptions) {
    if let Some(sni) = tls.server_name.as_deref().filter(|value| !value.is_empty()) {
        rows.push(("SNI", sni.to_owned()));
    }
    if let Some(fingerprint) = tls
        .utls_fingerprint
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        rows.push(("Fingerprint", fingerprint.to_owned()));
    }
    if !tls.alpn.is_empty() {
        rows.push(("ALPN", tls.alpn.join(", ")));
    }
    if tls.allow_insecure {
        rows.push(("TLS verify", "insecure/disabled".to_owned()));
    }
    if let Some(reality) = &tls.reality {
        rows.push((
            "Reality",
            format!(
                "public key set{}",
                reality
                    .short_id
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .map_or(String::new(), |short| format!(" · short id {short}"))
            ),
        ));
    }
}

fn append_transport(rows: &mut Vec<(&'static str, String)>, transport: &Transport) {
    match transport {
        Transport::Tcp => {}
        Transport::WebSocket { path, host } | Transport::HttpUpgrade { path, host } => {
            rows.push(("Path", nonempty_or(path, "/").to_owned()));
            if let Some(host) = host.as_deref().filter(|value| !value.is_empty()) {
                rows.push(("Host", host.to_owned()));
            }
        }
        Transport::Grpc { service_name } => {
            rows.push(("Service", nonempty_or(service_name, "-").to_owned()));
        }
        Transport::Http { path, host } => {
            rows.push((
                "Path",
                path.as_deref()
                    .filter(|value| !value.is_empty())
                    .unwrap_or("/")
                    .to_owned(),
            ));
            if let Some(host) = host.as_deref().filter(|value| !value.is_empty()) {
                rows.push(("Host", host.to_owned()));
            }
        }
        Transport::Xhttp {
            path,
            host,
            mode,
            extra,
        } => {
            rows.push(("Path", nonempty_or(path, "/").to_owned()));
            if let Some(host) = host.as_deref().filter(|value| !value.is_empty()) {
                rows.push(("Host", host.to_owned()));
            }
            rows.push(("Mode", mode.as_str().to_owned()));
            if extra.is_some() {
                rows.push(("Extra", "preserved".to_owned()));
            }
        }
        Transport::TcpHttpHeader { path, host } => {
            if let Some(path) = path.as_deref().filter(|value| !value.is_empty()) {
                rows.push(("Path", path.to_owned()));
            }
            if let Some(host) = host.as_deref().filter(|value| !value.is_empty()) {
                rows.push(("Host", host.to_owned()));
            }
        }
        Transport::Mkcp { header_type, seed } => {
            if let Some(header_type) = header_type.as_deref().filter(|value| !value.is_empty()) {
                rows.push(("Header", header_type.to_owned()));
            }
            if seed.is_some() {
                rows.push(("Seed", "configured".to_owned()));
            }
        }
    }
}

fn transport_label(transport: &Transport) -> &'static str {
    match transport {
        Transport::Tcp => "TCP",
        Transport::WebSocket { .. } => "WebSocket",
        Transport::Grpc { .. } => "gRPC",
        Transport::Http { .. } => "HTTP",
        Transport::HttpUpgrade { .. } => "HTTP Upgrade",
        Transport::Xhttp { .. } => "XHTTP",
        Transport::TcpHttpHeader { .. } => "TCP HTTP-header",
        Transport::Mkcp { .. } => "mKCP",
    }
}

fn tls_label(tls: &TlsOptions) -> String {
    format!("{:?}", tls.mode)
}

fn compatibility_label(
    backend: neko_domain::RequiredBackend,
    compatibility: &RuntimeCompatibility,
) -> String {
    match compatibility {
        RuntimeCompatibility::Supported => format!("{backend} · supported"),
        RuntimeCompatibility::Unsupported {
            reason_code,
            message,
        } => format!("{backend} · unsupported · {reason_code} · {message}"),
    }
}

fn test_label(
    status: TestStatus,
    latency_ms: Option<u32>,
    down_mbps: Option<f32>,
    up_mbps: Option<f32>,
) -> String {
    let mut out = format!("{status:?}");
    if let Some(latency) = latency_ms {
        out.push_str(&format!(" · {latency} ms"));
    }
    if down_mbps.is_some() || up_mbps.is_some() {
        out.push_str(&format!(
            " · ↓{} ↑{} Mbps",
            down_mbps.map_or("-".to_owned(), |value| format!("{value:.1}")),
            up_mbps.map_or("-".to_owned(), |value| format!("{value:.1}"))
        ));
    }
    out
}

fn nonempty_or<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() { fallback } else { value }
}

fn human_bytes(value: u64) -> String {
    if value >= 1_073_741_824 {
        format!("{:.1} GiB", value as f64 / 1_073_741_824.0)
    } else if value >= 1_048_576 {
        format!("{:.1} MiB", value as f64 / 1_048_576.0)
    } else if value >= 1024 {
        format!("{:.1} KiB", value as f64 / 1024.0)
    } else {
        format!("{value} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{
        Endpoint, GroupId, ImportFormat, RuntimeCompatibility, ServerId, ServerLive, ServerSummary,
        SocksSpec, SocksVersion, SourceKind, SourceMeta,
    };
    use std::sync::Arc;

    #[test]
    fn details_keep_copyable_raw_uri_and_hide_separate_secret_values() {
        let details = ServerDetails {
            summary: ServerSummary {
                id: ServerId::new(),
                group_id: GroupId::new(),
                protocol: neko_domain::ProtocolKind::Socks,
                required_backend: neko_domain::RequiredBackend::SingBox,
                address: Arc::from("127.0.0.1"),
                port: 1080,
                name: Arc::from("example"),
                geo_country_code: None,
                geo_city: None,
                test_status: TestStatus::Unknown,
                latency_ms: None,
                speed_down_mbps: None,
                speed_up_mbps: None,
                traffic_up_total: 0,
                traffic_down_total: 0,
                sort_order: 0,
                search_key: Arc::from("example"),
                update_rev: 1,
                measured_via_chain: false,
                unencrypted: false,
                test_degree: None,
                colo: None,
            },
            spec: ServerSpec::Socks(SocksSpec {
                endpoint: Endpoint {
                    host: "127.0.0.1".into(),
                    port: 1080,
                },
                version: SocksVersion::V5,
                username: None,
                password: None,
                source: SourceMeta {
                    source_kind: SourceKind::Manual,
                    source_name: None,
                    imported_at_ms: 0,
                    original_format: ImportFormat::Uri,
                },
            }),
            compatibility: RuntimeCompatibility::Supported,
            canonical_uri: Some("socks5://127.0.0.1:1080".into()),
        };
        let text = format(&details, None);
        assert!(text.lines().any(|line| {
            line.starts_with("Raw URI") && line.ends_with("socks5://127.0.0.1:1080")
        }));
        assert!(text.lines().any(|line| {
            line.starts_with("Backend") && line.ends_with("sing-box · supported")
        }));
        let separators = text
            .lines()
            .filter(|line| !line.is_empty())
            .filter_map(|line| line.find(" │ "))
            .collect::<Vec<_>>();
        assert!(!separators.is_empty());
        assert!(separators.iter().all(|offset| *offset == separators[0]));
    }

    /// A WARP node's details carry the tunnel and its public device fields, and never a secret —
    /// `ADR-0117` decision 4 makes the credentials self-contained in the row, which is exactly why
    /// the panel must not be the place they leak from.
    #[test]
    fn a_warp_node_shows_its_tunnel_but_not_its_keys() {
        let id = ServerId::new();
        let details = ServerDetails {
            summary: ServerSummary {
                id,
                group_id: GroupId::new(),
                protocol: neko_domain::ProtocolKind::Wg,
                required_backend: neko_domain::RequiredBackend::Xray,
                address: Arc::from("162.159.192.1"),
                port: 2408,
                name: Arc::from("WARP 8f3d (WireGuard)"),
                geo_country_code: None,
                geo_city: None,
                test_status: TestStatus::Unknown,
                latency_ms: None,
                speed_down_mbps: None,
                speed_up_mbps: None,
                traffic_up_total: 0,
                traffic_down_total: 0,
                sort_order: 0,
                search_key: Arc::from("warp"),
                update_rev: 1,
                measured_via_chain: false,
                unencrypted: false,
                test_degree: None,
                colo: Some("ARN".into()),
            },
            spec: ServerSpec::Wg(neko_domain::WgWarpSpec {
                tunnel: Endpoint {
                    host: "162.159.192.1".into(),
                    port: 2408,
                },
                account: neko_domain::WgAccount {
                    private_key: neko_domain::SecretString::new("SUPER-SECRET-PRIVATE-KEY"),
                    address_v4: "172.16.0.2".into(),
                    address_v6: String::new(),
                    peer_public_key: "bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=".into(),
                    mtu: 1280,
                    reserved: Some(vec![1, 2, 3]),
                    pre_shared_key: None,
                    keepalive: None,
                    device_id: "8f3d0b12-0000-4000-8000-000000000001".into(),
                    access_token: neko_domain::SecretString::new("SUPER-SECRET-TOKEN"),
                    endpoint_ports: vec![2408, 500],
                    created_at_ms: 0,
                },
                decoy: neko_domain::WarpDecoy::default_quic(),
                source: SourceMeta {
                    source_kind: SourceKind::Manual,
                    source_name: None,
                    imported_at_ms: 0,
                    original_format: ImportFormat::Uri,
                },
            }),
            compatibility: RuntimeCompatibility::Supported,
            canonical_uri: None,
        };
        let text = format(&details, None);
        for needle in [
            "WireGuard/UDP",
            "162.159.192.1:2408",
            "172.16.0.2",
            "MTU",
            "010203",
            "Decoy",
            "Advertised ports",
        ] {
            assert!(
                text.contains(needle),
                "details should mention {needle}:\n{text}"
            );
        }
        assert!(
            text.lines()
                .any(|line| line.starts_with("Colo") && line.ends_with("ARN")),
            "the measured colo is shown:\n{text}"
        );
        assert!(
            !text.contains("Live via"),
            "no session means no live rows:\n{text}"
        );

        // The session's own endpoint and colo are shown beside the saved ones, which is the whole
        // answer to "the row says ARN but the tunnel is on DME" (`ADR-0219`).
        let live = ServerLive {
            server_id: id,
            via: "wg:162.159.195.200:5956".into(),
            colo: Some("DME".into()),
        };
        let text = format(&details, Some(&live));
        assert!(
            text.lines()
                .any(|line| line.starts_with("Live via")
                    && line.ends_with("wg:162.159.195.200:5956")),
            "the live endpoint is shown:\n{text}"
        );
        assert!(
            text.lines()
                .any(|line| line.starts_with("Live colo") && line.ends_with("DME")),
            "the live colo is shown:\n{text}"
        );
        assert!(
            !text.contains("SUPER-SECRET-PRIVATE-KEY"),
            "the private key must never be displayed"
        );
        assert!(
            !text.contains("SUPER-SECRET-TOKEN"),
            "the device token must never be displayed"
        );
    }
}
