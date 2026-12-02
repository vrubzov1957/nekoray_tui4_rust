use crate::{
    sidecar::{
        SidecarInfo,
        process::{RunningSidecar, SidecarRuntimePaths},
    },
    singbox::{SingBoxInfo, compiler::compile_test_config, validate_config, validator::redact},
    xray::{RunningXray, XrayInfo, synthetic_socks_spec},
};
use futures_util::StreamExt;
use neko_domain::{ChainHop, ChainRoute, ErrorCode, PublicError, RequiredBackend, ServerSpec};
use reqwest::{Body, Client, Proxy};
use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    net::TcpStream,
    process::{Child, Command},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

const LATENCY_TIMEOUT: Duration = Duration::from_secs(8);
const RELAXED_LATENCY_TIMEOUT: Duration = Duration::from_secs(3);
const SPEED_TIMEOUT: Duration = Duration::from_secs(12);
const RELAXED_SPEED_TIMEOUT: Duration = Duration::from_secs(8);
const GEOIP_PROVIDER_TIMEOUT: Duration = Duration::from_secs(2);
const GEOIP_OVERALL_BUDGET: Duration = Duration::from_secs(3);
const GEOIP_PROVIDERS: [&str; 4] = ["cloudflare-trace", "ip-api", "ipapi.co", "ipwho.is"];
const GEOIP_POST_SPEED_GRACE: Duration = Duration::from_millis(500);
const SPEED_LATENCY_BUDGET: Duration = Duration::from_secs(3);
const READY_TIMEOUT: Duration = Duration::from_secs(2);
const SPEED_WARMUP_BYTES: u64 = 256 * 1024;
const SPEED_MIN_MEASURED_BYTES: u64 = 512 * 1024;
const SPEED_TAIL_BYTES: u64 = 2 * 1024 * 1024;
const SPEED_UPLOAD_BYTES: usize = 8 * 1024 * 1024;
const SPEED_UPLOAD_CHUNK_BYTES: usize = 64 * 1024;
const PROCESS_ATTEMPTS: usize = 3;
const PROCESS_LOG_BYTES: usize = 16 * 1024;

static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Default)]
struct ProcessLog {
    lines: VecDeque<String>,
    bytes: usize,
}

impl ProcessLog {
    fn push(&mut self, line: &str) {
        let line = redact(line).chars().take(2048).collect::<String>();
        let bytes = line.len().saturating_add(1);
        self.lines.push_back(line);
        self.bytes = self.bytes.saturating_add(bytes);
        while self.bytes > PROCESS_LOG_BYTES {
            let Some(oldest) = self.lines.pop_front() else {
                self.bytes = 0;
                break;
            };
            self.bytes = self.bytes.saturating_sub(oldest.len().saturating_add(1));
        }
    }

    fn text(&self) -> String {
        self.lines.iter().cloned().collect::<Vec<_>>().join("\n")
    }
}

#[derive(Debug)]
struct RunningTestProxy {
    child: Child,
    log: Arc<Mutex<ProcessLog>>,
    drains: Vec<JoinHandle<()>>,
}

impl RunningTestProxy {
    async fn stop(mut self) -> String {
        let _ = self.child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
        for drain in std::mem::take(&mut self.drains) {
            let _ = tokio::time::timeout(Duration::from_millis(250), drain).await;
        }
        self.log
            .lock()
            .map_or_else(|_| String::new(), |log| log.text())
    }
}

impl Drop for RunningTestProxy {
    /// A dropped probe must not leave its `sing-box` running.
    ///
    /// The sweep driver is wrapped in a guard for cancellation and panic (`SweepGuard`), but the
    /// futures inside `buffer_unordered` are dropped **before** that guard runs, and a dropped future
    /// never reaches [`Self::stop`]. Without this, a cancelled sweep left one test proxy per in-flight
    /// row and those processes kept their local listener and upstream dial for the life of the
    /// application — the observed 32 `sing-box` processes after the iteration-106 hang.
    ///
    /// `start_kill` is synchronous; tokio's orphan queue reaps the child once it exits.
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        for drain in &self.drains {
            drain.abort();
        }
    }
}

fn spawn_log_drain<R>(reader: R, log: Arc<Mutex<ProcessLog>>) -> JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Ok(mut log) = log.lock() {
                log.push(&line);
            }
        }
    })
}

const LATENCY_URLS: [&str; 2] = [
    "https://www.gstatic.com/generate_204",
    "https://cp.cloudflare.com/generate_204",
];
// Discovery is intentionally more permissive, matching Throne's URL-test idea: prove that
// application traffic can traverse the proxy without requiring the stricter HTTPS/throughput
// contract. A discovery-only result is surfaced as blue `Reachable`; strict success is green.
const RELAXED_LATENCY_URLS: [&str; 2] = [
    "http://cp.cloudflare.com/",
    "http://www.gstatic.com/generate_204",
];
const RELAXED_SPEED_URLS: [&str; 2] = [
    "https://speed.cloudflare.com/__down?bytes=262144",
    "http://cachefly.cachefly.net/1mb.test",
];
const RELAXED_SPEED_PROOF_BYTES: u64 = 64 * 1024;
const RELAXED_SPEED_SAMPLE_BYTES: u64 = 256 * 1024;
const SPEED_DOWNLOAD_BYTES: [u64; 2] = [8 * 1024 * 1024, 16 * 1024 * 1024];
const SPEED_DOWNLOAD_URL: &str = "https://speed.cloudflare.com/__down";
const SPEED_UPLOAD_URL: &str = "https://speed.cloudflare.com/__up";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerTestMode {
    Latency,
    Speed,
}

#[derive(Debug, Clone, Default)]
pub struct ServerTestResult {
    pub available: bool,
    pub strict: bool,
    pub latency_ms: Option<u32>,
    pub speed_down_mbps: Option<f32>,
    pub speed_up_mbps: Option<f32>,
    pub geo_country_code: Option<String>,
    pub geo_city: Option<String>,
    pub geo_error: Option<String>,
    pub error: Option<String>,
    /// Whether this measurement ran through an applied chain (`CD-14`, `ADR-0133`).
    ///
    /// A fact about the **plan**, not about where the hop physically sits: a node whose dial is its
    /// own sidecar carries the hop inside the sidecar's config, so this is `true` for it as well. The
    /// tester is the only place that knows which config it compiled, so it is the place that answers.
    pub measured_via_chain: bool,
}

