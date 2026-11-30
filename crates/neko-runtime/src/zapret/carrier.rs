//! The container runtime, as a **thin adapter over its own CLI** (handbook §4.3, §5.2, Р8).
//!
//! # What this module is, and the inversion it exists to fix
//!
//! A zapret exit is a container. Something has to start it, publish its port and remove it, and the
//! first version of this track put that something in `scripts/zapret-ctr.sh` — which meant the
//! *build* tier chose a strategy and a port, and nekotui only ever found out afterwards. That is the
//! inversion the user named: recipes must create the **ecosystem** (is the runtime installed, is the
//! image built, is the corpus converted) and the product must own the **traffic** (which exit, which
//! strategy, which port). This module is the product's half of that split.
//!
//! It is deliberately thin, because Р8 says there is no protocol between the host and the container:
//! every method here is one runtime subcommand and a parse of its output. There is no agent inside
//! the image, no socket, and nothing to speak to — which is also why nothing here needs to be
//! versioned against the image.
//!
//! # What it deliberately does not do
//!
//! * **It does not choose a strategy.** [`ExitRun::strategy`] is a parameter. A carrier that could
//!   pick one would be the script again, one layer down.
//! * **It does not choose a port.** [`ExitRun::host_port`] is a parameter, allocated by the caller
//!   with [`crate::ports::allocate_reserved`] so that the same collision-checked search the AUX
//!   slots use decides it, and the runtime's own ports are excluded.
//! * **It does not judge the carrier.** Whether the carrier forwards packets at L3 is the one thing
//!   that decides whether an exit can desynchronise anything at all
//!   (`zapret-container-carrier-verdict.md` §3), and answering it needs a probe rather than a
//!   version string. That verdict belongs to the ecosystem's doctor; this module assumes it was
//!   asked.
//!
//! # On Windows: a `dockerd` inside WSL2, not Docker Desktop
//!
//! `docker` on `PATH` is Docker Desktop on Windows, and Docker Desktop measures as a carrier that
//! **terminates the container's TCP in userspace** and reopens it from the host, so the desync
//! inside the container never reaches the wire (`zapret-container-carrier-verdict.md` §10). The
//! carrier that does forward is a `dockerd` running inside a WSL2 distribution, which is reachable
//! from Windows only through the `wsl` command — so on Windows [`Carrier::detect`] prefers a native
//! WSL2 daemon and spells every subcommand as `wsl -d <distro> -u root -- docker …`.
//!
//! One thing has to be translated with it: a bind mount's source. Docker Desktop shares `C:\…` with
//! its own engine, but a Linux `dockerd` receives the string verbatim, so `C:\Users\…` becomes a
//! directory that does not exist (and, being a bind mount, an *empty* one rather than an error).
//! [`Carrier::mount_path`] therefore rewrites a Windows drive path to the `/mnt/<drive>/…` spelling
//! the distribution sees before it reaches the command line.
//!
//! The distro is taken from `NEKOTUI_CTR_WSL_DISTRO` when the ecosystem tier set it, and otherwise
//! discovered by asking which running distribution has a `dockerd` that answers — which is what
//! makes `just run-package` (the product started without the script) work as well as
//! `just zapret-ctr-exit-up` (the script setting the variable).
//!
//! # The one check that is *not* delegated, because it fails silently
//!
//! A bind mount of a host path the carrier does not share yields an **empty directory**, not an
//! error. The exit then starts with no `argv.txt` and the failure surfaces as "the strategy is not
//! doing anything". [`Carrier::run`] therefore verifies the bundle is visible *inside* the container
//! before it reports success, and tears the container down if it is not — a check that costs one
//! `exec` and replaces a class of bug report that has no other symptom.

use crate::zapret::exit;
use neko_domain::{EngineFamily, ErrorCode, PublicError};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

/// The `--format` string [`Carrier::list`] asks the runtime for.
///
/// Tab-separated with no header, because it is parsed rather than read: [`exit::parse_records`]
/// splits on tabs and every field after the name is optional, which is what lets a container this
/// product did not start be *reported* rather than mistaken for an exit.
///
/// The label names are written out rather than interpolated, and
/// `the_listing_format_asks_for_the_labels_the_records_are_built_from` fails if one of them drifts
/// from [`exit::LABEL_STRATEGY`] and friends: a rename that reached the constants and not this string
/// would make every exit look label-less, which reads exactly like "no exits are running".
pub const LIST_FORMAT: &str = concat!(
    r#"{{.Names}}\t{{.Label "nekotui.zapret.port"}}"#,
    r#"\t{{.Label "nekotui.zapret.strategy"}}"#,
    r#"\t{{.Label "nekotui.zapret.queue"}}"#,
    r#"\t{{.Label "nekotui.zapret.lan"}}"#,
    // Before `.Status`, because [`exit::parse_records`] reads positionally and `.Status` is the one
    // field it takes as a trailing remainder: anything appended after it would be swallowed into the
    // status string rather than parsed.
    r#"\t{{.Label "nekotui.zapret.role"}}"#,
    // Beside the role and for the same reason: it is a label, so it has to sit before `.Status`.
    // Asked for even though a container started by an older build answers `<no value>`: the empty
    // column is what keeps that container from being *matched* as one of ours by strategy name
    // alone (`ADR-0086`).
    r#"\t{{.Label "nekotui.zapret.engine"}}"#,
    // The accounting API's host port (`ADR-0208`). A label rather than a field remembered by the
    // starter, because an exit outlives the process that started it: after a daemon restart the
    // reader has only the container to ask. `<no value>` means "started before the API existed",
    // which reads as "not accounted" and not as a guessed port.
    r#"\t{{.Label "nekotui.zapret.controller"}}"#,
    r#"\t{{.Status}}"#,
);

/// The filter [`Carrier::list`] uses: the marker label, not the name prefix.
///
/// A name is something a user can reproduce by hand, and a container called
/// `nekotui-zapret-exit-2081` that this product did not start must not be reported as an exit, let
/// alone removed by `exit down --all`. The label is set by [`ExitRun::labels`] and by nothing else.
pub const LIST_FILTER: &str = "label=nekotui.zapret.exit=1";

/// How long one runtime subcommand may take before it is reported as a timeout.
///
/// Generous for the ones that only talk to the daemon, and deliberately shorter than
/// [`RUN_TIMEOUT`]: a `docker ps` that takes thirty seconds is a wedged daemon, and waiting longer
/// only delays the message.
const CLI_TIMEOUT: Duration = Duration::from_secs(30);

/// How long `run` may take, including pulling nothing (the image is local by construction).
const RUN_TIMEOUT: Duration = Duration::from_secs(120);

/// The prefixes a container runtime's CLI is installed in on a machine where a login shell would
/// have found it and a service manager will not.
///
/// [`Carrier::detect`] tries the bare name first, which is what a shell does and what a `PATH`-aware
/// launcher needs. That is enough for the TUI, which inherits the shell that started it, and it is
/// **not** enough for the daemon: launchd starts a `LaunchAgent` with
/// `PATH=/usr/bin:/bin:/usr/sbin:/sbin` and nothing else, and `docker` is installed in a prefix —
/// `/usr/local/bin` for Homebrew on Intel and for Docker Desktop's own symlink, `/opt/homebrew/bin`
/// on Apple Silicon. So a daemon that could serve an exit perfectly well reported
/// "no container runtime" while the TUI in the same session reported the exit ready, and switching
/// the engine to background — which is the documented way to keep the tier alive — silently took the
/// zapret tier away.
///
/// Absolute and ordered by likelihood rather than read out of the environment, because the daemon
/// has no login shell to read a `PATH` from: a plist that froze the user's `PATH` at install time
/// would go stale the first time they changed their shell, and would carry the whole of it into a
/// world-readable file. This is the fallback, not the primary — a machine with two runtimes still
/// gets the one its `PATH` names.
const RUNTIME_DIRS: &[&str] = &[
    "/usr/local/bin",
    "/opt/homebrew/bin",
    "/opt/local/bin",
    "/usr/bin",
    "/bin",
    "/snap/bin",
    "/Applications/Docker.app/Contents/Resources/bin",
    "/Applications/OrbStack.app/Contents/MacOS/xbin",
];

/// The directories [`RUNTIME_DIRS`] names, plus the per-user ones that only exist under `$HOME`.
///
/// `$HOME` rather than a `directories` lookup: this crate has no business depending on a
/// home-directory crate for three string joins, and a daemon started by launchd has `HOME` set for
/// exactly the user whose agent it is.
fn runtime_search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = RUNTIME_DIRS.iter().map(PathBuf::from).collect();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        dirs.extend(
            [".docker/bin", ".local/bin", ".rd/bin", ".colima/bin"]
                .iter()
                .map(|rel| home.join(rel)),
        );
    }
    dirs
}

/// Every spelling of `cli` this process should try, most-likely first.
///
/// The bare name is first and is **not** redundant with the absolute ones: it is the only spelling
/// that honours `PATH`, and a user with two runtimes installed gets the one their shell would run.
/// The absolute candidates are what makes the daemon work at all, and they are only ever reached
/// when the bare name did not answer — so this cannot change which runtime an interactive run picks.
///
/// A name that already holds a path separator is taken as given and returned alone: a caller who
/// spelled a path meant that path, and searching for it by name would run a different program than
/// the one they named.
fn runtime_candidates(cli: &str) -> Vec<String> {
    let mut candidates = vec![cli.to_owned()];
    if cli.contains(std::path::MAIN_SEPARATOR) {
        return candidates;
    }
    candidates.extend(
        runtime_search_dirs()
            .into_iter()
            .map(|dir| dir.join(cli))
            .filter(|path| is_executable(path))
            .map(|path| path.to_string_lossy().into_owned()),
    );
    candidates
}

/// Whether `path` is a file this process could exec.
///
/// The mode bits are checked rather than only the file type, because a runtime installed from a
/// tarball can land as a plain file and a spawn of it would fail with `EACCES` — a second, more
/// confusing spelling of "not found" that would send a user looking for the wrong problem.
fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        return meta.permissions().mode() & 0o111 != 0;
    }
    #[allow(unreachable_code)]
    true
}

/// The absolute path of a helper program, or `None` when the machine has none.
///
/// [`runtime_candidates`] cannot answer this: it always puts the bare name first, because that is the
/// spelling a `PATH`-aware spawn needs, so "the candidate list is non-empty" is true on every
/// machine. A caller that has to *decide* about a program — "is Colima here at all" — needs a real
/// answer, which is the one thing a filesystem check gives and a spawn does not: an installed program
/// is found without starting it.
///
/// `PATH` first and [`RUNTIME_DIRS`] after, exactly as [`runtime_candidates`] does, so a program
/// found one way is found the other. The mode bits are checked, because a `colima` that exists and
/// cannot be executed is not a carrier this can start.
fn find_program(program: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|value| std::env::split_paths(&value).collect())
        .unwrap_or_default();
    dirs.extend(runtime_search_dirs());
    find_in(&dirs, program)
}

/// The first directory in `dirs` holding an executable `program`, in order.
fn find_in(dirs: &[PathBuf], program: &str) -> Option<PathBuf> {
    dirs.iter()
        .map(|dir| dir.join(program))
        .find(|path| is_executable(path))
}

/// Lima's home for Colima's instances, when there is one.
///
/// `LIMA_HOME` when the environment names a directory, and otherwise `~/.colima/_lima`: Colima keeps
/// its instances there rather than under `~/.lima`, and without the right value `limactl` reports
/// **no instance at all** — which would read as "nothing to recover" on the one machine this exists
/// for.
fn lima_home_dir() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("LIMA_HOME").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(value);
        return path.is_dir().then_some(path);
    }
    let home = std::env::var_os("HOME")?;
    let path = PathBuf::from(home).join(".colima/_lima");
    path.is_dir().then_some(path)
}

/// Run a program with a bound and an optional environment variable, or `None`.
///
/// Every failure is the same `None` — a spawn that failed, a status that was non-zero, a step that
/// did not finish inside `limit` — because every caller is on the recovery path, where the question
/// is only "did this step get us a working daemon". Which step failed is the `tracing` line's job,
/// not a value to thread through six returns.
async fn run_program(
    program: &Path,
    args: &[&str],
    env: Option<(&str, &std::ffi::OsStr)>,
    limit: Duration,
) -> Option<std::process::Output> {
    let mut command = Command::new(program);
    command.args(args);
    if let Some((key, value)) = env {
        command.env(key, value);
    }
    // The runtime CLIs are console applications and the daemon may be the windowless service
    // binary: without the flag every probe would be handed a fresh, visible window (ADR-0162).
    #[cfg(windows)]
    command.creation_flags(neko_platform::process::console_hiding_flags());
    tokio::time::timeout(limit, command.output())
        .await
        .ok()?
        .ok()
}

/// [`run_program`] with a document on standard input, for the one script that has to arrive intact.
///
/// The bootstrap is a multi-line shell script, and passing it as an **argument** to `wsl.exe` does not
/// survive the trip: the Windows command line is re-parsed on the Linux side, and a measured run
/// arrived with the loop's `i=0` gone (`sh: 7: [: Illegal number:`). Standard input has no quoting
/// to lose, so the script is written there and `sh` reads it with `-s`.
#[cfg(windows)]
async fn run_program_with_stdin(
    program: &std::path::Path,
    args: &[&str],
    stdin_text: &str,
    limit: Duration,
) -> Option<std::process::Output> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;

    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(neko_platform::process::console_hiding_flags());
    let mut child = command.spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        // Closing the handle (dropping it) is what makes `sh -s` start running instead of waiting.
        let _ = stdin.write_all(stdin_text.as_bytes()).await;
        drop(stdin);
    }
    tokio::time::timeout(limit, child.wait_with_output())
        .await
        .ok()?
        .ok()
}

/// The first `<name> <status>` line of `limactl list`, or `None`.
///
/// Split on the **first** space, because instance names are file names and cannot contain one, while
/// a status is a single word today and need not stay one. A `limactl` that failed, an empty list and
/// a malformed line all produce `None` rather than a half-answer, which is what keeps "no instance"
/// from being read as "an instance called `List`".
fn parse_lima_instance(output: &str) -> Option<(String, String)> {
    let line = output.lines().next()?.trim();
    let (name, status) = line.split_once(' ')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some((name.to_owned(), status.trim().to_owned()))
}

/// What, if anything, the carrier's VM needs.
///
/// The decision is a value so it can be asserted without a machine, and it is exactly the ecosystem
/// script's `ensure_daemon` tree: the two conditions that say "this machine could be repaired at all"
/// (there is an instance, and its guest answers nothing) are checked before the state file is
/// believed, because the whole reason the recovery exists is that the state file **lies** — Lima says
/// `Running` while the VM is dead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CarrierRecovery {
    /// Leave it alone. The guest answers, so the daemon's silence has some other cause and the
    /// printed advice stands; or there is no instance to recover.
    Nothing,
    /// `colima start`: the VM is stopped or was never started.
    Start,
    /// `limactl stop -f <instance>` and then `colima start`: the state file says `Running` while the
    /// guest answers nothing, and a plain start refuses until the state file stops saying so.
    Restart,
}

/// The recovery [`Carrier::ensure_daemon`] would perform, given what the VM looks like.
///
/// `instance` is the name `limactl list` reported, or `None` when it reported none.
fn recovery_plan(instance: Option<&str>, status: &str, guest_answers: bool) -> CarrierRecovery {
    if instance.is_none() || guest_answers {
        return CarrierRecovery::Nothing;
    }
    if status == "Running" {
        CarrierRecovery::Restart
    } else {
        CarrierRecovery::Start
    }
}

/// How long [`Carrier::pull`] may take.
///
/// Far longer than every other budget here, and it has to be: this is the one command that talks to a
/// registry over the network rather than to the local daemon. A resolver image is tens of megabytes
/// and a slow link can legitimately spend minutes on it, so a timeout sized like the others would
/// report a working pull as a wedged daemon — the exact misdiagnosis the `m` window's damping exists
/// to avoid, one layer down.
const PULL_TIMEOUT: Duration = Duration::from_secs(600);

/// How long [`Carrier::run`] waits for the container to expose the mounted bundle.
///
/// The entrypoint installs the rule and starts two processes before it is idle, and `exec` works
/// from the moment the container's init is up — so this is short and polled rather than a single
/// sleep, because the common case is "immediately" and a fixed sleep would make every activation
/// pay for the slowest one.
const VISIBILITY_POLLS: u32 = 20;

/// The pause between visibility polls.
const VISIBILITY_INTERVAL: Duration = Duration::from_millis(200);

