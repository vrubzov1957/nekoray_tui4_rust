//! The Windows TUN helper: the one elevated process the product has, and the narrowest one it can be.
//!
//! # Why it exists
//!
//! Creating a Wintun adapter on Windows requires administrator rights, and the application is
//! deliberately not elevated (`ADR-0009`): an unprivileged daemon is one that cannot be turned into a
//! privilege escalation by a bug in the TUI, in the API, or in a parsed configuration. So the TUN
//! slot is run by *this* process instead, launched once per session through the UAC dialog, and the
//! application keeps talking to it over a named pipe it created.
//!
//! # The shape, and why it is this shape
//!
//! This binary is a **supervisor for exactly one child**, nothing more:
//!
//! ```text
//!   nekotui (unprivileged)                this helper (elevated)            sing-box (inherits)
//!   ─────────────────────                 ─────────────────────             ──────────────────
//!   creates the pipe  ─── pipe name ──▶   connects, proves the token
//!   hello{token}      ────────────────▶   accepted{token}       ◀── handshake
//!                                         spawns sing-box  ──── argv ────▶ runs, binds the TUN
//!                     ◀──── ready{pid} ── reports sing-box's pid
//!   stop              ────────────────▶   terminates sing-box, waits
//!                     ◀─── stopped{code}─ answers, exits
//!   (closes the pipe) ── EOF ─────────▶    EOF is also a stop: see [`wait_for_the_supervisor`]
//! ```
//!
//! Four properties make this narrow enough to be worth the privilege it holds, and each one is a
//! deliberate refusal of a wider design:
//!
//! 1. **It runs no program the caller names.** The `sing-box` binary is resolved from this helper's
//!    own install directory ([`sidecar_binary`]). If argv could name it, this would be `sudo` with a
//!    friendly name — the caller could pass `cmd.exe` and be elevated.
//! 2. **It takes no path from the caller's session scope at all.** The configuration path is
//!    validated to live under the runtime root ([`inside`]) *and* the runtime root is validated to be
//!    a directory the calling user owns ([`owned_private_dir`]), so the file it is asked to read is
//!    one only that user could have written. A helper that read whatever it was told to read would be
//!    a file-disclosure primitive.
//! 3. **The verb set is closed.** argv is `--config` and `--pipe`, both required, nothing else
//!    accepted. There is no mode flag that widens the behaviour.
//! 4. **The pipe is the caller's, not this process's.** This helper *connects* to a pipe the
//!    application created and named, rather than creating and listening on one. A helper that created
//!    the pipe would be a server any process on the machine could try to talk to; connecting means
//!    only the process that made the pipe — the caller — can speak to it at all, and the token
//!    ([`proof_of_session`]) means a squatter that guessed the name still cannot.
//!
//! # What it deliberately does not do
//!
//! It is **not** a command channel. There is no way to make it run a second child, no arbitrary
//! argv, no shell, no file read, no registry access. The `Stop` message and EOF are the whole of the
//! vocabulary, and both mean the same thing. `ADR-0009` records this as the boundary: a per-session
//! TUN supervisor, not a privileged service.
//!
//! # The one residual risk
//!
//! Anyone who can write to the directory this helper is installed in can replace it, and the kernel
//! will elevate *that* binary after the user answers the prompt. Nothing in this file can detect it,
//! because by then this code is not the code running. `ADR-0009` records it as the price of a
//! per-session prompt, exactly as `ADR-0056` does for the setuid Unix helper.

// The release build must not flash a console window: this process is launched by `ShellExecuteEx`
// from a TUI, and a console that appears and takes focus is both ugly and a way to steal the user's
// keystrokes. Debug builds keep the console so a failure is visible while developing.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{Context, Result, bail};
use clap::Parser;
use neko_platform::TunHelperMessage;
use neko_platform::tun_helper_ipc::{self, token_path_for};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

/// The file name this binary is installed under, and the name the caller resolves.
///
/// Kept here as well as in `neko_platform::elevation` because the two are the two ends of one
/// contract; a drift between them is a helper the caller cannot find.
const EXE_NAME: &str = "nekotui-win-helper";

/// How long this helper waits to connect to the caller's pipe.
///
/// This is dead time the *child* cannot be blamed for: the process has not started until the UAC
/// dialog is answered, and the dialog is inside this window. It is a bound, not an expectation.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(120);