#[derive(Debug, Clone)]
pub struct ServerTester {
    sing_box: SingBoxInfo,
    xray: Option<XrayInfo>,
    /// The `sing-box-lx` binary, when the installation has one (`ADR-0212`).
    ///
    /// Only the direct measurement path needs it: the application starts a node's sidecar before
    /// asking for a test, and then measures through its loopback listener. This is the fallback for a
    /// caller that holds a spec with no sidecar — the same role `xray` plays for the Xray path.
    sing_box_lx: Option<SidecarInfo>,
    root: Arc<PathBuf>,
}

impl ServerTester {
    #[must_use]
    pub fn new(
        sing_box: SingBoxInfo,
        xray: Option<XrayInfo>,
        sing_box_lx: Option<SidecarInfo>,
        runtime_dir: PathBuf,
    ) -> Self {
        Self {
            sing_box,
            xray,
            sing_box_lx,
            root: Arc::new(runtime_dir.join("tests")),
        }
    }

    pub async fn test(
        &self,
        spec: &ServerSpec,
        mode: ServerTestMode,
        cancellation: CancellationToken,
        warp_socks_port: Option<u16>,
        chain: Option<&ChainRoute>,
    ) -> ServerTestResult {
        // Read before the run: the mark describes the **plan** the measurement was asked for, and it
        // must survive a failure — a probe that ran through the chain and found nothing is still a
        // chained probe, and a reader comparing it with a direct one needs to know that.
        let through_chain = chain.is_some();
        let mut cancelled = false;
        let mut result = match self
            .run(spec, mode, cancellation, warp_socks_port, chain)
            .await
        {
            Ok(result) => result,
            Err(error) => {
                cancelled = error.code == ErrorCode::Cancelled;
                ServerTestResult {
                    error: Some(public_error_text(&error)),
                    ..ServerTestResult::default()
                }
            }
        };
        result.measured_via_chain = through_chain;
        // §9's `chain.measure_cancelled`: a **chained** probe that was cancelled rather than run to a
        // verdict. Emitted here because this is the only place that knows both halves — that the
        // measurement was asked for through the chain and that it ended as a cancellation — and
        // because a cancelled chained probe is otherwise indistinguishable from a cancelled direct one
        // in the log. A **direct** cancellation is not a chain event and is deliberately not reported.
        //
        // The identifying field is the endpoint rather than a server id: the tester is handed a
        // `ServerSpec` and never learns which row it came from (`test_server` takes the same shape), so
        // naming an id here would mean inventing one. The endpoint is what a reader greps the store
        // for anyway.
        if through_chain && cancelled {
            let endpoint = spec.endpoint();
            tracing::info!(
                target: neko_domain::CHAIN_LOG_TARGET,
                event = neko_domain::CHAIN_LOG_MEASURE_CANCELLED,
                endpoint = %format!("{}:{}", endpoint.host, endpoint.port),
                protocol = %spec.protocol(),
                "a chained measurement was cancelled"
            );
        }
        result
    }

    async fn run(
        &self,
        spec: &ServerSpec,
        mode: ServerTestMode,
        cancellation: CancellationToken,
        warp_socks_port: Option<u16>,
        chain: Option<&ChainRoute>,
    ) -> Result<ServerTestResult, PublicError> {
        // A WARP node's spec cannot be compiled directly (`ADR-0117`): the plan dials the node's
        // own sidecar, whose port is a start-time decision the caller makes before testing. When
        // the port is here, the test measures the **tunnel** through a synthetic SOCKS bridge —
        // the same shape the Xray path below uses for its own sidecar.
        if let Some(port) = warp_socks_port {
            // No hop goes into this config, and it is not an oversight (`CD-04`): the caller started
            // the node's sidecar **with** the hop, and this config's proxy is a dial to that
            // sidecar's loopback listener. A hop here would send a loopback dial through the
            // Primary, which cannot reach this machine's loopback — the same rule `compile_aux`
            // applies to a sidecar-backed AUX.
            let bridged = crate::xray::synthetic_socks_spec(spec, port);
            return self.run_sing_box(&bridged, mode, cancellation, None).await;
        }
        match spec.required_backend() {
            RequiredBackend::SingBox => {
                return self.run_sing_box(spec, mode, cancellation, chain).await;
            }
            RequiredBackend::SingBoxLx => {
                return self.run_lx(spec, mode, cancellation, chain).await;
            }
            RequiredBackend::Xray => {}
            // A `mieru` node is only ever measured through its own sidecar, whose port the caller
            // passes as `warp_socks_port` (`ADR-0251`). Reaching here means the caller tried to
            // compile the profile into `sing-box`, which has no `mieru` outbound.
            RequiredBackend::Mieru => {
                return Err(PublicError::new(
                    ErrorCode::SidecarEngineUnavailable,
                    "a mieru node is measured through its sidecar, not compiled into this plan",
                ));
            }
        }
        let xray = self.xray.as_ref().ok_or_else(|| {
            PublicError::new(
                ErrorCode::NotFound,
                "this server requires Xray, but the Xray executable is unavailable",
            )
        })?;
        // A chained measurement must go through the chain, or `measured_via_chain` would be a claim
        // about a route the probe never used (`CD-13`). The hop carries no epoch here: a measurement
        // is not a sidecar the actor tracks, and a renderer reads only the port and the password.
        let hop = chain.map(|route| neko_domain::ChainHop::from_route(route, 0));
        let sidecar = RunningXray::start(
            xray,
            &self.root.join("xray"),
            spec,
            cancellation.clone(),
            hop.as_ref(),
        )
        .await?;
        let bridged = synthetic_socks_spec(spec, sidecar.socks_port());
        let result = self.run_sing_box(&bridged, mode, cancellation, None).await;
        let stop_result = sidecar.stop().await;
        match (result, stop_result) {
            (Ok(result), Ok(())) => Ok(result),
            // A failed probe wins over a failed stop: the caller wants to know why the test
            // failed, and the stop can only ever add a second cause to it.
            (Err(error), _) | (Ok(_), Err(error)) => Err(error),
        }
    }

