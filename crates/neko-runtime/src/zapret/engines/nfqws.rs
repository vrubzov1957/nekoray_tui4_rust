//! The Linux raw-tier engine: a supervised `nfqws` process (handbook §11.4, §12.2).
//!
//! Linux-only, because `nfqws` is the Linux build of zapret's packet engine. A build selects its
//! engine at compile time (ADR-0027 decision 2), so there is no reason to carry a Windows or macOS
//! variant of this file.
//!
//! # What the supervisor owns that the compiler does not
//!
//! The compiler emits only what the *strategy* says, and deliberately omits process-level flags.
//! Two consequences shape this module:
//!
//! * **`--qnum` is mandatory.** `nfqws` initialises `params.qnum = -1` on Linux, so an argv without
//!   it cannot bind a queue. The supervisor adds it.
//! * **Asset names resolve against the working directory.** `nfqws` opens hostlist and fake-payload
//!   paths verbatim (`hostlist.c` calls `fopen(filename)`, fake payloads go through
//!   `load_file_or_exit`) and never reads `EXEDIR` — `set_env_exedir` exists for zapret's shell
//!   scripts, not for the binary. The compiler emits `AssetRef::name`, so the engine is launched
//!   with the run directory as its working directory.
//!
//! # What this module does *not* decide
//!
//! A lossy compile (`CompiledZapretConfig::is_lossless() == false`) is **not** refused here. The
//! caller has already had the chance to refuse or warn at §9.3 step 4, and 10 of the 21 parity
//! strategies legitimately need the dropped fields; refusing them at this layer would make those
//! strategies unrunnable rather than merely reported.

use crate::zapret::{
    CompileTarget, CompiledZapretConfig, ZapretEngineHealth, ZapretEngineSupervisor,
};
use neko_domain::{ErrorCode, PublicError, RawEngineKind};
use neko_platform::elevation;
use std::{
    ffi::OsString,
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    process::{Child, Command},
    task::JoinHandle,
};

/// The NFQUEUE number `nfqws` binds when the caller does not choose one.
///
/// Matches zapret's own examples. It must stay in sync with whatever installs the capture rule.
pub const DEFAULT_QUEUE: u16 = 200;

/// How long the engine gets to prove it survived startup.
///
/// `nfqws` fails fast — a bad port filter, an unknown mode or a missing capability all exit during
/// startup — so a short window is enough to turn "started" into "did not immediately die". This is
/// a liveness check, not proof that packets are being captured; that is what
/// [`ZapretEngineHealth::Degraded`] is reserved for once the capture rule exists.
const READINESS_GRACE: Duration = Duration::from_millis(750);

/// How much of the engine's own output is kept for diagnostics.
const MAX_TAIL_LINES: usize = 40;

/// How long a polite termination gets before the process is killed.
const TERM_TIMEOUT: Duration = Duration::from_secs(3);
const KILL_TIMEOUT: Duration = Duration::from_secs(2);

/// A supervised `nfqws` process.
#[derive(Debug)]
pub struct NfqwsEngine {
    /// The resolved engine binary, as handed to `neko-platform` for privilege handling.
    binary: PathBuf,
    /// Where the capability-granted private copy is kept.
    runtime_dir: PathBuf,
    /// The engine's working directory: the directory holding the strategy's materialised assets
    /// under the names the compiled argv refers to.
    run_dir: PathBuf,
    queue: u16,
    running: Option<Running>,
}

#[derive(Debug)]
struct Running {
    child: Child,
    pid: u32,
    /// Whether this process must be signalled through the privilege boundary. Recorded because the
    /// runtime journal needs it to reap an engine orphaned by a crash: the capability path runs the
    /// copy as the ordinary user (`false`), the `pkexec`/`sudo` fallback does not (`true`), and a
    /// journal that guessed wrong would either fail to stop the engine or ask for authorization it
    /// does not need.
    privileged: bool,
    /// Bounded tail of the engine's stdout/stderr, for a useful failure message.
    output: Arc<Mutex<Vec<String>>>,
    drains: Vec<JoinHandle<()>>,
}

