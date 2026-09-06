use crate::singbox::{
    SingBoxInfo, compiler::compile_test_config, validate_config, validator::redact,
};
use futures_util::StreamExt;
use neko_domain::{ErrorCode, PublicError, ServerSpec};
use reqwest::{Body, Client, Proxy};
use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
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
const RELAXED_SPEED_TIMEOUT: Duration = Duration::from_secs(5);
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
        for drain in self.drains {
            let _ = tokio::time::timeout(Duration::from_millis(250), drain).await;
        }
        self.log
            .lock()
            .map_or_else(|_| String::new(), |log| log.text())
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
const RELAXED_SPEED_URL: &str = "http://cachefly.cachefly.net/1mb.test";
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
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ServerTester {
    sing_box: SingBoxInfo,
    root: Arc<PathBuf>,
}

impl ServerTester {
    #[must_use]
    pub fn new(sing_box: SingBoxInfo, runtime_dir: PathBuf) -> Self {
        Self {
            sing_box,
            root: Arc::new(runtime_dir.join("tests")),
        }
    }

    pub async fn test(
        &self,
        spec: &ServerSpec,
        mode: ServerTestMode,
        cancellation: CancellationToken,
    ) -> ServerTestResult {
        match self.run(spec, mode, cancellation).await {
            Ok(result) => result,
            Err(error) => ServerTestResult {
                error: Some(public_error_text(&error)),
                ..ServerTestResult::default()
            },
        }
    }

    async fn run(
        &self,
        spec: &ServerSpec,
        mode: ServerTestMode,
        cancellation: CancellationToken,
    ) -> Result<ServerTestResult, PublicError> {
        if cancellation.is_cancelled() {
            return Err(PublicError::new(
                ErrorCode::Cancelled,
                "server test cancelled",
            ));
        }
        std::fs::create_dir_all(self.root.as_ref()).map_err(io_error)?;
        set_private_dir(self.root.as_ref())?;

        let (process, proxy_port, test_dir) =
            self.start_test_proxy(spec, cancellation.clone()).await?;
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
                ServerTestMode::Speed => probe_speed_session(&client, cancellation.clone()).await,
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
    ) -> Result<(RunningTestProxy, u16, PathBuf), PublicError> {
        let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let test_dir = self.root.join(format!("{}-{sequence}", std::process::id()));
        std::fs::create_dir_all(&test_dir).map_err(io_error)?;
        set_private_dir(&test_dir)?;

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
            let config = compile_test_config(spec, port)
                .map_err(|message| PublicError::new(ErrorCode::SingBoxIncompatible, message))?;
            let config_path = test_dir.join(format!("config-{attempt}.json"));
            write_private_json(&config_path, &config)?;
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
    let proxy = Proxy::all(format!("http://127.0.0.1:{port}")).map_err(|error| {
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
                _ = cancellation.cancelled() => {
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
                _ = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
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
    let relaxed_down = tokio::time::timeout(
        RELAXED_SPEED_TIMEOUT,
        probe_download_url(client, RELAXED_SPEED_URL, cancellation.clone()),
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

    match probe_speed_strict_session(client, cancellation.clone()).await {
        Ok(result) if result.available => Ok(result),
        Ok(strict_result) => {
            if relaxed_latency.is_some() || relaxed_down.is_some() {
                Ok(ServerTestResult {
                    available: true,
                    strict: false,
                    latency_ms: relaxed_latency.or(strict_result.latency_ms),
                    speed_down_mbps: relaxed_down,
                    speed_up_mbps: None,
                    error: strict_result.error.map(|error| {
                        format!("strict speed probe failed after discovery success: {error}")
                    }),
                })
            } else {
                Ok(strict_result)
            }
        }
        Err(error) if error.code == ErrorCode::Cancelled => Err(error),
        Err(error) => {
            if relaxed_latency.is_some() || relaxed_down.is_some() {
                Ok(ServerTestResult {
                    available: true,
                    strict: false,
                    latency_ms: relaxed_latency,
                    speed_down_mbps: relaxed_down,
                    speed_up_mbps: None,
                    error: Some(format!(
                        "strict speed probe failed after discovery success: {}",
                        public_error_text(&error)
                    )),
                })
            } else {
                Err(error)
            }
        }
    }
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
            error: None,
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
        _ = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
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
        _ = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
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
        _ = cancellation.cancelled() => return Err(PublicError::new(ErrorCode::Cancelled, "server test cancelled")),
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

fn write_private_json(path: &Path, value: &serde_json::Value) -> Result<(), PublicError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        PublicError::new(ErrorCode::Internal, "failed to encode sing-box test config")
            .detail(error.to_string())
    })?;
    std::fs::write(path, bytes).map_err(io_error)?;
    set_private_file(path)
}

#[cfg(unix)]
fn set_private_file(path: &Path) -> Result<(), PublicError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(io_error)
}
#[cfg(not(unix))]
fn set_private_file(_path: &Path) -> Result<(), PublicError> {
    Ok(())
}

#[cfg(unix)]
fn set_private_dir(path: &Path) -> Result<(), PublicError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(io_error)
}
#[cfg(not(unix))]
fn set_private_dir(_path: &Path) -> Result<(), PublicError> {
    Ok(())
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