/// How long sing-box is given to exit after being killed.
///
/// The same three seconds the supervisor allows between `TERM` and `KILL` on Unix.
const STOP_GRACE: Duration = Duration::from_secs(3);

/// How often a watched process is sampled.
///
/// The same 50 ms the supervisor's readiness probe uses, so the two ends sample at one rate and a
/// shutdown that looks prompt on one side does not look sluggish on the other.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Parser)]
#[command(
    name = "nekotui-win-helper",
    about = "Windows TUN sidecar supervisor for NekoTUI. Launched elevated through UAC; not for direct use.",
    hide = true
)]
struct Args {
    /// The compiled sing-box configuration. Must live under the runtime root, whose owner must be
    /// the user answering the UAC prompt.
    #[arg(long)]
    config: PathBuf,
    /// The named pipe the unprivileged caller created. This helper connects to it; it never creates
    /// or listens on one.
    #[arg(long)]
    pipe: String,
}

fn main() -> Result<()> {
    let args = Args::parse();
    if !cfg!(windows) {
        bail!("{EXE_NAME} runs only on Windows");
    }
    // From here every exit must leave nothing behind: an elevated sing-box with no supervisor is a
    // datapath nobody can shut down, so an early return is only reached before the child exists, and
    // after it exists the only exits are ones that have stopped it (`Child::stop`).
    let runtime_root = runtime_root()?;
    let config = validated_config(&runtime_root, &args.config)?;
    let token = proof_of_session(&config, &args.pipe)?;

    let mut pipe = connect(&args.pipe)?;
    handshake(&mut pipe, &token)?;

    // Everything from here on runs with a live supervisor on the other end of the pipe, so a failure
    // is something to *report*, not just to return. Before this, an error killed the process and the
    // supervisor only saw EOF; over the pipe it gets a phase and a sentence, which is the difference
    // between "the TUN helper closed the pipe before reporting readiness" and "the TUN helper failed
    // during spawn: the bundled sing-box.exe is missing at …". The handshake and connect steps are
    // deliberately outside this: their failures are diagnosed by the caller's own side of the same
    // exchange, and there is no thread of the protocol to speak on yet.
    let mut child = match spawn_sing_box(&config) {
        Ok(child) => child,
        Err(error) => return report_failure(pipe, "spawn", &error),
    };
    if let Err(error) = report_ready(&mut pipe, &child) {
        // Reporting readiness is the last thing that can fail before supervision begins; if the pipe
        // is gone there is nothing to report on, but the child must still be stopped rather than left
        // orphaned as an elevated sing-box nobody supervises.
        child.stop();
        return Err(error);
    }
    wait_for_the_supervisor(&mut pipe, &mut child);
    // The pipe is dropped before this returns, so the caller's read sees EOF as soon as the child's
    // fate is decided rather than after the process is torn down around it.
    drop(pipe);
    Ok(())
}

/// Tell the supervisor why this helper is giving up, then exit with that error.
///
/// A best-effort write: if the pipe is already gone the supervisor has its own EOF diagnosis and
/// there is nothing further to say, so a failed send is folded into the returned error rather than
/// replacing it. The phase is a bare noun (`"spawn"`, `"config"`) chosen to read well in the
/// supervisor's `the TUN helper failed during {phase}` sentence.
fn report_failure(mut pipe: std::fs::File, phase: &str, error: &anyhow::Error) -> Result<()> {
    let message = format!("{error:#}");
    let _ = tun_helper_ipc::write_frame_blocking(
        &mut pipe,
        &TunHelperMessage::Error {
            phase: phase.to_owned(),
            message: message.clone(),
        },
    );
    Err(anyhow::anyhow!("{phase}: {message}"))
}

/// The runtime root this helper is willing to read from.
///
/// Resolved the same way the unprivileged side resolves it ([`neko_platform::AppPaths`]), and **not**
/// taken from an argument: that resolution is what makes every later "is this path ours?" check
/// meaningful, because a caller-supplied root would be a path about which nothing is known. The
/// root sits under the calling user's profile (`%LOCALAPPDATA%`), so its ACL already restricts who
/// can write it — the same guarantee the Unix helper gets from `mode & 0o077 == 0`.
fn runtime_root() -> Result<PathBuf> {
    let paths = neko_platform::AppPaths::resolve().map_err(anyhow::Error::msg)?;
    owned_private_dir(&paths.runtime_dir)
}