    /// Measure a node the plan's own binary cannot render (`ADR-0212`).
    ///
    /// The same shape as the Xray branch above and for the same reason: start the engine on a
    /// loopback listener, compile a **synthetic SOCKS spec** for the measuring plan, and let
    /// `run_sing_box` make the one measurement. The application normally passes the node's sidecar
    /// port, so this branch is the direct caller's path — and it is here so that "the engine is a
    /// property of the node" holds for a test that never went through the actor.
    async fn run_lx(
        &self,
        spec: &ServerSpec,
        mode: ServerTestMode,
        cancellation: CancellationToken,
        chain: Option<&ChainRoute>,
    ) -> Result<ServerTestResult, PublicError> {
        let lx = self.sing_box_lx.as_ref().ok_or_else(|| {
            PublicError::new(
                ErrorCode::NotFound,
                "this server requires sing-box-lx, but that executable is unavailable",
            )
        })?;
        if cancellation.is_cancelled() {
            return Err(PublicError::new(
                ErrorCode::Cancelled,
                "server test cancelled",
            ));
        }
        // A chained measurement goes through the chain, exactly as the Xray branch's does (`CD-13`).
        let hop = chain.map(|route| ChainHop::from_route(route, 0));
        let reservation = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
            .map_err(io_error)?;
        let port = reservation.local_addr().map_err(io_error)?.port();
        drop(reservation);
        let paths = SidecarRuntimePaths::under(self.root.join("lx").join(port.to_string()));
        let launch = crate::sidecar::lx::render(spec, port, &paths.config, hop.as_ref())?;
        let sidecar =
            RunningSidecar::start(&lx.path, &launch, port, paths, cancellation.clone()).await?;
        let bridged = synthetic_socks_spec(spec, port);
        let result = self.run_sing_box(&bridged, mode, cancellation, None).await;
        let stop_result = sidecar.stop().await;
        match (result, stop_result) {
            (Ok(result), Ok(())) => Ok(result),
            (Err(error), _) | (Ok(_), Err(error)) => Err(error),
        }
    }

    async fn run_sing_box(
        &self,
        spec: &ServerSpec,
        mode: ServerTestMode,
        cancellation: CancellationToken,
        chain: Option<&ChainRoute>,
    ) -> Result<ServerTestResult, PublicError> {
        if cancellation.is_cancelled() {
            return Err(PublicError::new(
                ErrorCode::Cancelled,
                "server test cancelled",
            ));
        }
        std::fs::create_dir_all(self.root.as_ref()).map_err(io_error)?;
        neko_platform::fs_private::set_private_dir(
            self.root.as_ref(),
            "the server-test directory",
        )?;

        let (process, proxy_port, test_dir) = self
            .start_test_proxy(spec, cancellation.clone(), chain)
            .await?;
        let result = async {
            let client = proxy_client(proxy_port, mode)?;
            match mode {
                ServerTestMode::Latency => {
                    let relaxed = probe_latency_relaxed(&client, cancellation.clone()).await;
                    if cancellation.is_cancelled() {
                        return Err(PublicError::new(
                            ErrorCode::Cancelled,
                            "server test cancelled",
                        ));
                    }
                    match probe_latency(&client, cancellation.clone()).await {
                        Ok(latency_ms) => Ok(ServerTestResult {
                            available: true,
                            strict: true,
                            latency_ms: Some(latency_ms),
                            ..ServerTestResult::default()
                        }),
                        Err(strict_error) if strict_error.code == ErrorCode::Cancelled => {
                            Err(strict_error)
                        }
                        Err(strict_error) => match relaxed {
                            Ok(latency_ms) => Ok(ServerTestResult {
                                available: true,
                                strict: false,
                                latency_ms: Some(latency_ms),
                                error: Some(format!(
                                    "strict latency probe failed after discovery success: {}",
                                    public_error_text(&strict_error)
                                )),
                                ..ServerTestResult::default()
                            }),
                            Err(relaxed_error) => Err(PublicError::new(
                                ErrorCode::Timeout,
                                "discovery and strict latency probes failed",
                            )
                            .detail(format!(
                                "discovery: {}; strict: {}",
                                public_error_text(&relaxed_error),
                                public_error_text(&strict_error)
                            ))),
                        },
                    }
                }
                ServerTestMode::Speed => {
                    let geo_client = client.clone();
                    let geo_cancellation = cancellation.clone();
                    let mut geo_task =
                        tokio::spawn(
                            async move { probe_geoip(&geo_client, geo_cancellation).await },
                        );
                    let mut result = match probe_speed_session(&client, cancellation.clone()).await
                    {
                        Ok(result) => result,
                        Err(error) => {
                            geo_task.abort();
                            return Err(error);
                        }
                    };
                    if cancellation.is_cancelled() {
                        geo_task.abort();
                        return Err(PublicError::new(
                            ErrorCode::Cancelled,
                            "server test cancelled",
                        ));
                    }
                    match tokio::time::timeout(GEOIP_POST_SPEED_GRACE, &mut geo_task).await {
                        Ok(Ok(Ok(geo))) => {
                            result.geo_country_code = Some(geo.country_code);
                            result.geo_city = geo.city;
                        }
                        Ok(Ok(Err(error))) => {
                            result.geo_error = Some(public_error_text(&error));
                        }
                        Ok(Err(error)) => {
                            result.geo_error = Some(format!("geoip task failed: {error}"));
                        }
                        Err(_) => {
                            geo_task.abort();
                            result.geo_error =
                                Some("geoip lookup did not finish before post-speed grace".into());
                        }
                    }
                    Ok(result)
                }
            }
        }
        .await;

        let process_log = process.stop().await;
        let _ = std::fs::remove_dir_all(test_dir);
        match result {
            Ok(mut result) => {
                if !result.available && !process_log.trim().is_empty() {
                    let current = result
                        .error
                        .take()
                        .unwrap_or_else(|| "server probe failed".into());
                    result.error = Some(format!("{current}; sing-box: {process_log}"));
                }
                Ok(result)
            }
            Err(error) => Err(with_process_log(error, &process_log)),
        }
    }