/// How long [`Carrier::run`] watches a container it just started before it will call it started.
///
/// The entrypoint installs the capture rule, starts the SOCKS listener and starts the engine — and
/// the engine can **refuse**. That refusal is fast and fatal: measured on 2026-10-07,
/// `1:original_bolvan_v2_badsum_3 [bolvan]`, whose argv the zapret1 engine rejects with
/// `could not mod tls`, is `exited 1` 1.2 s after `docker run -d` returns, while `2:general ALT11
/// [flowseal]` stays up indefinitely. The window is a margin over that measured number rather than a
/// round one.
///
/// It is deliberately **not** a health probe. A container is `running` from the moment its process
/// starts, so the only thing this can detect is a container that *stopped* — a slow start can never
/// be mistaken for a failure, which is what makes a fixed window safe here where a "wait until ready"
/// budget would not be.
///
/// What it costs is up to 2.6 s on every activation, and it passes as soon as the window closes
/// rather than waiting for anything to happen. What it buys is that a strategy the engine refuses is
/// reported **as refused**, carrying the engine's own words, instead of as an exit that is up while
/// every probe through it fails — which is how nine rows in the production catalogue came to read
/// `error` with no reason attached (ADR-0096).
const SETTLE_POLLS: u32 = 13;

/// The pause between settle polls.
const SETTLE_INTERVAL: Duration = Duration::from_millis(200);

/// The docker **context** Colima registers for the VM it runs.
///
/// It is how the carrier is named without a socket path: `docker --context colima …` resolves the
/// endpoint from the context, the same value `colima status --json` reports as `docker_socket`, and
/// it costs no extra spawn at detection time the way reading that JSON would.
///
/// Gated with the module that names it: [`colima_carrier`] is the only non-test reader and is
/// macOS-only, and a Linux or Windows build would carry it as dead code otherwise.
#[cfg(target_os = "macos")]
const COLIMA_CONTEXT: &str = "colima";

/// The program that owns the carrier's VM on macOS.
const COLIMA_PROGRAM: &str = "colima";

/// The program that reports and restarts that VM's instance (Lima is what Colima drives).
const LIMACTL_PROGRAM: &str = "limactl";

/// How long `colima start` may take before the carrier is reported as unrecoverable.
///
/// A minute and a half, matching the ecosystem script's own budget (`NEKOTUI_CTR_START_BUDGET`,
/// 1200 tenths): a start that has not finished by then has stopped making progress, and the caller
/// is a user waiting on a keystroke rather than a batch job.
const CARRIER_START_TIMEOUT: Duration = Duration::from_secs(120);

/// How long one step that touches the carrier's VM may take ([`CLI_TIMEOUT`] is for the daemon).
///
/// Ten seconds, matching the ecosystem script's `NEKOTUI_CTR_DAEMON_BUDGET`. The bound exists
/// because of one measured shape: when the VM dies while the host agent's port forwarder survives,
/// the forwarder keeps owning the socket, accepts the connection and holds it open with nothing
/// behind it, so `docker info` does not fail — it **waits**, measured at over seven minutes. The
/// same holds for the SSH the guest probe uses. A step that can hang makes the one diagnosis that
/// needs it into a hang of its own.
const CARRIER_STEP_TIMEOUT: Duration = Duration::from_secs(10);

/// How many of the engine's last lines [`engine_last_words`] reports.
///
/// More than one, because "the last line is the reason" is a claim about an upstream project this
/// product does not own, and the engine is free to print a routine line after a complaint. It does:
/// the measured `1:original_bolvan_v2_badsum_3 [bolvan]` reports `could not mod tls` and then the
/// profile count it had already computed, so a one-line window would have named the profile count.
///
/// Three is enough to span a complaint and its trailing context and small enough to stay a message
/// rather than a log excerpt. It is an upper bound, not a target: an engine that says one thing
/// reports one thing.
const ENGINE_LAST_WORDS: usize = 3;

/// A container's log, kept as the two streams the runtime wrote it to.
///
/// It is two fields rather than one string because `docker logs` **demuxes** the container's two
/// streams onto the CLI's own two streams: the container's stdout becomes the CLI's stdout and its
/// stderr becomes the CLI's stderr. A reader that captures only stdout therefore never sees a single
/// line the container wrote to stderr — and that is where the engine reports everything that went
/// wrong. Measured on `1:original_bolvan_v2_badsum_3 [bolvan]`, the reason the engine refuses it
/// (`could not mod tls`) was on the container's stderr while the routine output was on its stdout, so
/// the one thing the message existed to carry was the one thing the reader dropped.
///
/// The engine's own logging contract is what makes the split meaningful rather than incidental. Both
/// engines route by severity, in `params.c`:
///
/// ```c
/// int DLOG_CON(const char *format, int syslog_priority, va_list args)
/// {
///     return DLOG_FILE(syslog_priority==LOG_ERR ? stderr : stdout, format, args);
/// }
/// ```
///
/// `DLOG_ERR` is the `LOG_ERR` entry point and everything else — the version banner, the profile
/// count, the queue binding — goes to stdout. So "the engine's stderr" *is* "the engine's errors",
/// by the engine's own construction, and reading it is not a heuristic about which line looks like a
/// failure. That distinction is exactly what [`engine_last_words`] needs and what one merged string
/// would throw away.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExitLog {
    /// What the container wrote to its stdout: the entrypoint's progress lines and the engine's
    /// routine output.
    pub stdout: String,
    /// What the container wrote to its stderr: the entrypoint's own complaints, and — by the contract
    /// above — every error the engine reports.
    pub stderr: String,
}

impl ExitLog {
    /// Both streams as one block of text, for a caller that only displays it.
    ///
    /// The entrypoint's progress comes first and the complaints second, which is the order a reader
    /// wants: what it was doing, then what went wrong. Nothing decides anything from this — the
    /// separation survives in the fields, and this is for the two consumers that print.
    #[must_use]
    pub fn merged(&self) -> String {
        let mut text = self.stdout.clone();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&self.stderr);
        text
    }
}

/// The lines one stream holds that the engine wrote, with the entrypoint's own removed.
///
/// The entrypoint prefixes its lines with `zapret-exit:` and neither engine does, so the filter is a
/// property of this product's own script rather than a guess about an upstream project's phrasing.
fn engine_lines(stream: &str) -> Vec<&str> {
    stream
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("zapret-exit:"))
        .collect()
}

/// Why the engine stopped, in its own words.
///
/// The **errors first**: the engine's stderr is where it says what went wrong, so when it said
/// anything there that is the whole answer, and the routine output it printed first is noise in a
/// one-line message. Only when it died silently does this fall back to its stdout, which is then the
/// best available evidence — that it got as far as binding a queue and said nothing else.
///
/// The **last few** lines rather than the last, because the engine can print after its complaint: the
/// measured `1:original_bolvan_v2_badsum_3 [bolvan]` reports `could not mod tls` and then a routine
/// profile count, so the final line alone names the wrong thing.
///
/// The lines are joined with ` · ` so the result is one line wherever it is printed: a message with
/// embedded newlines breaks the CLI's `Error: …` shape and the TUI's single-line status.
#[must_use]
pub fn engine_last_words(logs: &ExitLog) -> String {
    let errors = engine_lines(&logs.stderr);
    let lines = if errors.is_empty() {
        engine_lines(&logs.stdout)
    } else {
        errors
    };
    if lines.is_empty() {
        return "the engine printed nothing".to_owned();
    }
    let start = lines.len().saturating_sub(ENGINE_LAST_WORDS);
    lines[start..].join(" · ")
}

/// The ecosystem commands to run when no container runtime is available.
///
/// A constant rather than a message built at each site, because it is printed by the CLI, by the
/// TUI's exit screen and inside the error's `detail`, and three spellings of the same instruction is
/// how a user ends up running the wrong one.
pub const GUIDANCE: &str = "\
this machine has no container runtime for a zapret exit; the ecosystem tier installs one:
  just zapret-ctr-carrier    on Windows, start a native dockerd inside WSL2 (Docker Desktop cannot desync)
  just zapret-ctr-doctor     what this machine can do, and what to install if it cannot
  just zapret-ctr-setup      check the carrier, build the exit image, convert the strategy corpus
then nekotui owns the exits:  nekotui zapret exit up <strategy>";

/// The container runtime's CLI, resolved once per command.
///
/// Holds the **executable name** rather than a path: the OS resolves it against `PATH` on every
/// invocation, so a user who installs Docker after starting nekotui does not have to restart it.
///
/// `cli` is the **display** name — always `docker` for a runtime that runs over the Docker protocol,
/// including the WSL2 case — while `wsl` is what decides how a command is actually invoked. Keeping
/// the two apart is what lets `exit status` keep saying `docker` while the process it starts is
/// `wsl -d Ubuntu -u root -- docker …`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carrier {
    cli: String,
    /// What is actually spawned, which is `cli` unless the bare name did not answer.
    ///
    /// A field of its own rather than a local in [`Self::invocation`] because it is decided once, at
    /// [`Self::detect`], from what the machine has — and because resolving it per call would make
    /// every argv assertion in this module depend on whether the test machine happens to have a
    /// runtime installed. It differs from `cli` in exactly one case: a launcher with no usable
    /// `PATH`, where it holds the absolute path [`RUNTIME_DIRS`] found. `cli` stays the **display**
    /// name, so a refusal still says `docker` rather than `/usr/local/bin/docker`.
    program: String,
    image: String,
    /// The docker **context** every subcommand is pinned to, when the carrier is not the CLI's active
    /// one.
    ///
    /// `None` means "whatever the CLI's own environment says", which is right on Linux and Windows
    /// where the daemon is local and unambiguous. On macOS the carrier that forwards at L3 is Colima
    /// and the `docker` on `PATH` may be another runtime's shim that has taken the active context
    /// over, so [`Self::detect`] names `colima` here: the exit then lives on the daemon the product
    /// can see, regardless of what else was installed next.
    ///
    /// A *context* rather than a socket path because the CLI resolves it, so this needs no read of
    /// `colima status --json` at detection time — and, measured, `--context` wins over a
    /// `DOCKER_HOST` in the environment, which a bare endpoint would not.
    context: Option<String>,
    wsl: Option<WslCarrier>,
}

/// The WSL2 transport a carrier uses on Windows: which distribution hosts the `dockerd`, and which
/// socket in it to talk to.
///
/// A socket is carried because there are two places a native daemon can live: the distribution's own
/// default socket (if `docker.service` is running under systemd), or the one the ecosystem tier's
/// `zapret-ctr-carrier` starts at a path of its own when the default is not there. Empty means the
/// default; the field is a `String` rather than an enum because it is handed to `docker -H`
/// verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WslCarrier {
    /// The distribution name, as `wsl -d` takes it.
    distro: String,
    /// The daemon's socket inside the distribution, or `None` for the default.
    docker_host: Option<String>,
}

/// What [`Carrier::run`] started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitStarted {
    /// The container's name.
    pub name: String,
    /// The container's log so far, for a caller that shows why an exit is unhappy. Both streams, so
    /// the engine's own errors are in it. Empty when the entrypoint has not printed anything yet,
    /// which is the normal case for a healthy start.
    pub logs: ExitLog,
}

/// One exit to start, with every choice already made by the caller.
#[derive(Debug, Clone)]
pub struct ExitRun<'a> {
    /// The container's name, from [`exit::container_name`].
    pub name: String,
    /// The loopback port the exit is published on: nekotui's choice, above every AUX listener.
    pub host_port: u16,
    /// The port the container listens on inside its netns, from [`exit::CONTAINER_SOCKS_PORT`].
    pub container_port: u16,
    /// The host **loopback** port the exit's Clash API is published on (`ADR-0208`).
    ///
    /// Chosen by the caller from the operating system's free range, not from the AUX block: it is
    /// not a channel and nothing a user dials. Always published on `127.0.0.1`, even when the exit
    /// itself is LAN-shared — the accounting API must not be reachable from the network.
    pub controller_port: u16,
    /// The strategy the exit runs, from the catalog.
    ///
    /// Paired with [`Self::engine`] wherever a running exit is matched (`ADR-0086`): the two engines
    /// share strategy names by design, so the name alone names two containers.
    pub strategy: &'a str,
    /// The engine family the exit executes.
    ///
    /// An [`EngineFamily`] rather than a string, so the label's value is the one
    /// `EngineFamily::display_name` produces and the two cannot disagree — the label is matched
    /// against on the way back in, and a spelling that drifted here would read as "not our
    /// container".
    pub engine: EngineFamily,
    /// The queue the rule feeds and the engine binds.
    pub queue: u16,
    /// The bundle directory, mounted read-only at [`exit::MOUNT_DIR`].
    pub bundle_dir: &'a Path,
    /// The engine's working directory, mounted **writable** at [`exit::ENGINE_CWD`].
    ///
    /// The one mount an exit does not make read-only, because the engine writes here: its
    /// `--hostlist-auto` cache is a file in its working directory. [`Self::run`] carries the
    /// measurement and the reason it is still safe.
    pub assets_dir: &'a Path,
    /// Where the published image caches the engines it fetched, mounted writable.
    ///
    /// A locally built image already carries the engines and never looks here. The published image
    /// (ADR-0259) carries none — ADR-0031 keeps those bytes out of anything we redistribute — and
    /// fetches them from the copyright holder's release on first start. This mount is what makes that
    /// a one-time cost per machine instead of one download per container.
    pub engine_cache_dir: &'a Path,
    /// The resolver the container's own `/etc/resolv.conf` gets.
    ///
    /// A fallback rather than the exit's resolver — `sing-box` resolves through the DoT server in its
    /// own document — but it is passed explicitly so that the container never inherits whatever the
    /// carrier hands out, which on the measured network answered `NXDOMAIN` for the names an exit
    /// exists to unblock.
    pub resolver: &'a str,
    /// Whether to publish the port on the LAN (`0.0.0.0`) rather than on loopback.
    ///
    /// Off by default and off unless a caller asks, because the safe direction is the one that only
    /// this machine can reach. Turning it on is an explicit act the user performs (`shift+-`), and the
    /// label records it so `exit status` can report it back.
    pub share_lan: bool,
    /// Why this exit exists — a channel, or an instrument a measurement started.
    ///
    /// A field of the run rather than of the container, because only the caller knows: `exit up` is
    /// the user's channel and a test's route is the tester's instrument, and they are the same
    /// `docker run` otherwise. See [`exit::ZapretExitRole`].
    pub role: exit::ZapretExitRole,
}

impl ExitRun<'_> {
    /// The host address the port is published on: loopback, or every interface when LAN-shared.
    fn publish_host(&self) -> &'static str {
        if self.share_lan {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        }
    }
}

impl ExitRun<'_> {
    /// The `--label` arguments, which are also how the exit is found again.
    fn labels(&self) -> Vec<String> {
        vec![
            format!("{}=1", exit::LABEL_MARK),
            format!("{}={}", exit::LABEL_STRATEGY, self.strategy),
            // The other half of the exit's identity. Written on every exit, including a probe's, so
            // that a lookup on `(strategy, engine)` finds exactly one container (`ADR-0086`).
            format!("{}={}", exit::LABEL_ENGINE, self.engine.display_name()),
            format!("{}={}", exit::LABEL_PORT, self.host_port),
            format!("{}={}", exit::LABEL_QUEUE, self.queue),
            // The accounting API's own mapping. Written on every exit, probe included, so the
            // reader never has to infer it from the channel's port — it is a different number on a
            // different interface (`ADR-0208`).
            format!("{}={}", exit::LABEL_CONTROLLER, self.controller_port),
            // Written as `1`/`0` rather than only when on, so the fact is explicit on every exit and
            // a reader never has to infer "no label" as "loopback".
            format!("{}={}", exit::LABEL_LAN, u8::from(self.share_lan)),
            // Always written, including for a channel, so that "no label" stays a fact about an
            // older container rather than a value this build might mean anything by.
            format!("{}={}", exit::LABEL_ROLE, self.role.as_str()),
        ]
    }
}

/// The transport a published port speaks.
///
/// Spelled out rather than implied, because docker's `-p` defaults to TCP: `-p 127.0.0.1:53:53` and
/// `-p 127.0.0.1:53:53/udp` are two different mappings, and a resolver that has only the first is
/// unreachable for the UDP query every stub resolver sends first — a failure that looks like "the
/// resolver is down" rather than "the UDP half of the mapping was never written".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortProtocol {
    /// Stream transport, and docker's default.
    Tcp,
    /// Datagram transport, which a DNS listener needs as much as the stream one.
    Udp,
}

impl PortProtocol {
    /// The suffix docker's `-p` takes for this transport.
    ///
    /// Empty for [`Self::Tcp`] rather than `"/tcp"`, so a rendered mapping is byte-identical to what
    /// a user would type by hand — the tests compare against that spelling, and an explicit `/tcp`
    /// would make every assertion in this file read as if it were proving something it is not.
    #[must_use]
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Tcp => "",
            Self::Udp => "/udp",
        }
    }
}