impl NfqwsEngine {
    #[must_use]
    pub fn new(
        binary: impl Into<PathBuf>,
        runtime_dir: impl Into<PathBuf>,
        run_dir: impl Into<PathBuf>,
        queue: u16,
    ) -> Self {
        Self {
            binary: binary.into(),
            runtime_dir: runtime_dir.into(),
            run_dir: run_dir.into(),
            queue,
            running: None,
        }
    }

    /// The NFQUEUE number this engine binds, which the capture rule must match.
    #[must_use]
    pub const fn queue(&self) -> u16 {
        self.queue
    }

    /// Everything the engine has printed so far, newest last.
    #[must_use]
    pub fn output_tail(&self) -> Vec<String> {
        self.running
            .as_ref()
            .map(|running| tail(&running.output))
            .unwrap_or_default()
    }

    /// The full command line: the strategy's argv plus the process-level flags it cannot know.
    fn command_line(
        config: &CompiledZapretConfig,
        queue: u16,
    ) -> Result<Vec<OsString>, PublicError> {
        let mut argv = nfqws_argv(config)?;
        let mut full = Vec::with_capacity(argv.len() + 1);
        full.push(OsString::from(format!("--qnum={queue}")));
        full.append(&mut argv);
        Ok(full)
    }

    async fn start_inner(&mut self, config: CompiledZapretConfig) -> Result<(), PublicError> {
        if self.running.is_some() {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                "the nfqws engine is already running",
            ));
        }
        // The asset names in the argv are relative, so a missing run directory is not a warning: the
        // engine would start and then fail to open every hostlist it was given.
        if !self.run_dir.is_dir() {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "the nfqws run directory does not exist; materialise the strategy assets first",
            )
            .detail(self.run_dir.display().to_string()));
        }
        let argv = Self::command_line(&config, self.queue)?;
        let elevated = elevation::zapret_engine_run_command(
            RawEngineKind::Nfqws,
            &self.binary,
            &argv,
            &self.runtime_dir,
        )?;
        let privileged = elevated.process_privileged;

        let mut command = Command::new(&elevated.program);
        command.args(&elevated.args);
        for (key, value) in &elevated.env {
            command.env(key, value);
        }
        command
            .current_dir(&self.run_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = command.spawn().map_err(|error| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "failed to start the nfqws engine",
            )
            .detail(error.to_string())
        })?;
        let pid = child.id().ok_or_else(|| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "the nfqws PID is unavailable",
            )
        })?;

        let output = Arc::new(Mutex::new(Vec::new()));
        let mut drains = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            drains.push(spawn_drain(stdout, Arc::clone(&output), "stdout"));
        }
        if let Some(stderr) = child.stderr.take() {
            drains.push(spawn_drain(stderr, Arc::clone(&output), "stderr"));
        }
        let mut running = Running {
            child,
            pid,
            privileged,
            output,
            drains,
        };

        if let Some(status) = settle(&mut running, READINESS_GRACE).await? {
            let reason = summarise(&tail(&running.output));
            running.abort_drains();
            return Err(PublicError::new(
                ErrorCode::ExternalProcessFailed,
                format!("the nfqws engine exited during startup: {status}"),
            )
            .detail(reason));
        }

        self.running = Some(running);
        Ok(())
    }

    async fn stop_inner(&mut self) -> Result<(), PublicError> {
        let Some(mut running) = self.running.take() else {
            // Not running is a success: a `Disable` after a crash must not become an error.
            return Ok(());
        };
        // `Child::start_kill` is the portable hard fallback. TERM first, without a shell, so the
        // engine can release the queue cleanly — the same order `RunningSlot::stop` uses.
        let mut term = Command::new("/bin/kill");
        term.args(["-TERM", &running.pid.to_string()]);
        let _ = term.status().await;
        if tokio::time::timeout(TERM_TIMEOUT, running.child.wait())
            .await
            .is_ok()
        {
            running.abort_drains();
            return Ok(());
        }
        let _ = running.child.start_kill();
        let _ = tokio::time::timeout(KILL_TIMEOUT, running.child.wait()).await;
        running.abort_drains();
        Ok(())
    }

    /// Observe the child without blocking. Deliberately not `async`: `try_wait` never awaits, and
    /// keeping the work synchronous leaves the trait contract as the only `async` in the module.
    fn health_inner(&mut self) -> ZapretEngineHealth {
        let Some(running) = self.running.as_mut() else {
            return ZapretEngineHealth::Stopped;
        };
        match running.child.try_wait() {
            Ok(None) => ZapretEngineHealth::Running,
            Ok(Some(status)) => {
                let error = PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    format!("the nfqws engine exited: {status}"),
                )
                .detail(summarise(&tail(&running.output)));
                // Reaping a process that has already died is not "stopping" it, and without this a
                // crashed engine could never be started again.
                if let Some(mut dead) = self.running.take() {
                    dead.abort_drains();
                }
                ZapretEngineHealth::Failed { error }
            }
            Err(error) => ZapretEngineHealth::Failed {
                error: PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "cannot observe the nfqws engine",
                )
                .detail(error.to_string()),
            },
        }
    }
}