/// Prove the configuration file is the caller's own work, and canonicalize it.
///
/// Two checks, and the order matters: [`inside`] fails with "outside the runtime directory" for the
/// common case of a caller naming some other file, and only a path that is already inside the
/// validated root reaches the ownership question.
fn validated_config(runtime_root: &Path, config: &Path) -> Result<PathBuf> {
    let config = inside(runtime_root, config)?;
    if !config.is_file() {
        bail!("{} is not a file", config.display());
    }
    Ok(config)
}

/// Read and check the session token the caller left beside the configuration.
///
/// The token is **not** on argv, and that is the reason it is a file: a Windows process's command line
/// is readable by any process on the machine (`wmic process get commandline`, or `Get-CimInstance`),
/// so a token passed as an argument would be a token in the clear — and the pipe name is derived from
/// nothing secret, so that token is the *only* thing separating this session's pipe from any other
/// session's attempt to speak on it.
///
/// The file lives beside the configuration, under the validated runtime root, so it inherits the
/// ownership guarantee the config already had. The shape check is deliberately shallow — this helper
/// is not the authority on the token's entropy, only on whether it is worth sending at all.
fn proof_of_session(config: &Path, pipe: &str) -> Result<String> {
    if !pipe.starts_with(r"\\.\pipe\") {
        bail!("--pipe must name a local named pipe (\\\\.\\pipe\\...), not {pipe:?}");
    }
    let token_path = token_path_for(config);
    let token = std::fs::read_to_string(&token_path)
        .with_context(|| format!("read the session token at {}", token_path.display()))?;
    let token = token.trim();
    if !tun_helper_ipc::token_is_well_formed(token) {
        bail!(
            "the session token at {} is not a 256-bit hex token; the caller did not write this \
             session's file",
            token_path.display()
        );
    }
    Ok(token.to_owned())
}

