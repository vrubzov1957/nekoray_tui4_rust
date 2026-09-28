//! The macOS raw-tier engine: the system `zapretd` daemon, driven over its control socket
//! (handbook §11.4, §12.3; ADR-0029).
//!
//! It *runs* on macOS only, but it is *compiled* everywhere for the same reason
//! [`crate::zapret::engines::nfqws`] is: the state machine below is the part worth testing, and
//! gating the module to `target_os = "macos"` would make it untestable on the host a Linux or
//! Windows developer sits at. Every platform-dependent step refuses on the wrong host by itself —
//! [`neko_platform::elevation::zapret_daemon_commands`] is `UnsupportedEnvironment` off macOS, and
//! the control socket simply does not exist.
//!
//! # What is different about this engine
//!
//! `nfqws` is a child process this supervisor owns. `zapretd` is a **system `LaunchDaemon`**: it is
//! started by launchd at boot, it runs as root, it outlives the process that activated a strategy,
//! and there is no `Child` handle to hold. Three consequences shape this module:
//!
//! * **The only handle is the socket.** `start` and `stop` are requests, not signals, and
//!   [`Self::pid`] is the pid the daemon *reports* rather than one we observed.
//! * **`stop` is always sent.** There is no "we are not running, nothing to do" shortcut: a daemon
//!   left steering traffic by a previous session, or by a crash of ours, is exactly the state a
//!   `Disable` has to clear. An unreachable daemon is still a success — that is "nothing to stop",
//!   not a failure.
//! * **Activation crosses the privilege boundary.** The daemon's `use` takes the *name* of a
//!   strategy installed in its own root-owned directory, so installing the document needs one
//!   authorization. See the next section for why that is not a design mistake.
//!
//! # Activation, measured
//!
//! Handbook §11.4 describes `start` as "write the TOML to the daemon's data directory and send
//! `use <path>`". Measurement says neither half works, and the halves fail for unrelated reasons
//! (ADR-0029 §1, §2 and §5):
//!
//! | What §11.4 assumes | What upstream v0.2.0 does |
//! |---|---|
//! | The data directory is writable by the caller | `install-daemon` creates it root:wheel `0755` |
//! | `use` takes a document path | `checkStrategyName` refuses a path, and `underDir` confines the name to `<data>/strategies` |
//! | A list or fake reference is resolved against the data directory | `resolveList` returns an absolute name as given; `LoadFake` skips the `fakes/` join for one |
//! | The job can be loaded before a strategy exists | `Daemon.Run` loads the strategy *before* it binds the socket, and its default `cloud-gaming` is not ours, so such a job exits and is restarted forever |
//!
//! So the split is forced, and it is the split this module implements:
//!
//! ```text
//! assets   -> the caller's own run directory, referenced by ABSOLUTE path in the document
//! document -> installed as root into <data>/strategies/nekotui-active.toml, then `use nekotui-active`
//! jobs     -> installed and loaded only once a document exists to name
//! datapath -> `start`, which is a separate command from `use` and the one that actually steers
//! ```
//!
//! The last line is the one that is easy to miss, and missing it is silent: `use` succeeds against a
//! daemon whose datapath is down, so an activation that stops there reports a running engine on a
//! machine that is still blocked. Upstream's `start` is idempotent and waits for the datapath, so it
//! is sent on every activation.
//!
//! The name is fixed ([`neko_platform::zapret_daemon::STRATEGY_NAME`]) rather than derived from the
//! document's bytes, for two reasons that point the same way: the plist has to name a strategy, and
//! it is rendered before the first activation exists — and a name derived from content would make a
//! daemon restart fall back to whichever name the plist still held, silently reverting the user's
//! choice. A fixed name means a restart resumes the document the user last activated.
//!
//! What a fixed name costs is that the document is *replaced* rather than added, so
//! [`Self::ensure_daemon`] compares bytes before spending an authorization. That comparison is what
//! keeps re-activating the same strategy — and the slot's rollback to the previous one — prompt-free.
//!
//! # What this module does not own
//!
//! The daemon job is *installed* lazily rather than by a separate one-time command, which is a
//! deliberate departure from §12.3's "the job is installed once, before the first `start`". The
//! measurement above is why: the job cannot be loaded until a strategy document exists, and only
//! `start` has one. Installing the job anyway would produce a launchd throttle loop with no socket —
//! a failure that looks like "the daemon is broken" rather than "the order was wrong".

use crate::zapret::{
    CompiledToml, CompiledZapretConfig, ZapretCtlClient, ZapretEngineHealth,
    ZapretEngineSupervisor, ZapretPlacement, ZapretdStatus, ZapretdUse, assets,
    compiler::rebase_assets,
};
use neko_domain::{ErrorCode, PublicError};
use neko_platform::{
    elevation::{self, ElevatedCommand},
    zapret_daemon::{self, BOOTSTRAP_STEP, DaemonStep, STRATEGY_NAME, ZapretSystemPaths},
};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::process::ChildStderr;

/// The file name of the staged document inside the strategy's run directory.
///
/// The daemon never opens this copy — it opens the installed one — but the staged copy is what the
/// installer reads and what a diagnostic can diff against.
pub const STAGED_DOCUMENT: &str = "active-strategy.toml";

/// The staged plists, so [`neko_platform::zapret_daemon::install_steps`] has files to copy.
const STAGED_DAEMON_PLIST: &str = "dev.nekotui.zapretd.plist";
const STAGED_GUARD_PLIST: &str = "dev.nekotui.zapretd.guard.plist";

/// How long a freshly bootstrapped job gets to bind its control socket.
///
/// `launchctl bootstrap` returns once the job is loaded, not once the daemon is listening, and the
/// daemon does real work before it binds — it runs a capability probe whose own budget is seconds.
/// Bounded rather than unbounded, so a daemon that fails to come up reports the failure instead of
/// hanging the caller; the daemon's own log is named in the error.
const BOOTSTRAP_GRACE: Duration = Duration::from_secs(10);

/// How often the socket is re-checked during [`BOOTSTRAP_GRACE`].
const BOOTSTRAP_POLL: Duration = Duration::from_millis(250);

/// How long an embedded `zapretd` gets to exit after `SIGTERM` before it is killed outright.
const CHILD_REAP_WAIT: Duration = Duration::from_secs(3);

/// A supervised `zapretd` daemon.
#[derive(Debug)]
pub struct ZapretdEngine {
    /// The resolved `zapretd` binary, for the stale-daemon check.
    ///
    /// Not used to start anything: launchd owns the process. It is the *identity* the daemon must
    /// report back, which is the only way to detect a swapped or stale copy (ADR-0029 §4).
    binary: PathBuf,
    /// Where the authorization helper is kept. Unused on this path — no elevated process is
    /// launched — but required by the shared elevation API.
    runtime_dir: PathBuf,
    /// Where the strategy's document and its assets are staged, under the strategy's own
    /// subdirectory. User-owned, and **stable**: the installed document refers to the staged assets
    /// by absolute path, so the daemon re-reads them after its own restart.
    run_dir: PathBuf,
    /// The content-addressed store the assets are read from, `AppPaths::zapret_assets_dir()`.
    assets_dir: PathBuf,
    /// The daemon's locations: the fixed system paths in [`ZapretPlacement::Service`], or the
    /// app-owned ones in [`ZapretPlacement::Embed`].
    paths: ZapretSystemPaths,
    /// Whether the daemon is this process's child or the installed system service (D1).
    placement: ZapretPlacement,
    /// The control socket.
    client: ZapretCtlClient,
    /// The foreground child, in [`ZapretPlacement::Embed`] only. `None` in service mode, where there
    /// is no child to hold — the daemon is launchd's.
    child: Option<tokio::process::Child>,
    /// What we activated, if anything. `None` means this supervisor never got a strategy live.
    active: Option<Active>,
}