    async fn start_test_proxy(
        &self,
        spec: &ServerSpec,
        cancellation: CancellationToken,
        chain: Option<&ChainRoute>,
    ) -> Result<(RunningTestProxy, u16, PathBuf), PublicError> {
        let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let test_dir = self.root.join(format!("{}-{sequence}", std::process::id()));
        std::fs::create_dir_all(&test_dir).map_err(io_error)?;
        neko_platform::fs_private::set_private_dir(&test_dir, "the server-test directory")?;

        let mut last_error = None;
        for attempt in 0..PROCESS_ATTEMPTS {
            if cancellation.is_cancelled() {
                let _ = std::fs::remove_dir_all(&test_dir);
                return Err(PublicError::new(
                    ErrorCode::Cancelled,
                    "server test cancelled",
                ));
            }
            let reservation =
                TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
                    .map_err(io_error)?;
            let port = reservation.local_addr().map_err(io_error)?.port();
            let config = compile_test_config(spec, port, chain)
                .map_err(|message| PublicError::new(ErrorCode::SingBoxIncompatible, message))?;
            let config_path = test_dir.join(format!("config-{attempt}.json"));
            let bytes = serde_json::to_vec_pretty(&config).map_err(|error| {
                PublicError::new(ErrorCode::Internal, "failed to encode sing-box test config")
                    .detail(error.to_string())
            })?;
            neko_platform::fs_private::write_private(
                &config_path,
                &bytes,
                "the sing-box test config",
            )?;
            validate_config(&self.sing_box.path, &config_path).await?;

            // Keep the ephemeral reservation until the candidate has been validated. sing-box
            // cannot inherit the listener, so a very small release/spawn race remains; bounded
            // retries make that race fail closed rather than misclassifying the remote server.
            drop(reservation);
            let mut command = Command::new(&self.sing_box.path);
            command
                .args(["run", "-c"])
                .arg(&config_path)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            // A latency probe spawns sing-box once per attempt, so without this the empty console window
            // would flash repeatedly; see `neko_platform::process` for the flag and why it is a no-op off
            // Windows. The async command type re-exports `CommandExt`, so no import is needed here.
            #[cfg(windows)]
            command.creation_flags(neko_platform::process::console_hiding_flags());
            let mut child = command.spawn().map_err(|error| {
                PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "failed to start sing-box test process",
                )
                .detail(error.to_string())
            })?;
            let log = Arc::new(Mutex::new(ProcessLog::default()));
            let mut drains = Vec::with_capacity(2);
            if let Some(stdout) = child.stdout.take() {
                drains.push(spawn_log_drain(stdout, log.clone()));
            }
            if let Some(stderr) = child.stderr.take() {
                drains.push(spawn_log_drain(stderr, log.clone()));
            }
            let mut process = RunningTestProxy { child, log, drains };
            match wait_ready(&mut process.child, port, cancellation.clone()).await {
                Ok(()) => return Ok((process, port, test_dir)),
                Err(error) => {
                    let process_log = process.stop().await;
                    last_error = Some(with_process_log(error, &process_log));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&test_dir);
        Err(last_error.unwrap_or_else(|| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "sing-box test proxy did not become ready",
            )
        }))
    }
}

