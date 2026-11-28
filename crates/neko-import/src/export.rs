use base64::{Engine as _, engine::general_purpose::STANDARD};
use neko_domain::{ServerSpec, SocksVersion, TlsMode, Transport, XhttpMode};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::json;

#[must_use]
pub fn canonical_uri(spec: &ServerSpec, name: &str) -> Option<String> {
    let fragment = utf8_percent_encode(name, NON_ALPHANUMERIC).to_string();
    match spec {
        ServerSpec::Vless(v) => {
            let mut q = Vec::new();
            push_transport(&mut q, &v.transport);
            push_tls(&mut q, &v.tls);
            if let Some(flow) = &v.flow {
                q.push(("flow", flow.clone()));
            }
            if let Some(encryption) = v.encryption_layer() {
                q.push(("encryption", encryption.to_owned()));
            }
            Some(format!(
                "vless://{}@{}:{}{}#{}",
                v.uuid.expose(),
                host_for_uri(&v.endpoint.host),
                v.endpoint.port,
                query(q),
                fragment
            ))
        }
        ServerSpec::Vmess(v) => {
            let mut obj = json!({"v":"2","ps":name,"add":v.endpoint.host,"port":v.endpoint.port.to_string(),"id":v.uuid.expose(),"aid":v.alter_id.to_string(),"scy":v.security.clone().unwrap_or_else(||"auto".into())});
            let (net, path, host) = transport_fields(&v.transport);
            obj["net"] = json!(net);
            obj["path"] = json!(path);
            obj["host"] = json!(host);
            // The v2rayN VMess shape has no XHTTP mode slot. Carry it as an extra key so our own
            // importer round-trips losslessly; other clients ignore it and fall back to `auto`.
            if let Transport::Xhttp { mode, .. } = &v.transport
                && *mode != XhttpMode::Auto
            {
                obj["mode"] = json!(mode.as_str());
            }
            obj["tls"] = json!(if v.tls.mode == TlsMode::Disabled {
                ""
            } else {
                "tls"
            });
            obj["sni"] = json!(v.tls.server_name.clone().unwrap_or_default());
            Some(format!(
                "vmess://{}",
                STANDARD.encode(serde_json::to_vec(&obj).ok()?)
            ))
        }
        ServerSpec::Shadowsocks(v) => {
            let user = STANDARD.encode(format!("{}:{}", v.method, v.password.expose()));
            let mut uri = format!(
                "ss://{}@{}:{}",
                user,
                host_for_uri(&v.endpoint.host),
                v.endpoint.port
            );
            let mut q = Vec::new();
            if let Some(plugin) = &v.plugin {
                let combined = if let Some(opts) = &v.plugin_opts {
                    format!("{plugin};{opts}")
                } else {
                    plugin.clone()
                };
                q.push(("plugin", combined));
            }
            uri.push_str(&query(q));
            uri.push('#');
            uri.push_str(&fragment);
            Some(uri)
        }
        ServerSpec::Trojan(v) => {
            let mut q = Vec::new();
            push_transport(&mut q, &v.transport);
            push_tls(&mut q, &v.tls);
            Some(format!(
                "trojan://{}@{}:{}{}#{}",
                utf8_percent_encode(v.password.expose(), NON_ALPHANUMERIC),
                host_for_uri(&v.endpoint.host),
                v.endpoint.port,
                query(q),
                fragment
            ))
        }
        ServerSpec::Hysteria2(v) => {
            let mut q = Vec::new();
            push_tls(&mut q, &v.tls);
            if let Some(obfs) = &v.obfs {
                q.push(("obfs", obfs.clone()));
            }
            if let Some(pass) = &v.obfs_password {
                q.push(("obfs-password", pass.expose().to_owned()));
            }
            if !v.server_ports.is_empty() {
                q.push(("mport", ports_to_link(&v.server_ports)));
            }
            if let Some(hop) = &v.hop_interval {
                q.push(("hopinterval", hop.clone()));
            }
            Some(format!(
                "hysteria2://{}@{}:{}{}#{}",
                utf8_percent_encode(v.password.expose(), NON_ALPHANUMERIC),
                host_for_uri(&v.endpoint.host),
                v.endpoint.port,
                query(q),
                fragment
            ))
        }
        ServerSpec::Hysteria(v) => {
            let mut q = Vec::new();
            push_tls(&mut q, &v.tls);
            if let Some(obfs) = &v.obfs {
                q.push(("obfs", obfs.clone()));
            }
            if let Some(pass) = &v.obfs_password {
                q.push(("obfsParam", pass.expose().to_owned()));
            }
            if let Some(up) = v.up_mbps {
                q.push(("upmbps", up.to_string()));
            }
            if let Some(down) = v.down_mbps {
                q.push(("downmbps", down.to_string()));
            }
            if !v.server_ports.is_empty() {
                q.push(("mport", ports_to_link(&v.server_ports)));
            }
            if let Some(hop) = &v.hop_interval {
                q.push(("hopinterval", hop.clone()));
            }
            q.push((
                "auth",
                utf8_percent_encode(v.auth.expose(), NON_ALPHANUMERIC).to_string(),
            ));
            Some(format!(
                "hysteria://{}:{}{}#{}",
                host_for_uri(&v.endpoint.host),
                v.endpoint.port,
                query(q),
                fragment
            ))
        }
        ServerSpec::Tuic(v) => {
            let mut q = Vec::new();
            push_tls(&mut q, &v.tls);
            if let Some(cc) = &v.congestion_control {
                q.push(("congestion_control", cc.clone()));
            }
            if let Some(mode) = &v.udp_relay_mode {
                q.push(("udp_relay_mode", mode.clone()));
            }
            if v.udp_over_stream {
                q.push(("udp_over_stream", "true".into()));
            }
            Some(format!(
                "tuic://{}:{}@{}:{}{}#{}",
                v.uuid.expose(),
                utf8_percent_encode(v.password.expose(), NON_ALPHANUMERIC),
                host_for_uri(&v.endpoint.host),
                v.endpoint.port,
                query(q),
                fragment
            ))
        }
        ServerSpec::Socks(v) => {
            let scheme = match v.version {
                SocksVersion::V4 | SocksVersion::V4a => "socks",
                SocksVersion::V5 => "socks5",
            };
            let auth = match (&v.username, &v.password) {
                (Some(u), Some(p)) => format!(
                    "{}:{}@",
                    utf8_percent_encode(u.expose(), NON_ALPHANUMERIC),
                    utf8_percent_encode(p.expose(), NON_ALPHANUMERIC)
                ),
                (Some(u), None) => {
                    format!("{}@", utf8_percent_encode(u.expose(), NON_ALPHANUMERIC))
                }
                _ => String::new(),
            };
            Some(format!(
                "{scheme}://{auth}{}:{}#{}",
                host_for_uri(&v.endpoint.host),
                v.endpoint.port,
                fragment
            ))
        }
        ServerSpec::Http(v) => {
            let scheme = if v.tls.mode == TlsMode::Disabled {
                "http"
            } else {
                "https"
            };
            let auth = match (&v.username, &v.password) {
                (Some(username), Some(password)) => format!(
                    "{}:{}@",
                    utf8_percent_encode(username.expose(), NON_ALPHANUMERIC),
                    utf8_percent_encode(password.expose(), NON_ALPHANUMERIC)
                ),
                (Some(username), None) => {
                    format!(
                        "{}@",
                        utf8_percent_encode(username.expose(), NON_ALPHANUMERIC)
                    )
                }
                _ => String::new(),
            };
            let mut q = Vec::new();
            push_tls(&mut q, &v.tls);
            Some(format!(
                "{scheme}://{auth}{}:{}{}#{}",
                host_for_uri(&v.endpoint.host),
                v.endpoint.port,
                query(q),
                fragment
            ))
        }
        ServerSpec::Naive(v) => {
            let scheme = if v.quic { "naive+quic" } else { "naive+https" };
            let auth = match (&v.username, &v.password) {
                (Some(username), Some(password)) => format!(
                    "{}:{}@",
                    utf8_percent_encode(username.expose(), NON_ALPHANUMERIC),
                    utf8_percent_encode(password.expose(), NON_ALPHANUMERIC)
                ),
                _ => String::new(),
            };
            let mut q = Vec::new();
            push_tls(&mut q, &v.tls);
            Some(format!(
                "{scheme}://{auth}{}:{}{}#{}",
                host_for_uri(&v.endpoint.host),
                v.endpoint.port,
                query(q),
                fragment
            ))
        }
        ServerSpec::AnyTls(v) => {
            let mut q = Vec::new();
            push_tls(&mut q, &v.tls);
            // The session tuning is part of the same de-facto extension as `pbk`/`sid` (`ADR-0258`).
            // It is written back so an exported link and an imported one describe the same client.
            if let Some(value) = &v.idle_session_check_interval {
                q.push(("idle_session_check_interval", value.clone()));
            }
            if let Some(value) = &v.idle_session_timeout {
                q.push(("idle_session_timeout", value.clone()));
            }
            if let Some(value) = v.min_idle_session {
                q.push(("min_idle_session", value.to_string()));
            }
            Some(format!(
                "anytls://{}@{}:{}{}#{}",
                utf8_percent_encode(v.password.expose(), NON_ALPHANUMERIC),
                host_for_uri(&v.endpoint.host),
                v.endpoint.port,
                query(q),
                fragment
            ))
        }
        // An imported `wireguard://` node has no device id and no Amnezia decoy, so it is exactly
        // the shape a share link can carry. A generated WARP node has a device id and usually a
        // measured decoy; those are deliberately not representable, because the link would either
        // lose the device identity or the masking recipe. `None` is the honest answer there.
        ServerSpec::Wg(v) if v.account.device_id.is_empty() && v.decoy.is_effectively_empty() => {
            let mut addresses = Vec::new();
            if !v.account.address_v4.is_empty() {
                addresses.push(format!("{}/32", v.account.address_v4));
            }
            if !v.account.address_v6.is_empty() {
                addresses.push(format!("{}/128", v.account.address_v6));
            }
            let mut q = vec![
                ("address", addresses.join(",")),
                ("publickey", v.account.peer_public_key.clone()),
                ("mtu", v.account.mtu.to_string()),
            ];
            if let Some(key) = &v.account.pre_shared_key
                && !key.expose().is_empty()
            {
                q.push(("presharedkey", key.expose().to_owned()));
            }
            if let Some(keepalive) = v.account.keepalive {
                q.push(("keepalive", keepalive.to_string()));
            }
            if let Some(reserved) = &v.account.reserved
                && !reserved.is_empty()
            {
                q.push((
                    "reserved",
                    reserved
                        .iter()
                        .map(u8::to_string)
                        .collect::<Vec<_>>()
                        .join(","),
                ));
            }
            Some(format!(
                "wireguard://{}@{}:{}{}#{}",
                utf8_percent_encode(v.account.private_key.expose(), NON_ALPHANUMERIC),
                host_for_uri(&v.tunnel.host),
                v.tunnel.port,
                query(q),
                fragment
            ))
        }
        // A generated WARP node has no share-link form, and `None` is the honest answer rather than
        // a composed one: the Cloudflare endpoint in the `address` column means nothing without the
        // profile's key, and the key is deliberately not in the spec (§22.11). `y`/`Y` therefore
        // copy nothing for such a row, which is exactly what `ADR-0037` requires — a capability is
        // not drawn when it is not there (`ADR-0113`).
        // An AmneziaWG node has no share-link grammar that carries its obfuscation: the
        // `wireguard://` form would keep the keys and silently drop `Jc`/`S*`/`H*`, producing a link
        // that imports as a tunnel which never comes up. The projection that *is* lossless is the
        // `.conf` ([`neko_domain::AwgSpec::to_awg_conf`]), which is what the details window copies.
        // `mieru` has a lossless readable form for **one** server; several servers in one profile
        // are represented by one link per server upstream, and a single canonical string cannot
        // carry that without inventing a merge. `None` is the honest answer and the details pane
        // lists the servers.
        ServerSpec::Mieru(v) if v.servers.len() == 1 => {
            let server = &v.servers[0];
            let mut q = vec![
                ("profile", v.profile_name.clone()),
                ("mtu", v.mtu.map(|mtu| mtu.to_string()).unwrap_or_default()),
                (
                    "multiplexing",
                    v.multiplexing
                        .map(|value| value.level.as_str().to_owned())
                        .unwrap_or_default(),
                ),
                (
                    "handshake-mode",
                    v.handshake_mode
                        .map(|mode| mode.as_str().to_owned())
                        .unwrap_or_default(),
                ),
            ];
            q.retain(|(_, value)| !value.is_empty());
            if let Some(pattern) = &v.traffic_pattern
                && !pattern.is_empty()
            {
                q.push(("traffic-pattern", STANDARD.encode(pattern.to_proto_bytes())));
            }
            for binding in &server.port_bindings {
                let port = match binding {
                    neko_domain::MieruPortBinding::Single { port, .. } => port.to_string(),
                    neko_domain::MieruPortBinding::Range { begin, end, .. } => {
                        format!("{begin}-{end}")
                    }
                };
                q.push(("port", port));
                q.push(("protocol", binding.protocol().as_str().to_owned()));
            }
            Some(format!(
                "mierus://{}:{}@{}:{}{}#{}",
                utf8_percent_encode(&v.user.name, NON_ALPHANUMERIC),
                utf8_percent_encode(v.user.password.expose(), NON_ALPHANUMERIC),
                host_for_uri(server.host.as_str()),
                server.first_port(),
                query(q),
                fragment
            ))
        }
        ServerSpec::Awg(_) | ServerSpec::Wg(_) | ServerSpec::Masque(_) | ServerSpec::Mieru(_) => {
            None
        }
    }
}