/// A strategy this supervisor installed and activated.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Active {
    /// The name the document is installed under, which is also what `use` took.
    name: String,
    /// The document inside the daemon's strategies directory.
    installed: PathBuf,
    /// The daemon's pid at the moment `use` succeeded.
    pid: u32,
    /// The daemon that answered was the binary this installation resolved.
    ///
    /// Recorded rather than re-checked on every observation: it is a property of *which* daemon is
    /// installed, and asking on every health poll would double the socket traffic to re-learn a
    /// constant. A daemon replaced under us is caught by the pid changing.
    binary_matches: bool,
}

impl ZapretdEngine {
    /// Build the engine around the binary `info` resolved and the daemon's fixed locations.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidArgument`] when the binary path is not absolute, which is a
    /// wiring bug rather than a missing file — the resolver only ever returns an absolute path.
    pub fn new(
        binary: impl Into<PathBuf>,
        runtime_dir: impl Into<PathBuf>,
        run_dir: impl Into<PathBuf>,
        assets_dir: impl Into<PathBuf>,
        paths: ZapretSystemPaths,
        placement: ZapretPlacement,
    ) -> Result<Self, PublicError> {
        let binary = binary.into();
        if !binary.is_absolute() {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "the zapretd binary path must be absolute",
            ));
        }
        let client = ZapretCtlClient::new(paths.socket_path.clone());
        Ok(Self {
            binary,
            runtime_dir: runtime_dir.into(),
            run_dir: run_dir.into(),
            assets_dir: assets_dir.into(),
            paths,
            placement,
            child: None,
            client,
            active: None,
        })
    }

    /// The control socket this engine drives.
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        self.client.socket_path()
    }

    /// The strategy name currently installed, if any.
    #[must_use]
    pub fn active_name(&self) -> Option<&str> {
        self.active.as_ref().map(|active| active.name.as_str())
    }

    /// Stage the strategy, install its document, and get it actually steering traffic.
    ///
    /// The last step is `start`, not `use`. `use` only loads a strategy into the daemon; it does not
    /// bring the datapath up, so an activation that stopped at `use` would report success on a
    /// machine that is still blocked. See [`ZapretCtlClient::start`] for the measurement.
    async fn start_inner(&mut self, config: CompiledZapretConfig) -> Result<(), PublicError> {
        if self.active.is_some() {
            return Err(PublicError::new(
                ErrorCode::RuntimeConflict,
                "the zapret daemon is already running a strategy from this process",
            ));
        }
        let document = zapretd_document(&config)?;
        let staged = self.stage(document)?;
        match self.placement {
            ZapretPlacement::Service => self.ensure_daemon(&staged).await?,
            ZapretPlacement::Embed => self.start_embedded(&staged).await?,
        }

        // The authorization is spent. From here a failure leaves an installed document and a loaded
        // job, which is a state the next attempt can recover from without a second prompt.
        let name = STRATEGY_NAME;
        let reply = self.client.use_strategy(name).await?;
        tracing::info!(
            target: "zapret_engine",
            name = %name,
            summary = %summarise_use(&reply),
            "activated a strategy on the zapret daemon"
        );
        // `use` switched the strategy; it did **not** bring the datapath up and never can — see
        // [`ZapretCtlClient::start`]. Without this call an activation that follows any `stop` leaves
        // the machine unprotected while the slot reports a running engine, because `use` is happy to
        // load a strategy into a daemon whose datapath is down. That is not a hypothetical: it is
        // what a session that ended badly, a `zaprctl stop`, or our own `Disable` leaves behind.
        //
        // `start` is idempotent and answers with the whole status, so it is sent unconditionally and
        // stands in for the `status` read that used to be here — one round trip, not two. It also
        // closes the bring-up race the first activation used to lose: the daemon starts the datapath
        // *after* `use` returns (measured: 323 ms later), so a `status` read at that moment reported
        // "the datapath is not active" for a daemon that was about to be perfectly healthy. `start`
        // waits for `running`, so what is recorded here is the datapath's real state.
        let status = self.client.start().await?;
        let pid = daemon_pid(&status)?;
        let binary_matches = self.daemon_is_ours().await;
        self.active = Some(Active {
            name: name.to_owned(),
            installed: staged.installed,
            pid,
            binary_matches,
        });
        Ok(())
    }

    /// Start the daemon as an owned foreground child (embed mode).
    ///
    /// Unlike [`Self::ensure_daemon`] nothing here crosses the privilege boundary for the
    /// *document*: the data directory belongs to this process, so the strategy is written directly.
    /// The only authorization is the one [`elevation::zapretd_foreground_command`] takes to run the
    /// root `zapretd` itself.
    async fn start_embedded(&mut self, staged: &Staged) -> Result<(), PublicError> {
        let bytes = std::fs::read(&staged.staged).map_err(|error| {
            PublicError::new(
                ErrorCode::IoError,
                "cannot read the staged strategy document",
            )
            .detail(format!("{}: {error}", staged.staged.display()))
        })?;
        write_file(&staged.installed, &bytes)?;
        self.spawn_child().await
    }

    /// Spawn `zapretd --foreground` and wait for its control socket.
    async fn spawn_child(&mut self) -> Result<(), PublicError> {
        // Building the command first is what takes the single authorization (it refreshes the sudo
        // lease), so the guard below can ride on it with plain `sudo -n` and cost no second prompt.
        let command = elevation::zapretd_foreground_command(
            &self.binary,
            &self.paths.data_dir,
            &self.paths.socket_path,
            self.paths.anchor,
            STRATEGY_NAME,
            &self.runtime_dir,
        )?;
        // Before the child exists: if a previous embed child was SIGKILLed with its pf rules loaded,
        // flushing them here is the difference between a clean bring-up and a stale port window.
        self.flush_orphaned_anchor().await;
        tracing::info!(
            target: "zapret_engine",
            socket = %self.paths.socket_path.display(),
            "starting the embedded zapret daemon"
        );
        let mut child = tokio::process::Command::new(&command.program)
            .args(&command.args)
            .envs(&command.env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // Piped, and drained immediately for the whole life of the child: a daemon that logs to
            // stderr with nobody reading the pipe blocks once the kernel buffer fills, so the pipe
            // has to be consumed while the child runs — and consuming it is what lets a child that
            // dies explain itself instead of leaving us to time out and blame the socket.
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "cannot start the embedded zapret daemon",
                )
                .detail(format!("{}: {error}", command.program.display()))
            })?;
        let stderr_sink = Arc::new(Mutex::new(String::new()));
        drain_child_stderr(child.stderr.take(), Arc::clone(&stderr_sink));
        self.child = Some(child);
        if let Err(error) = self.await_socket().await {
            return Err(describe_embed_failure(
                error,
                &stderr_sink,
                self.paths.anchor,
            ));
        }
        Ok(())
    }

    /// Flush the embed anchor if a `SIGKILL`ed embed child left rules in it — best effort.
    ///
    /// This is the embed-mode replacement for the guard **job** upstream installs with the service:
    /// macOS has no `PR_SET_PDEATHSIG` and a process killed with `SIGKILL` runs no drop handler, so an
    /// embedded `zapretd` can die with its pf rules still installed. The job cannot exist here (it
    /// would be a launchd job, which embed mode refuses by construction), so the dead-man's switch is
    /// this one shot, run while we already hold a sudo lease.
    ///
    /// Nothing here can fail the start: upstream's `guard` deliberately does nothing when a daemon
    /// holds the instance lock (an *alive* orphan is a live daemon, not a black hole) and answers
    /// success when there is nothing to flush. A refusal — a stale lease, a missing binary — is logged
    /// rather than raised, because the alternative is refusing to start the raw tier over a cleanup
    /// that is only ever an improvement over the state we found.
    async fn flush_orphaned_anchor(&self) {
        let command = match elevation::zapretd_guard_command(
            &self.binary,
            &self.paths.data_dir,
            self.paths.anchor,
        ) {
            Ok(command) => command,
            Err(error) => {
                tracing::debug!(
                    target: "zapret_engine",
                    message = %error.message,
                    "not flushing the embed anchor: the guard command is unavailable"
                );
                return;
            }
        };
        let outcome = tokio::process::Command::new(&command.program)
            .args(&command.args)
            .envs(&command.env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        match outcome {
            Ok(status) if status.success() => {
                tracing::debug!(
                    target: "zapret_engine",
                    anchor = %self.paths.anchor,
                    "the embed anchor guard found nothing to undo (or undid it)"
                );
            }
            Ok(status) => {
                tracing::warn!(
                    target: "zapret_engine",
                    anchor = %self.paths.anchor,
                    status = %status,
                    "the embed anchor guard reported a failure; a stale anchor may survive"
                );
            }
            Err(error) => {
                tracing::debug!(
                    target: "zapret_engine",
                    message = %error,
                    "the embed anchor guard could not run"
                );
            }
        }
    }

    /// Put the strategy's files where the document says they are, and render the document.
    ///
    /// The run directory is fixed (`<run_dir>/active`) rather than per-strategy: the installed
    /// document carries absolute paths into it, and it has to keep pointing at the same place across
    /// a daemon restart, which re-reads the document on its own. Only one strategy is active at a
    /// time, so nothing is lost by reusing the directory, and `materialise` overwrites each asset.
    fn stage(&self, document: &CompiledToml) -> Result<Staged, PublicError> {
        let strategy_dir = self.run_dir.join("active");
        // The assets first: `rebase_assets` needs the directory to exist to produce paths into it,
        // and `materialise` is what creates it.
        assets::materialise(document.assets.as_slice(), &self.assets_dir, &strategy_dir)?;
        let rebased = rebase_assets(&document.toml, &strategy_dir)?;
        let staged = strategy_dir.join(STAGED_DOCUMENT);
        write_file(&staged, rebased.as_bytes())?;
        let installed = zapret_daemon::strategy_document_path(&self.paths, STRATEGY_NAME)?;
        Ok(Staged { staged, installed })
    }

    /// Make the daemon able to run `staged`, spending at most one authorization.
    ///
    /// Three independent things can be missing, and each is checked against the world rather than
    /// remembered, so this is idempotent and self-healing after an upgrade:
    ///
    /// * the **plists**, when they are absent or differ from what this build renders;
    /// * the **document**, when its installed bytes differ from the staged ones;
    /// * the **loaded jobs**, when nothing is answering on the control socket.
    ///
    /// All the steps are handed to [`elevation::zapret_daemon_commands`] in one call, so one
    /// authorization covers the whole repair — and a re-activation of an unchanged strategy, or the
    /// slot's rollback to the previous one, needs none at all.
    async fn ensure_daemon(&self, staged: &Staged) -> Result<(), PublicError> {
        let steps = self.repair_steps(staged)?;
        if steps.is_empty() {
            tracing::debug!(
                target: "zapret_engine",
                "the daemon, its jobs and the strategy document are all current; no authorization \
                 needed"
            );
            return Ok(());
        }
        let names = steps
            .iter()
            .map(|step| step.what)
            .collect::<Vec<_>>()
            .join(", ");
        let bootstrapping = steps.iter().any(|step| step.what == BOOTSTRAP_STEP);
        tracing::info!(target: "zapret_engine", steps = %names, "repairing the zapret daemon");

        let commands = elevation::zapret_daemon_commands(
            &steps,
            &self.runtime_dir,
            "install the zapret daemon",
        )?;
        for command in &commands {
            run_elevated(command)?;
        }
        if bootstrapping {
            self.await_socket().await?;
        }
        Ok(())
    }

    /// The steps [`Self::ensure_daemon`] needs, in the order they have to run.
    ///
    /// The order is not arbitrary: the document has to be in place before the job that names it is
    /// loaded, or the daemon exits and launchd restarts it in a throttle loop.
    fn repair_steps(&self, staged: &Staged) -> Result<Vec<DaemonStep>, PublicError> {
        let mut steps = Vec::new();
        let daemon_plist = self.run_dir.join(STAGED_DAEMON_PLIST);
        let guard_plist = self.run_dir.join(STAGED_GUARD_PLIST);
        let daemon_xml = zapret_daemon::daemon_plist_xml(&self.binary, &self.paths)?;
        let guard_xml = zapret_daemon::guard_plist_xml(&self.binary, &self.paths)?;
        write_file(&daemon_plist, daemon_xml.as_bytes())?;
        write_file(&guard_plist, guard_xml.as_bytes())?;
        if !same_file(&daemon_plist, &self.paths.plist_path)?
            || !same_file(&guard_plist, &self.paths.guard_plist_path())?
        {
            steps.extend(zapret_daemon::install_steps(
                &self.binary,
                &self.paths,
                &daemon_plist,
                &guard_plist,
            )?);
        }
        if !document_is_installed(&staged.staged, &staged.installed)? {
            steps.push(zapret_daemon::strategy_install_step(
                &staged.staged,
                &self.paths,
            )?);
        }
        // `required: false`, because `launchctl bootstrap` refuses an already-loaded label and that
        // refusal is not a failure. Whether the daemon really came up is [`Self::await_socket`]'s
        // question, and it is asked next.
        if !zapret_daemon::status(&self.paths).is_running() {
            steps.extend(zapret_daemon::bootstrap_steps(&self.paths, false));
        }
        Ok(steps)
    }

    /// Install the service's two launchd job **definitions**, and load nothing.
    ///
    /// The other half of "Install service" (ADR-0033 decision 5): the user's "устанавливается и
    /// nekotuid, и zapretd" has to be split into two steps, and the split is forced rather than
    /// chosen — `Daemon.Run` loads the active strategy *before* it binds the control socket, so a job
    /// bootstrapped at install time has no document to load and restarts in a throttle loop with no
    /// socket. The files can be in place as soon as the service is asked for; the **job** is
    /// bootstrapped by the first daemon-mode enable, which is when a strategy document first exists.
    ///
    /// So this is [`Self::repair_steps`]' plist half and nothing else: no document, no
    /// `launchctl bootstrap`. It is also the half that is allowed to be idempotent — a second install
    /// that finds both plists byte-identical to what this build renders spends no authorization at
    /// all, which is the property that makes "Install service" affordable to press while the engine
    /// is already current.
    ///
    /// # Errors
    ///
    /// Whatever rendering the plists or the privileged copy reports. An embed placement returns
    /// `Ok(())` without touching anything: embed installs no job by construction (ADR-0033 decision
    /// 2), and a system path write here would be exactly the autostart embed mode exists to avoid.
    pub fn install_jobs(&self) -> Result<(), PublicError> {
        let steps = self.job_install_steps()?;
        if steps.is_empty() {
            tracing::debug!(
                target: "zapret_engine",
                "the zapret service job definitions are already what this build renders"
            );
            return Ok(());
        }
        let commands = elevation::zapret_daemon_commands(
            &steps,
            &self.runtime_dir,
            "install the zapret service jobs",
        )?;
        tracing::info!(
            target: "zapret_engine",
            "installing the zapret service job definitions"
        );
        for command in &commands {
            run_elevated(command)?;
        }
        Ok(())
    }

    /// The privileged steps [`Self::install_jobs`] would run, empty when there is nothing to do.
    ///
    /// Split out so "what would this authorize?" is answerable without authorizing: the whole point
    /// of the branch below is that an engine which finds both plists current, or an embed engine
    /// which has no plists to write, spends **no** authorization at all — and a test can only assert
    /// that if the decision is a function rather than a side effect.
    ///
    /// # Errors
    ///
    /// Whatever rendering the plists or comparing them reports.
    fn job_install_steps(&self) -> Result<Vec<DaemonStep>, PublicError> {
        if self.placement != ZapretPlacement::Service {
            return Ok(Vec::new());
        }
        let daemon_plist = self.run_dir.join(STAGED_DAEMON_PLIST);
        let guard_plist = self.run_dir.join(STAGED_GUARD_PLIST);
        write_file(
            &daemon_plist,
            zapret_daemon::daemon_plist_xml(&self.binary, &self.paths)?.as_bytes(),
        )?;
        write_file(
            &guard_plist,
            zapret_daemon::guard_plist_xml(&self.binary, &self.paths)?.as_bytes(),
        )?;
        if same_file(&daemon_plist, &self.paths.plist_path)?
            && same_file(&guard_plist, &self.paths.guard_plist_path())?
        {
            return Ok(Vec::new());
        }
        zapret_daemon::install_steps(&self.binary, &self.paths, &daemon_plist, &guard_plist)
    }

    /// Wait for a freshly loaded job to bind its socket.
    ///
    /// The daemon does real work before it listens — a capability probe whose own budget is seconds —
    /// so `launchctl bootstrap` returning is not the same as the socket existing. Bounded, because a
    /// daemon that fails to start must be reported rather than waited on; the error names its log.
    async fn await_socket(&self) -> Result<(), PublicError> {
        let deadline = tokio::time::Instant::now() + BOOTSTRAP_GRACE;
        loop {
            // Socket liveness, not `status`: an embedded daemon has no plist for `status` to key on.
            if zapret_daemon::socket_is_listening(&self.paths.socket_path) {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(PublicError::new(
                    ErrorCode::ZapretEngineUnavailable,
                    "the zapret daemon was loaded but never bound its control socket",
                )
                .detail(format!(
                    "nothing is listening on {} after {} s; read the daemon's own log",
                    self.paths.socket_path.display(),
                    BOOTSTRAP_GRACE.as_secs(),
                )));
            }
            tokio::time::sleep(BOOTSTRAP_POLL).await;
        }
    }

    /// Whether the daemon answering us is the binary this installation resolved.
    ///
    /// A failure to answer is `false`: "we could not confirm the daemon is ours" and "the daemon is
    /// not ours" both mean the pin is unverified, and reporting a verified pin we did not check
    /// would be the silent kind of wrong.
    async fn daemon_is_ours(&self) -> bool {
        match self.client.version().await {
            Ok(version) => same_binary(&version.binary, &self.binary),
            Err(_) => false,
        }
    }

    /// Stop the datapath and forget what we activated.
    async fn stop_inner(&mut self) -> Result<(), PublicError> {
        let daemon_pid = self.active.as_ref().map(|active| active.pid);
        // Always sent, even when `active` is `None`: the daemon outlives this process, so a datapath
        // left steering by a previous session is the case a `Disable` exists to clear.
        match self.client.stop().await {
            Ok(()) => {}
            // Nothing is listening: there is no datapath to take down, and `Disable` after a crash —
            // or before the job was ever installed — is a success.
            Err(error) if error.code == ErrorCode::ZapretEngineUnavailable => {
                tracing::debug!(
                    target: "zapret_engine",
                    message = %error.message,
                    "no zapret daemon is answering, so there is no datapath to stop"
                );
            }
            Err(error) => return Err(error),
        }
        self.active = None;
        if self.placement == ZapretPlacement::Embed {
            self.reap_child(daemon_pid).await;
        }
        Ok(())
    }

    /// Terminate the embedded child and wait for it to exit.
    ///
    /// The socket `stop` above already brought the datapath down; this is what removes the *process*,
    /// which is the whole difference between embed and service. The **daemon's** pid is signalled,
    /// not the `sudo` wrapper's: `zapretd` runs as root, and killing only the wrapper would leave an
    /// orphan holding `/dev/pf`.
    async fn reap_child(&mut self, daemon_pid: Option<u32>) {
        if let Some(pid) = daemon_pid {
            let _ = run_privileged_kill(pid, "-TERM").await;
        }
        if let Some(mut child) = self.child.take() {
            if tokio::time::timeout(CHILD_REAP_WAIT, child.wait())
                .await
                .is_err()
            {
                let _ = child.start_kill();
                let _ = child.wait().await;
            }
        }
    }

    /// Observe the daemon and turn its own report into a health.
    async fn health_inner(&self) -> ZapretEngineHealth {
        let Some(active) = self.active.as_ref() else {
            return ZapretEngineHealth::Stopped;
        };
        let status = match self.client.status().await {
            Ok(status) => status,
            Err(error) => return ZapretEngineHealth::Failed { error },
        };
        let reasons = degraded_reasons(active, &status);
        if reasons.is_empty() {
            ZapretEngineHealth::Running
        } else {
            ZapretEngineHealth::Degraded {
                reason: reasons.join("; "),
            }
        }
    }
}