async fn wait_ready(
    child: &mut tokio::process::Child,
    port: u16,
    cancellation: CancellationToken,
) -> Result<(), PublicError> {
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
    loop {
        if cancellation.is_cancelled() {
            return Err(PublicError::new(
                ErrorCode::Cancelled,
                "server test cancelled",
            ));
        }
        if TcpStream::connect(address).await.is_ok() {
            return Ok(());
        }
        if let Some(status) = child.try_wait().map_err(io_error)? {
            return Err(PublicError::new(
                ErrorCode::ExternalProcessFailed,
                format!("sing-box test process exited during startup: {status}"),
            ));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(PublicError::new(
                ErrorCode::Timeout,
                format!("sing-box test proxy did not bind 127.0.0.1:{port}"),
            ));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

fn proxy_client(port: u16, mode: ServerTestMode) -> Result<Client, PublicError> {
    let timeout = match mode {
        ServerTestMode::Latency => LATENCY_TIMEOUT,
        ServerTestMode::Speed => SPEED_TIMEOUT,
    };
    // SOCKS, not the HTTP side of the same `mixed` inbound. sing-box's HTTP forward answers a
    // failed upstream with a **locally generated `502 Bad Gateway`** (`transport/http/forward.go`),
    // and the relaxed discovery tier accepts *any* HTTP response as proof of application traffic.
    // A dead node therefore measured as blue `reachable` with a suspiciously round latency — the
    // 10 `tcp`+`headerType=http` rows in the live group all reported ~2 011 ms while curl through
    // the same sidecar got `Connection reset`. The SOCKS half reports the failure as a failed
    // handshake/dial instead of manufacturing a response, so the tier measures the node and not our
    // own proxy. `socks5h` resolves at the proxy, which is what the test config does anyway.
    let proxy = Proxy::all(format!("socks5h://127.0.0.1:{port}")).map_err(|error| {
        PublicError::new(ErrorCode::Internal, "invalid local test proxy URL")
            .detail(error.to_string())
    })?;
    Client::builder()
        .proxy(proxy)
        .connect_timeout(timeout)
        .timeout(timeout)
        .pool_max_idle_per_host(0)
        .user_agent("nekotui-rs/0.1 server-test")
        .build()
        .map_err(|error| {
            PublicError::new(
                ErrorCode::Internal,
                "failed to build server-test HTTP client",
            )
            .detail(error.to_string())
        })
}

async fn probe_latency_relaxed(
    client: &Client,
    cancellation: CancellationToken,
) -> Result<u32, PublicError> {
    let mut attempts = futures_util::stream::FuturesUnordered::new();
    for url in RELAXED_LATENCY_URLS {
        let client = client.clone();
        let cancellation = cancellation.clone();
        attempts.push(async move {
            let start = Instant::now();
            let response = tokio::select! {
                () = cancellation.cancelled() => {
                    return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled"));
                }
                response = tokio::time::timeout(
                    RELAXED_LATENCY_TIMEOUT,
                    client.get(url).header("Cache-Control", "no-store").send(),
                ) => response
                    .map_err(|_| PublicError::new(ErrorCode::Timeout, "discovery HTTP probe timed out"))?
                    .map_err(|error| {
                        PublicError::new(ErrorCode::ExternalProcessFailed, "discovery HTTP probe failed")
                            .detail(format!("{url}: {error}"))
                    })?,
            };
            // Throne-style discovery treats any HTTP response as proof that the outbound can carry
            // application traffic. Status/content validation belongs to the strict tier below.
            drop(response);
            Ok(u32::try_from(start.elapsed().as_millis().max(1)).unwrap_or(u32::MAX))
        });
    }

    let mut errors = Vec::with_capacity(RELAXED_LATENCY_URLS.len());
    while let Some(result) = attempts.next().await {
        match result {
            Ok(latency_ms) => return Ok(latency_ms),
            Err(error) if error.code == ErrorCode::Cancelled => return Err(error),
            Err(error) => errors.push(public_error_text(&error)),
        }
    }
    let mut error = PublicError::new(ErrorCode::Timeout, "all discovery probe targets failed");
    if !errors.is_empty() {
        error = error.detail(errors.join(" | "));
    }
    Err(error)
}

async fn probe_latency(
    client: &Client,
    cancellation: CancellationToken,
) -> Result<u32, PublicError> {
    let mut attempts = futures_util::stream::FuturesUnordered::new();
    for url in LATENCY_URLS {
        let client = client.clone();
        let cancellation = cancellation.clone();
        attempts.push(async move {
            let start = Instant::now();
            let response = tokio::select! {
                () = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
                response = client.get(url).header("Cache-Control", "no-store").send() => response.map_err(|error| {
                    PublicError::new(ErrorCode::ExternalProcessFailed, "latency HTTP probe failed")
                        .detail(format!("{url}: {error}"))
                })?,
            };
            let status = response.status();
            if !(status.is_success() || status.is_redirection()) {
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    format!("latency probe {url} returned HTTP {status}"),
                ));
            }
            Ok(u32::try_from(start.elapsed().as_millis().max(1)).unwrap_or(u32::MAX))
        });
    }

    let mut errors = Vec::with_capacity(LATENCY_URLS.len());
    while let Some(result) = attempts.next().await {
        match result {
            Ok(latency_ms) => return Ok(latency_ms),
            Err(error) if error.code == ErrorCode::Cancelled => return Err(error),
            Err(error) => errors.push(public_error_text(&error)),
        }
    }
    let mut error = PublicError::new(ErrorCode::Timeout, "all latency probe targets failed");
    if !errors.is_empty() {
        error = error.detail(errors.join(" | "));
    }
    Err(error)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GeoIpResult {
    country_code: String,
    city: Option<String>,
}

async fn probe_geoip(
    client: &Client,
    cancellation: CancellationToken,
) -> Result<GeoIpResult, PublicError> {
    // Match the field-tested Go provider priority instead of racing providers. Cloudflare is a
    // cheap country-only first answer; the following providers progressively enrich it with a
    // city. Sequential priority also avoids amplifying public-API rate limits for every server.
    let deadline = tokio::time::Instant::now() + GEOIP_OVERALL_BUDGET;
    let mut country_only = None;
    let mut errors = Vec::new();
    for provider in GEOIP_PROVIDERS {
        if cancellation.is_cancelled() {
            return Err(PublicError::new(
                ErrorCode::Cancelled,
                "server test cancelled",
            ));
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            errors.push("geoip overall budget exhausted".to_owned());
            break;
        }
        let remaining = deadline.saturating_duration_since(now);
        let timeout = GEOIP_PROVIDER_TIMEOUT.min(remaining);
        let result = tokio::time::timeout(
            timeout,
            probe_geoip_provider(client, provider, cancellation.clone()),
        )
        .await
        .map_err(|_| {
            PublicError::new(
                ErrorCode::Timeout,
                format!("geoip provider {provider} timed out"),
            )
        })
        .and_then(|result| result);
        match result {
            Ok(geo)
                if geo
                    .city
                    .as_deref()
                    .is_some_and(|city| !city.trim().is_empty()) =>
            {
                return Ok(geo);
            }
            Ok(geo) => {
                if country_only.is_none() {
                    country_only = Some(geo);
                }
            }
            Err(error) if error.code == ErrorCode::Cancelled => return Err(error),
            Err(error) => errors.push(public_error_text(&error)),
        }
    }
    if let Some(geo) = country_only {
        return Ok(geo);
    }
    let mut error = PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "all proxied geoip providers failed",
    );
    if !errors.is_empty() {
        error = error.detail(errors.join(" | "));
    }
    Err(error)
}

async fn probe_geoip_provider(
    client: &Client,
    provider: &str,
    cancellation: CancellationToken,
) -> Result<GeoIpResult, PublicError> {
    match provider {
        "ip-api" => {
            #[derive(serde::Deserialize)]
            struct Response {
                #[serde(default)]
                status: String,
                #[serde(default, rename = "countryCode")]
                country_code: Option<String>,
                #[serde(default)]
                city: Option<String>,
            }
            let body: Response = geoip_get_json(
                client,
                "http://ip-api.com/json/?fields=status,countryCode,city,query",
                cancellation,
            )
            .await?;
            if body.status != "success" {
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "ip-api returned non-success status",
                ));
            }
            normalize_geoip(body.country_code, body.city)
        }
        "ipapi.co" => {
            #[derive(serde::Deserialize)]
            struct Response {
                #[serde(default)]
                country_code: Option<String>,
                #[serde(default)]
                city: Option<String>,
                #[serde(default)]
                error: bool,
            }
            let body: Response =
                geoip_get_json(client, "https://ipapi.co/json/", cancellation).await?;
            if body.error {
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "ipapi.co returned an error response",
                ));
            }
            normalize_geoip(body.country_code, body.city)
        }
        "ipwho.is" => {
            #[derive(serde::Deserialize)]
            struct Response {
                #[serde(default)]
                success: bool,
                #[serde(default)]
                country_code: Option<String>,
                #[serde(default)]
                city: Option<String>,
            }
            let body: Response = geoip_get_json(client, "https://ipwho.is/", cancellation).await?;
            if !body.success {
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "ipwho.is returned an error response",
                ));
            }
            normalize_geoip(body.country_code, body.city)
        }
        "cloudflare-trace" => {
            let response = tokio::select! {
                () = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
                response = client
                    .get("https://www.cloudflare.com/cdn-cgi/trace")
                    .header("User-Agent", "NekoTUI-GeoIP/1.0")
                    .send() => response.map_err(http_error)?,
            };
            if !response.status().is_success() {
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    format!("cloudflare trace returned HTTP {}", response.status()),
                ));
            }
            let text = response.text().await.map_err(http_error)?;
            let country = text
                .lines()
                .find_map(|line| line.strip_prefix("loc="))
                .unwrap_or_default();
            normalize_geoip(Some(country.to_owned()), None)
        }
        _ => Err(PublicError::new(
            ErrorCode::Internal,
            "unknown geoip provider",
        )),
    }
}

