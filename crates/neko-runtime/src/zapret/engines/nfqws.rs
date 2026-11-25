//! The Linux raw-tier engine: a supervised `nfqws` process (handbook §11.4, §12.2).
//!
//! It *runs* on Linux only, because `nfqws` is the Linux build of zapret's packet engine — but it is
//! *compiled* everywhere, so that the state machine below is exercised by the test suite on whatever
//! host a developer is using. [`crate::zapret::engines`] records why that is not a loosening of
//! ADR-0027 decision 2.
//!
//! # What the supervisor owns that the compiler does not
//!
//! The compiler emits only what the *strategy* says, and deliberately omits process-level flags.
//! Three consequences shape this module:
//!
//! * **`--qnum` is mandatory.** `nfqws` initialises `params.qnum = -1` on Linux, so an argv without
//!   it cannot bind a queue. The supervisor adds it.
//! * **Asset names resolve against the working directory.** `nfqws` opens hostlist and fake-payload
//!   paths verbatim (`hostlist.c` calls `fopen(filename)`, fake payloads go through
//!   `load_file_or_exit`) and never reads `EXEDIR` — `set_env_exedir` exists for zapret's shell
//!   scripts, not for the binary. The compiler emits `AssetRef::name`, so the engine is launched
//!   with the run directory as its working directory *and* has to fill that directory first.
//! * **The queue has to be fed.** `nfqws` binds a queue and does nothing else about it; the
//!   `queue num ... bypass` rule is [`crate::zapret::capture`]'s. Nothing about the process's argv
//!   can express it.
//!
//! # Why staging and steering live *here* and not in the caller
//!
//! Both are derived from the configuration, both are required for the process to do anything, and
//! both must be redone every time the process is started — including the rollback inside
//! `ZapretEngineSlot::restore`, which re-starts the *previous* configuration without the caller
//! being consulted. A caller that staged assets before calling `start` would get the rollback case
//! wrong, and the failure would be an engine running the new strategy's hostlists under the old
//! strategy's name. Owning both here makes them a function of the configuration the process is
//! actually launched with.
//!
//! The order is: stage, then steer, then spawn. Steering before spawning is safe because every rule
//! bypasses the queue (see [`crate::zapret::capture`]), so the window between the rule existing and
//! the process binding the queue is "the strategy is not filtering yet" rather than "packets are
//! dropped". A failure after the rule is installed removes it again.
//!
//! # What this module does *not* decide
//!
//! A lossy compile (`CompiledZapretConfig::is_lossless() == false`) is **not** refused here. The
//! caller has already had the chance to refuse or warn at §9.3 step 4, and 10 of the 21 parity
//! strategies legitimately need the dropped fields; refusing them at this layer would make those
//! strategies unrunnable rather than merely reported.

