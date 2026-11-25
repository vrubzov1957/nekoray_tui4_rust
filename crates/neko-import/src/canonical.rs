use neko_domain::{ServerSpec, TlsMode, Transport};
use sha2::{Digest, Sha256};

#[must_use]
pub fn dedupe_key_v1(spec: &ServerSpec) -> String {
    let mut w = CanonicalWriter::new();
    w.field("schema", "nekotui-dedupe-v1");
    w.field(
        "protocol",
        &spec.protocol().to_string().to_ascii_lowercase(),
    );
    let ep = spec.endpoint();
    w.field("endpoint_host", &ep.host.to_ascii_lowercase());
    w.field("endpoint_port", &ep.port.to_string());
    match spec {
        ServerSpec::Vless(v) => {
            w.field("auth_identity", v.uuid.expose());
            transport(&mut w, &v.transport);
            tls(&mut w, &v.tls);
            w.field("flow", v.flow.as_deref().unwrap_or(""));
            w.field("encryption", v.encryption_layer().unwrap_or(""));
        }
        ServerSpec::Vmess(v) => {
            w.field("auth_identity", v.uuid.expose());
            transport(&mut w, &v.transport);
            tls(&mut w, &v.tls);
            w.field("alter_id", &v.alter_id.to_string());
        }
        ServerSpec::Shadowsocks(v) => {
            w.field("auth_identity", v.password.expose());
            w.field("method", &v.method.to_ascii_lowercase());
            w.field("plugin", v.plugin.as_deref().unwrap_or(""));
            w.field("plugin_opts", v.plugin_opts.as_deref().unwrap_or(""));
        }
        ServerSpec::Trojan(v) => {
            w.field("auth_identity", v.password.expose());
            transport(&mut w, &v.transport);
            tls(&mut w, &v.tls);
        }
        ServerSpec::Hysteria2(v) => {
            w.field("auth_identity", v.password.expose());
            tls(&mut w, &v.tls);
            w.field("obfs", v.obfs.as_deref().unwrap_or(""));
            w.field(
                "obfs_password",
                v.obfs_password.as_ref().map_or("", |s| s.expose()),
            );
            w.field("server_ports", &v.server_ports.join(","));
            w.field("hop_interval", v.hop_interval.as_deref().unwrap_or(""));
        }
        ServerSpec::Hysteria(v) => {
            w.field("auth_identity", v.auth.expose());
            tls(&mut w, &v.tls);
            w.field("obfs", v.obfs.as_deref().unwrap_or(""));
            w.field(
                "obfs_password",
                v.obfs_password.as_ref().map_or("", |s| s.expose()),
            );
            w.field("up_mbps", &v.up_mbps.unwrap_or(0).to_string());
            w.field("down_mbps", &v.down_mbps.unwrap_or(0).to_string());
            w.field("server_ports", &v.server_ports.join(","));
            w.field("hop_interval", v.hop_interval.as_deref().unwrap_or(""));
        }
        ServerSpec::Tuic(v) => {
            w.field("auth_identity", v.uuid.expose());
            w.field("password", v.password.expose());
            tls(&mut w, &v.tls);
            w.field(
                "congestion_control",
                v.congestion_control.as_deref().unwrap_or(""),
            );
            w.field("udp_relay_mode", v.udp_relay_mode.as_deref().unwrap_or(""));
        }
        ServerSpec::Socks(v) => {
            w.field("version", &format!("{:?}", v.version));
            w.field("username", v.username.as_ref().map_or("", |s| s.expose()));
            w.field("password", v.password.as_ref().map_or("", |s| s.expose()));
        }
        ServerSpec::Http(v) => {
            w.field("username", v.username.as_ref().map_or("", |s| s.expose()));
            w.field("password", v.password.as_ref().map_or("", |s| s.expose()));
            tls(&mut w, &v.tls);
        }
        ServerSpec::Naive(v) => {
            // The credential pair is the node's identity, and `quic` is part of what the node *is*:
            // the same host over HTTP/2 and over HTTP/3 are different servers in practice.
            w.field("username", v.username.as_ref().map_or("", |s| s.expose()));
            w.field("password", v.password.as_ref().map_or("", |s| s.expose()));
            w.field("quic", if v.quic { "1" } else { "0" });
            tls(&mut w, &v.tls);
        }
        ServerSpec::AnyTls(v) => {
            w.field("auth_identity", v.password.expose());
            tls(&mut w, &v.tls);
        }
        // A WARP node has no share-link form. What makes two of them the same node is the device
        // they carry: the protocol and the tunnel endpoint are already in the key above (`endpoint()`
        // answers the tunnel), and the device id is what distinguishes two devices pinned to the
        // same Cloudflare endpoint. An imported node has an empty device id, so its material — the
        // private key — is the discriminator instead. Secrets never enter the hash: the id is
        // public, and the key is hashed rather than written.
        ServerSpec::Wg(v) => {
            w.field("device", &v.account.device_id);
            w.field("key_digest", &digest(v.account.private_key.expose()));
            // An imported link has no device id, so the peer and its pre-shared key are what
            // distinguish two devices sharing an endpoint. Hashed, never written.
            w.field("peer_digest", &digest(&v.account.peer_public_key));
            w.field(
                "pre_shared_key_digest",
                &v.account
                    .pre_shared_key
                    .as_ref()
                    .map_or_else(String::new, |key| digest(key.expose())),
            );
        }
        // AmneziaWG is one more device behind the same `WireGuard` keys (`ADR-0209`). The
        // obfuscation parameters are deliberately **not** part of the identity: they describe how
        // the same device reaches the same peer, and a profile re-imported after the server changed
        // its `Jc` is still that node, not a second one.
        ServerSpec::Awg(v) => {
            w.field("device", &v.account.device_id);
            w.field("key_digest", &digest(v.account.private_key.expose()));
            w.field("peer_digest", &digest(&v.account.peer_public_key));
            w.field(
                "pre_shared_key_digest",
                &v.account
                    .pre_shared_key
                    .as_ref()
                    .map_or_else(String::new, |key| digest(key.expose())),
            );
        }
        // A MASQUE node is one kind (`ADR-0203`): the badge only records which engine renders the
        // tunnel, and the tunnel is still one device's key. The transport is part of the identity
        // because a re-registration may hand back the other one, so it is written once, next to the
        // key digest.
        ServerSpec::Masque(v) => {
            w.field("device", &v.account.device_id);
            w.field("key_digest", &digest(v.account.private_key.expose()));
            w.field("masque_sni", v.masque_sni.as_deref().unwrap_or_default());
        }
        // A `mieru` node is one profile: the user, every server and port binding, and the optional
        // protocol knobs are all part of what the node is. The password is hashed rather than
        // written, like every other credential in this key.
        ServerSpec::Mieru(v) => {
            w.field("auth_identity", &digest(v.user.password.expose()));
            w.field("user", &v.user.name);
            w.field("profile", &v.profile_name);
            w.field(
                "servers",
                &v.servers
                    .iter()
                    .map(|server| {
                        format!(
                            "{}|{}",
                            server.host.as_str().to_ascii_lowercase(),
                            server.ports_summary()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(";"),
            );
            w.field(
                "mtu",
                &v.mtu.map(|value| value.to_string()).unwrap_or_default(),
            );
            w.field(
                "multiplexing",
                &v.multiplexing
                    .map(|value| value.level.as_str().to_owned())
                    .unwrap_or_default(),
            );
            w.field(
                "handshake",
                &v.handshake_mode
                    .map(|value| value.as_str().to_owned())
                    .unwrap_or_default(),
            );
            w.field(
                "traffic_pattern",
                &v.traffic_pattern
                    .as_ref()
                    .map(|pattern| hex::encode(pattern.to_proto_bytes()))
                    .unwrap_or_default(),
            );
        }
    }
    hex::encode(Sha256::digest(w.buf))
}

/// A SHA-256 over one field, for a discriminator that must not appear in the clear.
fn digest(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

fn transport(w: &mut CanonicalWriter, value: &Transport) {
    match value {
        Transport::Tcp => w.field("transport", "tcp"),
        Transport::WebSocket { path, host } => {
            w.field("transport", "ws");
            w.field("path", path);
            w.field("host", host.as_deref().unwrap_or(""));
        }
        Transport::Grpc { service_name } => {
            w.field("transport", "grpc");
            w.field("service_name", service_name);
        }
        Transport::Http { path, host } => {
            w.field("transport", "http");
            w.field("path", path.as_deref().unwrap_or(""));
            w.field("host", host.as_deref().unwrap_or(""));
        }
        Transport::HttpUpgrade { path, host } => {
            w.field("transport", "httpupgrade");
            w.field("path", path);
            w.field("host", host.as_deref().unwrap_or(""));
        }
        Transport::Xhttp {
            path,
            host,
            mode,
            extra,
        } => {
            w.field("transport", "xhttp");
            w.field("path", path);
            w.field("host", host.as_deref().unwrap_or(""));
            w.field("mode", mode.as_str());
            w.field("extra", extra.as_deref().unwrap_or(""));
        }
        Transport::TcpHttpHeader { path, host } => {
            w.field("transport", "tcp-http-header");
            w.field("path", path.as_deref().unwrap_or(""));
            w.field("host", host.as_deref().unwrap_or(""));
        }
        Transport::Mkcp { header_type, seed } => {
            w.field("transport", "mkcp");
            w.field("header_type", header_type.as_deref().unwrap_or(""));
            w.field("seed", seed.as_deref().unwrap_or(""));
        }
    }
}

fn tls(w: &mut CanonicalWriter, value: &neko_domain::TlsOptions) {
    let mode = match value.mode {
        TlsMode::Disabled => "disabled",
        TlsMode::Tls => "tls",
        TlsMode::Reality => "reality",
    };
    w.field("tls_mode", mode);
    w.field("server_name", value.server_name.as_deref().unwrap_or(""));
    w.field(
        "allow_insecure",
        if value.allow_insecure { "1" } else { "0" },
    );
    if let Some(reality) = &value.reality {
        w.field("reality_public_key", &reality.public_key);
        w.field(
            "reality_short_id",
            reality.short_id.as_deref().unwrap_or(""),
        );
    }
    if let Some(ech) = &value.ech {
        w.field(
            "ech",
            ech.config_list
                .as_deref()
                .map_or_else(|| "enabled".to_owned(), digest)
                .as_str(),
        );
    }
    w.field("disable_sni", if value.disable_sni { "1" } else { "0" });
}

struct CanonicalWriter {
    buf: Vec<u8>,
}
impl CanonicalWriter {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(256),
        }
    }
    fn field(&mut self, key: &str, value: &str) {
        self.buf.extend_from_slice(key.as_bytes());
        self.buf.push(0);
        self.buf
            .extend_from_slice(value.len().to_string().as_bytes());
        self.buf.push(b':');
        self.buf.extend_from_slice(value.as_bytes());
        self.buf.push(0);
    }
}