/// One port mapping, with the host side and the container side named separately.
///
/// Separate ports rather than one, because they answer different questions: the container's port is
/// part of the image's contract with us, and the host's is ours to choose. [`ExitRun`] makes the same
/// split; this type is what lets a caller make it for a container that is not an exit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortPublish {
    /// The host address the port is published on.
    ///
    /// `127.0.0.1` for anything built by [`Self::loopback`]. A resolver published on `0.0.0.0` is an
    /// open resolver for the whole network, which is why the DNS subsystem refuses a wildcard rather
    /// than trusting the caller to remember — see [`Self::is_wildcard`].
    pub host_ip: String,
    /// The port on the host.
    pub host_port: u16,
    /// The port inside the container.
    pub container_port: u16,
    /// The transport.
    pub protocol: PortProtocol,
}

impl PortPublish {
    /// A mapping on loopback — the direction only this machine can reach.
    ///
    /// The constructor the DNS subsystem uses for the resolver's HTTP interface, and the default
    /// direction everywhere else in this module: sharing beyond the machine is an act a caller has to
    /// write out, not one it can arrive at by forgetting a field.
    #[must_use]
    pub fn loopback(host_port: u16, container_port: u16, protocol: PortProtocol) -> Self {
        Self::on_host("127.0.0.1", host_port, container_port, protocol)
    }

    /// A mapping on a named host address.
    ///
    /// The caller names the address, and this type never guesses one. It is a separate constructor
    /// rather than a field a caller may set so that "share this" is something written down: the DNS
    /// subsystem is the one caller that does, and it does it because the address it names is the
    /// container runtime's own and is reachable from nowhere else (ADR-0071).
    #[must_use]
    pub fn on_host(
        host_ip: &str,
        host_port: u16,
        container_port: u16,
        protocol: PortProtocol,
    ) -> Self {
        Self {
            host_ip: host_ip.to_owned(),
            host_port,
            container_port,
            protocol,
        }
    }

    /// Whether this mapping is confined to the loopback interface.
    ///
    /// Both families, because `::1` is as unreachable from the network as `127.0.0.1` and a check
    /// that only knew the `IPv4` spelling would report a correct v6-only mapping as exposed.
    #[must_use]
    pub fn is_loopback(&self) -> bool {
        self.host_ip == "127.0.0.1" || self.host_ip == "::1"
    }

    /// Whether this mapping is published on **every** address the machine has.
    ///
    /// The one state no caller may produce: a service on `0.0.0.0` (or `::`) is reachable from the
    /// local network, and for a resolver that is an open resolver. Compared as the string the field
    /// is, because docker's `-p` takes the address it was handed and no normalisation on our side
    /// would change what the daemon binds.
    #[must_use]
    pub fn is_wildcard(&self) -> bool {
        matches!(self.host_ip.as_str(), "0.0.0.0" | "::" | "[::]" | "")
    }

    /// The value docker's `-p` takes.
    #[must_use]
    pub fn render(&self) -> String {
        format!(
            "{}:{}:{}{}",
            self.host_ip,
            self.host_port,
            self.container_port,
            self.protocol.suffix()
        )
    }
}

/// A bind mount: a host path, the path it appears at inside the container, and whether the container
/// may write it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// The host path.
    ///
    /// Translated by [`Carrier::mount_path`] before it reaches the command line, which is what keeps
    /// a Windows drive path usable on the WSL2 carrier — a bind mount the daemon cannot resolve is
    /// an *empty directory* rather than an error, the silent failure this module's docs describe.
    pub source: PathBuf,
    /// The absolute path inside the container.
    pub target: String,
    /// Whether the container may write the mount.
    ///
    /// `false` is the safer direction and the one an exit takes for its bundle; a container that has
    /// to rewrite a config file it was given (the DNS resolver does) needs `true`, and it is written
    /// out here rather than assumed so that a read-only mount is never what a caller got by accident.
    pub read_only: bool,
}

/// What the runtime does when a container exits on its own.
///
/// An enum rather than a `&str`, because the choice that matters here is the *opposite* of the one an
/// exit makes, and a caller should have to write it down rather than pass a string that could be
/// spelled wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartPolicy {
    /// Never restart — what an exit uses, and the runtime's own default.
    ///
    /// A crashed exit must be visible as crashed rather than silently resurrected, which is the
    /// complaint that opened the zapret track (handbook §5.4).
    No,
    /// Restart unless the user stopped it — what the DNS container uses.
    ///
    /// The two situations are genuinely different: a dead exit means one channel stopped steering,
    /// while a dead resolver means every name on the machine stops resolving. Visibility, which is
    /// what `No` buys an exit, comes to the resolver from the guard and the event stream instead.
    UnlessStopped,
}

impl RestartPolicy {
    /// The value docker's `--restart` takes.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::No => "no",
            Self::UnlessStopped => "unless-stopped",
        }
    }
}

/// What the runtime reports about a container's lifecycle.
///
/// Three values rather than a `bool`, because the caller's next move is different for each: a
/// `Stopped` container is started where it is, an `Absent` one has to be created, and a `Running` one
/// is left alone. Collapsing the first two into "not running" is what makes a guard recreate a
/// container it could have simply started — and recreate it with a fresh config, discarding whatever
/// the resolver had learned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerState {
    /// No container with this name.
    Absent,
    /// It exists and is not running.
    Stopped,
    /// It is running.
    Running,
}

impl ContainerState {
    /// Whether the container exists in any form.
    #[must_use]
    pub const fn exists(self) -> bool {
        !matches!(self, Self::Absent)
    }
}

/// One container to start, with every choice already made by the caller.
///
/// The generic counterpart of [`ExitRun`], and deliberately **not** a generalisation of it: an exit's
/// spec carries a strategy, a queue and a role because those are what make it an exit, and folding
/// them into `Option`s here would let an exit be started without them. This type exists for a
/// container that is *infrastructure* rather than a traffic channel — the DNS resolver — and it stays
/// thin because the carrier's job is to spell one `docker run`, not to model what is being run.
#[derive(Debug, Clone)]
pub struct ContainerRun<'a> {
    /// The container's name.
    pub name: String,
    /// The ports to publish. Empty means a container reachable only from its own netns.
    pub ports: Vec<PortPublish>,
    /// The `--label` pairs, which are also how the container is found again.
    pub labels: Vec<(String, String)>,
    /// The `--env` pairs.
    pub env: Vec<(String, String)>,
    /// The bind mounts.
    pub mounts: Vec<Mount>,
    /// The `--cap-add` names. Empty for a container that needs no capability at all.
    pub caps: Vec<String>,
    /// The restart policy, or `None` for the runtime's default.
    pub restart: Option<RestartPolicy>,
    /// The address the container's own `/etc/resolv.conf` gets, or `None` to let the runtime choose.
    ///
    /// `None` is the right value for a resolver container: it does not look names up itself (its
    /// upstreams are IP literals), and inheriting the host's resolver is precisely the leak a
    /// resolver container exists to close.
    pub resolver: Option<&'a str>,
    /// The command to run, appended after the image name. Empty means the image's own default.
    pub command: Vec<String>,
}

impl Carrier {
    /// Find a container runtime, or the refusal that names what to install.
    ///
    /// `NEKOTUI_CTR_RUNTIME` wins when it is set, because that is the name the ecosystem tier already
    /// uses and a machine with two runtimes has to be able to say which one an exit belongs to. It is
    /// taken as given rather than probed first: a user who named a runtime meant that runtime, and
    /// silently falling back to another would put an exit somewhere they are not looking. Resolving
    /// that name through [`RUNTIME_DIRS`] is not a fallback to another runtime — it is the same one,
    /// found without a `PATH` — so the named runtime is searched exactly like the default pair.
    ///
    /// The environment is read **once**, by [`runtime_from_env`], and the rest is
    /// [`Self::detect_with`], which takes the value as an argument.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::UnsupportedEnvironment`] when nothing answers `--version`, with [`GUIDANCE`] in
    /// the detail.
    pub async fn detect(image: impl Into<String>) -> Result<Self, PublicError> {
        Self::detect_with(image, runtime_from_env()).await
    }

    /// [`Self::detect`] with the runtime a caller already resolved.
    ///
    /// `explicit` is the value of `NEKOTUI_CTR_RUNTIME`, resolved once at the process boundary and
    /// threaded in here. It is a parameter rather than a second environment read for two reasons:
    ///
    /// * **One reader.** The interfaces pass the value their configuration carries and the daemon
    ///   passes its own, so no two components can read one variable at two instants and disagree
    ///   about which daemon holds the exits; and
    /// * **Testability.** A search order that can only be exercised by mutating a process-global is
    ///   one no test can drive, and this workspace forbids the mutation
    ///   (`unsafe_code = "forbid"`). A test passes a name that resolves to nothing to see what a
    ///   machine with no container runtime does — which is the only state in which the layer suite is
    ///   safe to run against a live daemon.
    ///
    /// This is the same shape `neko_runtime::xray::XrayResolver` uses for its environment override,
    /// and for the same reason. `None` means "no runtime was named", which is the ordinary case on
    /// every machine that does not set the variable.
    ///
    /// # Errors
    ///
    /// As [`Self::detect`].
    pub async fn detect_with(
        image: impl Into<String>,
        explicit: Option<String>,
    ) -> Result<Self, PublicError> {
        let image = image.into();
        if let Some(explicit) = explicit {
            for program in runtime_candidates(&explicit) {
                let carrier = Self {
                    cli: explicit.clone(),
                    program,
                    image: image.clone(),
                    context: None,
                    wsl: None,
                };
                if carrier.answers().await {
                    return Ok(carrier);
                }
            }
            return Err(unavailable(&explicit));
        }
        // On macOS the carrier that can desynchronise is **Colima**, and it is reached through the
        // docker context it registers. The `docker` on `PATH` may be another runtime's shim — and
        // installing one rewrites the CLI's active context — so resolving by CLI name alone makes the
        // product talk to a daemon that is not the carrier: an exit that is running becomes invisible
        // (`exit status` lists none while `colima` shows it `Up 41 hours`), the image it is running
        // from reads as "not built", and a foreign context that is still booting is reported as "the
        // daemon is not answering" while Colima answers the whole time.
        //
        // So on this platform the carrier is named rather than inferred, unless the user said
        // otherwise: `NEKOTUI_CTR_RUNTIME` still wins above, which is the escape hatch for a machine
        // that deliberately keeps its exits on a context of its own. The `--context` flag is used
        // rather than `docker context use`, because the latter would rewrite the user's global
        // configuration — a side effect of *asking a question* that this must never have.
        //
        // `Colima` is preferred even when another daemon would answer, and that is the point: a
        // daemon that answers is not the same question as a carrier that forwards, and only the
        // latter can desynchronise anything (`zapret-container-carrier-verdict.md` §3, §8).
        #[cfg(target_os = "macos")]
        if let Some(carrier) = colima_carrier(&image).await {
            return Ok(carrier);
        }
        // On Windows the carrier that can desynchronise is a `dockerd` inside WSL2, and `docker` on
        // `PATH` is Docker Desktop — which cannot. Try the native one first, then fall back to
        // whatever is on `PATH` so a machine without a WSL daemon keeps its previous behaviour.
        #[cfg(windows)]
        if let Some(wsl) = detect_wsl().await {
            let carrier = Self {
                cli: "docker".to_owned(),
                program: "wsl".to_owned(),
                image: image.clone(),
                context: None,
                wsl: Some(wsl),
            };
            if carrier.answers().await {
                return Ok(carrier);
            }
        }
        // Every candidate is tried rather than only the first that exists, because "installed" and
        // "answers" are different questions: a stale `docker` shim on `PATH` that fails to run must
        // not hide the real one a prefix over, which is the shape a half-finished Docker Desktop
        // upgrade leaves behind.
        for cli in ["docker", "podman"] {
            for program in runtime_candidates(cli) {
                let carrier = Self {
                    cli: cli.to_owned(),
                    program,
                    image: image.clone(),
                    context: None,
                    wsl: None,
                };
                if carrier.answers().await {
                    return Ok(carrier);
                }
            }
        }
        Err(unavailable("docker"))
    }

    /// The runtime CLI's name, for a caller that prints it.
    #[must_use]
    pub fn cli(&self) -> &str {
        &self.cli
    }

    /// The image an exit is started from.
    #[must_use]
    pub fn image(&self) -> &str {
        &self.image
    }

    /// Whether the CLI exists at all, which is a different question from whether its daemon answers.
    async fn answers(&self) -> bool {
        self.output(&["--version"]).await.is_ok()
    }

    /// Whether the daemon is reachable.
    ///
    /// Separate from [`Self::answers`] so that a machine with the CLI installed and the daemon
    /// stopped gets a message about the daemon. That is the state a fresh install is in, and telling
    /// a user to install Docker when they already have it is worse than saying nothing.
    #[must_use]
    pub async fn daemon_answers(&self) -> bool {
        self.output(&["info", "--format", "{{.ServerVersion}}"])
            .await
            .is_ok()
    }

    /// Whether this carrier forwards packets at L3, or terminates the container's TCP in userspace.
    ///
    /// Only Windows has a carrier that answers every question and cannot desynchronise: `docker` on
    /// `PATH` is Docker Desktop, which reassembles the container's stream and reopens the connection
    /// from its own address, so the fake and split segments an exit produces never reach the wire
    /// (`zapret-container-carrier-verdict.md` §2). The daemon names itself in `OperatingSystem` —
    /// Docker Desktop on every platform, the distribution for a native `dockerd` — which is the same
    /// distinction [`wsl_docker_answers`] uses.
    ///
    /// Every other platform answers `false`, because the carriers the product selects there
    /// (Colima with `--network-address`, a Linux `dockerd`, Podman) are L3 forwarders, and Colima
    /// without the address flags is a different instance the doctor rejects by name rather than by
    /// this question.
    async fn forwards_at_l3(&self) -> bool {
        #[cfg(windows)]
        {
            match self
                .output(&["info", "--format", "{{.OperatingSystem}}"])
                .await
            {
                Ok(output) => !output.contains("Docker Desktop"),
                // A daemon that cannot even name its operating system is not one to trust with a
                // desync; the caller's start path still has the native one to try.
                Err(_) => false,
            }
        }
        #[cfg(not(windows))]
        {
            true
        }
    }