impl ZapretEngineSupervisor for NfqwsEngine {
    async fn start(&mut self, config: CompiledZapretConfig) -> Result<(), PublicError> {
        self.start_inner(config).await
    }

    async fn stop(&mut self) -> Result<(), PublicError> {
        self.stop_inner().await
    }

    /// `unused_async_trait_impl` fires because observing the child is a synchronous `try_wait`; the
    /// trait (§11.4) declares `async fn`, so the signature is not this module's to change.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    async fn health(&mut self) -> ZapretEngineHealth {
        self.health_inner()
    }

    fn pid(&self) -> Option<u32> {
        self.running.as_ref().map(|running| running.pid)
    }

    fn privileged(&self) -> bool {
        // No process means nothing to signal through the privilege boundary, and `false` is the
        // safe answer: recovery would use a plain `kill`, which is exactly right when there is no
        // elevated process to kill.
        self.running
            .as_ref()
            .is_some_and(|running| running.privileged)
    }
}

impl Running {
    fn abort_drains(&mut self) {
        for drain in self.drains.drain(..) {
            drain.abort();
        }
    }
}

/// The compiled argv, or a refusal naming what was handed over instead.
fn nfqws_argv(config: &CompiledZapretConfig) -> Result<Vec<OsString>, PublicError> {
    match config {
        CompiledZapretConfig::Argv(compiled) if compiled.target == CompileTarget::NfqwsArgv => {
            Ok(compiled.argv.clone())
        }
        other => Err(PublicError::new(
            ErrorCode::InvalidArgument,
            format!(
                "the nfqws engine runs from an nfqws argv, but was given a {:?} configuration",
                other.target()
            ),
        )),
    }
}

/// Wait up to `grace` for the child to exit. `Ok(Some(_))` means it died; `Ok(None)` means it
/// survived the window.
async fn settle(
    running: &mut Running,
    grace: Duration,
) -> Result<Option<std::process::ExitStatus>, PublicError> {
    let deadline = tokio::time::Instant::now() + grace;
    loop {
        match running.child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) => {}
            Err(error) => {
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "cannot observe the nfqws engine during startup",
                )
                .detail(error.to_string()));
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(None);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Keep reading one stream so the child never blocks on a full pipe, retaining a bounded tail.
fn spawn_drain<R>(
    stream: R,
    output: Arc<Mutex<Vec<String>>>,
    stream_name: &'static str,
) -> JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(stream).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let line: String = line.chars().take(500).collect();
            tracing::info!(target: "zapret_engine", stream = stream_name, message = %line);
            if let Ok(mut buffer) = output.lock() {
                if buffer.len() >= MAX_TAIL_LINES {
                    buffer.remove(0);
                }
                buffer.push(line);
            }
        }
    })
}

fn tail(output: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    output
        .lock()
        .map(|buffer| buffer.clone())
        .unwrap_or_default()
}

