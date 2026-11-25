use crate::warp::SidecarLaunch;
use neko_domain::{
    ChainHop, Endpoint, ErrorCode, PublicError, ServerSpec, SidecarEngineKind, SocksSpec,
    SocksVersion, TlsMode, TlsOptions, Transport,
};
use neko_platform::AppConfig;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

const READY_TIMEOUT: Duration = Duration::from_secs(3);
const CHECK_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone)]
pub struct XrayInfo {
    pub path: PathBuf,
    pub version: String,
}

#[derive(Debug, Clone)]
pub struct XrayResolver {
    pub install_root: PathBuf,
    pub release_mode: bool,
}

impl XrayResolver {
    pub fn resolve_optional(&self, cfg: &AppConfig) -> Result<Option<XrayInfo>, PublicError> {
        let candidate = if let Some(path) =
            cfg.xray_path.as_deref().filter(|v| !v.trim().is_empty())
        {
            Some(PathBuf::from(path))
        } else {
            let bundled =
                self.install_root
                    .join("bin")
                    .join(if cfg!(windows) { "xray.exe" } else { "xray" });
            if bundled.exists() {
                Some(bundled)
            } else if !self.release_mode {
                std::env::var_os("NEKOTUI_XRAY").map(PathBuf::from)
            } else {
                None
            }
        };
        let Some(candidate) = candidate else {
            return Ok(None);
        };
        let absolute = std::fs::canonicalize(&candidate).map_err(|error| {
            PublicError::new(ErrorCode::NotFound, "Xray binary cannot be resolved")
                .detail(format!("{}: {error}", candidate.display()))
        })?;
        inspect(&absolute).map(Some)
    }
}

fn inspect(path: &Path) -> Result<XrayInfo, PublicError> {
    let mut command = std::process::Command::new(path);
    command.arg("version");
    // Probing `Xray version` must not flash a console window on Windows; see `neko_platform::process`.
    neko_platform::process::no_console_window(&mut command);
    let output = command.output().map_err(|error| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "failed to execute Xray version",
        )
        .detail(error.to_string())
    })?;
    if !output.status.success() {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "Xray version command failed",
        ));
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let version = text.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let first = fields.next()?;
        if !first.eq_ignore_ascii_case("xray") {
            return None;
        }
        Some(fields.next()?.trim_start_matches('v').to_owned())
    });
    let Some(version) = version else {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "cannot parse Xray version output",
        ));
    };
    Ok(XrayInfo {
        path: path.to_path_buf(),
        version,
    })
}

#[derive(Debug)]
pub(crate) struct RunningXray {
    child: Child,
    config_path: PathBuf,
    socks_port: u16,
    semantic_hash: String,
    log_task: Option<JoinHandle<()>>,
}