    /// The carrier to use, having brought it up — or `None` when it cannot be made to answer.
    ///
    /// The **returned carrier is the one that answered**, not necessarily `self`: on Windows the
    /// daemon that has to serve an exit is a native `dockerd` inside WSL2, and a machine whose daemon
    /// is merely stopped is detected as the `docker` on `PATH` (Docker Desktop). Starting the native
    /// one therefore *switches* the carrier, and returning `bool` would leave the caller asking a
    /// Desktop that does not hold the image whether the image is built (`ADR-0165`).
    ///
    /// [`Self::daemon_answers`] first, because that is the ordinary case and it must cost exactly one
    /// `docker info`. Only when that fails is the carrier's machine examined and, if it can be made to
    /// serve, started.
    ///
    /// # What this is the twin of
    ///
    /// `scripts/zapret-ctr.sh::ensure_daemon`, which exists because of one incident: the carrier's VM
    /// died while the host agent that owned it kept running, so Lima still reported the instance as
    /// `Running`, the forwarded socket still accepted a connection, and every command printed "the
    /// daemon is not answering" with the advice `colima start` — advice that could not work, because
    /// Colima believed the VM was up. The recovery that fixed it is reproduced here for the product,
    /// along with its three conditions and its bounds. The script remains the ecosystem's copy; this
    /// is the one an installed product can reach, since it has no `just` and no repository.
    ///
    /// # Why the caller decides when this runs
    ///
    /// It **starts a virtual machine**, so it is only ever called from a path the user asked for: the
    /// act of starting an exit ([`Self::run`]'s callers) or of arming the tier. A read — `exit status`,
    /// the TUI's five-second router probe, `doctor` — must call [`Self::daemon_answers`] instead, or a
    /// stopped carrier would turn every probe into a minute-long wait ([`CARRIER_START_TIMEOUT`]).
    ///
    /// # Errors
    ///
    /// None: it answers whether the daemon is reachable, and a machine this cannot repair is the same
    /// "no" as a daemon that never answered. The refusal is built by the caller, from the same status
    /// a plain probe would have produced, so a recovery that fails changes nothing a user sees.
    #[must_use]
    pub async fn ensure_daemon(&self) -> Option<Self> {
        let answers = self.daemon_answers().await;
        // Answering is not forwarding. Docker Desktop answers every question and reassembles the
        // container's TCP, so accepting it here is how an exit came to be started on the one runtime
        // the verdict rules out while the native `dockerd` prepared for this machine sat stopped —
        // the exit answered, served the hosts no strategy touches, and failed every desynced one
        // (`ADR-0165`). Only a carrier that forwards short-circuits the start below.
        // A carrier this process built from the native WSL2 socket has already been classified by
        // `wsl_docker_answers`, so the question is only worth a second `docker info` when the answer
        // came from a daemon found some other way — `docker` on `PATH`, which on Windows is Desktop.
        if answers && (self.wsl.is_some() || self.forwards_at_l3().await) {
            return Some(self.clone());
        }
        // Windows: the carrier that forwards at L3 is a native `dockerd` inside WSL2, and the ecosystem
        // tier prepared one at a socket of its own. It is *not* running after a reboot or a
        // `wsl --shutdown`, and the user is not expected to run anything outside the product — so this
        // is where it is started (`ADR-0165`). It is tried even when `self` is the Desktop CLI: that is
        // exactly the machine that needs the switch.
        #[cfg(windows)]
        if let Some(wsl) = ensure_wsl_daemon().await {
            return Some(Self {
                cli: "docker".to_owned(),
                program: "wsl".to_owned(),
                image: self.image.clone(),
                context: None,
                wsl: Some(wsl),
            });
        }
        // A machine whose native daemon cannot be started keeps its previous behaviour rather than
        // losing the only carrier it has. The exit is then a Desktop exit, and it cannot
        // desynchronise: that is a limit the status reports, not one this may hide.
        if answers {
            tracing::warn!(
                target: "runtime",
                "the container carrier terminates TCP in userspace (Docker Desktop), so a desync \
                 started on it will not reach the wire; no native WSL2 dockerd could be started"
            );
            return Some(self.clone());
        }
        if !cfg!(target_os = "macos") {
            return None;
        }
        let Some(colima) = find_program(COLIMA_PROGRAM) else {
            return None;
        };
        let Some(limactl) = find_program(LIMACTL_PROGRAM) else {
            return None;
        };
        let Some(lima_home) = lima_home_dir() else {
            return None;
        };

        // `<name> <status>`, first line. Read from local state, but bounded all the same: this is one
        // `limactl` spawn on a path that already knows the daemon is unhappy, and a `limactl` that
        // hangs must not become the product's hang.
        let Some(listed) = run_program(
            &limactl,
            &["list", "--format", "{{.Name}} {{.Status}}"],
            None,
            CLI_TIMEOUT,
        )
        .await
        else {
            return None;
        };
        let listed = String::from_utf8_lossy(&listed.stdout);
        let Some((instance, status)) = parse_lima_instance(&listed) else {
            return None;
        };

        // The third condition: the guest answers. Against a dead VM the SSH handshake rides the live
        // forwarder and never completes, which is why this is bounded like every other step here.
        let guest_answers = run_program(
            &limactl,
            &["shell", &instance, "--", "true"],
            Some(("LIMA_HOME", lima_home.as_os_str())),
            CARRIER_STEP_TIMEOUT,
        )
        .await
        .is_some_and(|output| output.status.success());

        let plan = recovery_plan(Some(&instance), &status, guest_answers);
        let (CarrierRecovery::Start | CarrierRecovery::Restart) = plan else {
            return None;
        };
        tracing::info!(
            target: "runtime",
            instance = %instance,
            status = %status,
            restart = plan == CarrierRecovery::Restart,
            "the container carrier is silent; starting it (each step is bounded)"
        );
        if plan == CarrierRecovery::Restart {
            // Forced, and its error ignored: on an instance that is already stopped the forced stop
            // is a no-op, which is what lets one path cover both the corpse and the stopped VM.
            let _ = run_program(
                &limactl,
                &["stop", "-f", &instance],
                Some(("LIMA_HOME", lima_home.as_os_str())),
                CARRIER_STEP_TIMEOUT,
            )
            .await;
        }
        // No flags: the recommended ones (`--vm-type vz`, `--network-address`,
        // `--network-preferred-route`) are one-time settings the profile already carries, so a plain
        // start reproduces them rather than overriding them.
        let started = run_program(&colima, &["start"], None, CARRIER_START_TIMEOUT)
            .await
            .is_some_and(|output| output.status.success());
        if !started {
            return None;
        }
        self.daemon_answers().await.then(|| self.clone())
    }

    /// Whether the exit image is present locally.
    #[must_use]
    pub async fn image_present(&self) -> bool {
        self.output(&["image", "inspect", &self.image])
            .await
            .is_ok()
    }

    /// Fetch `self.image` without starting anything.
    ///
    /// A verb of its own rather than leaving the pull to [`Self::run_container`], and the difference is
    /// the whole point of the preparation tier: `docker run` pulls implicitly, so a "prepare the
    /// ecosystem" step built on `run` would leave a container **running** — the activation the
    /// preparation is defined as *not* doing. This asks the daemon for the image and stops there.
    ///
    /// The image is the pinned `name@sha256:…` reference, never a tag, so this is also where §D1's
    /// digest pin becomes true on a real machine rather than only in a constant.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when the daemon refuses or cannot reach the registry, and
    /// [`ErrorCode::Timeout`] when it does not finish inside [`PULL_TIMEOUT`].
    pub async fn pull(&self) -> Result<(), PublicError> {
        let args = vec!["pull".to_owned(), self.image.clone()];
        self.output_owned(&args, PULL_TIMEOUT).await.map(|_| ())
    }

    /// Every exit this product started, running or not.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when the daemon refuses, and [`ErrorCode::Timeout`] when
    /// it does not answer in time.
    pub async fn list(&self) -> Result<Vec<exit::ExitRecord>, PublicError> {
        let output = self
            .output(&["ps", "-a", "--filter", LIST_FILTER, "--format", LIST_FORMAT])
            .await?;
        Ok(exit::parse_records(&output))
    }

    /// Start an exit and confirm it can see what it was given.
    ///
    /// Idempotent by construction: an exit *is* "a container with this name", so a previous one is
    /// removed first. That is also how a strategy is changed on the same port, and it costs nothing
    /// on the host — the netns and the rule inside it die with the container (handbook §5.4).
    ///
    /// # Errors
    ///
    /// * [`ErrorCode::ExternalProcessFailed`] when the runtime refuses to start the container.
    /// * [`ErrorCode::UnsupportedEnvironment`] when the bundle is not visible inside the container,
    ///   which is the silent empty-mount failure the module docs describe. The container is removed
    ///   before the error is returned, so a failed activation does not leave an exit behind.
    /// * [`ErrorCode::Timeout`] when the runtime does not answer.
    pub async fn run(&self, spec: &ExitRun<'_>) -> Result<ExitStarted, PublicError> {
        // Best effort: "there was no previous container" and "the previous container is gone" are the
        // same state, and reporting the first as a failure would make the second activation on a port
        // refuse.
        let _ = self.output(&["rm", "-f", &spec.name]).await;

        let args = self.exit_argv(spec);

        // No `--restart`: a crashed exit must be visible as crashed rather than silently resurrected,
        // which is the complaint that opened this track (handbook §5.4).
        self.output_owned(&args, RUN_TIMEOUT).await?;

        if let Err(error) = self.confirm_visible(&spec.name).await {
            // The container is torn down before the error travels: leaving it would make the next
            // attempt on this port remove it anyway, and in between a user would see an exit in the
            // list that is not steering anything.
            let _ = self.output(&["rm", "-f", &spec.name]).await;
            return Err(error);
        }

        if let Err(error) = self.confirm_running(&spec.name).await {
            let _ = self.output(&["rm", "-f", &spec.name]).await;
            return Err(error);
        }

        Ok(ExitStarted {
            name: spec.name.clone(),
            logs: self.logs(&spec.name).await.unwrap_or_default(),
        })
    }

    /// Start a container described by `spec`, without the assumptions [`Self::run`] makes for an exit.
    ///
    /// The differences are the whole reason there is a second entry point rather than a wider
    /// [`ExitRun`]:
    ///
    /// * **No `rm -f` first.** An exit *is* its name, so replacing a previous one is how a strategy
    ///   changes on a port; a container that is infrastructure is not, and deleting the previous one
    ///   unasked would turn "start it" into "restart it" without the caller having said so. A caller
    ///   that wants replacement calls [`Self::remove`] first.
    /// * **No capabilities of its own.** [`Self::run`] adds `NET_ADMIN`/`NET_RAW` because a packet
    ///   filter needs them; this adds only what `spec.caps` names, so a container that needs none
    ///   gets none — granting a capability "just in case" is how a bonus subsystem becomes a
    ///   privileged one.
    /// * **No visibility check.** [`Self::run`] confirms the strategy bundle is readable inside the
    ///   container because an invisible bundle is a silent empty mount. A caller here is expected to
    ///   ask the container itself whether it is healthy — the DNS engine polls the resolver's own
    ///   HTTP endpoint — which is the same check made against the thing that would actually fail,
    ///   rather than against a proxy for it.
    ///
    /// The container id `docker run -d` prints is returned, trimmed: it is what a diagnostic shows
    /// when a container started but is not behaving.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when the runtime refuses to start the container, and
    /// [`ErrorCode::Timeout`] when it does not answer.
    pub async fn run_container(&self, spec: &ContainerRun<'_>) -> Result<String, PublicError> {
        let args = self.container_argv(spec);
        Ok(self
            .output_owned(&args, RUN_TIMEOUT)
            .await?
            .trim()
            .to_owned())
    }

    /// The arguments one `docker run` for an **exit** becomes.
    ///
    /// Separate from [`Self::run`] for the reason [`Self::container_argv`] is separate from
    /// [`Self::run_container`]: the mapping from a description to a command line is the part that can
    /// be wrong in a way nobody notices. This one was inline for as long as it existed, and the mount
    /// modes below are exactly what that cost — the working directory was read-only, which is correct
    /// for a file the container only reads and wrong for the one the engine writes, and no test could
    /// see it because there was no function to test.
    fn exit_argv(&self, spec: &ExitRun<'_>) -> Vec<String> {
        let mut args = vec![
            "run".to_owned(),
            "-d".to_owned(),
            "--name".to_owned(),
            spec.name.clone(),
            // The two capabilities `nft -f` and a raw socket need. Nothing else is added: the exit
            // is a packet filter, not a privileged helper.
            "--cap-add".to_owned(),
            "NET_ADMIN".to_owned(),
            "--cap-add".to_owned(),
            "NET_RAW".to_owned(),
            "--dns".to_owned(),
            spec.resolver.to_owned(),
            // A bare `-p <p>:<p>` would publish on every interface *and* tie the exit's identity to
            // a number the image owns. The host is bound explicitly: loopback unless the user asked
            // for LAN sharing (`shift+-`), so the default is the direction only this machine can
            // reach. The two ports differ because the container listens on its own fixed port and the
            // host publishes it somewhere nekotui chose.
            "-p".to_owned(),
            format!(
                "{}:{}:{}",
                spec.publish_host(),
                spec.host_port,
                spec.container_port
            ),
            // The accounting API. A second mapping, always on loopback: the controller is not a
            // channel, and a LAN-shared exit must not expose it (`ADR-0208`). The container side is
            // the fixed port the rendered `sing-box` document binds.
            "-p".to_owned(),
            format!(
                "127.0.0.1:{}:{}",
                spec.controller_port,
                exit::CONTAINER_CONTROLLER_PORT
            ),
            // The bundle: the command line, the capture rule, the resolver document. The engine never
            // writes here, so it is read-only.
            "-v".to_owned(),
            format!(
                "{}:{}:ro",
                self.mount_path(spec.bundle_dir),
                exit::MOUNT_DIR
            ),
            // The engine's working directory, **writable** — the only mount here that is.
            //
            // The engine's cwd is not only where it *reads* its relative file names, it is where it
            // *writes* them: `--hostlist-auto=<file>` is a discovery cache the engine creates and
            // appends to as it finds hosts, and upstream runs the engine from the zapret directory,
            // which is writable. A read-only cwd turns that feature into a startup refusal — measured
            // on `1:YTDisBystro_34_2 [zapretgui]` and `1:YTDisBystro_34_4 [zapretgui]`, whose engine
            // exits 1 with `cannot create autohostlist.txt` while the capture rule is installed and
            // the queue is bound, so the exit reports "up" and every probe through it times out. The
            // two strategies are in the vendored corpus and their argv is correct; the mount was not.
            //
            // It is safe because of what this directory is. It is *derived state*: `exit::reset`
            // removes the whole bundle before every export, and the export re-materialises each asset
            // from the content-addressed store, which is never mounted into the container. So nothing
            // the engine writes here can outlive one activation, and nothing it writes can reach a
            // file the product owns. The `..` of this mount is the container's own `/`, not the host's
            // parent directory, so there is nowhere else for it to write either.
            "-v".to_owned(),
            format!("{}:{}", self.mount_path(spec.assets_dir), exit::ENGINE_CWD),
            // The published image's engine cache. Writable, and outside both the bundle and the
            // engine's working directory so a strategy cannot see or alter what is reused. A locally
            // built image ignores it; the published one fills it once (ADR-0259).
            "-v".to_owned(),
            format!(
                "{}:{}",
                self.mount_path(spec.engine_cache_dir),
                exit::ENGINE_CACHE
            ),
        ];
        for label in spec.labels() {
            args.push("--label".to_owned());
            args.push(label);
        }
        args.push(self.image.clone());
        args
    }

    /// The arguments one `docker run` for `spec` becomes.
    ///
    /// A pure function of the spec and the carrier, and separate from [`Self::run_container`] for the
    /// reason every renderer in this workspace is separate from its effect: the mapping from a
    /// description to a command line is the part that can be wrong in a way nobody notices, and it is
    /// the part a test can check without a container runtime.
    fn container_argv(&self, spec: &ContainerRun<'_>) -> Vec<String> {
        let mut args = vec![
            "run".to_owned(),
            "-d".to_owned(),
            "--name".to_owned(),
            spec.name.clone(),
        ];
        for port in &spec.ports {
            args.push("-p".to_owned());
            args.push(port.render());
        }
        for (key, value) in &spec.labels {
            args.push("--label".to_owned());
            args.push(format!("{key}={value}"));
        }
        for (key, value) in &spec.env {
            args.push("--env".to_owned());
            args.push(format!("{key}={value}"));
        }
        for mount in &spec.mounts {
            args.push("-v".to_owned());
            args.push(format!(
                "{}:{}{}",
                self.mount_path(&mount.source),
                mount.target,
                if mount.read_only { ":ro" } else { "" }
            ));
        }
        for cap in &spec.caps {
            args.push("--cap-add".to_owned());
            args.push(cap.clone());
        }
        if let Some(policy) = spec.restart {
            args.push("--restart".to_owned());
            args.push(policy.as_str().to_owned());
        }
        if let Some(resolver) = spec.resolver {
            args.push("--dns".to_owned());
            args.push(resolver.to_owned());
        }
        args.push(self.image.clone());
        args.extend(spec.command.iter().cloned());
        args
    }

    /// Start an existing container that is not running.
    ///
    /// The one operation a guard needs and an exit never does: an exit is removed and recreated when
    /// its strategy changes, while a resolver container that the runtime stopped — because the daemon
    /// restarted, or the machine woke — is the same container with the same published port, and
    /// starting it is cheaper and less disruptive than replacing it.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when there is no such container or the runtime refuses.
    pub async fn start(&self, name: &str) -> Result<(), PublicError> {
        self.output(&["start", name]).await.map(|_| ())
    }

    /// What the runtime says about the container's lifecycle.
    ///
    /// One `inspect` rather than an existence test plus a running test, because the caller's next move
    /// depends on all three answers and asking twice can see two different states: a container that
    /// was stopped between the calls would be reported as absent and started a second time.
    ///
    /// [`ContainerState::Absent`] is also what a **daemon that is not answering** produces, because
    /// `docker inspect` fails the same way for both and the runtime's error text is not a contract.
    /// A caller that has to tell them apart asks [`Self::daemon_answers`] first — the same split
    /// [`Self::image_present`] already relies on.
    #[must_use]
    pub async fn state(&self, name: &str) -> ContainerState {
        match self
            .output(&["inspect", "--format", "{{.State.Status}}", name])
            .await
        {
            Ok(out) if out.trim() == "running" => ContainerState::Running,
            Ok(_) => ContainerState::Stopped,
            Err(_) => ContainerState::Absent,
        }
    }

    /// Stop and remove an exit.
    ///
    /// Removal rather than `stop`, because a stopped exit is a container that still owns its name and
    /// its published port, and the next activation on that port would have to remove it anyway.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when the runtime refuses. A missing container is not a
    /// refusal: `rm -f` is idempotent and reports success.
    pub async fn remove(&self, name: &str) -> Result<(), PublicError> {
        self.output(&["rm", "-f", name]).await.map(|_| ())
    }

    /// The container's log, both streams.
    ///
    /// **Both**, and that is the whole point of this signature. The runtime demuxes the container's
    /// two streams onto the CLI's own, so a reader that returns the CLI's stdout returns only what the
    /// container wrote to *its* stdout — the engine's routine output, with every error missing. See
    /// [`ExitLog`] for the measurement and for why the split is the engine's own logging contract
    /// rather than a guess.
    ///
    /// `--tail 40` bounds it because the common case is a healthy exit whose log nobody reads, and a
    /// container that has been up for a week would otherwise be read in full on every call.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when the container does not exist.
    pub async fn logs(&self, name: &str) -> Result<ExitLog, PublicError> {
        let (stdout, stderr) = self.output_streams(&["logs", "--tail", "40", name]).await?;
        Ok(ExitLog { stdout, stderr })
    }