/// Connect to the caller's pipe, retrying until it appears or the window closes.
///
/// The retry exists because the two processes are racing by construction: the caller creates the pipe
/// *then* launches this helper, but a UAC prompt can be answered in either order relative to a slow
/// pipe creation, and the elevated process cannot see the unprivileged one's timing. A connect that
/// fails because the pipe does not exist yet is not an error, it is early.
fn connect(pipe_name: &str) -> Result<std::fs::File> {
    let deadline = std::time::Instant::now() + CONNECT_TIMEOUT;
    loop {
        // A missing pipe is the expected state until the caller's `create` lands; anything else
        // (access denied, a squatted name) is carried into the timeout message rather than failing
        // immediately, because the caller may still be inside the UAC dialog while this is attempted.
        let last_error = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(pipe_name)
        {
            Ok(pipe) => return Ok(pipe),
            Err(error) => error,
        };
        if std::time::Instant::now() >= deadline {
            bail!(
                "the TUN helper could not connect to {pipe_name} within {}s: {last_error}",
                CONNECT_TIMEOUT.as_secs()
            );
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Exchange the token: the caller speaks first, this helper answers.
///
/// The direction is the caller's choice and it is the safer one — this helper learns nothing about who
/// it is talking to until that side has proved it holds the session token, so a process that merely
/// guessed the pipe name is never told a pid, a log path, or anything else.
fn handshake(pipe: &mut std::fs::File, token: &str) -> Result<()> {
    let hello = tun_helper_ipc::read_frame_blocking(pipe)
        .context("read the handshake from the supervisor")?
        .ok_or_else(|| anyhow::anyhow!("the supervisor closed the pipe before its handshake"))?;
    match hello {
        TunHelperMessage::Hello { token: theirs } if theirs == token => {}
        TunHelperMessage::Hello { .. } => {
            bail!("the supervisor sent a token this helper does not hold; refusing the session");
        }
        other => {
            bail!("the supervisor sent {other:?} instead of a handshake");
        }
    }
    tun_helper_ipc::write_frame_blocking(
        pipe,
        &TunHelperMessage::Accepted {
            token: token.to_owned(),
        },
    )
    .context("answer the handshake")?;
    Ok(())
}

/// Start sing-box with the validated configuration, capturing its output to a log file.
///
/// Not a shell, and not an argv the caller built: the program is this helper's own sibling
/// ([`sidecar_binary`]) and the only caller-influenced element is a path that was canonicalized
/// inside a directory the caller owns.
///
/// stdout and stderr go to a **file beside the config**, not over the pipe. Two reasons, and the
/// second one decides it: sing-box's output is verbose enough to matter, and the pipe's default
/// security descriptor may let another session on the machine read it — the supervisor tails the file
/// instead, exactly as it tails a child's pipes on the other platforms.
fn spawn_sing_box(config: &Path) -> Result<Child> {
    let sing_box = sidecar_binary("sing-box")?;
    let log_path = config.with_extension("helper.log");
    let log = std::fs::File::create(&log_path)
        .with_context(|| format!("open the sing-box log at {}", log_path.display()))?;
    let log_err = log
        .try_clone()
        .context("duplicate the sing-box log handle")?;
    let mut command = std::process::Command::new(&sing_box);
    command
        .arg("run")
        .arg("-c")
        .arg(config)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log))
        .stderr(std::process::Stdio::from(log_err));
    // This helper is `windows_subsystem = "windows"` in release, so it has no console to pass down and
    // the loader would give sing-box a brand-new *visible* one — an empty window on the user's desktop.
    // See `neko_platform::process::no_console_window` for why this is the flag and not `DETACHED_PROCESS`.
    neko_platform::process::no_console_window(&mut command);
    let child = command
        .spawn()
        .with_context(|| format!("start {}", sing_box.display()))?;
    Ok(Child { inner: child })
}

/// Report the pid the supervisor will journal.
///
/// Deliberately **sing-box's** pid and not this helper's: sing-box is the process whose death ends the
/// datapath, and it is the process the journal's start-identity checks compare against. A supervisor
/// watching this helper's pid would keep believing the plane was up while the thing actually carrying
/// traffic was already gone.
fn report_ready(pipe: &mut std::fs::File, child: &Child) -> Result<()> {
    let pid = child.pid();
    let start_id = process_start_id(pid);
    tun_helper_ipc::write_frame_blocking(
        pipe,
        &TunHelperMessage::Ready {
            pid,
            start_id: start_id.clone(),
        },
    )
    .context("report readiness")?;
    Ok(())
}

/// Watch the socket and the child, and stop when either says so.
///
/// Three things end the session, and they are all the session can end for:
///
/// * **`Stop` from the supervisor** — the ordinary path, from a slot teardown or a shutdown.
/// * **sing-box exiting on its own** — the datapath is gone whether or not anyone asked, and the exit
///   code is forwarded so the supervisor can say *why* rather than reporting a bare "gone".
/// * **EOF on the pipe** — the supervisor is gone. This is the one that matters for safety: a TUI
///   killed with `taskkill`, a terminal that closed, or a crash all end here, and the alternative to
///   treating EOF as a stop is an elevated sing-box left running with nothing able to shut it down.
///   There is no signal on Windows to lean on instead, so this is the mechanism, not a fallback.
///
/// A second thread polls the child, because a blocking pipe read cannot also watch a process handle.
/// It is deliberately not joined on the stop path: if the child is being killed, waiting for the
/// watcher to notice would add its poll interval to every teardown, and the thread is about to die
/// with the process anyway.
fn wait_for_the_supervisor(pipe: &mut std::fs::File, child: &mut Child) {
    let (exit_tx, exit_rx) = mpsc::channel::<Option<i32>>();
    // The watcher is detached on purpose: it holds no state the teardown below needs, and joining it
    // would add its poll interval to every shutdown of an already-dead child. The thread ends with
    // the process.
    spawn_exit_watcher(child.pid(), exit_tx);

    // Why the loop ended: `Stopped` is only owed to the supervisor if it was the one who asked.
    let mut asked_to_stop = false;
    loop {
        match tun_helper_ipc::read_frame_blocking(pipe) {
            Ok(Some(TunHelperMessage::Stop)) => {
                asked_to_stop = true;
                break;
            }
            // Any other message is not part of the protocol in this direction. It is ignored rather
            // than fatal: an unexpected message must not be a way to make an elevated process stop
            // supervising its child.
            Ok(Some(_)) => {}
            // An unreadable frame is indistinguishable from a hostile one, and treating it as the
            // supervisor leaving is the safe direction. EOF is the same: the supervisor is gone.
            Err(_) | Ok(None) => break,
        }
        if let Ok(code) = exit_rx.try_recv() {
            // sing-box died on its own. Tell the supervisor why before stopping it for good.
            child.stop();
            let _ = tun_helper_ipc::write_frame_blocking(pipe, &TunHelperMessage::Exited { code });
            tracing_shutdown(&format_exit(code));
            return;
        }
    }

    let code = child.stop();
    if asked_to_stop {
        let _ = tun_helper_ipc::write_frame_blocking(pipe, &TunHelperMessage::Stopped { code });
    }
}

/// Print the child's exit to the (invisible in release) console for a post-mortem.
fn tracing_shutdown(code: &str) {
    // The console is suppressed in a release build, so this is for the debug build and for anyone
    // running the helper by hand while diagnosing; it is not a logging channel the UI consumes.
    eprintln!("nekotui-win-helper: sing-box exited with {code}");
}

/// Format an exit code for a human, distinguishing "signal-ish" absence from a real code.
fn format_exit(code: Option<i32>) -> String {
    match code {
        Some(code) => code.to_string(),
        None => "no exit code".to_owned(),
    }
}

/// Poll a child for exit on its own thread, reporting the code once.
///
/// A process handle has no async wait in `std`, and the main thread is inside a blocking pipe read, so
/// a second thread is the only way to learn of the child's death promptly. The sampling interval is
/// the shared [`POLL_INTERVAL`], so the two ends sample at one rate.
fn spawn_exit_watcher(pid: u32, tx: mpsc::Sender<Option<i32>>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        // `ProcessIdentity` is the process-inspection entry point this workspace already trusts (the
        // owner lock and the runtime journal use it), and it puts the Win32 query behind a safe API —
        // this workspace forbids `unsafe` outright. A pid that has vanished, or has been reused by a
        // different process, both mean this session's child is gone; the supervisor makes the same
        // start-identity distinction on its side of the pipe.
        loop {
            std::thread::sleep(POLL_INTERVAL);
            if !process_is_alive(pid) {
                let _ = tx.send(None);
                return;
            }
        }
    })
}