impl RunningXray {
    /// Start Xray for `spec`, optionally with a chain hop on its own dial.
    ///
    /// `hop` is `Some` only where a node is measured **through** a chain (`CD-04`): the Primary's
    /// path passes `None`, because a Primary that is itself chained would dial its own `chain-in`.
    pub(crate) async fn start(
        info: &XrayInfo,
        runtime_dir: &Path,
        spec: &ServerSpec,
        cancellation: CancellationToken,
        hop: Option<&ChainHop>,
    ) -> Result<Self, PublicError> {
        if cancellation.is_cancelled() {
            return Err(PublicError::new(
                ErrorCode::Cancelled,
                "Xray startup cancelled",
            ));
        }
        std::fs::create_dir_all(runtime_dir).map_err(io_error)?;
        neko_platform::fs_private::set_private_dir(runtime_dir, "the Xray runtime directory")?;
        let reservation = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
            .map_err(io_error)?;
        let socks_port = reservation.local_addr().map_err(io_error)?.port();
        let semantic_hash = semantic_hash(spec, hop)?;
        let config = generate_config(spec, socks_port, hop)?;
        let config_path =
            runtime_dir.join(format!("xray-{}-{socks_port}.json", std::process::id()));
        let bytes = serde_json::to_vec_pretty(&config).map_err(|error| {
            PublicError::new(ErrorCode::Internal, "failed to serialize Xray config")
                .detail(error.to_string())
        })?;
        neko_platform::fs_private::write_private(&config_path, &bytes, "the Xray config")?;
        if let Err(error) = validate_config(&info.path, &config_path).await {
            let _ = std::fs::remove_file(&config_path);
            return Err(error);
        }
        drop(reservation);

        let mut command = Command::new(&info.path);
        // A sidecar's dialling is decided by the config we wrote, never by the environment the
        // product happens to have been started from (iteration 52, `ADR-0143`).
        crate::engine_env::without_proxy_environment(&mut command);
        command
            .args(["run", "-config"])
            .arg(&config_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Xray is a console application too; the TUI has no console to pass down, so the loader would
        // give it a visible empty one (see `neko_platform::process`). The async command type re-exports
        // `CommandExt`, so no import is needed here.
        #[cfg(windows)]
        command.creation_flags(neko_platform::process::console_hiding_flags());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_file(&config_path);
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "failed to start Xray sidecar",
                )
                .detail(error.to_string()));
            }
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let log_task = Some(tokio::spawn(async move {
            let stdout_loop = async move {
                if let Some(stream) = stdout {
                    let mut lines = BufReader::new(stream).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        tracing::info!(target: "xray", stream = "stdout", message = %redact(&line));
                    }
                }
            };
            let stderr_loop = async move {
                if let Some(stream) = stderr {
                    let mut lines = BufReader::new(stream).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        tracing::info!(target: "xray", stream = "stderr", message = %redact(&line));
                    }
                }
            };
            tokio::join!(stdout_loop, stderr_loop);
        }));

        let mut running = Self {
            child,
            config_path,
            socks_port,
            semantic_hash,
            log_task,
        };
        if let Err(error) = running.wait_ready(cancellation).await {
            let _ = running.stop().await;
            return Err(error);
        }
        Ok(running)
    }

    #[must_use]
    pub(crate) fn socks_port(&self) -> u16 {
        self.socks_port
    }

    pub(crate) fn matches(&self, spec: &ServerSpec, hop: Option<&ChainHop>) -> bool {
        semantic_hash(spec, hop).is_ok_and(|value| value == self.semantic_hash)
    }

    pub(crate) fn poll_exit(&mut self) -> Result<Option<String>, PublicError> {
        let status = self.child.try_wait().map_err(io_error)?;
        if status.is_some() {
            self.finish();
        }
        Ok(status.map(|value| value.to_string()))
    }

    pub(crate) async fn stop(mut self) -> Result<(), PublicError> {
        if self.child.try_wait().map_err(io_error)?.is_none() {
            #[cfg(unix)]
            {
                if let Some(pid) = self.child.id() {
                    // Null stdio: this runs on the stop path, which a `z`/`shift+enter` keystroke
                    // reaches, and `/bin/kill` has nothing to say that the exit status does not.
                    let _ = Command::new("/bin/kill")
                        .args(["-TERM", &pid.to_string()])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .await;
                    if tokio::time::timeout(Duration::from_secs(3), self.child.wait())
                        .await
                        .is_err()
                    {
                        let _ = self.child.start_kill();
                        let _ =
                            tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
                    }
                } else {
                    let _ = self.child.start_kill();
                    let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
                }
            }
            #[cfg(not(unix))]
            {
                let _ = self.child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
            }
        }
        self.finish();
        Ok(())
    }

    fn finish(&mut self) {
        if let Some(task) = self.log_task.take() {
            task.abort();
        }
        let _ = std::fs::remove_file(&self.config_path);
    }

    async fn wait_ready(&mut self, cancellation: CancellationToken) -> Result<(), PublicError> {
        let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.socks_port);
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        loop {
            if cancellation.is_cancelled() {
                return Err(PublicError::new(
                    ErrorCode::Cancelled,
                    "Xray startup cancelled",
                ));
            }
            if TcpStream::connect(address).await.is_ok() {
                return Ok(());
            }
            if let Some(status) = self.child.try_wait().map_err(io_error)? {
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    format!("Xray sidecar exited during startup: {status}"),
                ));
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(PublicError::new(
                    ErrorCode::Timeout,
                    format!("Xray sidecar did not bind 127.0.0.1:{}", self.socks_port),
                ));
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
}