    /// The program and arguments a subcommand becomes on this carrier.
    ///
    /// For a WSL2 carrier this is the one place the `wsl -d <distro> -u root -- docker …` spelling is
    /// written: `-u root` because the daemon's socket is owned by root inside the distribution and the
    /// product runs as the Windows user, and `-H` only when the daemon is at the socket the ecosystem
    /// tier started rather than the distribution's own. For a carrier pinned to a docker **context**
    /// (macOS, [`Self::context`]) it is where `--context <name>` is written. For every other carrier
    /// it is the CLI and the arguments unchanged — the CLI being [`Self::program`], which is the bare
    /// name on a machine whose `PATH` answers it and an absolute path on one whose launcher has no
    /// usable `PATH`.
    fn invocation(&self, subcommand: &[String]) -> (String, Vec<String>) {
        match &self.wsl {
            None => {
                let mut argv = Vec::with_capacity(subcommand.len() + 2);
                // The context goes **before** the subcommand, which is where the CLI's own global
                // flags live — the same place the WSL transport puts `-H`. It is the pinned carrier
                // and not the active one, which is the whole of `ADR-0150`.
                if let Some(context) = &self.context {
                    argv.push("--context".to_owned());
                    argv.push(context.clone());
                }
                argv.extend(subcommand.iter().cloned());
                (self.program.clone(), argv)
            }
            Some(wsl) => {
                let mut argv = vec![
                    "-d".to_owned(),
                    wsl.distro.clone(),
                    "-u".to_owned(),
                    "root".to_owned(),
                    "--".to_owned(),
                    "docker".to_owned(),
                ];
                if let Some(host) = &wsl.docker_host {
                    argv.push("-H".to_owned());
                    argv.push(host.clone());
                }
                argv.extend(subcommand.iter().cloned());
                ("wsl".to_owned(), argv)
            }
        }
    }

    /// A host path as the carrier must see it.
    ///
    /// Unchanged except on a WSL2 carrier, where a Windows drive path has to become `/mnt/<drive>/…`:
    /// a Linux `dockerd` cannot interpret `C:\…`, and a bind mount it cannot resolve yields an empty
    /// directory rather than an error — the silent failure this module's docs name.
    fn mount_path(&self, path: &Path) -> String {
        if self.wsl.is_some() {
            wsl_mount_path(path)
        } else {
            path.display().to_string()
        }
    }

    /// Whether the bundle the exit was given is actually visible inside it.
    ///
    /// The check is one `exec` against the file the entrypoint itself reads first, so a success here
    /// means the two mounts resolved *and* the entrypoint will find its command line. Polled rather
    /// than slept on: a container that has just been created is not always ready for `exec`, and the
    /// common case is ready immediately.
    async fn confirm_visible(&self, name: &str) -> Result<(), PublicError> {
        let probe = format!("{}/{}", exit::MOUNT_DIR, exit::ARGV_FILE);
        for _ in 0..VISIBILITY_POLLS {
            if self
                .output(&["exec", name, "test", "-f", &probe])
                .await
                .is_ok()
            {
                return Ok(());
            }
            tokio::time::sleep(VISIBILITY_INTERVAL).await;
        }
        Err(PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "the exit started but cannot see the strategy it was given",
        )
        .detail(format!(
            "{probe} is not readable inside the container {name}. This is how a bind mount of a path \
             the carrier does not share fails: it produces an empty directory rather than an error, \
             so the exit would run with no command line and appear to do nothing. Move the state \
             directory under a shared path, or run 'just zapret-ctr-doctor' to see what this carrier \
             shares. The container was removed."
        )))
    }

    /// Refuse to call an exit started when it has already stopped.
    ///
    /// A container that starts and stops within a second is the shape this exists for, and it is
    /// indistinguishable from a healthy one at every earlier point: `docker run -d` succeeds, the
    /// bundle is mounted and readable, and the SOCKS listener binds. Only the engine refuses, and its
    /// refusal takes the whole container down with it because the entrypoint stops the other child as
    /// soon as either exits — which is the correct behaviour and the reason this check can be a
    /// liveness poll rather than a log inspection.
    ///
    /// The error is [`ErrorCode::ZapretIncompatibleField`] on purpose. It is the code
    /// `ZapretService::test` reads as "this is a property of the strategy, not of the machine"
    /// (`is_strategy_fault`), so a strategy the engine refuses is recorded as `unusable` and the sweep
    /// walks past it rather than stopping on it or filing nine timeouts under its name. The engine's
    /// own last words go in the `detail`, because "the engine refused" without the reason is a
    /// message a user cannot act on.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ZapretIncompatibleField`] when the container stopped inside the settle window, and
    /// [`ErrorCode::ExternalProcessFailed`] when the runtime cannot be asked about it at all — the
    /// second is not a strategy fault and must not be classified as one.
    async fn confirm_running(&self, name: &str) -> Result<(), PublicError> {
        // Kept across the polls: an error at the *end* of the window is the runtime's answer, while an
        // error in the middle of it is a daemon that has not caught up with the container it just
        // created. The distinction is the whole of the retry.
        let mut last_error: Option<PublicError> = None;
        for _ in 0..SETTLE_POLLS {
            match self
                .output(&["inspect", "-f", "{{.State.Status}}", name])
                .await
            {
                Ok(status) if status.trim() == "running" => {}
                Ok(status) => {
                    let logs = self.logs(name).await.unwrap_or_default();
                    // The engine's words go in the **message**, not only in the `detail`, and that is
                    // a deliberate departure from how the rest of this module reports. `PublicError`'s
                    // `Display` is the message alone and `nekotui` converts errors with
                    // `anyhow::Error::msg`, so a `detail` never reaches a terminal — and the reason
                    // the engine refused is the one thing a user can act on. It is also what the
                    // sweep's log line prints, so a sweep of two hundred strategies leaves a record
                    // of *why* each unusable one was unusable.
                    return Err(PublicError::new(
                        ErrorCode::ZapretIncompatibleField,
                        format!(
                            "the exit started and stopped: the engine refused this strategy ({})",
                            engine_last_words(&logs)
                        ),
                    )
                    .detail(format!(
                        "{name} is {}, and the engine's own last words are above. The strategy is \
                         recorded as unusable and is skipped; it will fail the same way until the \
                         strategy or the exit image changes. The container was removed.",
                        status.trim(),
                    )));
                }
                // The runtime cannot describe a container it just started. Retried rather than
                // returned, because the first `inspect` of a container started through `wsl.exe` can
                // arrive before the daemon has an answer (`docker inspect … failed` in the footer,
                // beside an exit that then worked). An error that outlives the settle window is still
                // returned: a machine that cannot answer is not a strategy that cannot run, and the two
                // must not be conflated.
                Err(error) => last_error = Some(error),
            }
            tokio::time::sleep(SETTLE_INTERVAL).await;
        }
        // The window closed with the runtime still unable to describe the container. That is a fault
        // of the runtime rather than of the strategy, so it is returned as it stands.
        match last_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Run one subcommand and return its stdout, or the refusal that names it.
    async fn output(&self, args: &[&str]) -> Result<String, PublicError> {
        let owned: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        self.output_owned(&owned, CLI_TIMEOUT).await
    }

    async fn output_owned(&self, args: &[String], limit: Duration) -> Result<String, PublicError> {
        let (stdout, _) = self.output_streams_owned(args, limit).await?;
        Ok(stdout)
    }

    /// Both of a subcommand's streams, with the same shape as [`Self::output`].
    async fn output_streams(&self, args: &[&str]) -> Result<(String, String), PublicError> {
        let owned: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        self.output_streams_owned(&owned, CLI_TIMEOUT).await
    }

    /// Run one subcommand and return **both** of its streams.
    ///
    /// The pair exists because one subcommand's stderr is data rather than a complaint: `logs` puts
    /// the container's stderr records there, and the only way to see them is to read the CLI's stderr
    /// as well. Everything else wants [`Self::output_owned`], which discards it.
    ///
    /// A non-zero status is still an error whichever subcommand it was: a `logs` that failed has a
    /// reason on one of the two streams, and that reason is the error's message.
    async fn output_streams_owned(
        &self,
        args: &[String],
        limit: Duration,
    ) -> Result<(String, String), PublicError> {
        let (program, argv) = self.invocation(args);
        let mut command = Command::new(&program);
        command.args(&argv);
        // Windows: run the child **without our console**. Two reasons, both measured. A console
        // application given this console can set `ENABLE_VIRTUAL_TERMINAL_INPUT` on the input buffer
        // every process here shares, which is what turned an arrow into `ESC [ A` mid-session
        // (`ADR-0157`, `ADR-0158`); and a console child can read the keys the interface is waiting
        // for. Neither is a thing a carrier subcommand needs, and `CREATE_NO_WINDOW` is the documented
        // way to say so. It is not `DETACHED_PROCESS`: stdin/stdout/stderr stay the pipes this call
        // gave them, so the output is still captured.
        #[cfg(windows)]
        command.creation_flags(neko_platform::process::console_hiding_flags());
        let future = command.output();
        let output = tokio::time::timeout(limit, future)
            .await
            .map_err(|_| {
                PublicError::new(
                    ErrorCode::Timeout,
                    format!(
                        "{} {} did not answer",
                        self.cli,
                        args.first().map_or("", String::as_str)
                    ),
                )
                .detail(format!("waited {}s", limit.as_secs()))
            })?
            .map_err(|error| {
                PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    format!("cannot run {}", self.cli),
                )
                .detail(error.to_string())
            })?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if !output.status.success() {
            let message = if stderr.trim().is_empty() {
                stdout.trim().to_owned()
            } else {
                stderr.trim().to_owned()
            };
            return Err(PublicError::new(
                ErrorCode::ExternalProcessFailed,
                format!(
                    "{} {} failed",
                    self.cli,
                    args.first().map_or("", String::as_str)
                ),
            )
            .detail(message));
        }
        Ok((stdout, stderr))
    }
}

/// The refusal [`Carrier::detect`] returns when nothing answers.
fn unavailable(cli: &str) -> PublicError {
    PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        format!("no container runtime found (tried {cli})"),
    )
    .detail(GUIDANCE)
}

/// A runtime name that **resolves to nothing**: the documented way to ask the product to behave as if
/// the machine had no container runtime.
///
/// Set `NEKOTUI_CTR_RUNTIME=nekotui-none` and every carrier detection reports the "no container
/// runtime" state and prints [`GUIDANCE`] — which is what a diagnostic wants to show without
/// uninstalling anything, and what a user wants when they are checking which errors come from the
/// carrier and which do not.
///
/// The `neko-control` integration tests set it for the same reason, and it is the reason this is a
/// named constant rather than a literal: a fixture that drives a real `AppService` reaches the
/// **live daemon** otherwise — a restore tears down the exits it finds, so a suite run on a
/// developer's machine would delete the containers that developer is using (`ADR-0150`).
pub const NO_RUNTIME: &str = "nekotui-none";

/// The container runtime `NEKOTUI_CTR_RUNTIME` names, if it names one.
///
/// The **one** place the variable's name is spelled. [`Carrier::detect`] uses it, and the binaries
/// use it to fill the field their services carry ([`Carrier::detect_with`]), so "which runtime" has
/// a single reader rather than a reader per component (`ADR-0150`). A value that is empty or only
/// whitespace is not a name, and is dropped here rather than wherever it would first be spawned.
#[must_use]
pub fn runtime_from_env() -> Option<String> {
    std::env::var_os("NEKOTUI_CTR_RUNTIME")
        .map(|value| value.to_string_lossy().into_owned())
        .filter(|value| !value.trim().is_empty())
}

/// The Colima carrier on macOS, pinned to the context Colima registers, or `None`.
///
/// `None` means *the Colima context is not registered*, which is the only case that sends
/// [`Carrier::detect`] on to the CLI's own context: a machine whose exits deliberately live on
/// another runtime keeps working exactly as before, and a machine with Colima does not have to have
/// the right context active.
///
/// The `colima` binary is deliberately **not** part of the answer (iteration 66). It used to be
/// required here, on the reasoning that a context is meaningless without the program that made it;
/// that is true for *starting* the VM ([`Carrier::ensure_daemon`], which still needs `colima` and
/// `limactl`) and false for *using* it. A daemon started by launchd has no login `PATH`, so
/// `find_program("colima")` returned `None` on a machine where `docker --context colima` answered,
/// and every zapret exit of the snapshot was reported as "no container runtime" after a reboot.
///
/// No daemon is asked about here either — a registered context with a stopped VM is the state
/// `ensure_daemon` exists for, and detection must not confuse it with a machine that has no Colima.
#[cfg(target_os = "macos")]
async fn colima_carrier(image: &str) -> Option<Carrier> {
    if !colima_context_registered() {
        return None;
    }
    for program in runtime_candidates("docker") {
        let carrier = Carrier {
            cli: "docker".to_owned(),
            program,
            image: image.to_owned(),
            context: Some(COLIMA_CONTEXT.to_owned()),
            wsl: None,
        };
        if carrier.answers().await {
            return Some(carrier);
        }
    }
    None
}

/// Whether the docker CLI has a context named `colima` registered.
///
/// Read from the CLI's own **configuration**, not by running `docker context …`, which the product
/// never does (`ADR-0150`): a subcommand that reads or rewrites the user's global docker
/// configuration is not a question this product may ask. The configuration is data, and one file per
/// context names it — `<docker config>/contexts/meta/<hash>/meta.json`.
///
/// This is the fact that had to be separated from "is `colima` on `PATH`" (iteration 66). A daemon
/// started by launchd has `PATH=/usr/bin:/bin:/usr/sbin:/sbin`, so the binary lookup failed on a
/// machine whose `docker --context colima` answered perfectly well — and a restore then skipped every
/// zapret exit of the snapshot with "no container runtime", the reader's `docker ps failed`.
///
/// A registered context with a **stopped** VM still counts, deliberately: starting it is
/// [`Carrier::ensure_daemon`]'s job, and reporting it as "no carrier" would tell a reader to install
/// what they already have.
#[cfg(target_os = "macos")]
#[must_use]
fn colima_context_registered() -> bool {
    let config = std::env::var_os("DOCKER_CONFIG")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".docker")));
    config.is_some_and(|config| colima_context_registered_in(&config))
}

/// [`colima_context_registered`] against a given docker configuration directory.
///
/// The directory is a parameter so the rule can be held by a test without a docker installation and
/// without mutating the process environment, which this workspace forbids.
#[cfg(target_os = "macos")]
#[must_use]
fn colima_context_registered_in(docker_config: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(docker_config.join("contexts/meta")) else {
        return false;
    };
    entries.flatten().any(|entry| {
        std::fs::read_to_string(entry.path().join("meta.json"))
            .is_ok_and(|meta| docker_context_name(&meta).as_deref() == Some(COLIMA_CONTEXT))
    })
}

/// The name a context's `meta.json` declares, read without a JSON parser.
///
/// One field of one file this product does not own: a full parse would add a dependency for a string
/// that is always `"Name": "<name>"` at the top level, and a panic on a document that lacks it would
/// turn a foreign configuration into a crash.
#[cfg(target_os = "macos")]
#[must_use]
fn docker_context_name(meta: &str) -> Option<String> {
    let key = "\"Name\"";
    let after = &meta[meta.find(key)? + key.len()..];
    let after = after.trim_start().strip_prefix(':')?.trim_start();
    let mut chars = after.strip_prefix('"')?.chars();
    let mut name = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(name),
            '\\' => name.push(chars.next()?),
            ch => name.push(ch),
        }
    }
}