/// A rendered document, staged and ready to install.
struct Staged {
    /// The copy in the run directory, which is what the installer reads.
    staged: PathBuf,
    /// Where the daemon will look for it.
    installed: PathBuf,
}

impl ZapretEngineSupervisor for ZapretdEngine {
    async fn start(&mut self, config: CompiledZapretConfig) -> Result<(), PublicError> {
        self.start_inner(config).await
    }

    async fn stop(&mut self) -> Result<(), PublicError> {
        self.stop_inner().await
    }

    async fn health(&mut self) -> ZapretEngineHealth {
        self.health_inner().await
    }

    /// The pid the daemon reported when the strategy was activated.
    ///
    /// Deliberately the daemon's pid and not a pid of ours: there is no child to hold. It is `Some`
    /// exactly while a strategy we activated is live, because that is what the slot's `is_running`
    /// means — a daemon that is merely *installed* is not running a strategy.
    fn pid(&self) -> Option<u32> {
        self.active.as_ref().map(|active| active.pid)
    }

    /// Always `true`.
    ///
    /// The daemon is a root `LaunchDaemon`, so anything that signals it crosses the privilege
    /// boundary. Recorded as a deliberate answer rather than a default: recovery uses this to decide
    /// between a plain `kill` and `pkexec`/`sudo`, and guessing `false` would silently fail to stop
    /// it. Note that a launchd-managed process is restarted by its own `KeepAlive` — the recovery
    /// path for this platform is `launchctl bootout`, which is a decision for the recovery slice and
    /// is recorded in `project.json`.
    fn privileged(&self) -> bool {
        true
    }
}

