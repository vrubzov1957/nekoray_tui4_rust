use neko_domain::{
    RuntimeCompatibility, ServerDetails, ServerSpec, TestStatus, TlsOptions, Transport,
};

pub(crate) fn format(details: &ServerDetails) -> String {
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
        // A `WGx`/`Mu` node is self-contained (`ADR-0117`): the details show the tunnel (what the
        // node is about — the same value the `address` column and the summary carry) and the device
        // it dials as. The sidecar's dial address is a start-time decision and is deliberately not
        // a field here.
        ServerSpec::Wgx(node) => {
            append_warp_node(rows, &node.tunnel, &node.account.device_id, "WireGuard/UDP")
        }
        ServerSpec::Mu(node) => {
            append_warp_node(rows, &node.tunnel, &node.account.device_id, "MASQUE/QUIC")
        }
    }
}

/// The tunnel a `WGx`/`Mu` node is about, plus the device it was registered for.
fn append_warp_node(
    rows: &mut Vec<(&'static str, String)>,
    tunnel: &neko_domain::Endpoint,
    device_id: &str,
    network: &str,
) {
    rows.push(("Network", network.to_owned()));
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
        Transport::Xhttp { path, host, mode } => {
            rows.push(("Path", nonempty_or(path, "/").to_owned()));
            if let Some(host) = host.as_deref().filter(|value| !value.is_empty()) {
                rows.push(("Host", host.to_owned()));
            }
            rows.push(("Mode", mode.as_str().to_owned()));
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
        Endpoint, GroupId, ImportFormat, RuntimeCompatibility, ServerId, ServerSummary, SocksSpec,
        SocksVersion, SourceKind, SourceMeta,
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
        let text = format(&details);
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
}