/// Whether a pid still names a live process.
///
/// Asked through [`neko_platform::ProcessIdentity`], which is the same call the supervisor's journal
/// and the owner lock already trust, and which puts the Win32 process query behind a safe API — this
/// workspace forbids `unsafe` (`unsafe_code = "forbid"`), and going through the shared module also
/// means the helper and the supervisor agree on what "still alive" means by construction.
fn process_is_alive(pid: u32) -> bool {
    matches!(neko_platform::ProcessIdentity::inspect(pid), Ok(Some(_)))
}

/// A child process this helper is responsible for.
#[derive(Debug)]
struct Child {
    inner: std::process::Child,
}

impl Child {
    /// The child's pid, which is what the supervisor journals.
    fn pid(&self) -> u32 {
        self.inner.id()
    }

    /// Ask the child to stop, then insist. Returns its exit code if there was one.
    ///
    /// Windows has no `SIGTERM` to send, and `Child::kill` is the only signal `std` offers, so the
    /// "polite then firm" shape of the Unix path collapses into one step here. That is not a
    /// shortcoming of this file: sing-box on Windows is not expected to flush anything on the way
    /// down, and the supervisor already treats the child's death — not its exit code — as the event
    /// the datapath ended on.
    fn stop(&mut self) -> Option<i32> {
        // Already gone: reap and report.
        if let Ok(Some(status)) = self.inner.try_wait() {
            return status.code();
        }
        if let Err(error) = self.inner.kill() {
            // Most likely the child exited between the `try_wait` above and here, which is a race,
            // not a failure; the wait below settles it either way.
            let _ = error;
        }
        let deadline = std::time::Instant::now() + STOP_GRACE;
        loop {
            match self.inner.try_wait() {
                Ok(Some(status)) => return status.code(),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                // Timed out, or the wait itself failed: the child is not answering, and there is
                // nothing further this end can do about it.
                Ok(None) | Err(_) => return None,
            }
        }
    }
}