#[must_use]
pub fn synthetic_socks_spec(spec: &ServerSpec, port: u16) -> ServerSpec {
    ServerSpec::Socks(SocksSpec {
        endpoint: Endpoint {
            host: "127.0.0.1".to_owned(),
            port,
        },
        version: SocksVersion::V5,
        username: None,
        password: None,
        source: spec.source().clone(),
    })
}

async fn validate_config(binary: &Path, config_path: &Path) -> Result<(), PublicError> {
    // The validation run and the serving run must see the same environment, or the check is not
    // evidence about the process that will serve (iteration 52, `ADR-0143`).
    let mut probe = Command::new(binary);
    crate::engine_env::without_proxy_environment(&mut probe);
    // The validation run is the same console child the serving run would be (see the spawn site
    // above), and the daemon may be the windowless service binary — without the flag the loader
    // hands it a visible window (ADR-0162).
    #[cfg(windows)]
    probe.creation_flags(neko_platform::process::console_hiding_flags());
    let output = tokio::time::timeout(
        CHECK_TIMEOUT,
        probe
            .args(["run", "-test", "-config"])
            .arg(config_path)
            .output(),
    )
    .await
    .map_err(|_| PublicError::new(ErrorCode::Timeout, "Xray config validation timed out"))?
    .map_err(|error| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "failed to validate Xray config",
        )
        .detail(error.to_string())
    })?;
    if output.status.success() {
        return Ok(());
    }
    let detail = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Err(PublicError::new(
        ErrorCode::UnsupportedProtocol,
        "server cannot be represented safely by the Xray sidecar",
    )
    .detail(redact(detail.trim())))
}

// The sidecar's hop tag is the plan's (`ADR-0210`): one spelling for the Primary's `dialerProxy` and
// the AUX sidecar's, so the two cannot drift into different names for the same outbound.
use crate::chain::CHAIN_HOP_TAG;

fn generate_config(
    spec: &ServerSpec,
    socks_port: u16,
    hop: Option<&ChainHop>,
) -> Result<Value, PublicError> {
    let mut outbound = outbound(spec)?;
    let mut outbounds = vec![outbound.clone()];
    if let Some(hop) = hop {
        // Xray's own chaining: the outbound dials its **transport** through another outbound. It is
        // the same mechanism the Primary's WARP rows already use (`ADR-0203`), and it is measured for
        // XHTTP as well as for VLESS/REALITY (`ADR-0210` H1).
        //
        // The hop is `chain_hop_xray`, not a hand-written object: Xray names SOCKS credentials
        // `servers[].users[]`, and a second spelling here is how the Primary's `chain-in` came to
        // reject every chained Xray AUX with an unauthenticated handshake. One builder for both
        // engines means the two cannot disagree about the shape `chain-in` expects.
        outbound["streamSettings"]["sockopt"]["dialerProxy"] = json!(CHAIN_HOP_TAG);
        outbounds[0] = outbound;
        outbounds.push(crate::chain::chain_hop_xray(
            hop.port,
            hop.password.expose(),
        ));
    }
    Ok(json!({
        "log": {"loglevel": "warning"},
        "inbounds": [{
            "listen": "127.0.0.1",
            "port": socks_port,
            "protocol": "socks",
            "tag": "nekotui-in",
            "settings": {"auth": "noauth", "udp": true, "ip": "127.0.0.1"}
        }],
        "outbounds": outbounds,
        "routing": {"rules": [{"type": "field", "inboundTag": ["nekotui-in"], "outboundTag": "proxy"}]}
    }))
}