async fn geoip_get_json<T: serde::de::DeserializeOwned>(
    client: &Client,
    url: &str,
    cancellation: CancellationToken,
) -> Result<T, PublicError> {
    let response = tokio::select! {
        () = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
        response = client
            .get(url)
            .header("Accept", "application/json")
            .header("User-Agent", "NekoTUI-GeoIP/1.0")
            .send() => response.map_err(http_error)?,
    };
    if !response.status().is_success() {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("geoip request {url} returned HTTP {}", response.status()),
        ));
    }
    response.json::<T>().await.map_err(http_error)
}

fn normalize_geoip(
    country_code: Option<String>,
    city: Option<String>,
) -> Result<GeoIpResult, PublicError> {
    let country_code = country_code.unwrap_or_default();
    let country_code = country_code.trim().to_ascii_uppercase();
    if country_code.len() != 2 || !country_code.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "geoip provider returned invalid country code",
        ));
    }
    let city = city.unwrap_or_default();
    let city = city.trim();
    Ok(GeoIpResult {
        country_code,
        city: (!city.is_empty()).then(|| city.to_owned()),
    })
}

#[cfg(test)]
mod geoip_tests {
    use super::GEOIP_PROVIDERS;

    #[test]
    fn geoip_provider_priority_matches_reference() {
        assert_eq!(
            GEOIP_PROVIDERS,
            ["cloudflare-trace", "ip-api", "ipapi.co", "ipwho.is"]
        );
    }
}

async fn probe_speed_session(
    client: &Client,
    cancellation: CancellationToken,
) -> Result<ServerTestResult, PublicError> {
    let relaxed_latency = tokio::time::timeout(
        RELAXED_LATENCY_TIMEOUT,
        probe_latency_relaxed(client, cancellation.clone()),
    )
    .await
    .ok()
    .and_then(Result::ok);
    if cancellation.is_cancelled() {
        return Err(PublicError::new(
            ErrorCode::Cancelled,
            "server test cancelled",
        ));
    }

    // The relaxed speed tier must prove a real data path, not merely HTTP reachability.
    // This mirrors Throne/NekoTUI quick-speed semantics: a small bounded download that
    // receives enough payload is blue Reachable evidence. Latency-only success is metadata
    // and is never allowed to keep a failed speed test blue.
    let relaxed_speed = probe_speed_relaxed(client, cancellation.clone()).await;
    if cancellation.is_cancelled() {
        return Err(PublicError::new(
            ErrorCode::Cancelled,
            "server test cancelled",
        ));
    }

    let strict = probe_speed_strict_session(client, cancellation.clone()).await;
    match strict {
        Ok(mut result) if result.available => {
            if result.latency_ms.is_none() {
                result.latency_ms = relaxed_latency;
            }
            Ok(result)
        }
        Ok(strict_result) => match relaxed_speed {
            Ok(relaxed_down) => Ok(ServerTestResult {
                available: true,
                strict: false,
                latency_ms: relaxed_latency.or(strict_result.latency_ms),
                speed_down_mbps: Some(relaxed_down),
                speed_up_mbps: None,
                error: strict_result.error.map(|error| {
                    format!("strict speed probe failed after quick data-path success: {error}")
                }),
                ..ServerTestResult::default()
            }),
            Err(relaxed_error) => Ok(ServerTestResult {
                available: false,
                strict: false,
                latency_ms: relaxed_latency.or(strict_result.latency_ms),
                error: Some(combine_speed_probe_errors(
                    Some(&relaxed_error),
                    strict_result.error,
                )),
                ..ServerTestResult::default()
            }),
        },
        Err(error) if error.code == ErrorCode::Cancelled => Err(error),
        Err(strict_error) => match relaxed_speed {
            Ok(relaxed_down) => Ok(ServerTestResult {
                available: true,
                strict: false,
                latency_ms: relaxed_latency,
                speed_down_mbps: Some(relaxed_down),
                speed_up_mbps: None,
                error: Some(format!(
                    "strict speed probe failed after quick data-path success: {}",
                    public_error_text(&strict_error)
                )),
                ..ServerTestResult::default()
            }),
            Err(relaxed_error) => Ok(ServerTestResult {
                available: false,
                strict: false,
                latency_ms: relaxed_latency,
                error: Some(combine_speed_probe_errors(
                    Some(&relaxed_error),
                    Some(public_error_text(&strict_error)),
                )),
                ..ServerTestResult::default()
            }),
        },
    }
}

fn combine_speed_probe_errors(relaxed: Option<&PublicError>, strict: Option<String>) -> String {
    let mut parts = Vec::with_capacity(2);
    if let Some(error) = relaxed {
        parts.push(format!("quick speed: {}", public_error_text(error)));
    }
    if let Some(error) = strict.filter(|value| !value.trim().is_empty()) {
        parts.push(format!("strict speed: {error}"));
    }
    if parts.is_empty() {
        "speed probe failed or returned zero".into()
    } else {
        parts.join("; ")
    }
}

async fn probe_speed_relaxed(
    client: &Client,
    cancellation: CancellationToken,
) -> Result<f32, PublicError> {
    let mut attempts = futures_util::stream::FuturesUnordered::new();
    for url in RELAXED_SPEED_URLS {
        let client = client.clone();
        let cancellation = cancellation.clone();
        attempts.push(async move {
            tokio::time::timeout(
                RELAXED_SPEED_TIMEOUT,
                probe_relaxed_download_url(&client, url, cancellation),
            )
            .await
            .map_err(|_| {
                PublicError::new(ErrorCode::Timeout, "quick speed data-path probe timed out")
            })?
        });
    }

    let mut errors = Vec::with_capacity(RELAXED_SPEED_URLS.len());
    while let Some(result) = attempts.next().await {
        match result {
            Ok(mbps) => return Ok(mbps),
            Err(error) if error.code == ErrorCode::Cancelled => return Err(error),
            Err(error) => errors.push(public_error_text(&error)),
        }
    }
    let mut error = PublicError::new(
        ErrorCode::Timeout,
        "all quick speed data-path targets failed",
    );
    if !errors.is_empty() {
        error = error.detail(errors.join(" | "));
    }
    Err(error)
}