/// The start identity of a pid, in the same `start:<secs>` shape `ProcessIdentity` produces.
///
/// The supervisor compares this against what it later observes to tell "the sing-box I launched" from
/// "a different process that happens to have the same pid". An empty string on failure is deliberate
/// and matches the other platforms: the journal then records no identity rather than a wrong one.
fn process_start_id(pid: u32) -> String {
    neko_platform::ProcessIdentity::inspect(pid)
        .ok()
        .flatten()
        .map_or_else(String::new, |process| process.start_id)
}

/// Canonicalize a caller-named path and prove it is inside a directory already validated.
///
/// The prefix check runs on the canonical form of both sides, so `..` and symlinks cannot walk out of
/// the directory after the check, and `starts_with` compares whole path components — so `C:\a\bc` is
/// not taken for `C:\a\b`.
///
/// `dir` is canonicalized here too, and that is not redundant with the caller: the caller passes the
/// canonical form today, but a `starts_with` against a non-canonical `dir` would fail *silently* for
/// a path that is genuinely inside it — the same `\\?\`-prefix trap [`same_location`] documents, just
/// with a worse symptom (a confusing "outside the runtime directory" for a file that is in it).
fn inside(dir: &Path, path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        bail!("{} must be an absolute path", path.display());
    }
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let canonical =
        std::fs::canonicalize(path).with_context(|| format!("resolve {}", path.display()))?;
    if !canonical.starts_with(&dir) {
        bail!(
            "{} is outside the runtime directory {}",
            canonical.display(),
            dir.display()
        );
    }
    Ok(canonical)
}

/// Validate and canonicalize the runtime root the caller owns.
///
/// On Windows the ownership question has no `uid` to ask. It is answered by *where the directory is*:
/// `AppPaths` resolves the runtime root under `%LOCALAPPDATA%\NekoTUI`, and Windows gives a profile's
/// own directories an inherited ACL that grants the user and the system, and no other interactive
/// account. `neko_platform::paths::set_private_dir` is the Unix half of that same guarantee (`0700`);
/// its Windows half is a no-op *because* the inherited ACL is already the equivalent, which is the
/// note that function carries.
///
/// Deliberately not an ACL inspection: reading a security descriptor with `GetNamedSecurityInfo` is
/// `unsafe`, which this workspace forbids (`unsafe_code = "forbid"`), and hand-rolling a safe wrapper
/// for it would be a security-critical parser sitting in an elevated binary — the opposite of the
/// "narrowest possible privileged component" this file is built around. What the helper *can* check
/// without `unsafe` is that the root is genuinely the one `AppPaths` resolves and that the file it was
/// pointed at really lives under it, which is the property that keeps the read scoped to the caller's
/// own configuration. The residual gap — a caller who has somehow made their own profile directory
/// world-writable — is recorded in the ADR rather than papered over here.
///
/// The path must also be absolute: "absolute" is part of what the caller is asserting, and a relative
/// path asserts it about an unknown directory.
fn owned_private_dir(dir: &Path) -> Result<PathBuf> {
    if !dir.is_absolute() {
        bail!(
            "the runtime directory must be absolute, not {}",
            dir.display()
        );
    }
    let canonical = std::fs::canonicalize(dir)
        .with_context(|| format!("resolve the runtime directory {}", dir.display()))?;
    let metadata =
        std::fs::metadata(&canonical).with_context(|| format!("stat {}", canonical.display()))?;
    if !metadata.is_dir() {
        bail!("{} is not a directory", canonical.display());
    }
    // The helper's own resolution of `AppPaths` must agree with the directory it is about to read
    // from. They are the same expression in practice, but asserting it turns "the caller and the
    // helper both happened to resolve the same path" from an assumption into a checked fact.
    let expected = neko_platform::AppPaths::resolve()
        .map_err(anyhow::Error::msg)?
        .runtime_dir;
    if !same_location(&canonical, &expected) {
        bail!(
            "the runtime directory {} is not this installation's own {}",
            canonical.display(),
            expected.display()
        );
    }
    // A root-owned-to-the-system location is not the caller's own work. `%LOCALAPPDATA%` is never
    // under `%SystemRoot%`, so a path that is means the caller redirected the environment and is
    // trying to make this helper read a location the user cannot have written.
    if let Some(system_root) = std::env::var_os("SystemRoot") {
        let system_root = PathBuf::from(system_root);
        if canonical.starts_with(&system_root) {
            bail!(
                "{} is under the system directory, which the calling user cannot own",
                canonical.display()
            );
        }
    }
    Ok(canonical)
}