/// The WSL2 daemon to use on Windows, from the environment or by discovery.
///
/// The environment is consulted first because the ecosystem tier already knows the answer and sets
/// it (`NEKOTUI_CTR_WSL_DISTRO`, and `NEKOTUI_CTR_WSL_DOCKER_HOST` when the daemon is at the socket
/// `zapret-ctr-carrier` starts); discovery is the fallback that makes a product launched without the
/// script (`just run-package`) still choose the carrier that can desynchronise.
///
/// Discovery asks each **running** distribution in turn, and only accepts one whose `dockerd`
/// answers. A distribution that is not running is not started — starting one changes the machine and
/// costs minutes — and `docker-desktop` is skipped because it is Docker Desktop's own distribution,
/// not a native daemon.
#[cfg(windows)]
async fn detect_wsl() -> Option<WslCarrier> {
    let non_empty = |name: &str| {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    if let Some(distro) = non_empty("NEKOTUI_CTR_WSL_DISTRO") {
        return Some(WslCarrier {
            distro,
            docker_host: non_empty("NEKOTUI_CTR_WSL_DOCKER_HOST"),
        });
    }
    for distro in running_wsl_distros().await {
        // The socket `zapret-ctr-carrier` starts first, because Docker Desktop's WSL integration
        // replaces a distribution's own `/var/run/docker.sock` with its own: asking there succeeds and
        // reports `Docker Desktop (containerized)`, which is not a carrier. Only a daemon that names
        // the distribution is accepted, and only after the native socket has been tried.
        if wsl_docker_answers(&distro, Some(NATIVE_DOCKERD_SOCKET)).await {
            return Some(WslCarrier {
                distro,
                docker_host: Some(NATIVE_DOCKERD_SOCKET.to_owned()),
            });
        }
        if wsl_docker_answers(&distro, None).await {
            return Some(WslCarrier {
                distro,
                docker_host: None,
            });
        }
    }
    None
}

/// Whether a **native** `dockerd` answers inside `distro`, at `host` or at the distribution's default
/// socket.
///
/// Answering is not enough. Docker Desktop's WSL integration replaces the distribution's default
/// `/var/run/docker.sock`, so `docker info` there succeeds and reports `Docker Desktop
/// (containerized)` — the carrier that cannot forward at L3. The daemon's own `OperatingSystem` is
/// what separates the two: Docker Desktop names itself on every platform, a native `dockerd` names the
/// distribution. So this is true only for a daemon that names something other than Docker Desktop.
#[cfg(windows)]
async fn wsl_docker_answers(distro: &str, host: Option<&str>) -> bool {
    let mut args = vec!["-d", distro, "-u", "root", "--", "docker"];
    if let Some(host) = host {
        args.push("-H");
        args.push(host);
    }
    args.push("info");
    args.push("--format");
    args.push("{{.OperatingSystem}}");
    let mut command = Command::new("wsl");
    command.args(&args);
    // `wsl.exe` is a console application and the daemon may be the windowless service binary, so
    // every discovery probe would otherwise flash a window on the user's desktop (ADR-0162).
    #[cfg(windows)]
    command.creation_flags(neko_platform::process::console_hiding_flags());
    match command.output().await {
        Ok(output) if output.status.success() => {
            let os = String::from_utf8_lossy(&output.stdout);
            let os = os.trim();
            !os.is_empty() && !os.contains("Docker Desktop")
        }
        _ => false,
    }
}

/// The socket the ecosystem tier's native `dockerd` answers on, inside the WSL2 distribution.
///
/// A path of its own rather than the distribution's default, because Docker Desktop's WSL integration
/// owns `/var/run/docker.sock` and a `docker.service` may own it too: one path, one writer
/// (`scripts/zapret-ctr.ps1`, `ADR-0150`).
#[cfg(windows)]
const NATIVE_DOCKERD_SOCKET: &str = "unix:///run/nekotui-docker/docker.sock";

/// The `sh` script that starts that daemon, or reports that it is already there.
///
/// Started **detached** (`setsid nohup … &`), because the caller is one `wsl.exe` invocation: a
/// `dockerd` in its process group would die with the console that started it. The host is written on
/// the command line and nothing else decides it — a daemon that silently binds the distribution's
/// default socket would displace Docker Desktop's integration and, measured, take the whole WSL
/// integration down with it.
///
/// The script then **waits** for the socket, up to twenty seconds, instead of exiting the moment the
/// background job is spawned. That wait is not politeness: WSL tears the distribution's session down
/// when its last client leaves, and a `dockerd` that has not finished initialising is killed with it.
/// Measured on a windowless start (the daemon's own `wsl.exe`, which has no console): backgrounding
/// and exiting immediately left an empty log, no socket and no process, every time; backgrounding and
/// staying connected until the socket answered left the daemon running after the session ended. The
/// caller's own poll loop still decides — this one only keeps the session alive while it can.
#[cfg(windows)]
fn dockerd_bootstrap_script() -> String {
    let socket_path = NATIVE_DOCKERD_SOCKET.trim_start_matches("unix://");
    format!(
        "sock={socket_path}\n\
         mkdir -p /run/nekotui-docker /var/lib/nekotui-docker\n\
         if [ -S \"$sock\" ] && docker -H \"unix://$sock\" info >/dev/null 2>&1; then exit 0; fi\n\
         rm -f \"$sock\"\n\
         setsid nohup dockerd --host \"unix://$sock\" \\\n\
         --data-root /var/lib/nekotui-docker --exec-root /run/nekotui-docker/exec \\\n\
         --pidfile /run/nekotui-docker/docker.pid \\\n\
         --bip 172.31.240.1/24 --iptables=true --ip-forward=true \\\n\
         > /var/log/nekotui-dockerd.log 2>&1 < /dev/null &\n\
         i=0\n\
         while [ \"$i\" -lt 20 ]; do\n\
         if docker -H \"unix://$sock\" info >/dev/null 2>&1; then exit 0; fi\n\
         i=$((i + 1)); sleep 1\n\
         done\n"
    )
}

/// Bring the native `dockerd` up inside a running WSL2 distribution, and return the carrier that owns it.
///
/// Bounded at every step, and only ever reached from a path the user asked for (starting an exit or
/// arming the tier) — never from a read, and never from detection (`ADR-0150`, `ADR-0165`). The wait is
/// polled rather than slept on, because a `dockerd` that has to create its bridge is ready in anywhere
/// from one second to half a minute.
#[cfg(windows)]
async fn ensure_wsl_daemon() -> Option<WslCarrier> {
    let mut distros = Vec::new();
    if let Some(named) = std::env::var("NEKOTUI_CTR_WSL_DISTRO")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        distros.push(named);
    }
    for distro in running_wsl_distros().await {
        if !distros.contains(&distro) {
            distros.push(distro);
        }
    }
    for distro in distros.iter() {
        if let Some(carrier) = start_wsl_daemon(distro).await {
            return Some(carrier);
        }
    }
    // Cold boot: **nothing** is running, so the list above is empty — and the daemon's Task
    // Scheduler action carries no environment, so `NEKOTUI_CTR_WSL_DISTRO` is absent there too.
    // That is the one state in which a restore after a reboot found no native daemon, fell back to
    // Docker Desktop and produced an exit that could not desynchronise (`ADR-0180`). The default
    // distribution is the single candidate worth starting: it is what `wsl` itself would start, and
    // it costs one distribution rather than booting every one the user has installed.
    if let Some(default) = default_wsl_distro().await
        && !distros.contains(&default)
    {
        return start_wsl_daemon(&default).await;
    }
    None
}

/// Bring the native `dockerd` up inside `distro`, or answer [`None`] when it would not answer.
#[cfg(windows)]
async fn start_wsl_daemon(distro: &str) -> Option<WslCarrier> {
    if wsl_docker_answers(distro, Some(NATIVE_DOCKERD_SOCKET)).await {
        return Some(WslCarrier {
            distro: distro.to_owned(),
            docker_host: Some(NATIVE_DOCKERD_SOCKET.to_owned()),
        });
    }
    // The answer is deliberately not required: a bootstrap that reports failure while the daemon
    // comes up a moment later is a false negative, and the poll below is the real question.
    let _ = run_program_with_stdin(
        std::path::Path::new("wsl"),
        &["-d", distro, "-u", "root", "--", "sh", "-s"],
        &dockerd_bootstrap_script(),
        CARRIER_START_TIMEOUT,
    )
    .await;
    for _ in 0..DAEMON_START_POLLS {
        if wsl_docker_answers(distro, Some(NATIVE_DOCKERD_SOCKET)).await {
            tracing::info!(target: "runtime", distro = %distro, "the native WSL dockerd is up");
            return Some(WslCarrier {
                distro: distro.to_owned(),
                docker_host: Some(NATIVE_DOCKERD_SOCKET.to_owned()),
            });
        }
        tokio::time::sleep(DAEMON_START_INTERVAL).await;
    }
    None
}

/// The distribution `wsl -l -v` marks with `*` — the one `wsl` starts when no `-d` names another.
///
/// Read only when nothing is running: on a cold boot this is the one piece of knowledge the daemon
/// has about a machine it is restoring onto, and it is cheaper and narrower than enumerating every
/// installed distribution (which *starts* each one, the reason `scripts/zapret-ctr.ps1` asks only
/// about the running ones).
#[cfg(windows)]
async fn default_wsl_distro() -> Option<String> {
    let mut command = Command::new("wsl");
    command.args(["-l", "-v"]);
    command.creation_flags(neko_platform::process::console_hiding_flags());
    let output = command.output().await.ok()?;
    parse_default_wsl_distro(&decode_wsl_text(&output.stdout))
}

/// The name on the `*` row of `wsl -l -v`, and nothing else.
///
/// The table's columns and its header are localized, but the marker is not: only the default row
/// starts with `*`. Docker Desktop's own distribution is refused here for the same reason
/// [`running_wsl_distros`] filters it — it is not a native carrier.
#[cfg(any(windows, test))]
fn parse_default_wsl_distro(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim_start)
        .find_map(|line| line.strip_prefix('*'))
        .and_then(|rest| rest.split_whitespace().next())
        .filter(|name| !name.is_empty() && !name.starts_with("docker-desktop"))
        .map(str::to_owned)
}

/// How many seconds the native daemon is given to answer after its bootstrap returned.
#[cfg(windows)]
const DAEMON_START_POLLS: u32 = 30;

/// How long between those polls.
#[cfg(windows)]
const DAEMON_START_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// The **running** WSL2 distributions, in the order `wsl` lists them, without Docker Desktop's own.
///
/// One reader of `wsl -l --running -q`, shared by detection and by [`ensure_wsl_daemon`]: two copies
/// would be two chances to disagree about which distribution the exits live in.
#[cfg(windows)]
async fn running_wsl_distros() -> Vec<String> {
    let mut command = Command::new("wsl");
    command.args(["-l", "--running", "-q"]);
    command.creation_flags(neko_platform::process::console_hiding_flags());
    let Ok(output) = command.output().await else {
        return Vec::new();
    };
    decode_wsl_names(&output.stdout)
        .into_iter()
        .filter(|name| !name.starts_with("docker-desktop"))
        .collect()
}

/// The text of a `wsl` listing.
///
/// `wsl` writes UTF-16LE on Windows, so the bytes arrive with a NUL after almost every character and
/// decoding them as UTF-8 would produce a string no `wsl -d` accepts. Noticing the NULs is what makes
/// the same reader work for `-l -q` and for the `-l -v` table.
#[cfg(windows)]
fn decode_wsl_text(bytes: &[u8]) -> String {
    if bytes.contains(&0) {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// The distribution names in `wsl -l -q` output.
///
/// A localized error line can be present as a line of its own, so only strings that can be a
/// distribution name are kept.
#[cfg(windows)]
fn decode_wsl_names(bytes: &[u8]) -> Vec<String> {
    decode_wsl_text(bytes)
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            line.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        })
        .map(str::to_owned)
        .collect()
}

/// A host path in the spelling a WSL2 distribution uses for it.
fn wsl_mount_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let slash = text.replace('\\', "/");
    translate_drive_path(&slash).unwrap_or(slash)
}

/// Rewrite a Windows drive path (`C:/Users/…`) to its `/mnt/<drive>/…` spelling.
///
/// `None` when `path` is not a drive path, which is the case for a path that is already a Linux one
/// or for a relative path; the caller keeps those unchanged.
fn translate_drive_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let is_drive = bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes.get(2), Some(b'/') | Some(b'\\'));
    if !is_drive {
        return None;
    }
    let drive = char::from(bytes[0]).to_ascii_lowercase();
    let rest = path[2..].replace('\\', "/");
    let rest = rest.trim_start_matches('/');
    Some(format!("/mnt/{drive}/{rest}"))
}

/// Where a caller can find the bundle directory for a port, without knowing the layout.
///
/// A convenience for the CLI and the TUI, and the reason [`crate::zapret::exit`] does not need to
/// know about [`neko_platform::AppPaths`].
#[must_use]
pub fn bundle_dir(exits_root: &Path, host_port: u16) -> PathBuf {
    exits_root.join(host_port.to_string())
}