async fn probe_relaxed_download_url(
    client: &Client,
    url: &str,
    cancellation: CancellationToken,
) -> Result<f32, PublicError> {
    let started = Instant::now();
    let response = tokio::select! {
        () = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
        response = client
            .get(url)
            .header("Cache-Control", "no-store")
            .header("User-Agent", "nekotui-quick-speed/1.0")
            .send() => response.map_err(http_error)?,
    };
    let status = response.status();
    if status.is_client_error() || status.is_server_error() {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("quick speed download {url} returned HTTP {status}"),
        ));
    }

    let mut stream = response.bytes_stream();
    let mut total = 0u64;
    while total < RELAXED_SPEED_SAMPLE_BYTES {
        let Some(next) = tokio::select!(
            () = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
            next = stream.next() => next,
        ) else {
            break;
        };
        let chunk = next.map_err(http_error)?;
        total = total.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
    }
    if total < RELAXED_SPEED_PROOF_BYTES {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!(
                "quick speed data proof read only {total}/{RELAXED_SPEED_PROOF_BYTES} bytes from {url}"
            ),
        ));
    }
    let elapsed = started.elapsed().as_secs_f64().max(0.001);
    Ok(((total as f64 * 8.0) / elapsed / 1_000_000.0) as f32)
}

async fn probe_speed_strict_session(
    client: &Client,
    cancellation: CancellationToken,
) -> Result<ServerTestResult, PublicError> {
    let session_started = Instant::now();
    // Strict latency is best-effort metadata for speed mode. Keep it short so a blocked 204
    // endpoint cannot consume the entire throughput budget. The reference implementation uses
    // the same shape: a short latency attempt followed by a single bounded speed session.
    let latency_ms = tokio::time::timeout(
        SPEED_LATENCY_BUDGET,
        probe_latency(client, cancellation.clone()),
    )
    .await
    .ok()
    .and_then(Result::ok);
    if cancellation.is_cancelled() {
        return Err(PublicError::new(
            ErrorCode::Cancelled,
            "server test cancelled",
        ));
    }

    let remaining = SPEED_TIMEOUT.saturating_sub(session_started.elapsed());
    if remaining.is_zero() {
        return Err(PublicError::new(
            ErrorCode::Timeout,
            "speed probe exceeded per-server timeout",
        ));
    }
    let throughput = tokio::time::timeout(remaining, async {
        let down = probe_download(client, cancellation.clone()).await;
        if cancellation.is_cancelled() {
            return Err(PublicError::new(
                ErrorCode::Cancelled,
                "server test cancelled",
            ));
        }
        let up = probe_upload(client, cancellation.clone()).await;
        if cancellation.is_cancelled() {
            return Err(PublicError::new(
                ErrorCode::Cancelled,
                "server test cancelled",
            ));
        }
        Ok((down, up))
    })
    .await
    .map_err(|_| {
        PublicError::new(
            ErrorCode::Timeout,
            "speed probe exceeded per-server timeout",
        )
    })??;
    let (down, up) = throughput;

    let down_mbps = down.as_ref().ok().copied();
    let up_mbps = up.as_ref().ok().copied();
    if down_mbps.is_some() || up_mbps.is_some() {
        return Ok(ServerTestResult {
            available: true,
            strict: true,
            latency_ms,
            speed_down_mbps: down_mbps,
            speed_up_mbps: up_mbps,
            ..ServerTestResult::default()
        });
    }

    let mut details = Vec::with_capacity(2);
    if let Err(error) = down {
        details.push(format!("download: {}", public_error_text(&error)));
    }
    if let Err(error) = up {
        details.push(format!("upload: {}", public_error_text(&error)));
    }
    Ok(ServerTestResult {
        available: false,
        latency_ms,
        error: Some(if details.is_empty() {
            "speed probe failed or returned zero".into()
        } else {
            details.join("; ")
        }),
        ..ServerTestResult::default()
    })
}

async fn probe_download(
    client: &Client,
    cancellation: CancellationToken,
) -> Result<f32, PublicError> {
    let mut last_value = None;
    let mut last_error = None;
    for target_bytes in SPEED_DOWNLOAD_BYTES {
        match probe_download_size(client, target_bytes, cancellation.clone()).await {
            Ok(value) => last_value = Some(value),
            Err(error) => last_error = Some(error),
        }
    }
    last_value.ok_or_else(|| {
        last_error
            .unwrap_or_else(|| PublicError::new(ErrorCode::Timeout, "download speed probe failed"))
    })
}

async fn probe_download_size(
    client: &Client,
    target_bytes: u64,
    cancellation: CancellationToken,
) -> Result<f32, PublicError> {
    let url = format!("{SPEED_DOWNLOAD_URL}?bytes={target_bytes}");
    probe_download_url(client, &url, cancellation).await
}

async fn probe_download_url(
    client: &Client,
    url: &str,
    cancellation: CancellationToken,
) -> Result<f32, PublicError> {
    let response = tokio::select! {
        () = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
        response = client.get(url).header("Cache-Control", "no-store").send() => response.map_err(http_error)?,
    };
    if response.status().is_client_error() || response.status().is_server_error() {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("download speed probe returned HTTP {}", response.status()),
        ));
    }

    let mut stream = response.bytes_stream();
    let mut total = 0u64;
    let mut window_bytes = 0u64;
    let mut window_start = None;
    let mut last_bytes = 0u64;
    let mut last_elapsed = None;
    while let Some(next) = tokio::select! {
        () = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
        next = stream.next() => next,
    } {
        let chunk = next.map_err(http_error)?;
        let bytes = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
        total = total.saturating_add(bytes);
        if total < SPEED_WARMUP_BYTES {
            continue;
        }
        let now = Instant::now();
        let start = window_start.get_or_insert(now);
        window_bytes = window_bytes.saturating_add(bytes);
        if window_bytes >= SPEED_TAIL_BYTES {
            last_bytes = window_bytes;
            last_elapsed = Some(now.duration_since(*start));
            window_bytes = 0;
            window_start = Some(now);
        }
    }

    let (measured, elapsed) = if window_bytes >= SPEED_MIN_MEASURED_BYTES {
        let elapsed = window_start
            .map(|start| start.elapsed())
            .unwrap_or_default();
        (window_bytes, elapsed)
    } else if last_bytes > 0 {
        (last_bytes, last_elapsed.unwrap_or_default())
    } else {
        (total, Duration::from_nanos(1))
    };
    if measured < SPEED_MIN_MEASURED_BYTES {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("download probe returned only {measured} measured bytes"),
        ));
    }
    let elapsed = elapsed.as_secs_f64().max(0.001);
    Ok(((measured as f64 * 8.0) / elapsed / 1_000_000.0) as f32)
}