/// Retained as a small utility for diagnostics and tests; activation itself uses the fixed
/// [`STRATEGY_NAME`] required by the daemon's launchd plist.
pub const DOCUMENT_PREFIX: &str = "nekotui-";

/// The name a document would receive in a content-addressed catalog.
///
/// Sixteen hex characters of SHA-256 — 64 bits. Long enough that two different documents of one
/// installation cannot collide by accident, short enough to read in `zaprctl list` and to keep the
/// socket line small. The digest is taken over the **portable** document, before the asset
/// references are rebased: hashing the rebased text would make the name depend on the run directory,
/// so moving the directory would look like a different strategy.
#[must_use]
pub fn document_name(document: &str) -> String {
    let digest = Sha256::digest(document.as_bytes());
    let hex = hex::encode(&digest[..8]);
    format!("{DOCUMENT_PREFIX}{hex}")
}

/// The `zapretd` document, or a refusal naming what was handed over instead.
fn zapretd_document(config: &CompiledZapretConfig) -> Result<&CompiledToml, PublicError> {
    match config {
        CompiledZapretConfig::Toml(document) => Ok(document),
        CompiledZapretConfig::Argv(_) => Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the zapret daemon runs from a strategy document, but was given an argv configuration",
        )),
    }
}

/// Write a derived file, creating its parent first.
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), PublicError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            PublicError::new(
                ErrorCode::IoError,
                "cannot create the zapret staging directory",
            )
            .detail(format!("{}: {error}", parent.display()))
        })?;
    }
    std::fs::write(path, bytes).map_err(|error| {
        PublicError::new(ErrorCode::IoError, "cannot write the zapret staging file")
            .detail(format!("{}: {error}", path.display()))
    })
}