fn host_for_uri(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}
fn query(fields: Vec<(&'static str, String)>) -> String {
    if fields.is_empty() {
        return String::new();
    }
    let encoded = fields
        .into_iter()
        .map(|(k, v)| format!("{}={}", k, utf8_percent_encode(&v, NON_ALPHANUMERIC)))
        .collect::<Vec<_>>()
        .join("&");
    format!("?{encoded}")
}
fn push_tls(out: &mut Vec<(&'static str, String)>, tls: &neko_domain::TlsOptions) {
    match tls.mode {
        TlsMode::Disabled => {}
        TlsMode::Tls => out.push(("security", "tls".into())),
        TlsMode::Reality => out.push(("security", "reality".into())),
    }
    if let Some(sni) = &tls.server_name {
        out.push(("sni", sni.clone()));
    }
    if let Some(fp) = &tls.utls_fingerprint {
        out.push(("fp", fp.clone()));
    }
    if tls.allow_insecure {
        out.push(("allowInsecure", "1".into()));
    }
    if let Some(r) = &tls.reality {
        out.push(("pbk", r.public_key.clone()));
        if let Some(sid) = &r.short_id {
            out.push(("sid", sid.clone()));
        }
    }
    if let Some(ech) = &tls.ech {
        match &ech.config_list {
            Some(value) => out.push(("ech", value.clone())),
            None => out.push(("ech", "true".into())),
        }
    }
    if tls.disable_sni {
        out.push(("disable_sni", "1".into()));
    }
}
fn push_transport(out: &mut Vec<(&'static str, String)>, transport: &Transport) {
    match transport {
        Transport::Tcp => out.push(("type", "tcp".into())),
        Transport::WebSocket { path, host } => {
            out.push(("type", "ws".into()));
            out.push(("path", path.clone()));
            if let Some(h) = host {
                out.push(("host", h.clone()));
            }
        }
        Transport::Grpc { service_name } => {
            out.push(("type", "grpc".into()));
            out.push(("serviceName", service_name.clone()));
        }
        Transport::Http { path, host } => {
            out.push(("type", "http".into()));
            if let Some(p) = path {
                out.push(("path", p.clone()));
            }
            if let Some(h) = host {
                out.push(("host", h.clone()));
            }
        }
        Transport::HttpUpgrade { path, host } => {
            out.push(("type", "httpupgrade".into()));
            out.push(("path", path.clone()));
            if let Some(h) = host {
                out.push(("host", h.clone()));
            }
        }
        Transport::Xhttp {
            path,
            host,
            mode,
            extra,
        } => {
            out.push(("type", "xhttp".into()));
            out.push(("path", path.clone()));
            if let Some(h) = host {
                out.push(("host", h.clone()));
            }
            // `auto` is the documented Xray default, so emitting it would only add noise to the
            // canonical URI. Omitting it round-trips to the same value.
            if *mode != XhttpMode::Auto {
                out.push(("mode", mode.as_str().into()));
            }
            if let Some(extra) = extra {
                out.push(("extra", extra.clone()));
            }
        }
        Transport::TcpHttpHeader { path, host } => {
            out.push(("type", "tcp".into()));
            out.push(("headerType", "http".into()));
            if let Some(p) = path {
                out.push(("path", p.clone()));
            }
            if let Some(h) = host {
                out.push(("host", h.clone()));
            }
        }
        Transport::Mkcp { header_type, seed } => {
            out.push(("type", "kcp".into()));
            if let Some(header_type) = header_type {
                out.push(("headerType", header_type.clone()));
            }
            if let Some(seed) = seed {
                out.push(("seed", seed.clone()));
            }
        }
    }
}
fn transport_fields(t: &Transport) -> (&'static str, String, String) {
    match t {
        Transport::Tcp => ("tcp", String::new(), String::new()),
        Transport::WebSocket { path, host } => {
            ("ws", path.clone(), host.clone().unwrap_or_default())
        }
        Transport::Grpc { service_name } => ("grpc", service_name.clone(), String::new()),
        Transport::Http { path, host } => (
            "http",
            path.clone().unwrap_or_default(),
            host.clone().unwrap_or_default(),
        ),
        Transport::HttpUpgrade { path, host } => (
            "httpupgrade",
            path.clone(),
            host.clone().unwrap_or_default(),
        ),
        Transport::Xhttp { path, host, .. } => {
            ("xhttp", path.clone(), host.clone().unwrap_or_default())
        }
        Transport::TcpHttpHeader { path, host } => (
            "tcp",
            path.clone().unwrap_or_default(),
            host.clone().unwrap_or_default(),
        ),
        Transport::Mkcp { .. } => ("kcp", String::new(), String::new()),
    }
}

/// `server_ports` is sing-box's `start:end`; the share-link spelling is `start-end`.
fn ports_to_link(ports: &[String]) -> String {
    ports
        .iter()
        .map(|port| {
            port.split_once(':')
                .map_or_else(|| port.clone(), |(start, end)| format!("{start}-{end}"))
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// One `zapret://` link for a strategy — the single-strategy transfer channel (handbook §14.5).
///
/// A thin, deliberately named wrapper over [`crate::zapret::codec::encode`], so that the export
/// surface reads the same way as [`canonical_uri`] does for servers: the caller's question is "what
/// do I put on the clipboard", and the answer must not depend on knowing the codec's module path.
///
/// # Errors
///
/// Returns [`neko_domain::ErrorCode::Internal`] when the spec cannot be serialized, and
/// [`neko_domain::ErrorCode::InvalidArgument`] when it is too large for a link. The handbook writes
/// this signature as returning `String`; it is fallible here because a strategy that cannot be
/// encoded must be reported, not silently truncated.
pub fn zapret_share_uri(
    spec: &neko_domain::ZapretStrategySpec,
) -> Result<String, neko_domain::PublicError> {
    crate::zapret::codec::encode(spec)
}

#[cfg(test)]
mod zapret_tests {
    use super::*;
    use crate::zapret::codec;

    #[test]
    fn the_share_link_is_the_codec_link_and_round_trips() {
        let spec = crate::zapret::test_support::spec_fixture();
        let uri = zapret_share_uri(&spec).expect("share uri");
        assert!(uri.starts_with(codec::ZAPRET_URI_PREFIX));
        assert_eq!(codec::decode(&uri).expect("decode"), spec);
    }
}