/// The engine's own words, so a failure is actionable rather than just a status code.
fn summarise(lines: &[String]) -> String {
    if lines.is_empty() {
        return "the engine produced no output".to_owned();
    }
    lines.join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zapret::{CompiledArgv, IncompatibleField};

    fn argv_config(target: CompileTarget, argv: &[&str]) -> CompiledZapretConfig {
        CompiledZapretConfig::Argv(CompiledArgv {
            target,
            argv: argv.iter().map(OsString::from).collect(),
            dropped: Vec::new(),
        })
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nekotui-nfqws-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn the_queue_number_is_added_and_the_strategy_argv_follows_it() {
        // `nfqws` defaults `params.qnum` to -1 on Linux, so an argv without this flag cannot bind a
        // queue. The flag must also come first, before the first profile.
        let config = argv_config(CompileTarget::NfqwsArgv, &["--filter-tcp=443", "--new"]);
        let full = NfqwsEngine::command_line(&config, 200).expect("a command line");
        let rendered: Vec<String> = full
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            rendered,
            vec!["--qnum=200", "--filter-tcp=443", "--new"],
            "the queue flag is prepended and the strategy argv is untouched"
        );
    }

    #[test]
    fn the_queue_number_is_the_one_the_engine_was_constructed_with() {
        let config = argv_config(CompileTarget::NfqwsArgv, &[]);
        let full = NfqwsEngine::command_line(&config, 4321).expect("a command line");
        assert_eq!(full[0].to_string_lossy(), "--qnum=4321");
        assert_eq!(full.len(), 1, "nothing is invented beyond the queue flag");
    }

    #[test]
    fn a_configuration_for_another_engine_is_refused() {
        // A winws argv or a zapretd document reaching the Linux engine is a wiring bug, and running
        // either through `nfqws` would be nonsense rather than a harmless no-op.
        for config in [
            argv_config(CompileTarget::WinwsArgv, &["--wf-tcp=443"]),
            CompiledZapretConfig::Toml(crate::zapret::CompiledToml {
                toml: String::new(),
                dropped: Vec::new(),
            }),
        ] {
            let error = nfqws_argv(&config).expect_err("wrong engine");
            assert_eq!(error.code, ErrorCode::InvalidArgument);
            assert!(error.message.contains("nfqws argv"), "{error:?}");
        }
    }

    #[test]
    fn a_lossy_configuration_is_still_runnable() {
        // The caller already decided to accept the drops at §9.3 step 4. Refusing here would make
        // the 10 of 21 parity strategies that need them permanently unrunnable.
        let config = CompiledZapretConfig::Argv(CompiledArgv {
            target: CompileTarget::NfqwsArgv,
            argv: vec![OsString::from("--filter-tcp=443")],
            dropped: vec![IncompatibleField {
                profile: "probe / profile 0 (p1)".to_owned(),
                op: "0 (tamper)".to_owned(),
                reason: "no argv spelling".to_owned(),
            }],
        });
        let full = NfqwsEngine::command_line(&config, 200).expect("a command line");
        assert_eq!(full.len(), 2);
    }

    #[test]
    fn the_engine_reports_its_queue_and_has_no_pid_before_it_starts() {
        let dir = temp_dir("accessors");
        let engine = NfqwsEngine::new("/usr/bin/false", &dir, &dir, DEFAULT_QUEUE);
        assert_eq!(engine.queue(), DEFAULT_QUEUE);
        assert_eq!(engine.pid(), None);
        assert!(engine.output_tail().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stopping_an_engine_that_never_started_succeeds() {
        let dir = temp_dir("stop-idle");
        let mut engine = NfqwsEngine::new("/usr/bin/false", &dir, &dir, DEFAULT_QUEUE);
        engine.stop().await.expect("nothing to release");
        assert_eq!(engine.health().await, ZapretEngineHealth::Stopped);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_missing_run_directory_is_refused_before_the_engine_is_spawned() {
        // The asset names in the argv are relative, so starting without the run directory would
        // produce an engine that cannot open any hostlist it was handed.
        let dir = temp_dir("no-run-dir");
        let missing = dir.join("absent");
        let mut engine = NfqwsEngine::new("/usr/bin/false", &dir, &missing, DEFAULT_QUEUE);
        let error = engine
            .start(argv_config(CompileTarget::NfqwsArgv, &[]))
            .await
            .expect_err("a missing run directory is refused");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert!(error.message.contains("run directory"), "{error:?}");
        assert_eq!(engine.pid(), None, "nothing was spawned");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_summary_reports_when_there_was_no_output() {
        assert_eq!(summarise(&[]), "the engine produced no output");
        assert_eq!(
            summarise(&["bad port filter".to_owned(), "exit 1".to_owned()]),
            "bad port filter | exit 1"
        );
    }
}