async fn probe_upload(
    client: &Client,
    cancellation: CancellationToken,
) -> Result<f32, PublicError> {
    let measurement = Arc::new(Mutex::new(UploadMeasurement::default()));
    let measured = measurement.clone();
    let body_stream = futures_util::stream::unfold(0usize, move |sent| {
        let measured = measured.clone();
        async move {
            if sent >= SPEED_UPLOAD_BYTES {
                return None;
            }
            let chunk_len = SPEED_UPLOAD_CHUNK_BYTES.min(SPEED_UPLOAD_BYTES - sent);
            if let Ok(mut state) = measured.lock() {
                state.note(u64::try_from(chunk_len).unwrap_or(u64::MAX), Instant::now());
            }
            Some((
                Ok::<Vec<u8>, std::io::Error>(vec![0u8; chunk_len]),
                sent.saturating_add(chunk_len),
            ))
        }
    });
    let response = tokio::select! {
        () = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
        response = client
            .post(SPEED_UPLOAD_URL)
            .header("Cache-Control", "no-store")
            .header("Content-Type", "application/octet-stream")
            .header("Content-Length", SPEED_UPLOAD_BYTES.to_string())
            .body(Body::wrap_stream(body_stream))
            .send() => response.map_err(http_error)?,
    };
    if response.status().is_client_error() || response.status().is_server_error() {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("upload speed probe returned HTTP {}", response.status()),
        ));
    }
    let (measured_bytes, elapsed) = measurement
        .lock()
        .map_err(|_| PublicError::new(ErrorCode::Internal, "upload measurement lock poisoned"))?
        .result();
    if measured_bytes < SPEED_MIN_MEASURED_BYTES || elapsed.is_zero() {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("upload probe measured only {measured_bytes} bytes"),
        ));
    }
    Ok(((measured_bytes as f64 * 8.0) / elapsed.as_secs_f64().max(0.001) / 1_000_000.0) as f32)
}

#[derive(Debug, Default)]
struct UploadMeasurement {
    total: u64,
    window_bytes: u64,
    window_start: Option<Instant>,
    last_bytes: u64,
    last_elapsed: Option<Duration>,
}

impl UploadMeasurement {
    fn note(&mut self, bytes: u64, now: Instant) {
        if bytes == 0 {
            return;
        }
        self.total = self.total.saturating_add(bytes);
        if self.total < SPEED_WARMUP_BYTES {
            return;
        }
        let start = self.window_start.get_or_insert(now);
        self.window_bytes = self.window_bytes.saturating_add(bytes);
        if self.window_bytes >= SPEED_TAIL_BYTES {
            self.last_bytes = self.window_bytes;
            self.last_elapsed = Some(now.duration_since(*start));
            self.window_bytes = 0;
            self.window_start = Some(now);
        }
    }

    fn result(&self) -> (u64, Duration) {
        if self.window_bytes >= SPEED_MIN_MEASURED_BYTES {
            let elapsed = self
                .window_start
                .map(|start| start.elapsed())
                .unwrap_or_default();
            return (self.window_bytes, elapsed);
        }
        if self.last_bytes > 0 {
            return (self.last_bytes, self.last_elapsed.unwrap_or_default());
        }
        (self.total, Duration::from_nanos(1))
    }
}

fn http_error(error: reqwest::Error) -> PublicError {
    PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "HTTP probe through test proxy failed",
    )
    .detail(error.to_string())
}

fn io_error(error: std::io::Error) -> PublicError {
    PublicError::new(
        ErrorCode::IoError,
        "server-test filesystem/process operation failed",
    )
    .detail(error.to_string())
}

fn public_error_text(error: &PublicError) -> String {
    match error.detail.as_deref() {
        Some(detail) if !detail.is_empty() => format!("{}: {detail}", error.message),
        _ => error.message.clone(),
    }
}

fn with_process_log(mut error: PublicError, process_log: &str) -> PublicError {
    let process_log = process_log.trim();
    if process_log.is_empty() {
        return error;
    }
    let detail = error.detail.take().unwrap_or_default();
    error.detail = Some(if detail.is_empty() {
        format!("sing-box: {process_log}")
    } else {
        format!("{detail}; sing-box: {process_log}")
    });
    error
}

#[cfg(test)]
mod tests {
    use super::{ServerTestMode, normalize_geoip, probe_latency_relaxed, proxy_client};
    use tokio::io::AsyncWriteExt;
    use tokio_util::sync::CancellationToken;

    /// A failure inside the test proxy is not application traffic.
    ///
    /// sing-box's HTTP forward turns a failed upstream into a local `502 Bad Gateway`. The relaxed
    /// discovery tier accepts any HTTP response, so routing the measurement over the HTTP half of
    /// the `mixed` inbound turned every dead node into a blue `reachable` row — measured on the live
    /// `tcp`+`headerType=http` rows, which all reported ~2 011 ms while the same sidecar reset the
    /// connection. The client speaks SOCKS to the same inbound instead, where a failed dial is a
    /// failed dial.
    #[tokio::test]
    async fn a_proxy_that_answers_502_is_not_a_reachable_node() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("a loopback listener");
        let port = listener.local_addr().expect("a bound port").port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let _ = socket
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                    .await;
            }
        });
        let client = proxy_client(port, ServerTestMode::Latency).expect("a test client");
        let result = probe_latency_relaxed(&client, CancellationToken::new()).await;
        assert!(
            result.is_err(),
            "a proxy-side 502 is not a reachable node: {result:?}"
        );
    }

    #[test]
    fn normalize_geoip_accepts_country_and_optional_city() {
        let geo =
            normalize_geoip(Some(" nl ".into()), Some(" Amsterdam ".into())).expect("valid geo");
        assert_eq!(geo.country_code, "NL");
        assert_eq!(geo.city.as_deref(), Some("Amsterdam"));

        let country_only = normalize_geoip(Some("jp".into()), None).expect("country-only geo");
        assert_eq!(country_only.country_code, "JP");
        assert_eq!(country_only.city, None);
    }

    #[test]
    fn normalize_geoip_rejects_invalid_country_code() {
        assert!(normalize_geoip(Some("unknown".into()), Some("X".into())).is_err());
        assert!(normalize_geoip(None, None).is_err());
    }
}