/// Compare two derived files, treating a missing destination as unequal.
fn same_file(left: &Path, right: &Path) -> Result<bool, PublicError> {
    let left_bytes = std::fs::read(left).map_err(|error| {
        PublicError::new(ErrorCode::IoError, "cannot read the rendered zapret file")
            .detail(format!("{}: {error}", left.display()))
    })?;
    match std::fs::read(right) {
        Ok(right_bytes) => Ok(left_bytes == right_bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(PublicError::new(
            ErrorCode::IoError,
            "cannot read the installed zapret file",
        )
        .detail(format!("{}: {error}", right.display()))),
    }
}

/// Whether the installed document already holds exactly the staged bytes.
///
/// A missing file is `false` and an unreadable one is an error: the first means "install it", and the
/// second means we cannot tell — and a `false` for an unreadable file would send us through an
/// authorization prompt to overwrite a file we cannot read, which is the wrong way round.
fn document_is_installed(staged: &Path, installed: &Path) -> Result<bool, PublicError> {
    let fresh = std::fs::read(staged).map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            "cannot read the staged strategy document",
        )
        .detail(format!("{}: {error}", staged.display()))
    })?;
    match std::fs::read(installed) {
        Ok(existing) => Ok(existing == fresh),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(PublicError::new(
            ErrorCode::IoError,
            "cannot read the installed strategy document",
        )
        .detail(format!("{}: {error}", installed.display()))),
    }
}

/// Signal the root daemon through the privilege boundary (`sudo -n /bin/kill`).
///
/// A signal that cannot be delivered is not an error the caller can act on — the datapath is already
/// down and the caller is tearing the process down as best it can — so the result is reported and
/// callers treat a failure as best-effort.
#[cfg(target_os = "macos")]
async fn run_privileged_kill(pid: u32, signal: &str) -> Result<(), PublicError> {
    let status = tokio::process::Command::new("/usr/bin/sudo")
        .args(["-n", "/bin/kill", signal, &pid.to_string()])
        .status()
        .await
        .map_err(|error| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "cannot signal the embedded zapret daemon",
            )
            .detail(error.to_string())
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("the embedded zapret daemon (pid {pid}) did not accept {signal}"),
        ))
    }
}

/// A platform whose raw tier is not a daemon has no child to signal.
#[cfg(not(target_os = "macos"))]
#[allow(clippy::unused_async)]
async fn run_privileged_kill(_pid: u32, _signal: &str) -> Result<(), PublicError> {
    Ok(())
}

/// How much of an embed child's stderr is kept for diagnostics.
///
/// Bounded, and keeping the **first** bytes rather than the last: upstream prints its reason on the
/// first line ("another instance is running (pid N)", a refused pf rule, a document it could not
/// load), and a failure that already wrote four kilobytes is one whose reason has come and gone.
const STDERR_CAP: usize = 4096;

/// Consume an embed child's stderr for as long as it lives, into a bounded shared buffer.
///
/// The pipe is drained rather than read-on-demand for a reason that is easy to miss: a daemon that
/// logs to stderr and has nobody reading it **blocks** the moment the kernel's pipe buffer fills. So
/// the diagnostic and the anti-hang are the same code — reading the pipe is what keeps the child
/// running and what makes its last words available when the socket never comes up.
fn drain_child_stderr(pipe: Option<ChildStderr>, sink: Arc<Mutex<String>>) {
    let Some(mut pipe) = pipe else {
        return;
    };
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut chunk = [0_u8; 1024];
        loop {
            match pipe.read(&mut chunk).await {
                // End of stream, or a pipe we can no longer read: the child is gone.
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    // Continue reading even past the cap, so a chatty child stays unstuck; only the
                    // sink stops growing.
                    let Ok(mut guard) = sink.lock() else {
                        break;
                    };
                    if guard.len() < STDERR_CAP {
                        let taken = read.min(STDERR_CAP - guard.len());
                        guard.push_str(&String::from_utf8_lossy(&chunk[..taken]));
                    }
                }
            }
        }
    });
}