/// A carrier that *describes* an image without having found a runtime.
///
/// Test-only, and only for the tests that need to describe a container rather than run one: every
/// production path goes through [`Carrier::detect`], and a carrier built without detection is one
/// that was never checked to exist. Nothing reachable through this constructor runs a command.
#[cfg(test)]
impl Carrier {
    pub(crate) fn described_for_tests(image: &str) -> Self {
        Self {
            cli: "docker".to_owned(),
            // The bare name, so an argv assertion reads the way the docs spell it and does not
            // depend on which runtime the test machine happens to have installed.
            program: "docker".to_owned(),
            image: image.to_owned(),
            context: None,
            wsl: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zapret::exit;

    /// `ADR-0165`: the daemon the product starts on Windows is the native one, at its own socket, and
    /// nothing in the script can move it onto the distribution's default.
    ///
    /// That is not a style point. Measured on the maintainer's machine, a `dockerd` whose `--host` did
    /// not survive became the owner of `/var/run/docker.sock` and took Docker Desktop's WSL integration
    /// down with it; the product's promise is that starting an exit cannot disturb a runtime it did not
    /// mean to touch.
    #[cfg(windows)]
    #[test]
    fn the_native_dockerd_bootstrap_names_the_products_socket_and_detaches() {
        let script = dockerd_bootstrap_script();
        assert!(
            script.contains("sock=/run/nekotui-docker/docker.sock"),
            "the script must pin the socket path: {script}"
        );
        assert!(
            !script.contains("/var/run/docker.sock"),
            "the distribution's default socket belongs to Docker Desktop: {script}"
        );
        assert!(
            script.contains("setsid nohup dockerd --host \"unix://$sock\""),
            "the daemon has to outlive the one `wsl.exe` invocation that starts it: {script}"
        );
        assert!(
            script.contains("--data-root /var/lib/nekotui-docker")
                && script.contains("--bip 172.31.240.1/24"),
            "the data root and the bridge subnet are the ecosystem tier's, not a second set: {script}"
        );
        assert_eq!(
            NATIVE_DOCKERD_SOCKET,
            "unix:///run/nekotui-docker/docker.sock"
        );
    }

    /// Why a container stopped is in the engine's **error** stream, and the entrypoint's own lines
    /// have to be filtered out of it to reach it.
    ///
    /// The log below is `docker logs` from `1:original_bolvan_v2_badsum_3 [bolvan]`, copied verbatim
    /// and split the way the runtime splits it: the CLI's stdout on the left, its stderr on the right.
    /// Two things about that split are what this helper is shaped around.
    ///
    /// **The refusal is on stderr and the routine output is on stdout.** `could not mod tls` is what
    /// the engine reports, and `github version …` / `we have 5 …` are what it says on the way. A
    /// reader that took the CLI's stdout alone — which is what this used to do — saw the routine
    /// lines and nothing else, and reported them as the reason.
    ///
    /// **The engine prints after its complaint.** Within stdout the profile count comes last, so even
    /// with both streams in hand a one-line window would have named the wrong thing.
    #[test]
    fn the_reason_a_container_stopped_is_in_the_engines_error_stream_not_the_entrypoints() {
        let logs = ExitLog {
            stdout: "\
zapret-exit: capture rule installed
zapret-exit: socks on :1080 · nfqws pid 15
github version v72.13 (87e058624c72863db53bdaf7fb6f16576dddb6ab)

we have 5 user defined desync profile(s) and default low priority profile 0
"
            .to_owned(),
            stderr: "\
could not mod tls
zapret-exit: a child exited; stopping the other
"
            .to_owned(),
        };

        // What the two naive readings would produce, asserted so the shape has something to be a fix
        // for. The CLI's stdout alone — which is what the reader used to return — never held the
        // refusal at all; and within it the last engine line is the routine profile count.
        assert!(
            !logs.stdout.contains("could not mod tls"),
            "the refusal is not on the container's stdout, which is why reading only stdout lost it"
        );
        let routine = engine_lines(&logs.stdout);
        assert_eq!(
            routine.last().copied(),
            Some("we have 5 user defined desync profile(s) and default low priority profile 0"),
            "the refusal is not the last line of the routine output either"
        );

        // The answer is the error stream, with the entrypoint's notice filtered out of it.
        assert_eq!(engine_last_words(&logs), "could not mod tls");

        // A silent engine falls back to what it did say, rather than to nothing: that it bound a
        // queue and stopped is the only evidence there is, and it is better than a blank.
        let quiet = ExitLog {
            stdout:
                "zapret-exit: socks on :1080 · nfqws pid 15\nbinding this socket to queue '200'\n"
                    .to_owned(),
            stderr: "zapret-exit: a child exited; stopping the other\n".to_owned(),
        };
        assert_eq!(
            engine_last_words(&quiet),
            "binding this socket to queue '200'",
            "an engine that said nothing on stderr is reported by what it did say"
        );

        // Nothing to report is a sentence, not an empty string: the message it is interpolated into
        // has to read as a sentence whatever the log holds.
        assert_eq!(
            engine_last_words(&ExitLog::default()),
            "the engine printed nothing"
        );
        assert_eq!(
            engine_last_words(&ExitLog {
                stdout: String::new(),
                stderr: "zapret-exit: socks on :1080 · nfqws pid 15\n".to_owned(),
            }),
            "the engine printed nothing",
            "the entrypoint's lines are not the engine's words even when they are all there is"
        );

        // One line, whatever it holds: the result is interpolated into a CLI `Error:` line and a
        // single-line TUI status, so an embedded newline would break both.
        let many = ExitLog {
            stdout: String::new(),
            stderr: "a\nb\nc\nd\n".to_owned(),
        };
        assert!(!engine_last_words(&many).contains('\n'));
        assert_eq!(engine_last_words(&many), "b · c · d");

        // The two streams are still both reachable for the callers that display rather than decide:
        // a user running `exit up` sees what the engine said *and* what it complained about.
        assert!(logs.merged().contains("github version"));
        assert!(logs.merged().contains("could not mod tls"));
        assert!(
            !logs.merged().contains("\n\n\n"),
            "no blank block between them"
        );
    }

    /// The exit's two mounts differ in exactly one thing, and getting it backwards is invisible until
    /// a strategy needs it.
    ///
    /// The bundle is what the engine *reads* — its command line, its capture rule, its resolver
    /// document — and it is read-only. The working directory is what the engine *writes*, because
    /// `--hostlist-auto=<file>` is a file the engine creates in its own cwd, and it is writable.
    /// Measured the wrong way round on `1:YTDisBystro_34_2 [zapretgui]`, whose engine exits 1 with
    /// `cannot create autohostlist.txt`: the capture rule installs, the queue binds, `exit up` reports
    /// success, and every probe through the exit times out. Nothing in the argv said so, which is why
    /// this asserts the argv.
    #[test]
    fn an_exits_bundle_is_read_only_and_its_working_directory_is_not() {
        let carrier = Carrier {
            cli: "docker".to_owned(),
            program: "docker".to_owned(),
            image: "nekotui-zapret-exit:latest".to_owned(),
            context: None,
            wsl: None,
        };
        let spec = ExitRun {
            name: "nekotui-zapret-exit-2081".to_owned(),
            host_port: 2081,
            container_port: exit::CONTAINER_SOCKS_PORT,
            controller_port: 49152,
            strategy: "ALT11 [flowseal]",
            engine: EngineFamily::Nfqws2,
            queue: 200,
            bundle_dir: Path::new("/state/exits/2081"),
            assets_dir: Path::new("/state/exits/2081/assets"),
            engine_cache_dir: Path::new("/state/engines"),
            resolver: "1.1.1.1",
            share_lan: false,
            role: exit::ZapretExitRole::Transport,
        };
        let line = carrier.exit_argv(&spec).join(" ");

        assert!(
            line.starts_with("run -d --name nekotui-zapret-exit-2081"),
            "{line}"
        );
        // The bundle keeps `:ro`; the working directory must not have it.
        assert!(
            line.contains(&format!("-v /state/exits/2081:{}:ro", exit::MOUNT_DIR)),
            "{line}"
        );
        assert!(
            line.contains(&format!(
                "-v /state/exits/2081/assets:{} ",
                exit::ENGINE_CWD
            )),
            "the engine's working directory is the one mount that stays writable: {line}"
        );
        assert!(
            !line.contains(&format!(
                "-v /state/exits/2081/assets:{}:ro",
                exit::ENGINE_CWD
            )),
            "a read-only working directory is what the engine answers with `cannot create \
             autohostlist.txt`: {line}"
        );
        // The published image's cache, writable and outside the bundle/working directory (`ADR-0259`).
        assert!(
            line.contains(&format!("-v /state/engines:{}", exit::ENGINE_CACHE)),
            "the published image needs its engine cache mounted: {line}"
        );
        // Loopback by default, and the two capabilities `nft -f` and a raw socket need — nothing more.
        assert!(line.contains("-p 127.0.0.1:2081:1080"), "{line}");
        // The accounting API, on its own loopback mapping (`ADR-0208`).
        assert!(line.contains("-p 127.0.0.1:49152:9090"), "{line}");
        assert!(
            line.contains("--cap-add NET_ADMIN --cap-add NET_RAW"),
            "{line}"
        );
        assert!(!line.contains("--restart"), "{line}");
    }

    /// The listing format asks for the labels the records are built from.
    #[test]
    fn the_listing_format_asks_for_the_labels_the_records_are_built_from() {
        // A rename that reached the constants and not the format string would make every exit look
        // label-less, and a label-less exit reads exactly like "no exits are running" — the failure
        // mode where the product reports the opposite of the truth.
        for label in [
            exit::LABEL_PORT,
            exit::LABEL_STRATEGY,
            exit::LABEL_ENGINE,
            exit::LABEL_QUEUE,
            exit::LABEL_LAN,
            exit::LABEL_ROLE,
            exit::LABEL_CONTROLLER,
        ] {
            assert!(
                LIST_FORMAT.contains(label),
                "{label} is missing from the listing format"
            );
        }
        assert!(LIST_FORMAT.contains("{{.Names}}"));
        assert!(LIST_FORMAT.contains("{{.Status}}"));
        // Eight tabs, so nine fields: the parser reads positionally and a missing separator would
        // silently shift every column.
        assert_eq!(LIST_FORMAT.matches(r"\t").count(), 8);
    }

    #[test]
    fn the_listing_filter_is_the_marker_label_not_the_name_prefix() {
        // A name is something a user can reproduce by hand. Filtering on it would let a container
        // this product did not start be reported as an exit and removed by `exit down --all`.
        assert!(LIST_FILTER.contains(exit::LABEL_MARK));
        assert!(LIST_FILTER.contains(exit::MARK_VALUE));
        assert!(!LIST_FILTER.contains(exit::NAME_PREFIX));
    }

    #[test]
    fn the_labels_carry_every_choice_the_caller_made() {
        let spec = ExitRun {
            name: exit::container_name(2081),
            host_port: 2081,
            container_port: exit::CONTAINER_SOCKS_PORT,
            controller_port: 49152,
            strategy: "general-alt9",
            engine: EngineFamily::Nfqws1,
            queue: exit::QUEUE,
            bundle_dir: Path::new("/tmp/bundle"),
            assets_dir: Path::new("/tmp/bundle/assets"),
            engine_cache_dir: Path::new("/tmp/engines"),
            resolver: "1.1.1.1",
            share_lan: false,
            role: exit::ZapretExitRole::Transport,
        };
        let labels = spec.labels();
        assert!(labels.contains(&format!("{}=1", exit::LABEL_MARK)));
        assert!(labels.contains(&format!("{}={}", exit::LABEL_STRATEGY, "general-alt9")));
        assert!(labels.contains(&format!("{}={}", exit::LABEL_ENGINE, "nfqws")));
        assert!(labels.contains(&format!("{}={}", exit::LABEL_PORT, 2081)));
        assert!(labels.contains(&format!("{}={}", exit::LABEL_QUEUE, exit::QUEUE)));
        assert!(labels.contains(&format!("{}=0", exit::LABEL_LAN)));
        assert!(labels.contains(&format!("{}=transport", exit::LABEL_ROLE)));
        assert!(labels.contains(&format!("{}=49152", exit::LABEL_CONTROLLER)));
    }

    #[test]
    fn a_lan_shared_exit_still_publishes_its_controller_on_loopback_only() {
        // The controller is accounting, not a channel: sharing the exit with the network must not
        // share the API that can reconfigure it.
        let carrier = Carrier {
            cli: "docker".to_owned(),
            program: "docker".to_owned(),
            image: "nekotui-zapret-exit:latest".to_owned(),
            context: None,
            wsl: None,
        };
        let spec = ExitRun {
            name: exit::container_name(2081),
            host_port: 2081,
            container_port: exit::CONTAINER_SOCKS_PORT,
            controller_port: 49152,
            strategy: "general-alt9",
            engine: EngineFamily::Nfqws1,
            queue: exit::QUEUE,
            bundle_dir: Path::new("/tmp/bundle"),
            assets_dir: Path::new("/tmp/bundle/assets"),
            engine_cache_dir: Path::new("/tmp/engines"),
            resolver: "1.1.1.1",
            share_lan: true,
            role: exit::ZapretExitRole::Transport,
        };
        let line = carrier.exit_argv(&spec).join(" ");
        assert!(line.contains("-p 0.0.0.0:2081:1080"), "{line}");
        assert!(line.contains("-p 127.0.0.1:49152:9090"), "{line}");
        assert!(!line.contains("-p 0.0.0.0:49152"), "{line}");
    }

    #[test]
    fn a_probe_exit_writes_the_probe_role_and_a_channel_the_transport_one() {
        // The label is the only thing that survives the container: a probe exit and a channel are the
        // same `docker run`, so if the role were not written here the list would report a test's
        // instrument as a channel a user can route through.
        let mut spec = ExitRun {
            name: exit::container_name(2081),
            host_port: 2081,
            container_port: exit::CONTAINER_SOCKS_PORT,
            controller_port: 49152,
            strategy: "general-alt9",
            engine: EngineFamily::Nfqws1,
            queue: exit::QUEUE,
            bundle_dir: Path::new("/tmp/bundle"),
            assets_dir: Path::new("/tmp/bundle/assets"),
            engine_cache_dir: Path::new("/tmp/engines"),
            resolver: "1.1.1.1",
            share_lan: false,
            role: exit::ZapretExitRole::Transport,
        };
        assert!(
            spec.labels()
                .contains(&format!("{}=transport", exit::LABEL_ROLE))
        );
        spec.role = exit::ZapretExitRole::Probe;
        assert!(
            spec.labels()
                .contains(&format!("{}=probe", exit::LABEL_ROLE))
        );
    }

    /// Iteration 66: the Colima carrier is named by a **registered context**, read from the CLI's own
    /// configuration — never by running `docker context …` (`ADR-0150`) and never by requiring the
    /// `colima` binary, which a launchd daemon's `PATH` does not contain. This is the regression that
    /// made a restore skip every zapret exit after a reboot, so it is pinned three ways: the parser,
    /// the directory rule, and the shape of the detector.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_colima_context_is_found_in_the_cli_configuration() {
        assert_eq!(
            docker_context_name(r#"{"Name":"colima","Metadata":{},"Endpoints":{}}"#),
            Some("colima".to_owned())
        );
        assert_eq!(
            docker_context_name(r#"{ "Name" : "desktop-linux" }"#),
            Some("desktop-linux".to_owned())
        );
        assert_eq!(docker_context_name(r#"{"Metadata":{}}"#), None);

        let root = std::env::temp_dir().join(format!("nekotui-context-{}", std::process::id()));
        let colima = root.join("contexts/meta/abc123");
        std::fs::create_dir_all(&colima).expect("create context dir");
        std::fs::write(
            colima.join("meta.json"),
            r#"{"Name":"colima","Metadata":{}}"#,
        )
        .expect("write meta");
        assert!(
            colima_context_registered_in(&root),
            "a registered context is the carrier without any binary lookup"
        );
        std::fs::remove_dir_all(&colima).expect("remove the colima context");
        assert!(!colima_context_registered_in(&root));
        let _ = std::fs::remove_dir_all(&root);

        let source = include_str!("carrier.rs");
        let production = source.split("mod tests").next().unwrap_or(source);
        assert!(
            !production.contains("\"context\", \""),
            "the product never runs a `context` subcommand (`ADR-0150`)"
        );
        let body = production
            .split("async fn colima_carrier")
            .nth(1)
            .expect("colima_carrier exists")
            .split("\n}\n")
            .next()
            .unwrap_or_default();
        assert!(
            !body.contains("find_program"),
            "the carrier is named by the context the CLI knows, not by the `colima` binary"
        );
        assert!(body.contains("colima_context_registered"));
    }

    #[test]
    fn the_guidance_names_both_ecosystem_commands_and_the_products_own() {
        // Three tiers in one message: the two the ecosystem owns and the one the product owns. A
        // guidance that only said "install docker" would leave the user with a runtime and no image.
        assert!(GUIDANCE.contains("zapret-ctr-carrier"));
        assert!(GUIDANCE.contains("zapret-ctr-doctor"));
        assert!(GUIDANCE.contains("zapret-ctr-setup"));
        assert!(GUIDANCE.contains("nekotui zapret exit up"));
    }

    #[test]
    fn a_bundle_directory_is_keyed_by_the_published_port() {
        // The port is the exit's identity, so the directory is too — and this is the one place the
        // layout is written down for callers that only have the root.
        let root = Path::new("/state/exits");
        assert_eq!(bundle_dir(root, 2081), root.join("2081"));
    }

    #[test]
    fn a_windows_drive_path_is_rewritten_for_the_distribution() {
        // A Linux `dockerd` cannot interpret `C:\…`, and a bind mount it cannot resolve is an empty
        // directory rather than an error — so the translation is what keeps the exit's bundle
        // visible inside the container on the WSL2 carrier.
        assert_eq!(
            wsl_mount_path(Path::new(
                r"C:\Users\User\AppData\Local\NekoTUI\zapret-ctr\exits\2082"
            )),
            "/mnt/c/Users/User/AppData/Local/NekoTUI/zapret-ctr/exits/2082"
        );
        // A forward-slashed drive path is the same path, and the drive letter is lowercased.
        assert_eq!(
            wsl_mount_path(Path::new("D:/Xeon/dev/nekoray_tui4_rust/target")),
            "/mnt/d/Xeon/dev/nekoray_tui4_rust/target"
        );
        // A path that is already a Linux one is untouched, and a relative one keeps its meaning.
        assert_eq!(
            wsl_mount_path(Path::new("/var/lib/nekotui")),
            "/var/lib/nekotui"
        );
        assert_eq!(
            wsl_mount_path(Path::new("target/dev-home")),
            "target/dev-home"
        );
        assert_eq!(translate_drive_path("target/dev-home"), None);
    }

    #[test]
    fn the_wsl_transport_is_the_only_thing_that_rewrites_a_mount_path() {
        // The direct carriers pass their paths through untouched: only the WSL2 carrier sees a Linux
        // daemon whose bind mounts need the `/mnt/…` spelling.
        let direct = Carrier {
            cli: "docker".to_owned(),
            program: "docker".to_owned(),
            image: "nekotui-zapret-exit:latest".to_owned(),
            context: None,
            wsl: None,
        };
        assert_eq!(
            direct.mount_path(Path::new(r"C:\state\exits\2082")),
            r"C:\state\exits\2082"
        );
        assert_eq!(
            direct.invocation(&["ps".to_owned()]),
            ("docker".to_owned(), vec!["ps".to_owned()])
        );

        let over_wsl = Carrier {
            cli: "docker".to_owned(),
            program: "docker".to_owned(),
            image: "nekotui-zapret-exit:latest".to_owned(),
            context: None,
            wsl: Some(WslCarrier {
                distro: "Ubuntu".to_owned(),
                docker_host: Some("unix:///run/nekotui-docker/docker.sock".to_owned()),
            }),
        };
        // The command becomes the `wsl … docker …` spelling, with the daemon's socket named.
        let (program, argv) = over_wsl.invocation(&["ps".to_owned()]);
        assert_eq!(program, "wsl");
        assert_eq!(
            argv.join(" "),
            "-d Ubuntu -u root -- docker -H unix:///run/nekotui-docker/docker.sock ps"
        );
        assert_eq!(
            over_wsl.mount_path(Path::new(r"C:\state\exits\2082")),
            "/mnt/c/state/exits/2082"
        );
    }

    #[cfg(any(windows, test))]
    #[test]
    fn the_default_wsl_distro_is_the_starred_row() {
        // The header and the columns are localized; the marker is not. A localized header row must
        // not be read as a name, and Docker Desktop's own distribution is not a native carrier.
        let table = "  NAME                   STATE           VERSION\n\
                     * Ubuntu                 Running         2\n\
                       rancher-desktop-data   Stopped         2\n";
        assert_eq!(parse_default_wsl_distro(table), Some("Ubuntu".to_owned()));
        // A table where the default is the only stopped distribution is still the default: the
        // caller is about to start it.
        assert_eq!(
            parse_default_wsl_distro("  NAME  STATE  VERSION\n* Ubuntu  Stopped  2\n"),
            Some("Ubuntu".to_owned())
        );
        assert_eq!(parse_default_wsl_distro("  NAME  STATE  VERSION\n"), None);
        assert_eq!(
            parse_default_wsl_distro("* docker-desktop  Running  2\n"),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn wsl_names_are_decoded_from_bytes_and_a_non_name_is_dropped() {
        // `wsl -l -q` is UTF-16LE on this platform, and a localized error line can travel on as if
        // it were a distribution name; both are what a naive UTF-8 read gets wrong.
        let utf16: Vec<u8> = "Ubuntu\r\n\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_wsl_names(&utf16), vec!["Ubuntu".to_owned()]);
        assert_eq!(
            decode_wsl_names(b"Ubuntu\r\nrancher-desktop\r\n"),
            vec!["Ubuntu".to_owned(), "rancher-desktop".to_owned()]
        );
        // A message with spaces and punctuation is not a name.
        assert!(decode_wsl_names(b"WSL_E_DISTRO_NOT_FOUND: something").is_empty());
    }

    #[test]
    fn a_published_port_names_its_transport_and_confines_itself_to_loopback() {
        // The transport is written out rather than implied: docker's `-p` defaults to TCP, so a UDP
        // mapping that forgot the suffix would leave a resolver that answers over TCP and never
        // receives the UDP query every stub resolver sends first — a failure that reads as "the
        // resolver is down".
        assert_eq!(
            PortPublish::loopback(53, 53, PortProtocol::Udp).render(),
            "127.0.0.1:53:53/udp"
        );
        assert_eq!(
            PortPublish::loopback(53, 53, PortProtocol::Tcp).render(),
            "127.0.0.1:53:53"
        );
        // The host port and the container port are separate choices, which is the whole reason the
        // type carries both.
        assert_eq!(
            PortPublish::loopback(35353, 53, PortProtocol::Udp).render(),
            "127.0.0.1:35353:53/udp"
        );
        assert!(PortPublish::loopback(53, 53, PortProtocol::Udp).is_loopback());
        // Both families: a `::1`-only mapping is as unreachable from the network as a `127.0.0.1`
        // one, and a check that knew only the IPv4 spelling would call it exposed.
        let mut v6 = PortPublish::loopback(53, 53, PortProtocol::Udp);
        v6.host_ip = "::1".to_owned();
        assert!(v6.is_loopback());
        let mut exposed = PortPublish::loopback(53, 53, PortProtocol::Udp);
        exposed.host_ip = "0.0.0.0".to_owned();
        assert!(!exposed.is_loopback());
    }

    #[test]
    fn a_container_run_writes_every_choice_and_grants_nothing_it_was_not_given() {
        // The reason a second entry point exists rather than a wider `ExitRun`: this one adds no
        // capability of its own. `run` hands an exit `NET_ADMIN`/`NET_RAW`; a container described
        // here gets exactly what its spec names, which for a resolver is nothing.
        let carrier = Carrier {
            cli: "docker".to_owned(),
            program: "docker".to_owned(),
            image: "adguard/adguardhome:v0.107.79".to_owned(),
            context: None,
            wsl: None,
        };
        let spec = ContainerRun {
            name: "nekotui-dns".to_owned(),
            ports: vec![
                PortPublish::loopback(53, 53, PortProtocol::Udp),
                PortPublish::loopback(53, 53, PortProtocol::Tcp),
                PortPublish::loopback(3000, 3000, PortProtocol::Tcp),
            ],
            labels: vec![("nekotui.dns".to_owned(), "1".to_owned())],
            env: vec![("TZ".to_owned(), "UTC".to_owned())],
            mounts: vec![Mount {
                source: PathBuf::from("/state/dns/conf"),
                target: "/opt/adguardhome/conf".to_owned(),
                read_only: false,
            }],
            caps: Vec::new(),
            restart: Some(RestartPolicy::UnlessStopped),
            resolver: None,
            command: vec!["--no-check-update".to_owned()],
        };
        let line = carrier.container_argv(&spec).join(" ");
        assert!(line.starts_with("run -d --name nekotui-dns"), "{line}");
        // Both halves of the 53 mapping, because either one alone is a resolver that half works.
        assert!(line.contains("-p 127.0.0.1:53:53/udp"), "{line}");
        assert!(line.contains("-p 127.0.0.1:53:53 "), "{line}");
        assert!(line.contains("-p 127.0.0.1:3000:3000"), "{line}");
        assert!(line.contains("--label nekotui.dns=1"), "{line}");
        assert!(line.contains("--env TZ=UTC"), "{line}");
        // A writable mount writes no `:ro`, which is what lets the resolver rewrite the config it was
        // handed — the opposite of the exit's read-only bundle, and the reason the flag is explicit.
        assert!(
            line.contains("-v /state/dns/conf:/opt/adguardhome/conf "),
            "{line}"
        );
        assert!(!line.contains(":ro"), "{line}");
        assert!(line.contains("--restart unless-stopped"), "{line}");
        // No capability at all, and no `--dns`: a resolver container must not inherit the host's
        // resolver, since closing that leak is the reason it exists.
        assert!(!line.contains("--cap-add"), "{line}");
        assert!(!line.contains("--dns"), "{line}");
        // The image is the last thing before the command, so the command belongs to the image rather
        // than being read as an argument of the runtime.
        assert!(
            line.ends_with("adguard/adguardhome:v0.107.79 --no-check-update"),
            "{line}"
        );
    }

    #[test]
    fn a_read_only_mount_is_marked_and_an_explicit_resolver_is_written_verbatim() {
        let carrier = Carrier {
            cli: "docker".to_owned(),
            program: "docker".to_owned(),
            image: "img".to_owned(),
            context: None,
            wsl: None,
        };
        let spec = ContainerRun {
            name: "c".to_owned(),
            ports: Vec::new(),
            labels: Vec::new(),
            env: Vec::new(),
            mounts: vec![Mount {
                source: PathBuf::from("/a"),
                target: "/b".to_owned(),
                read_only: true,
            }],
            caps: vec!["NET_RAW".to_owned()],
            // `None` is the runtime's default, and it is *not* written as `--restart no`: a caller
            // that made no choice should not have one made for it on the command line.
            restart: None,
            resolver: Some("1.1.1.1"),
            command: Vec::new(),
        };
        let line = carrier.container_argv(&spec).join(" ");
        assert!(line.contains("-v /a:/b:ro"), "{line}");
        // The resolver is the spec's, verbatim — the exit path depends on the same property, which is
        // what keeps a container's resolver from ever being "whatever the host happens to have".
        assert!(line.contains("--dns 1.1.1.1"), "{line}");
        assert!(line.contains("--cap-add NET_RAW"), "{line}");
        assert!(!line.contains("--restart"), "{line}");
        // An empty command leaves the image's own default in place.
        assert!(line.ends_with("img"), "{line}");
    }

    #[test]
    fn the_restart_policies_are_the_two_the_module_uses() {
        // An exit must never be resurrected silently (`no`), and a resolver must be (`unless-stopped`).
        // Two spellings, because the runtime's vocabulary is what reaches the command line.
        assert_eq!(RestartPolicy::No.as_str(), "no");
        assert_eq!(RestartPolicy::UnlessStopped.as_str(), "unless-stopped");
    }

    /// Every subcommand of a pinned carrier names the daemon it means, and a carrier that was not
    /// pinned names none.
    ///
    /// This is the whole of the fix for the reported defect: with the `docker` on `PATH` belonging to
    /// one runtime and the exits living on another, a carrier that does not name a context answers
    /// from the wrong daemon — the exit list reads empty, the image reads unbuilt, and both are
    /// there (`zapret-container-carrier-verdict.md` §8: on macOS the carrier is Colima). The pin is
    /// written where the CLI's own global flags live, before the subcommand, beside the WSL `-H`.
    #[test]
    fn a_pinned_context_is_written_before_the_subcommand_and_an_unpinned_one_is_not() {
        let pinned = Carrier {
            cli: "docker".to_owned(),
            program: "docker".to_owned(),
            image: "nekotui-zapret-exit:latest".to_owned(),
            context: Some("colima".to_owned()),
            wsl: None,
        };
        assert_eq!(
            pinned.invocation(&["ps".to_owned(), "-a".to_owned()]),
            (
                "docker".to_owned(),
                vec![
                    "--context".to_owned(),
                    "colima".to_owned(),
                    "ps".to_owned(),
                    "-a".to_owned(),
                ],
            )
        );
        // `--version` is one of the subcommands detection itself runs, and it is measured to accept
        // the flag — a pin that broke detection would take the carrier away rather than name it.
        assert_eq!(
            pinned.invocation(&["--version".to_owned()]).1,
            vec![
                "--context".to_owned(),
                "colima".to_owned(),
                "--version".to_owned()
            ]
        );

        let ambient = Carrier {
            context: None,
            ..pinned
        };
        assert_eq!(
            ambient.invocation(&["ps".to_owned()]),
            ("docker".to_owned(), vec!["ps".to_owned()])
        );
    }

    /// The recovery believes the guest's silence and not the state file, and it does nothing when it
    /// could not help — the negative controls that make it a diagnosis rather than a restart button.
    ///
    /// The corpse is the shape it exists for: Lima reports `Running` while the guest answers nothing,
    /// so a plain `colima start` refuses and the instance has to be killed with `-f` first. A guest
    /// that *does* answer means the daemon's silence has another cause, and a start would be this
    /// product restarting a healthy machine.
    #[test]
    fn the_recovery_starts_a_stopped_vm_and_restarts_a_corpse_but_touches_nothing_else() {
        assert_eq!(
            recovery_plan(Some("colima"), "Running", true),
            CarrierRecovery::Nothing,
            "a guest that answers means the fault is elsewhere"
        );
        assert_eq!(
            recovery_plan(Some("colima"), "Stopped", true),
            CarrierRecovery::Nothing
        );
        assert_eq!(
            recovery_plan(None, "", false),
            CarrierRecovery::Nothing,
            "no instance is nothing to recover"
        );
        assert_eq!(
            recovery_plan(None, "Running", false),
            CarrierRecovery::Nothing,
            "a status without a name is not an instance"
        );
        assert_eq!(
            recovery_plan(Some("colima"), "Running", false),
            CarrierRecovery::Restart,
            "Running while the guest is silent is the corpse: stop -f, then start"
        );
        assert_eq!(
            recovery_plan(Some("colima"), "Stopped", false),
            CarrierRecovery::Start
        );
        assert_eq!(
            recovery_plan(Some("colima"), "", false),
            CarrierRecovery::Start
        );
    }

    /// `limactl list`'s first line names the instance, and a list that failed is not an instance
    /// called `List`.
    ///
    /// The split is on the **first** space: an instance name is a file name and cannot hold one,
    /// while a status is one word today and need not stay one. A malformed line produces `None`
    /// rather than a half-answer, which is what keeps "no instance" from being read as a name.
    #[test]
    fn a_lima_instance_is_read_from_the_first_listed_line() {
        assert_eq!(
            parse_lima_instance("colima Running\n"),
            Some(("colima".to_owned(), "Running".to_owned()))
        );
        assert_eq!(
            parse_lima_instance("default Stopped\nsecond Running\n"),
            Some(("default".to_owned(), "Stopped".to_owned())),
            "the list is read from the top"
        );
        assert_eq!(
            parse_lima_instance("colima Some Future Word"),
            Some(("colima".to_owned(), "Some Future Word".to_owned()))
        );
        assert_eq!(parse_lima_instance(""), None);
        assert_eq!(parse_lima_instance("\n"), None);
        assert_eq!(parse_lima_instance("colima"), None);
        assert_eq!(parse_lima_instance(" Working"), None);
    }
}

/// Resolution of the runtime CLI — the whole of "a daemon can serve an exit on a machine whose
/// launcher has no `PATH`".
///
/// These assert the **shape** of the answer rather than a particular directory, because which
/// prefixes exist is the machine's business: a test that demanded `/usr/local/bin/docker` would fail
/// on a Linux runner that has it in `/usr/bin`, which is the opposite of what it is checking. The
/// one thing asserted exactly is the order, because the order is the contract: `PATH` first, so a
/// machine with two runtimes still gets the one its shell would run.
#[cfg(test)]
mod runtime_resolution_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        // The clock alone is not enough: `as_nanos` on macOS has microsecond resolution, so two calls
        // in the same microsecond — two tests in parallel, or `first`/`second` in one test — collide
        // and one test's `remove_dir_all` then pulls the directory out from under the other. A
        // process-local counter makes the name unique by construction.
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "nekotui-carrier-{}-{stamp}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// The bare name is first and is never dropped, because it is the only spelling that honours
    /// `PATH` — and `PATH` is what decides which runtime a user with two of them gets.
    #[test]
    fn the_bare_name_is_the_first_candidate_whatever_the_machine_has() {
        let candidates = runtime_candidates("docker");
        assert_eq!(candidates.first().map(String::as_str), Some("docker"));
    }

    /// A name that is already a path is returned alone: a caller who spelled a path meant that path,
    /// and searching for it by name would run a different program than the one they named.
    #[test]
    fn a_name_that_is_already_a_path_is_taken_as_given() {
        let spelled = format!("/opt/elsewhere{}docker", std::path::MAIN_SEPARATOR);
        assert_eq!(runtime_candidates(&spelled), vec![spelled]);
    }

    /// Every fallback is absolute, is spelled for the same CLI, and could actually be executed —
    /// the three properties that make it a fallback rather than a guess.
    #[test]
    fn every_fallback_is_an_absolute_executable_for_the_same_cli() {
        for candidate in runtime_candidates("docker").into_iter().skip(1) {
            let path = PathBuf::from(&candidate);
            assert!(path.is_absolute(), "{candidate} is not absolute");
            assert_eq!(
                path.file_name().and_then(|name| name.to_str()),
                Some("docker")
            );
            assert!(is_executable(&path), "{candidate} is not executable");
        }
    }

    /// The mode bits are checked, not only the file type: a runtime unpacked from a tarball can land
    /// without `+x`, and spawning it fails with `EACCES` — a second, more confusing spelling of "not
    /// found" that would send a user looking for the wrong problem.
    #[test]
    fn a_path_that_could_not_be_executed_is_not_a_candidate() {
        let dir = temp_dir();
        // The execute bit is a Unix concept, and `is_executable` decides by extension on Windows
        // (where a plain file with the right name is not a runnable image either) — so the mode-bit
        // half of this test is asserted only where the bits exist.
        #[cfg(unix)]
        {
            let plain = dir.join("docker");
            std::fs::write(&plain, b"not a runtime").expect("write");
            assert!(
                !is_executable(&plain),
                "a non-executable file must not be offered"
            );
        }
        assert!(!is_executable(&dir), "a directory must not be offered");
        assert!(
            !is_executable(&dir.join("nothing-here")),
            "a missing path must not be offered"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The per-user prefixes are searched as well as the system ones, because a rootless or
    /// per-user install (`~/.local/bin`, Rancher Desktop's `~/.rd/bin`, Colima's own bin) puts the
    /// CLI nowhere a system prefix would find it.
    #[test]
    fn the_search_covers_the_per_user_prefixes() {
        let dirs = runtime_search_dirs();
        for system in RUNTIME_DIRS {
            assert!(
                dirs.iter().any(|dir| dir == Path::new(system)),
                "{system} is searched"
            );
        }
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            for relative in [".docker/bin", ".local/bin", ".rd/bin"] {
                assert!(
                    dirs.contains(&home.join(relative)),
                    "~/{relative} is searched"
                );
            }
        }
    }

    /// A program is *found* only when the file could be executed, and the first directory wins.
    ///
    /// [`find_program`] answers "is Colima here at all", which a candidate list cannot: the list
    /// always holds the bare name, so it is non-empty on every machine. The mode bits are the other
    /// half — a `colima` unpacked from a tarball without `+x` exists and is not a carrier this can
    /// start, and treating it as one would have recovery spawn a program that cannot run.
    #[test]
    fn a_program_is_found_only_where_it_could_be_executed() {
        let first = temp_dir();
        let second = temp_dir();
        let dirs = vec![first.clone(), second.clone()];

        // Nothing anywhere.
        assert_eq!(find_in(&dirs, "colima"), None);

        // The execute bit is a Unix concept, and Windows decides by extension, so the "exists but
        // cannot be run" half belongs to the platform that has the bit. The missing-file answer
        // above is checked on every host.
        #[cfg(unix)]
        {
            // A file that exists without the execute bit is not found, even in the first directory.
            let plain = first.join("colima");
            std::fs::write(&plain, b"#!/bin/sh\n").expect("write");
            assert_eq!(find_in(&dirs, "colima"), None);

            use std::os::unix::fs::PermissionsExt;
            let chmod = |path: &Path| {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
                    .expect("chmod");
            };

            // An executable in the *second* directory is found when the first has none.
            let later = second.join("colima");
            std::fs::write(&later, b"#!/bin/sh\n").expect("write");
            chmod(&later);
            assert_eq!(find_in(&dirs, "colima"), Some(later));

            // And the first directory wins once it holds one too: the order is the contract, `PATH`
            // first, so a machine with two runtimes gets the one its shell would run.
            chmod(&plain);
            assert_eq!(find_in(&dirs, "colima"), Some(plain));
        }

        let _ = std::fs::remove_dir_all(first);
        let _ = std::fs::remove_dir_all(second);
    }
}