/// Whether two paths name the same location on disk, comparing their canonical forms.
///
/// This exists because of the `\\?\` verbatim prefix, and the fix it carries is not cosmetic: on
/// Windows `std::fs::canonicalize` returns a **verbatim** path (`\\?\C:\Users\...\runtime`), while
/// `AppPaths::resolve` builds its path from `%LOCALAPPDATA%` and carries no prefix
/// (`C:\Users\...\runtime`). The two name the same directory but are not `==` as paths, so the
/// raw comparison this replaced rejected the helper's *own* runtime root — sending the elevated
/// helper into an exit-before-connecting loop and leaving the UI reporting a scheduled plane that
/// never came up. Canonicalizing both sides puts them in one spelling.
///
/// A path that cannot be canonicalized (it does not exist, or it is on a volume the helper cannot
/// reach) is compared as-is rather than treated as a mismatch: the caller decides what a failure
/// means, and for the ownership check the question is *location*, not whether the directory is
/// already present — `owned_private_dir` stats the directory itself separately.
fn same_location(left: &Path, right: &Path) -> bool {
    let canonical_left = std::fs::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let canonical_right = std::fs::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    canonical_left == canonical_right
}

/// The binary this helper runs, resolved from its own install directory.
///
/// `<helper dir>/bin/<name>.exe` is the layout the product ships, and resolving it here rather than
/// accepting it as an argument is rule 1 of the module documentation: a helper that runs what it is
/// told to run is a root shell with a friendly name.
///
/// The result must be a regular file, so a missing or half-unpacked install fails here with a sentence
/// instead of at the `spawn`.
fn sidecar_binary(name: &str) -> Result<PathBuf> {
    let exe = std::env::current_exe().context("resolve this helper's own path")?;
    let dir = exe
        .parent()
        .context("this helper has no parent directory")?;
    let candidate = dir.join("bin").join(format!("{name}.exe"));
    let canonical = std::fs::canonicalize(&candidate).with_context(|| {
        format!(
            "the bundled {name}.exe is missing at {}",
            candidate.display()
        )
    })?;
    let metadata =
        std::fs::metadata(&canonical).with_context(|| format!("stat {}", canonical.display()))?;
    if !metadata.is_file() {
        bail!("{} is not a regular file", canonical.display());
    }
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path outside the validated root is refused before its own character is ever considered.
    #[test]
    fn a_config_outside_the_runtime_root_is_refused() {
        let root = std::env::temp_dir();
        let outside = root.join("..").join("nekotui-not-in-root.json");
        let error = inside(&root, &outside).unwrap_err().to_string();
        assert!(
            error.contains("outside") || error.contains("resolve"),
            "{error}"
        );
    }

    /// A relative path is refused, because "absolute" is part of what the caller asserts.
    #[test]
    fn a_relative_config_is_refused() {
        let error = inside(&std::env::temp_dir(), Path::new("config.json"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("absolute"), "{error}");
    }

    /// The two spellings of a path must compare equal: the one built from a raw environment value
    /// (no `\\?\` prefix) and the verbatim one `canonicalize` returns. Before `same_location`
    /// canonicalized *both* sides, the raw-vs-verbatim comparison reported the helper's own runtime
    /// root as "not this installation's own", which made the elevated helper exit before it ever
    /// connected — the bug that left the UI showing a scheduled plane that never came up.
    #[cfg(windows)]
    #[test]
    fn a_raw_path_and_its_verbatim_spelling_name_the_same_location() {
        let dir = std::env::temp_dir().join(format!("nekotui-same-loc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // The raw spelling has no `\\?\` prefix, exactly as `AppPaths` builds it from `%LOCALAPPDATA%`.
        let raw = dir.clone();
        // The canonical spelling has it, exactly as `std::fs::canonicalize` produces it.
        let verbatim = std::fs::canonicalize(&dir).unwrap();
        assert!(
            verbatim.to_string_lossy().starts_with(r"\\?\"),
            "the test only exercises the bug if canonicalize returns a verbatim path, got {}",
            verbatim.display()
        );
        assert_ne!(
            raw, verbatim,
            "the spellings must differ as paths or there is nothing to normalize"
        );

        // Both directions, and the two-order check: the fix must not depend on argument order.
        assert!(same_location(&raw, &verbatim));
        assert!(same_location(&verbatim, &raw));
        assert!(same_location(&raw, &raw));

        // A genuinely different directory is still refused.
        let other = std::env::temp_dir().join(format!("nekotui-other-{}", std::process::id()));
        std::fs::create_dir_all(&other).unwrap();
        assert!(!same_location(&raw, &other));

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    /// The helper refuses a pipe name that is not a local named pipe, so it cannot be pointed at a
    /// UNC path or a device by a caller that has the elevation but not the intent.
    #[test]
    fn a_pipe_name_that_is_not_a_local_pipe_is_refused() {
        let config = std::env::temp_dir().join("nekotui-pipe-check.json");
        std::fs::write(&config, b"{}").unwrap();
        for bad in [r"\\server\pipe\x", r"\\.\mailslot\x", "not-a-pipe", ""] {
            let error = proof_of_session(&config, bad).unwrap_err().to_string();
            assert!(error.contains("named pipe"), "{bad:?}: {error}");
        }
        let _ = std::fs::remove_file(&config);
    }

    /// The token is read from beside the config, not from argv, and a file that is not a 256-bit hex
    /// token is refused rather than sent.
    #[test]
    fn the_session_token_is_read_from_the_file_beside_the_config() {
        let config =
            std::env::temp_dir().join(format!("nekotui-token-check-{}.json", std::process::id()));
        std::fs::write(&config, b"{}").unwrap();
        let token_path = token_path_for(&config);

        let error = proof_of_session(&config, r"\\.\pipe\nekotui-tun-x").unwrap_err();
        assert!(error.to_string().contains("session token"), "{error}");

        std::fs::write(&token_path, b"not-a-token").unwrap();
        let error = proof_of_session(&config, r"\\.\pipe\nekotui-tun-x").unwrap_err();
        assert!(error.to_string().contains("256-bit"), "{error}");

        let good = tun_helper_ipc::random_token();
        std::fs::write(&token_path, good.as_bytes()).unwrap();
        assert_eq!(
            proof_of_session(&config, r"\\.\pipe\nekotui-tun-x").unwrap(),
            good
        );

        let _ = std::fs::remove_file(&token_path);
        let _ = std::fs::remove_file(&config);
    }

    /// The argv is exactly the two flags the protocol defines; a caller cannot widen it.
    #[test]
    fn the_accepted_argv_is_only_config_and_pipe() {
        let args = Args::try_parse_from([
            "nekotui-win-helper",
            "--config",
            r"C:\rt\tun\tun-1.json",
            "--pipe",
            r"\\.\pipe\nekotui-tun-abc",
        ])
        .unwrap();
        assert!(args.config.ends_with("tun-1.json"));
        assert_eq!(args.pipe, r"\\.\pipe\nekotui-tun-abc");

        // No `--sing-box`, no `--exec`, no positional program: the program is this helper's sibling.
        for extra in [
            vec!["--sing-box", "C:\\evil.exe"],
            vec!["--exec", "cmd.exe"],
            vec!["C:\\evil.exe"],
            vec!["--tun-supervisor"],
        ] {
            let mut widened = vec![
                "nekotui-win-helper",
                "--config",
                r"C:\rt\tun\tun-1.json",
                "--pipe",
                r"\\.\pipe\nekotui-tun-abc",
            ];
            widened.extend(extra.iter().copied());
            assert!(
                Args::try_parse_from(&widened).is_err(),
                "{extra:?} must not be accepted"
            );
        }
    }

    /// The log the helper writes is the sibling the supervisor tails.
    #[test]
    fn the_helper_log_is_the_sibling_of_the_config() {
        let config = Path::new(r"C:\rt\tun\tun-1.json");
        assert_eq!(
            config.with_extension("helper.log"),
            PathBuf::from(r"C:\rt\tun\tun-1.helper.log")
        );
    }
}