/// Render an ordinary node as a **sidecar** the plan dials on loopback (`ADR-0210`).
///
/// This is the same config the Primary path builds — [`generate_config`] — plus exactly one thing: a
/// chain hop. Keeping it one function is what makes an AUX Xray node and a Primary Xray node
/// impossible to render differently by accident; the only difference chain mode asks for is where the
/// server connection is dialled.
///
/// `config_path` is written into the argv rather than into the JSON: the engine takes `-config`, and
/// the caller owns the path because it owns the per-node directory.
///
/// # Errors
///
/// [`crate::xray::outbound`]'s refusal for a node Xray cannot represent losslessly.
pub(crate) fn sidecar_config(
    spec: &ServerSpec,
    port: u16,
    config_path: &std::path::Path,
    hop: Option<&ChainHop>,
) -> Result<SidecarLaunch, PublicError> {
    let config = generate_config(spec, port, hop)?;
    let config_json = serde_json::to_string_pretty(&config).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "cannot serialise the Xray sidecar config",
        )
        .detail(error.to_string())
    })?;
    let endpoint = spec.endpoint();
    Ok(SidecarLaunch {
        config_json,
        argv: vec![
            "run".to_owned(),
            "-config".to_owned(),
            config_path.display().to_string(),
        ],
        label: format!("xray:{}:{}", endpoint.host, endpoint.port),
        env: Vec::new(),
        capture_stdout: false,
        engine: SidecarEngineKind::Xray,
    })
}

fn outbound(spec: &ServerSpec) -> Result<Value, PublicError> {
    let endpoint = spec.endpoint();
    let (protocol, settings, stream) = match spec {
        ServerSpec::Vless(value) => {
            let flow = value.flow.as_deref().unwrap_or("").trim();
            if !matches!(flow, "" | "xtls-rprx-vision" | "xtls-rprx-vision-udp443") {
                return Err(unsupported(format!("unsupported Xray VLESS flow: {flow}")));
            }
            let mut settings = json!({
                "address": endpoint.host.as_str(),
                "port": endpoint.port,
                "id": value.uuid.expose(),
                "encryption": value.encryption_layer().unwrap_or("none")
            });
            if !flow.is_empty() {
                settings["flow"] = json!(flow);
            }
            (
                "vless",
                settings,
                stream_settings(&value.transport, &value.tls, None)?,
            )
        }
        ServerSpec::Vmess(value) => (
            "vmess",
            json!({
                "address": endpoint.host.as_str(),
                "port": endpoint.port,
                "id": value.uuid.expose(),
                "security": value.security.as_deref().unwrap_or("auto")
            }),
            stream_settings(&value.transport, &value.tls, None)?,
        ),
        ServerSpec::Trojan(value) => (
            "trojan",
            json!({
                "address": endpoint.host.as_str(),
                "port": endpoint.port,
                "password": value.password.expose()
            }),
            stream_settings(&value.transport, &value.tls, None)?,
        ),
        ServerSpec::Shadowsocks(value) => {
            if value
                .plugin
                .as_deref()
                .is_some_and(|v| !v.trim().is_empty())
            {
                return Err(unsupported(
                    "Shadowsocks plugin cannot be represented losslessly by the Xray sidecar",
                ));
            }
            (
                "shadowsocks",
                json!({
                    "address": endpoint.host.as_str(),
                    "port": endpoint.port,
                    "method": value.method.as_str(),
                    "password": value.password.expose()
                }),
                json!({"method": "raw", "security": "none", "rawSettings": {}}),
            )
        }
        ServerSpec::Hysteria2(value) => {
            if value.obfs.as_deref().is_some_and(|v| !v.trim().is_empty())
                || value.obfs_password.is_some()
                || value.up_mbps.is_some()
                || value.down_mbps.is_some()
                || value.tls.certificate_pin_sha256.is_some()
            {
                return Err(unsupported(
                    "Hysteria2 obfs/bandwidth/pin fields are not yet losslessly rendered by Xray",
                ));
            }
            (
                "hysteria",
                json!({"address": endpoint.host.as_str(), "port": endpoint.port, "version": 2}),
                stream_settings(&Transport::Tcp, &value.tls, Some(value.password.expose()))?,
            )
        }
        ServerSpec::Tuic(_)
        | ServerSpec::Socks(_)
        | ServerSpec::Naive(_)
        | ServerSpec::AnyTls(_)
        | ServerSpec::Hysteria(_)
        | ServerSpec::Http(_) => {
            return Err(unsupported(format!(
                "protocol {} is not enabled for the Xray sidecar",
                spec.protocol()
            )));
        }
        // A sidecar node is never rendered by this *plan* builder: the plan's outbound is an
        // ordinary SOCKS dial to the sidecar and the sidecar — `xray` itself for both WARP
        // transports since `ADR-0203`, `sing-box-lx` for AmneziaWG since `ADR-0209` — is launched by
        // the sidecar subsystem, not by the plan (`ADR-0113`). The arm exists because the match is
        // total, and it refuses rather than emits a config that would dial Cloudflare from this
        // process.
        ServerSpec::Wg(_) | ServerSpec::Awg(_) | ServerSpec::Masque(_) | ServerSpec::Mieru(_) => {
            return Err(unsupported(format!(
                "protocol {} is built by its own sidecar, not by the Xray plan",
                spec.protocol()
            )));
        }
    };
    Ok(json!({
        "protocol": protocol,
        "settings": settings,
        "streamSettings": stream,
        "tag": "proxy"
    }))
}