use crate::zapret::{
    CompiledZapretConfig, ZapretEngineHealth, ZapretEngineSupervisor, assets, capture::CaptureRule,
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
/// Matches zapret's own examples. It is passed to `--qnum` *and* to the capture rule from one field
/// of [`NfqwsEngine`], so the queue the engine binds and the queue the kernel feeds cannot drift.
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
    /// Where the capability-granted private copies are kept.
    runtime_dir: PathBuf,
    /// The engine's working directory: the directory holding the strategy's materialised assets
    /// under the names the compiled argv refers to.
    run_dir: PathBuf,
    /// The content-addressed store the assets are read from, `AppPaths::zapret_assets_dir()`.
    assets_dir: PathBuf,
    queue: u16,
    running: Option<Running>,
    /// The capture rule this engine installed, if any. Holding it is what makes removal possible
    /// after the process is gone.
    capture: Option<CaptureRule>,
    /// Why the engine is up but not doing its job, if it is.
    ///
    /// Only one cause exists today — a strategy that declares no capture window — and it is
    /// deliberately not an error: the engine *can* run, it just has nothing to filter, and §11.4's
    /// `Degraded` is the variant reserved for saying exactly that.
    degraded: Option<String>,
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
        assets_dir: impl Into<PathBuf>,
        queue: u16,
    ) -> Self {
        Self {
            binary: binary.into(),
            runtime_dir: runtime_dir.into(),
            run_dir: run_dir.into(),
            assets_dir: assets_dir.into(),
            queue,
            running: None,
            capture: None,
            degraded: None,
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
    ///
    /// Delegates to [`crate::zapret::exit::argv_with_queue`] rather than building the line here, so
    /// that a host engine and a container exit run **the same** command line — the queue flag is
    /// added in one place, and the queue number is also what the capture rule renders. Two places
    /// that spelled `--qnum` could disagree with the rule, and the failure would be an engine bound
    /// to a queue nothing feeds: alive, and desynchronising nothing.
    fn command_line(
        config: &CompiledZapretConfig,
        queue: u16,
    ) -> Result<Vec<OsString>, PublicError> {
        crate::zapret::exit::argv_with_queue(config, queue)
    }

    async fn start_inner(&mut self, config: CompiledZapretConfig) -> Result<(), PublicError> {
        if self.running.is_some() {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                "the nfqws engine is already running",
            ));
        }
        // Refuses a configuration built for another engine, before anything is staged: an argv from
        // the Windows engine names assets that this host has no reason to write.
        let argv = Self::command_line(&config, self.queue)?;
        self.degraded = None;

        // 1. Put the files the argv refers to where the engine will open them. The names are
        //    relative, so this also creates the working directory the process is launched in.
        let assets = config.assets().unwrap_or_default();
        assets::materialise(assets, &self.assets_dir, &self.run_dir)?;

        // 2. Feed the queue the engine is about to bind. A strategy that declared no window gets no
        //    rule — and the engine, if it starts, is degraded rather than healthy.
        let window = config.window().cloned().unwrap_or_default();
        match CaptureRule::install(self.queue, &window, &self.runtime_dir).await {
            Ok(rule) => self.capture = rule,
            Err(error) => return Err(error),
        }
        if self.capture.is_none() {
            self.degraded = Some(no_capture_window());
        }

        // 3. Start the process. From here on every failure path has to undo step 2.
        let mut running = match self.spawn_process(&argv) {
            Ok(running) => running,
            Err(error) => {
                self.unstage_quietly().await;
                self.degraded = None;
                return Err(error);
            }
        };

        match settle(&mut running, READINESS_GRACE).await {
            Ok(None) => {}
            Ok(Some(status)) => {
                let reason = summarise(&tail(&running.output));
                running.abort_drains();
                self.unstage_quietly().await;
                self.degraded = None;
                return Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    format!("the nfqws engine exited during startup: {status}"),
                )
                .detail(reason));
            }
            Err(error) => {
                running.abort_drains();
                self.unstage_quietly().await;
                self.degraded = None;
                return Err(error);
            }
        }

        self.running = Some(running);
        Ok(())
    }

    /// Launch the engine process with the run directory as its working directory.
    ///
    /// Split out so that the failure paths in [`Self::start_inner`] have exactly one place to undo
    /// the capture rule from, instead of one per `?`. Deliberately *not* `async`: spawning and
    /// taking the PID are synchronous, and the only thing that waits is [`settle`].
    fn spawn_process(&self, argv: &[OsString]) -> Result<Running, PublicError> {
        let elevated = elevation::zapret_engine_run_command(
            RawEngineKind::Nfqws,
            &self.binary,
            argv,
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
        Ok(Running {
            child,
            pid,
            privileged,
            output,
            drains,
        })
    }

    async fn stop_inner(&mut self) -> Result<(), PublicError> {
        self.degraded = None;
        if let Some(mut running) = self.running.take() {
            // `Child::start_kill` is the portable hard fallback. TERM first, without a shell, so the
            // engine can release the queue cleanly — the same order `RunningSlot::stop` uses.
            let mut term = Command::new("/bin/kill");
            term.args(["-TERM", &running.pid.to_string()]);
            let _ = term.status().await;
            if tokio::time::timeout(TERM_TIMEOUT, running.child.wait())
                .await
                .is_err()
            {
                let _ = running.child.start_kill();
                let _ = tokio::time::timeout(KILL_TIMEOUT, running.child.wait()).await;
            }
            running.abort_drains();
        }
        // The rule outlives the process unless it is removed here, and `health` can reap a dead
        // child without going through this function at all — so the rule is dropped on every stop,
        // not only on the stops that had a live process to kill.
        self.unstage().await
    }

    /// Remove the capture rule this engine installed, if it installed one.
    ///
    /// Succeeds when there is nothing to remove, which is what makes `Disable` after a crash — or
    /// after a strategy that declared no window — a success rather than an error.
    async fn unstage(&mut self) -> Result<(), PublicError> {
        match self.capture.take() {
            Some(rule) => rule.remove().await,
            None => Ok(()),
        }
    }

    /// Remove the capture rule while already returning a failure.
    ///
    /// The caller has to be told why the strategy did not start, not why the cleanup of a rule that
    /// never carried a packet also failed; that second failure is logged instead of replacing the
    /// first. `unstage` is still the one place that knows how to remove the rule.
    async fn unstage_quietly(&mut self) {
        if let Err(error) = self.unstage().await {
            tracing::warn!(
                target: "zapret_engine",
                message = %error.message,
                "could not remove the capture rule after a failed start"
            );
        }
    }

    /// Observe the child without blocking. Deliberately not `async`: `try_wait` never awaits, and
    /// keeping the work synchronous leaves the trait contract as the only `async` in the module.
    fn health_inner(&mut self) -> ZapretEngineHealth {
        let Some(running) = self.running.as_mut() else {
            return ZapretEngineHealth::Stopped;
        };
        match running.child.try_wait() {
            Ok(None) => match self.degraded.as_ref() {
                Some(reason) => ZapretEngineHealth::Degraded {
                    reason: reason.clone(),
                },
                None => ZapretEngineHealth::Running,
            },
            Ok(Some(status)) => {
                let error = PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    format!("the nfqws engine exited: {status}"),
                )
                .detail(summarise(&tail(&running.output)));
                // Reaping a process that has already died is not "stopping" it, and without this a
                // crashed engine could never be started again. The capture rule is *not* removed
                // here: this function cannot await, and the rule is removed by the next `stop`.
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

/// Why an engine holding a queue nothing feeds is not healthy.
///
/// Phrased as a consequence rather than as a validation failure, because the engine really did
/// start: what is missing is the strategy's own declaration, and the fix is to author one.
fn no_capture_window() -> String {
    "the strategy declares no capture window, so the engine holds a queue that nothing feeds"
        .to_owned()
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
mod tests;