/// Turn a failed bring-up into the reason the child gave, when it gave one.
///
/// A timeout is a truthful report of the observation and a useless one: it says the socket never
/// appeared and not why. The original error is returned unchanged whenever the child is still alive
/// or said nothing — then the socket really is late rather than impossible — so this can only ever
/// *add* the diagnosis.
fn describe_embed_failure(error: PublicError, sink: &Mutex<String>, anchor: &str) -> PublicError {
    let reason = sink
        .lock()
        .map(|buffer| buffer.clone())
        .unwrap_or_default()
        .trim()
        .to_owned();
    if reason.is_empty() {
        return error;
    }
    tracing::warn!(
        target: "zapret_engine",
        reason = %reason,
        "the embedded zapret daemon exited before it bound its control socket"
    );
    PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "the embedded zapret daemon exited before it bound its control socket",
    )
    .detail(format!(
        "{}; if a previous embedded daemon outlived a killed runtime, stop it with `sudo \
         pfctl -a {anchor} -F all` if the port window is still black",
        reason.replace('\n', " ")
    ))
}

/// Run one elevated step to completion, reporting its own stderr on failure.
///
/// A one-shot command rather than a supervised process, so the output is read and discarded instead
/// of drained: `install` writes nothing on success and a single diagnostic line on failure, and a
/// pipe nobody reads cannot fill.
fn run_elevated(command: &ElevatedCommand) -> Result<(), PublicError> {
    let output = std::process::Command::new(&command.program)
        .args(&command.args)
        .envs(&command.env)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "cannot run the privileged step that installs the strategy document",
            )
            .detail(format!("{}: {error}", command.program.display()))
        })?;
    if output.status.success() {
        return Ok(());
    }
    Err(PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "the privileged step that installs the strategy document failed",
    )
    .detail(format!(
        "{} {}: {}",
        command.program.display(),
        command.args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

/// Whether the daemon's reported executable is the one we resolved.
///
/// Compared after resolving symlinks on our side only, because the daemon reports the path launchd
/// started it with, which is the path we wrote into the plist — not a canonicalized one.
fn same_binary(reported: &str, resolved: &Path) -> bool {
    if reported.is_empty() {
        return false;
    }
    let reported = Path::new(reported);
    if reported == resolved {
        return true;
    }
    match (reported.canonicalize(), resolved.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// The daemon's pid, as a `u32`.
///
/// Upstream reports it as a Go `int`, which is 64-bit here; a negative or oversized value is a
/// protocol violation rather than a pid, so it is reported as one instead of being truncated.
fn daemon_pid(status: &ZapretdStatus) -> Result<u32, PublicError> {
    u32::try_from(status.pid).map_err(|_| {
        PublicError::new(
            ErrorCode::ApiIncompatible,
            "the zapret daemon reported a pid this build cannot represent",
        )
        .detail(format!("pid = {}", status.pid))
    })
}

/// Everything that makes an activated strategy less than healthy, in the order a user should read it.
///
/// §25's "`Enable` never degrades silently" applies to observation too, so each reason names a
/// consequence rather than a field: a user has to be able to tell "the strategy is not filtering"
/// from "the strategy is filtering, but two of its ops were skipped".
fn degraded_reasons(active: &Active, status: &ZapretdStatus) -> Vec<String> {
    let mut reasons = Vec::new();
    if !status.running {
        reasons.push(
            "the daemon is up but its datapath is not active, so nothing is being desynchronised"
                .to_owned(),
        );
    }
    if !status.unsupported.is_empty() {
        reasons.push(format!(
            "the {} transport cannot honour {} of this strategy's ops: {}",
            if status.transport.is_empty() {
                "selected"
            } else {
                status.transport.as_str()
            },
            status.unsupported.len(),
            status.unsupported.join(", ")
        ));
    }
    // The daemon reports the document it loaded, and two documents may share a strategy name — so
    // this is the comparison that answers "is it running what we installed, or what somebody else
    // switched to with `zaprctl use`?".
    let installed = status.strategy_path.trim();
    if !installed.is_empty() && Path::new(installed) != active.installed {
        reasons.push(format!(
            "the daemon is running the strategy installed at {installed} rather than the one this \
             process installed at {}",
            active.installed.display()
        ));
    }
    if !active.binary_matches {
        reasons.push(
            "the answering daemon is not the zapretd binary this installation resolved, so the \
             control protocol is unverified"
                .to_owned(),
        );
    }
    reasons
}

/// The daemon's own `use` reply, for the caller that wants to report what it said.
///
/// Exposed because `unsupported` is the single most important thing an activation has to tell a
/// user, and a caller should not have to re-ask the daemon for it.
#[must_use]
pub fn summarise_use(reply: &ZapretdUse) -> String {
    let mut parts = vec![format!("activated {}", reply.strategy)];
    if reply.restarted {
        parts.push("the datapath was restarted".to_owned());
    }
    if !reply.unsupported.is_empty() {
        parts.push(format!("unsupported ops: {}", reply.unsupported.join(", ")));
    }
    parts.extend(reply.warnings.iter().cloned());
    parts.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zapret::CompiledToml;

    fn document(text: &str) -> CompiledToml {
        CompiledToml {
            toml: text.to_owned(),
            assets: Vec::new(),
            dropped: Vec::new(),
        }
    }

    fn active(name: &str) -> Active {
        Active {
            name: name.to_owned(),
            installed: PathBuf::from(format!(
                "/Library/Application Support/NekoTUI-Zapret/strategies/{name}.toml"
            )),
            pid: 4242,
            binary_matches: true,
        }
    }

    fn status(running: bool) -> ZapretdStatus {
        ZapretdStatus {
            running,
            transport: "divert".to_owned(),
            ..ZapretdStatus::default()
        }
    }

    #[test]
    fn the_document_name_is_content_addressed_and_namespaced() {
        let name = document_name("name = \"general\"\n");
        assert!(name.starts_with(DOCUMENT_PREFIX), "{name}");
        assert_eq!(name.len(), DOCUMENT_PREFIX.len() + 16);
        let suffix = &name[DOCUMENT_PREFIX.len()..];
        assert!(
            suffix.chars().all(|c| c.is_ascii_hexdigit()),
            "the addressed half is hex: {suffix}"
        );

        // Same bytes, same name — that is what makes re-activation prompt-free.
        assert_eq!(name, document_name("name = \"general\"\n"));
        // One byte different, a different name.
        assert_ne!(name, document_name("name = \"general\"\n\n"));
    }

    #[test]
    fn a_document_name_is_something_the_daemon_will_accept() {
        // The name is derived, not chosen, so this is the check that keeps a future change to the
        // spelling from producing one `use` refuses.
        for text in ["", "name = \"x\"", "\0\u{1}\u{2}"] {
            zapret_daemon::check_strategy_name(&document_name(text)).expect("a usable name");
        }
    }

    #[test]
    fn an_argv_configuration_is_refused_before_anything_is_staged() {
        let config = CompiledZapretConfig::Argv(crate::zapret::CompiledArgv {
            target: crate::zapret::CompileTarget::NfqwsArgv,
            argv: vec![std::ffi::OsString::from("--filter-tcp=443")],
            window: neko_domain::WindowSpec::default(),
            assets: Vec::new(),
            dropped: Vec::new(),
        });
        let error = zapretd_document(&config).expect_err("wrong engine");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert!(error.message.contains("strategy document"), "{error:?}");
    }

    #[test]
    fn a_toml_configuration_is_the_document() {
        let config = CompiledZapretConfig::Toml(document("name = \"general\"\n"));
        assert_eq!(
            zapretd_document(&config).expect("document").toml,
            "name = \"general\"\n"
        );
    }

    #[tokio::test]
    async fn an_engine_with_no_strategy_is_stopped_and_has_no_pid() {
        let paths = temp_paths("idle");
        let mut engine = engine(&paths);
        assert_eq!(engine.pid(), None);
        assert!(engine.active_name().is_none());
        assert_eq!(engine.health().await, ZapretEngineHealth::Stopped);
    }

    #[tokio::test]
    async fn health_is_stopped_rather_than_failed_before_anything_was_activated() {
        // The daemon may be installed and running; that is not the same as this process having
        // activated a strategy, and reporting `Failed` for an idle daemon would make the slot try to
        // restart something that was never started.
        let paths = temp_paths("idle-health");
        let mut engine = engine(&paths);
        assert_eq!(engine.health().await, ZapretEngineHealth::Stopped);
    }

    #[test]
    fn the_privilege_answer_is_always_true_for_a_system_daemon() {
        let paths = temp_paths("privileged");
        let engine = engine(&paths);
        assert!(engine.privileged());
    }

    #[test]
    fn the_binary_pin_compares_paths_not_strings() {
        let ours = Path::new("/usr/local/libexec/nekotui-zapretd");
        assert!(same_binary("/usr/local/libexec/nekotui-zapretd", ours));
        assert!(!same_binary("", ours), "an empty report verifies nothing");
        assert!(!same_binary("/opt/other/zapretd", ours));
    }

    #[test]
    fn a_daemon_that_reports_a_non_pid_is_an_api_mismatch() {
        let report = ZapretdStatus {
            pid: 4242,
            ..ZapretdStatus::default()
        };
        assert_eq!(daemon_pid(&report).expect("a pid"), 4242);
        let negative = ZapretdStatus {
            pid: -1,
            ..ZapretdStatus::default()
        };
        assert_eq!(
            daemon_pid(&negative).expect_err("must refuse").code,
            ErrorCode::ApiIncompatible
        );
    }

    #[test]
    fn a_running_datapath_with_nothing_unsupported_is_healthy() {
        assert!(degraded_reasons(&active("nekotui-abc"), &status(true)).is_empty());
    }

    #[test]
    fn a_datapath_that_is_not_running_is_degraded_and_says_so() {
        let reasons = degraded_reasons(&active("nekotui-abc"), &status(false));
        assert_eq!(reasons.len(), 1);
        assert!(reasons[0].contains("not active"), "{reasons:?}");
        assert!(
            reasons[0].contains("nothing is being desynchronised"),
            "the reason names the consequence, not the field: {reasons:?}"
        );
    }

    #[test]
    fn unsupported_ops_are_degraded_and_the_list_is_carried_verbatim() {
        let mut report = status(true);
        report.unsupported = vec!["udplen".to_owned(), "frag".to_owned()];
        let reasons = degraded_reasons(&active("nekotui-abc"), &report);
        assert_eq!(reasons.len(), 1);
        assert!(
            reasons[0].contains("2 of this strategy's ops"),
            "{reasons:?}"
        );
        assert!(reasons[0].contains("udplen, frag"), "{reasons:?}");
        assert!(reasons[0].contains("divert"), "the transport is named");
    }

    #[test]
    fn a_daemon_running_somebody_elses_document_is_degraded() {
        // The observable form of "another process owns this plane": `zaprctl use general` switches
        // the running daemon without telling us, and the strategy's own name cannot reveal it because
        // two documents may share one.
        let mut report = status(true);
        report.strategy_path =
            "/Library/Application Support/NekoTUI-Zapret/strategies/general.toml".to_owned();
        let reasons = degraded_reasons(&active("nekotui-abc"), &report);
        assert_eq!(reasons.len(), 1);
        assert!(reasons[0].contains("general.toml"), "{reasons:?}");
        assert!(reasons[0].contains("nekotui-abc.toml"), "{reasons:?}");
    }

    #[test]
    fn a_daemon_that_is_not_ours_is_degraded() {
        let mut ours = active("nekotui-abc");
        ours.binary_matches = false;
        let reasons = degraded_reasons(&ours, &status(true));
        assert_eq!(reasons.len(), 1);
        assert!(reasons[0].contains("not the zapretd binary"), "{reasons:?}");
    }

    #[test]
    fn several_reasons_are_all_reported_in_a_stable_order() {
        let mut ours = active("nekotui-abc");
        ours.binary_matches = false;
        let mut report = status(false);
        report.unsupported = vec!["udplen".to_owned()];
        report.strategy_path = "/elsewhere/general.toml".to_owned();
        let reasons = degraded_reasons(&ours, &report);
        assert_eq!(reasons.len(), 4, "{reasons:?}");
        assert!(reasons[0].contains("not active"));
        assert!(reasons[1].contains("cannot honour"));
        assert!(reasons[2].contains("rather than the one this process installed"));
        assert!(reasons[3].contains("not the zapretd binary"));
    }

    #[test]
    fn an_empty_strategy_path_is_not_a_mismatch() {
        // A daemon that has loaded nothing reports an empty path; treating that as "somebody else's
        // strategy" would make every first activation degrade.
        let mut report = status(true);
        report.strategy_path = String::new();
        assert!(degraded_reasons(&active("nekotui-abc"), &report).is_empty());
    }

    #[test]
    fn the_use_summary_names_the_strategy_and_everything_that_went_wrong() {
        let reply = ZapretdUse {
            strategy: "nekotui-abc".to_owned(),
            path: "/Library/x/nekotui-abc.toml".to_owned(),
            restarted: true,
            unsupported: vec!["udplen".to_owned()],
            warnings: vec!["the datapath is not running".to_owned()],
        };
        let summary = summarise_use(&reply);
        assert!(summary.contains("nekotui-abc"), "{summary}");
        assert!(summary.contains("restarted"), "{summary}");
        assert!(summary.contains("udplen"), "{summary}");
        assert!(summary.contains("the datapath is not running"), "{summary}");

        let quiet = ZapretdUse {
            strategy: "nekotui-abc".to_owned(),
            ..ZapretdUse::default()
        };
        assert_eq!(summarise_use(&quiet), "activated nekotui-abc");
    }

    #[test]
    fn a_document_that_is_already_installed_is_detected_by_its_bytes() {
        let root = scratch("installed");
        let staged = root.join("staged.toml");
        let installed = root.join("installed.toml");
        std::fs::write(&staged, b"name = \"general\"\n").expect("write");
        assert!(
            !document_is_installed(&staged, &installed).expect("absent is not an error"),
            "a missing document means `install it`, not `it is the same`"
        );

        std::fs::write(&installed, b"name = \"general\"\n").expect("write");
        assert!(document_is_installed(&staged, &installed).expect("read"));

        std::fs::write(&installed, b"name = \"other\"\n").expect("write");
        assert!(!document_is_installed(&staged, &installed).expect("read"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn stopping_an_unreachable_daemon_is_a_success() {
        // `Disable` before the job was ever installed, and `Disable` after a crash, both land here.
        // Neither is an error: there is no datapath to take down.
        let paths = temp_paths("stop-unreachable");
        let mut engine = engine(&paths);
        engine.stop().await.expect("nothing to stop");
        assert_eq!(engine.health().await, ZapretEngineHealth::Stopped);
    }

    #[tokio::test]
    async fn a_configuration_for_another_engine_is_refused_before_the_socket_is_touched() {
        // Nothing is listening on the temp socket, so reaching it at all would produce a different
        // error. That is what proves the refusal is ours.
        let paths = temp_paths("wrong-engine");
        let mut engine = engine(&paths);
        let config = CompiledZapretConfig::Argv(crate::zapret::CompiledArgv {
            target: crate::zapret::CompileTarget::WinwsArgv,
            argv: Vec::new(),
            window: neko_domain::WindowSpec::default(),
            assets: Vec::new(),
            dropped: Vec::new(),
        });
        let error = engine.start(config).await.expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert!(engine.active_name().is_none());
    }

    #[tokio::test]
    async fn a_missing_asset_is_refused_before_the_authorization() {
        // Staging runs before the document is installed, so a strategy whose files are not in the
        // catalog fails as an asset problem. The distinction matters to the user: "this strategy's
        // hostlist is missing" is actionable, "the privileged step failed" is not — and it is worth
        // one password prompt.
        let paths = temp_paths("staging-first");
        let mut engine = engine(&paths);
        let mut document = document("name = \"probe\"\n");
        document.assets = vec![neko_domain::AssetRef {
            sha256: [7_u8; 32],
            name: "list-general.txt".to_owned(),
            size: 12,
        }];
        let error = engine
            .start(CompiledZapretConfig::Toml(document))
            .await
            .expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::ZapretAssetMissing);
        assert!(engine.active_name().is_none());
    }

    // -----------------------------------------------------------------------------------------
    // Fixtures
    // -----------------------------------------------------------------------------------------

    /// A short scratch root: two tests below bind a Unix-domain socket, and the kernel caps a socket
    /// path at `SUN_LEN` (104 bytes on macOS) while a stock macOS `TMPDIR` is already 48.
    fn scratch(name: &str) -> PathBuf {
        let root = PathBuf::from("/tmp").join(format!("nekotui-zd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch root");
        root
    }

    fn temp_paths(name: &str) -> ZapretSystemPaths {
        let root = scratch(name);
        ZapretSystemPaths {
            data_dir: root.join("data"),
            socket_path: root.join("zapretd.sock"),
            plist_path: root.join("dev.nekotui.zapretd.plist"),
            label: neko_platform::zapret_daemon::LABEL,
            anchor: neko_platform::zapret_daemon::ANCHOR,
        }
    }

    /// An engine whose socket nothing is listening on and whose binary is not the daemon, so any test
    /// that reaches the control plane fails loudly instead of talking to a real one.
    ///
    /// **No test may get as far as `ensure_daemon`**, because that is the step that asks for a
    /// password. Every test below either refuses during validation or fails while staging the
    /// assets, both of which happen first.
    fn engine(paths: &ZapretSystemPaths) -> ZapretdEngine {
        engine_in(paths, ZapretPlacement::Service)
    }

    /// [`engine`] with the placement chosen, because the placement is what the two tests below are
    /// about.
    fn engine_in(paths: &ZapretSystemPaths, placement: ZapretPlacement) -> ZapretdEngine {
        ZapretdEngine::new(
            "/usr/local/libexec/nekotui-zapretd",
            &paths.data_dir,
            paths.data_dir.join("run"),
            paths.data_dir.join("assets"),
            paths.clone(),
            placement,
        )
        .expect("an absolute binary")
    }

    /// Embed mode installs no job at all (ADR-0033 decision 2).
    ///
    /// This is the property that keeps "Install service" from turning the engine a TUI owns into
    /// something that outlives the TUI: an embed engine asked to install the service does nothing —
    /// no staged definition, no system path, no authorization. It asserts the *absence* of files
    /// rather than a return value, because the failure this guards against is a write.
    #[test]
    fn an_embed_engine_installs_no_job_definition() {
        let paths = ZapretSystemPaths::embedded_in(&scratch("embed-install"));
        let engine = engine_in(&paths, ZapretPlacement::Embed);
        assert!(
            engine
                .job_install_steps()
                .expect("there is nothing to render")
                .is_empty()
        );
        assert!(
            !paths
                .data_dir
                .join("run")
                .join(STAGED_DAEMON_PLIST)
                .exists(),
            "an embed engine renders no launchd definition"
        );
        assert!(!paths.data_dir.join("run").join(STAGED_GUARD_PLIST).exists());
    }

    /// "Install service" writes both job definitions and loads neither (ADR-0033 decision 5).
    ///
    /// The split is the decision: `zapretd` loads its active strategy *before* it binds its socket,
    /// so a job bootstrapped by the installer — with no strategy document in existence yet — could
    /// not come up and would be restarted in a throttle loop. So the installer's plan must contain
    /// the two copies and nothing that loads them, and a second install whose definitions are
    /// already current must contain nothing at all (which is what spares it an authorization).
    ///
    /// The steps are read rather than run, as the fixture above requires: running them is the one
    /// thing a test must never do here, because that is where the password prompt lives.
    #[test]
    fn installing_the_service_writes_the_job_definitions_and_loads_nothing() {
        let paths = temp_paths("service-install");
        let engine = engine_in(&paths, ZapretPlacement::Service);
        let steps = engine.job_install_steps().expect("the plists render");
        assert!(
            steps
                .iter()
                .any(|step| step.what == "install the daemon job definition"),
            "the daemon definition is installed"
        );
        assert!(
            steps
                .iter()
                .any(|step| step.what == "install the anchor-guard job definition"),
            "the anchor guard goes with it"
        );
        assert!(
            steps.iter().all(|step| step.what != BOOTSTRAP_STEP),
            "the job is bootstrapped by the first daemon-mode enable, never by the installer"
        );

        // Put exactly this build's definitions where launchd would read them. The second install
        // then has nothing to do — the branch that makes "Install service" free to press again.
        let staged_daemon = paths.data_dir.join("run").join(STAGED_DAEMON_PLIST);
        let staged_guard = paths.data_dir.join("run").join(STAGED_GUARD_PLIST);
        write_file(
            &paths.plist_path,
            &std::fs::read(&staged_daemon).expect("the staged daemon definition"),
        )
        .expect("install the definition we just rendered");
        write_file(
            &paths.guard_plist_path(),
            &std::fs::read(&staged_guard).expect("the staged guard definition"),
        )
        .expect("install the definition we just rendered");
        assert!(
            engine
                .job_install_steps()
                .expect("re-render the same bytes")
                .is_empty(),
            "definitions that are already current cost no authorization"
        );
    }
}