fn stream_settings(
    transport: &Transport,
    tls: &TlsOptions,
    hysteria_auth: Option<&str>,
) -> Result<Value, PublicError> {
    if tls.certificate_pin_sha256.is_some() {
        return Err(unsupported(
            "certificate pinning is not yet rendered by the Xray sidecar",
        ));
    }
    let (method, settings_key, settings) = if let Some(auth) = hysteria_auth {
        (
            "hysteria",
            "hysteriaSettings",
            json!({"version": 2, "auth": auth}),
        )
    } else {
        match transport {
            Transport::Tcp => ("raw", "rawSettings", json!({})),
            Transport::WebSocket { path, host } => {
                let mut settings = json!({});
                if !path.is_empty() {
                    settings["path"] = json!(path);
                }
                if let Some(host) = host.as_deref().filter(|v| !v.is_empty()) {
                    settings["host"] = json!(host);
                }
                ("websocket", "wsSettings", settings)
            }
            Transport::Grpc { service_name } => {
                let mut settings = json!({});
                if !service_name.is_empty() {
                    settings["serviceName"] = json!(service_name);
                }
                ("grpc", "grpcSettings", settings)
            }
            Transport::HttpUpgrade { path, host } => {
                let mut settings = json!({});
                if !path.is_empty() {
                    settings["path"] = json!(path);
                }
                if let Some(host) = host.as_deref().filter(|v| !v.is_empty()) {
                    settings["host"] = json!(host);
                }
                ("httpupgrade", "httpupgradeSettings", settings)
            }
            // XHTTP (formerly `splithttp`) is a native Project X transport. The canonical model only
            // preserves host/path/mode, which are exactly the four fields a share link carries, so
            // nothing here is guessed.
            Transport::Xhttp {
                path, host, mode, ..
            } => {
                let mut settings = json!({});
                if !path.is_empty() {
                    settings["path"] = json!(path);
                }
                if let Some(host) = host.as_deref().filter(|v| !v.is_empty()) {
                    settings["host"] = json!(host);
                }
                settings["mode"] = json!(mode.as_str());
                ("xhttp", "xhttpSettings", settings)
            }
            Transport::Http { .. } => {
                return Err(unsupported(
                    "legacy HTTP/H2 transport cannot be losslessly mapped to current Xray",
                ));
            }
            Transport::TcpHttpHeader { path, host } => {
                // Xray's camouflage over raw TCP: the first bytes are an HTTP request, and the
                // connection is still `raw`. This is not the `http`/H2 transport.
                let mut request = json!({});
                if let Some(path) = path.as_deref().filter(|value| !value.is_empty()) {
                    request["path"] = json!([path]);
                }
                if let Some(host) = host.as_deref().filter(|value| !value.is_empty()) {
                    request["headers"] = json!({"Host": [host]});
                }
                let mut settings = json!({});
                let mut header = json!({"type": "http"});
                if !request.as_object().is_some_and(serde_json::Map::is_empty) {
                    header["request"] = request;
                }
                settings["header"] = header;
                ("raw", "rawSettings", settings)
            }
            Transport::Mkcp { header_type, seed } => {
                let mut settings = json!({});
                let header = header_type.as_deref().unwrap_or("none");
                settings["header"] = json!({"type": header});
                if let Some(seed) = seed.as_deref().filter(|value| !value.is_empty()) {
                    settings["seed"] = json!(seed);
                }
                ("kcp", "kcpSettings", settings)
            }
        }
    };
    let mut stream = json!({"method": method, "security": "none"});
    stream[settings_key] = settings;
    match tls.mode {
        TlsMode::Disabled => {}
        TlsMode::Tls => {
            // Xray 26 **removed** `allowInsecure` and refuses to start when it is `true`
            // (`infra/conf/transport_security.go:361` → `PrintRemovedFeatureError`). Measured on the
            // pinned 26.3.27: `xray run -test` answers `The feature "allowInsecure" has been removed
            // and migrated to "pinnedPeerCertSha256"`. Both replacements the engine names need
            // **more** trust information than a skip does, so "do not verify this certificate" has
            // no expression here at all — and a config that carries the key anyway is one the engine
            // rejects at start. The refusal replaces that silent start failure; it is the same class
            // of answer `normalize.rs` gives a Hysteria2 pin beside `allow_insecure`, and the same
            // class `outbound` gives a legacy HTTP transport.
            if tls.allow_insecure {
                return Err(unsupported(
                    "TLS certificate verification cannot be disabled on the pinned Xray",
                )
                .detail(
                    "`allowInsecure` was removed in Xray 26 and has no equivalent: its replacements \
                     (`pinnedPeerCertSha256`, `verifyPeerCertByName`) pin the certificate rather \
                     than skip it. Give the node a certificate pin, or use a node whose certificate \
                     verifies",
                ));
            }
            stream["security"] = json!("tls");
            // No `allowInsecure` key at all — not even `false`. It is a removed key, and the engine
            // is the authority on that; the only spelling that is certainly accepted is its absence.
            let mut options = json!({});
            append_tls_fields(&mut options, tls);
            if let Some(ech) = &tls.ech {
                if let Some(list) = &ech.config_list {
                    options["echConfigList"] = json!(list);
                }
            }
            stream["tlsSettings"] = options;
        }
        TlsMode::Reality => {
            let reality = tls
                .reality
                .as_ref()
                .ok_or_else(|| unsupported("REALITY mode is missing the required public key"))?;
            stream["security"] = json!("reality");
            let mut options = json!({
                "password": reality.public_key.as_str(),
                "fingerprint": tls.utls_fingerprint.as_deref().unwrap_or("chrome")
            });
            if let Some(sni) = tls.server_name.as_deref().filter(|v| !v.is_empty()) {
                options["serverName"] = json!(sni);
            }
            if let Some(short_id) = reality.short_id.as_deref().filter(|v| !v.is_empty()) {
                options["shortId"] = json!(short_id);
            }
            stream["realitySettings"] = options;
        }
    }
    Ok(stream)
}

