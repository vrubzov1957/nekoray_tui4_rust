use base64::{Engine as _, engine::general_purpose::STANDARD};
use neko_domain::{ServerSpec, SocksVersion, TlsMode, Transport, XhttpMode};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::json;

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
            if let Transport::Xhttp { mode, .. } = &v.transport {
                if *mode != XhttpMode::Auto {
                    obj["mode"] = json!(mode.as_str());
                }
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
            Some(format!(
                "hysteria2://{}@{}:{}{}#{}",
                utf8_percent_encode(v.password.expose(), NON_ALPHANUMERIC),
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
        Transport::Xhttp { path, host, mode } => {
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
    }
}