fn append_tls_fields(options: &mut Value, tls: &TlsOptions) {
    if let Some(sni) = tls.server_name.as_deref().filter(|v| !v.is_empty()) {
        options["serverName"] = json!(sni);
    }
    if let Some(fp) = tls.utls_fingerprint.as_deref().filter(|v| !v.is_empty()) {
        options["fingerprint"] = json!(fp);
    }
    if !tls.alpn.is_empty() {
        options["alpn"] = json!(&tls.alpn);
    }
}

/// The identity of a generated config: the spec **and** the hop.
///
/// The hop is part of it because two configs that differ only in which `chain-in` they dial are two
/// different processes; reusing one for the other would leave an AUX measuring through a listener the
/// Primary no longer holds (`CD-24`).
fn semantic_hash(spec: &ServerSpec, hop: Option<&ChainHop>) -> Result<String, PublicError> {
    let bytes = serde_json::to_vec(&(spec, hop.map(|hop| (hop.port, hop.password.expose()))))
        .map_err(|error| {
            PublicError::new(
                ErrorCode::Internal,
                "failed to hash Xray server specification",
            )
            .detail(error.to_string())
        })?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

fn unsupported(message: impl Into<String>) -> PublicError {
    PublicError::new(ErrorCode::UnsupportedProtocol, message)
}

fn io_error(error: std::io::Error) -> PublicError {
    PublicError::new(
        ErrorCode::IoError,
        "Xray filesystem/process operation failed",
    )
    .detail(error.to_string())
}

fn redact(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if ["password", "authorization", "uuid", "private_key", "token"]
        .iter()
        .any(|needle| lower.contains(needle))
    {
        "<redacted Xray output>".to_owned()
    } else {
        value.chars().take(4096).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{
        EchConfig, ImportFormat, SecretString, SourceKind, SourceMeta, TlsOptions, VlessSpec,
    };

    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::Uri,
        }
    }

    #[test]
    fn xray_vless_config_uses_loopback_socks_sidecar() {
        let spec = ServerSpec::Vless(VlessSpec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
            flow: Some("xtls-rprx-vision-udp443".into()),
            encryption: None,
            transport: Transport::Tcp,
            tls: TlsOptions::default(),
            packet_encoding: None,
            source: source(),
        });
        let config = generate_config(&spec, 10809, None).unwrap();
        assert_eq!(config["inbounds"][0]["listen"], "127.0.0.1");
        assert_eq!(config["inbounds"][0]["port"], 10809);
        assert_eq!(config["outbounds"][0]["protocol"], "vless");
        assert_eq!(
            config["outbounds"][0]["settings"]["flow"],
            "xtls-rprx-vision-udp443"
        );
    }

    /// A TLS VLESS node, with the two knobs that decide the TLS block.
    fn tls_vless(allow_insecure: bool) -> ServerSpec {
        ServerSpec::Vless(VlessSpec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
            flow: None,
            encryption: None,
            transport: Transport::Tcp,
            tls: TlsOptions {
                mode: TlsMode::Tls,
                server_name: Some("example.com".into()),
                alpn: vec!["h2".into(), "http/1.1".into()],
                allow_insecure,
                ..TlsOptions::default()
            },
            packet_encoding: None,
            source: source(),
        })
    }

    /// The key Xray 26 removed must never be written — **not even as `false`**. Measured on the
    /// pinned 26.3.27: `allowInsecure: true` fails `xray run -test` with
    /// `The feature "allowInsecure" has been removed and migrated to "pinnedPeerCertSha256"`, while
    /// the key's absence is accepted. A `false` is tolerated today, but it is still a removed key,
    /// and the engine is the authority on which spellings it will take.
    #[test]
    fn an_xray_tls_block_never_carries_the_removed_allow_insecure_key() {
        let config =
            generate_config(&tls_vless(false), 10809, None).expect("a verifiable node renders");
        let settings = &config["outbounds"][0]["streamSettings"];
        assert_eq!(settings["security"], "tls");
        let tls = &settings["tlsSettings"];
        assert!(
            tls.get("allowInsecure").is_none(),
            "a removed key must not be written: {tls}"
        );
        // The keys that *are* still Xray's are unaffected by the removal.
        assert_eq!(tls["serverName"], "example.com");
        assert_eq!(tls["alpn"], json!(["h2", "http/1.1"]));
    }

    /// A chained Xray sidecar must name its hop credentials the way Xray does — `servers[].users[]`.
    ///
    /// This is the regression that made every `vlessx`/`trojanx` chain test fail in 0–1 ms: the hop
    /// was written as `settings.auth.{user,pass}`, which Xray ignores, so its SOCKS client reached
    /// the Primary's `chain-in` unauthenticated and the handshake was rejected before `test_server`
    /// ran. The assertion is on the shape rather than on a rendered string, so a second spelling
    /// cannot creep back in unnoticed.
    #[test]
    fn a_chained_xray_sidecar_names_its_hop_credentials_as_servers_users() {
        let hop = ChainHop {
            port: 7799,
            password: SecretString::new("session-secret"),
            epoch: 1,
        };
        let config = generate_config(&tls_vless(false), 10809, Some(&hop))
            .expect("a chained TLS node renders");
        // The proxy outbound dials through the hop tag, and the hop is the second outbound.
        assert_eq!(
            config["outbounds"][0]["streamSettings"]["sockopt"]["dialerProxy"],
            json!(CHAIN_HOP_TAG)
        );
        let hop_outbound = &config["outbounds"][1];
        assert_eq!(hop_outbound["protocol"], "socks");
        let server = &hop_outbound["settings"]["servers"][0];
        assert_eq!(server["address"], "127.0.0.1");
        assert_eq!(server["port"], 7799);
        assert_eq!(server["users"][0]["user"], neko_domain::CHAIN_USER);
        assert_eq!(server["users"][0]["pass"], "session-secret");
        // The ignored spelling must be absent: an `auth` object here is an unauthenticated hop.
        assert!(
            hop_outbound["settings"].get("auth").is_none(),
            "Xray does not read `settings.auth`: {hop_outbound}"
        );
    }

    #[test]
    fn vless_encryption_is_rendered_even_without_tls() {
        let spec = ServerSpec::Vless(VlessSpec {
            endpoint: Endpoint {
                host: "enc.example".into(),
                port: 443,
            },
            uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
            flow: None,
            encryption: Some("mlkem768x25519plus.random.0rtt.AAAA".into()),
            transport: Transport::Tcp,
            tls: TlsOptions::default(),
            packet_encoding: None,
            source: source(),
        });
        let config = generate_config(&spec, 10809, None).expect("Xray 26 accepts a VLESS layer");
        let outbound = &config["outbounds"][0];
        assert_eq!(
            outbound["settings"]["encryption"],
            "mlkem768x25519plus.random.0rtt.AAAA"
        );
        // The layer is the node's security; `security=none` is allowed beside it.
        assert_eq!(outbound["streamSettings"]["security"], "none");
    }

    #[test]
    fn ech_is_the_base64_list_xray_reads() {
        let mut spec = tls_vless(false);
        let ServerSpec::Vless(v) = &mut spec else {
            unreachable!()
        };
        v.tls.ech = Some(EchConfig {
            config_list: Some("AHn+DQB1AA==".into()),
        });
        let config = generate_config(&spec, 10809, None).expect("Xray accepts echConfigList");
        assert_eq!(
            config["outbounds"][0]["streamSettings"]["tlsSettings"]["echConfigList"],
            "AHn+DQB1AA=="
        );
    }

    #[test]
    fn a_tcp_http_header_is_raw_tcp_with_an_http_header_not_h2() {
        let mut spec = tls_vless(false);
        let ServerSpec::Vless(v) = &mut spec else {
            unreachable!()
        };
        v.transport = Transport::TcpHttpHeader {
            path: Some("/probe".into()),
            host: Some("cdn.example".into()),
        };
        let config = generate_config(&spec, 10809, None).expect("Xray renders the camouflage");
        let stream = &config["outbounds"][0]["streamSettings"];
        assert_eq!(stream["method"], "raw");
        assert_eq!(stream["rawSettings"]["header"]["type"], "http");
        assert_eq!(
            stream["rawSettings"]["header"]["request"]["path"],
            json!(["/probe"])
        );
        assert_eq!(
            stream["rawSettings"]["header"]["request"]["headers"]["Host"],
            json!(["cdn.example"])
        );
        // The distinct H2 transport must not appear: this node is a raw TCP stream.
        assert!(
            stream.get("network").is_none(),
            "the http transport is a different wire protocol: {stream}"
        );
    }

    #[test]
    fn mkcp_renders_the_header_type_and_seed() {
        let mut spec = tls_vless(false);
        let ServerSpec::Vless(v) = &mut spec else {
            unreachable!()
        };
        v.transport = Transport::Mkcp {
            header_type: Some("srtp".into()),
            seed: Some("seed".into()),
        };
        let config = generate_config(&spec, 10809, None).expect("Xray renders mKCP");
        let stream = &config["outbounds"][0]["streamSettings"];
        assert_eq!(stream["method"], "kcp");
        assert_eq!(stream["kcpSettings"]["header"]["type"], "srtp");
        assert_eq!(stream["kcpSettings"]["seed"], "seed");
    }

    /// `allowInsecure` has no Xray equivalent, so the node is refused **by name** rather than handed
    /// to the engine as a config it will reject at start. The message must carry both the removed
    /// key and the replacement the engine itself names (`ADR-0094`: a refusal whose reason is not in
    /// the text is the defect).
    #[test]
    fn an_insecure_xray_node_is_refused_with_the_removed_key_and_the_replacement() {
        let error = generate_config(&tls_vless(true), 10809, None)
            .expect_err("Xray 26 cannot disable certificate verification");
        assert_eq!(error.code, ErrorCode::UnsupportedProtocol);
        let text = format!("{} {}", error.message, error.detail.unwrap_or_default());
        assert!(text.contains("allowInsecure"), "{text}");
        assert!(text.contains("pinnedPeerCertSha256"), "{text}");
    }
}
