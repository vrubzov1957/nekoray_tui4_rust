//! The macOS raw-tier daemon's fixed locations, its two launchd job definitions and its presence
//! (Zapret Handbook §12.3, §9.5; decision record `docs/adr/ADR-0029-zapret-macos-daemon.md`).
//!
//! `zapretd` is a **system `LaunchDaemon`**, not a sidecar: it runs as root, it lives between user
//! sessions, and it owns a pf anchor. That makes it a different privilege class from the user-level
//! `LaunchAgent` in [`crate::service`], which is why it gets its own module rather than a variant
//! there.
//!
//! # What this module owns, and what it deliberately does not
//!
//! It owns the *job definitions*: the two plists that decide what runs, under which label, against
//! which socket and which anchor. It does **not** shell out to `zapretd install-daemon`, because that
//! command hard-codes upstream's own guard label and plist path (`cmd/zapretd/install.go`'s
//! `installGuard` ignores `--label`/`--plist`) and its `uninstall-daemon` boots that same hard-coded
//! guard out — so delegating would write over a foreign installation's guard job on install and
//! delete it on uninstall, which §1 п.7 and §9.5 forbid. See ADR-0029 §3 for the measurement.
//!
//! It also does not run anything. Every privileged operation is returned as a [`DaemonStep`] — a
//! program and a fixed argv — so the plan can be asserted in a test and printed in a diagnostic
//! before a single byte of it is executed. The caller (`neko-runtime::zapret::engines::zapretd`)
//! runs the steps through the same authorization boundary the rest of the product uses.
//!
//! # Why activating a strategy is a privileged operation
//!
//! The handbook §11.4 describes `start` as "write the TOML to `ZapretSystemPaths::strategy_file()`
//! and send `use <path>`". Measurement says neither half works, and
//! [`strategy_install_step`] is the consequence:
//!
//! * The daemon's `use` command takes the **name** of an installed strategy, not a path. Upstream
//!   refuses a path outright (`cmd/zapretd/daemon.go`'s `checkStrategyName` rejects anything
//!   containing a separator, `..` or a leading `/`) and then re-checks that the resolved document is
//!   inside the strategies directory (`underDir`). The refusal is deliberate: the control socket is
//!   reachable by every member of `admin`, and a path-taking `use` would make the root daemon read
//!   whatever file that user chose.
//! * The strategies directory is created by `install-daemon` as root `0755` with no group write, so
//!   an unprivileged process cannot put a document there — which is exactly where `use` will look.
//!
//! What *is* accepted unprivileged is an absolute **asset** reference inside the document
//! (`internal/strategy/load.go`'s `resolveList` returns an absolute name as given, and
//! `internal/strategy/parse.go`'s `LoadFake` skips the `fakes/` join for one). So a strategy is
//! installed as root once and its hostlists and fakes stay in a user-owned directory that the
//! engine stages on every activation. See ADR-0029 §2.
//!
//! # Why the jobs are installed and loaded in two separate steps
//!
//! Upstream's daemon **cannot start without a strategy**: `Daemon.Run` calls `loadActiveStrategy`
//! before it binds the control socket, and returns the load error, so a daemon whose strategy does
//! not resolve exits and launchd restarts it in a throttle loop with no socket to talk to. The
//! default it falls back to is `cloud-gaming`, which our installation never provides — so a job
//! bootstrapped before any document exists would be a job that can never come up.
//!
//! That is why [`install_steps`] stops at writing the plists and [`bootstrap_steps`] loads them
//! separately: the plist names the strategy ([`STRATEGY_NAME`]), so the document has to be in place
//! before the job is loaded, and only the caller that holds a compiled strategy can put it there.
//!
//! # The two jobs
//!
//! * The **daemon** job (`dev.nekotui.zapretd`) runs `zapretd` with our own `--data`, `--socket`,
//!   `--anchor` and `--log`, so it shares nothing with an upstream installation.
//! * The **guard** job (`dev.nekotui.zapretd.guard`) runs `zapretd guard` every few seconds and
//!   flushes our anchor whenever no daemon owns it. It is not decoration: the steering rule is
//!   `pass out quick route-to (utunN peer) … no state`, the utun dies with the daemon but the rules
//!   do not, and `pf_route()` drops a packet whose `route-to` interface has gone away — so a
//!   `kill -9` would black-hole every outbound connection in the strategy's port window until
//!   something flushed the anchor. Upstream installs this job; we install our own.

use neko_domain::{ErrorCode, PublicError};
use std::{
    fmt::Write as FmtWrite,
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// Our launchd label, and therefore our service name in the system domain
/// (`system/dev.nekotui.zapretd`).
pub const LABEL: &str = "dev.nekotui.zapretd";

/// The label of our anchor-guard job. Derived from [`LABEL`] the same way upstream derives its own,
/// so the pair is obviously one installation.
pub const GUARD_LABEL: &str = "dev.nekotui.zapretd.guard";

/// How often the guard job runs, in seconds. Bounds how long a `SIGKILL`ed daemon can leave pf
/// steering at a dead utun. Upstream's own interval, kept because the number is a property of the
/// failure it bounds rather than of the implementation.
pub const GUARD_INTERVAL_SECS: u64 = 5;

/// The pf anchor the daemon owns exclusively (§12.3). Passed at install time, because the daemon's
/// default is upstream's `zapret-mac` and sharing an anchor with a foreign install is exactly what
/// §9.5 says must not happen.
pub const ANCHOR: &str = "nekotui-zapret";

/// The pf anchor an **embedded** daemon owns (D1 / §2.5 of
/// `docs/architecture/zapret-embed-tui-work-notes.md`).
///
/// Distinct from [`ANCHOR`] on purpose: the embed child is a short-lived, app-owned daemon, while
/// [`ANCHOR`] belongs to the installed service. Two daemons sharing one anchor would flush each
/// other's rules, and the flushes are exactly what the anchor is for.
pub const EMBED_ANCHOR: &str = "nekotui-zapret-embed";

/// Upstream's plist path. Its presence is a **foreign install marker** (§9.5) — informational, never
/// a reason to refuse or to adopt.
pub const UPSTREAM_PLIST: &str = "/Library/LaunchDaemons/io.zapretmac.zapretd.plist";

/// Upstream's control socket. The second foreign-install marker: a machine can have the socket from
/// a hand-started daemon with no plist at all.
pub const UPSTREAM_SOCKET: &str = "/var/run/zapret-mac.sock";

/// The one strategy name this product installs into the daemon's strategies directory.
///
/// A fixed name, not a content-addressed one, and the plist can therefore bake it into
/// `--strategy` at install time. The alternative — naming each document after its own digest — cannot
/// be written into the plist before the first activation, and worse, it would make a daemon restart
/// fall back to whatever name the plist still held, silently reverting the user's choice.
///
/// What the fixed name costs is that the document is *replaced* rather than added, so the caller has
/// to compare bytes to know whether an authorization is needed. What it buys is that a restart
/// resumes the strategy the user last activated, which is the behaviour a user expects from a
/// service that lives between sessions.
pub const STRATEGY_NAME: &str = "nekotui-active";

/// Absolute on purpose. A root daemon's installer must never resolve a helper through `$PATH`.
const LAUNCHCTL: &str = "/bin/launchctl";
const INSTALL_TOOL: &str = "/usr/bin/install";
const RM_TOOL: &str = "/bin/rm";

/// The `what` of a step that loads a job into the system domain.
///
/// Public so a caller can tell whether the plan it just built will actually load something, which is
/// the question "does the socket exist afterwards?" hinges on.
pub const BOOTSTRAP_STEP: &str = "bootstrap the job into the system domain";

/// The mode launchd requires of a system daemon plist: it refuses anything not owned by root and not
/// writable by group or other.
const PLIST_MODE: &str = "0644";

/// The mode of an installed strategy document.
///
/// The same bits as a plist, for a different reason: the daemon loads it as root and nobody else has
/// any business rewriting a file that decides what the root datapath does.
const DOCUMENT_MODE: &str = "0644";

/// The launchd domain our jobs are bootstrapped into.
const DOMAIN: &str = "system";

/// Where our installation's files live (§12.3). Fixed system paths: this is deliberately **not**
/// derived from the user's environment, so two users of the same machine address the same daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZapretSystemPaths {
    /// `/Library/Application Support/NekoTUI-Zapret`.
    pub data_dir: PathBuf,
    /// `/var/run/nekotui-zapretd.sock`.
    pub socket_path: PathBuf,
    /// `/Library/LaunchDaemons/dev.nekotui.zapretd.plist`.
    pub plist_path: PathBuf,
    /// [`LABEL`].
    pub label: &'static str,
    /// [`ANCHOR`].
    pub anchor: &'static str,
}

impl ZapretSystemPaths {
    /// The constants above, assembled.
    ///
    /// # Errors
    ///
    /// Never in practice: the paths are compile-time constants. The signature is fallible so that a
    /// future relocation (a test root, a sandbox) has somewhere to report a problem without changing
    /// every caller.
    pub fn resolve() -> Result<Self, PublicError> {
        Ok(Self {
            data_dir: PathBuf::from("/Library/Application Support/NekoTUI-Zapret"),
            socket_path: PathBuf::from("/var/run/nekotui-zapretd.sock"),
            plist_path: PathBuf::from("/Library/LaunchDaemons").join(format!("{LABEL}.plist")),
            label: LABEL,
            anchor: ANCHOR,
        })
    }

    /// The app-owned locations an **embedded** daemon uses (D1 / §2.5).
    ///
    /// The embedded daemon is a child of the runtime owner (the TUI, or `nekotuid` on Linux and
    /// Windows where there is no daemon at all), so it gets the caller's own writable directories and
    /// [`EMBED_ANCHOR`] — never `/Library/Application Support` or `/var/run`, and no plist. Only
    /// macOS reaches this constructor; on the other platforms the raw-tier engine is an ordinary
    /// child process with no control socket.
    #[must_use]
    pub fn embedded(data_dir: PathBuf, socket_path: PathBuf) -> Self {
        Self {
            data_dir,
            socket_path,
            // Embeds install no job, so there is no plist. Empty rather than a plausible path so a
            // caller that reads it by mistake fails loudly instead of touching a real file.
            plist_path: PathBuf::new(),
            label: LABEL,
            anchor: EMBED_ANCHOR,
        }
    }

    /// The app-owned locations an embedded daemon uses, derived from a raw runtime directory.
    ///
    /// This mirrors [`crate::AppPaths::zapret_embed_dir`]/[`crate::AppPaths::zapret_embed_socket`]
    /// and exists so a caller that holds only the runtime directory (the engine constructor) can
    /// build the same paths without threading `AppPaths` through. The two must agree; both derive
    /// from `<runtime_dir>/zapret`.
    #[must_use]
    pub fn embedded_in(runtime_dir: &Path) -> Self {
        let root = runtime_dir.join("zapret");
        Self::embedded(root.join("daemon"), root.join("zapretd.sock"))
    }

    /// The guard job's plist, next to ours and named after its label, which is what keeps
    /// `launchctl print` and the Login Items list readable.
    #[must_use]
    pub fn guard_plist_path(&self) -> PathBuf {
        self.plist_path
            .with_file_name(format!("{GUARD_LABEL}.plist"))
    }

    /// The file launchd captures the daemon's stdout into. Under `/var/log` because launchd creates
    /// it as root on the job's first run and a user-writable log path would be a way to fill a disk
    /// as root.
    #[must_use]
    pub fn log_path(&self) -> PathBuf {
        PathBuf::from("/var/log/nekotui-zapretd.log")
    }

    /// The daemon's stderr log, kept separate so a panic and a warning do not interleave.
    #[must_use]
    pub fn err_log_path(&self) -> PathBuf {
        PathBuf::from("/var/log/nekotui-zapretd.err.log")
    }

    /// The strategy document the daemon's own state directory remembers.
    ///
    /// **Not** where this product writes the strategy it activates: that file is staged into the
    /// caller's run directory and handed over by absolute path, because the daemon's data directory
    /// is root-owned `0755` and an unprivileged process cannot write it (§11.4 assumes it can —
    /// ADR-0029 §1). This path exists so diagnostics can name the daemon's own memory of the last
    /// strategy, which is the daemon's business and not ours to manage.
    #[must_use]
    pub fn daemon_state_file(&self) -> PathBuf {
        self.data_dir.join("state").join("active-strategy")
    }
}

/// Whether our daemon is installed, and whether it is answering (handbook §12.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonStatus {
    /// Our plist is not in place.
    NotInstalled,
    /// Our plist is in place. `running` is whether something is listening on our control socket.
    Installed {
        /// A listener answered on the control socket.
        running: bool,
    },
}

impl DaemonStatus {
    /// The daemon is installed and answering.
    #[must_use]
    pub const fn is_running(self) -> bool {
        matches!(self, Self::Installed { running: true })
    }
}

/// Our installation's status.
///
/// `installed` is decided by the plist, because that is the file launchd reads. `running` is decided
/// by **connecting to the control socket**, not by `launchctl print system/<label>`: reading the
/// system domain needs root, and the socket is the thing we are about to talk to anyway, so a socket
/// that accepts a connection is better evidence of a working daemon than a job that launchd believes
/// is up.
#[must_use]
pub fn status(paths: &ZapretSystemPaths) -> DaemonStatus {
    status_at(&paths.plist_path, &paths.socket_path)
}

/// Whether a listener is answering on `socket`, **independently of any plist**.
///
/// [`status`] cannot answer for an embedded daemon because there is no job definition to look at, so
/// the embed path asks this directly. A refusal counts as alive (the socket is `0660 root:<group>`,
/// so a caller outside the group is refused by the kernel before a byte is parsed); a stale or
/// missing socket answers `false`.
#[must_use]
pub fn socket_is_listening(socket: &Path) -> bool {
    socket_is_live(socket)
}

/// [`status`] over explicit paths, so the decision can be tested without touching the real system
/// locations.
#[must_use]
pub fn status_at(plist_path: &Path, socket_path: &Path) -> DaemonStatus {
    if !plist_path.is_file() {
        return DaemonStatus::NotInstalled;
    }
    DaemonStatus::Installed {
        running: socket_is_live(socket_path),
    }
}

/// The program the **installed** daemon job runs, as the plist on disk records it.
///
/// The question this answers is "which build installed the job here?", and the plist is the right
/// place to read it: it is the file a future `launchctl bootstrap` will read, and reading the system
/// domain through `launchctl print` would need root.
///
/// It is *not* the same question as "which daemon is running". Replacing a plist under an
/// already-loaded label does not change the loaded job — launchd keeps the program it started until
/// the job is booted out and bootstrapped again — so a machine can hold one build's plist and
/// another build's process. That divergence is precisely what a caller must be able to see, which is
/// why this reports what the file says and leaves the comparison to the caller.
///
/// `None` means the answer is unknown: the plist is absent, unreadable, or carries no `Program` key.
/// A diagnostic must report that as unknown rather than as a match.
#[must_use]
pub fn installed_program(paths: &ZapretSystemPaths) -> Option<PathBuf> {
    installed_program_at(&paths.plist_path)
}

/// [`installed_program`] over an explicit path, so the parse can be tested without the real system
/// locations.
#[must_use]
pub fn installed_program_at(plist_path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(plist_path).ok()?;
    plist_string(&text, "Program").map(PathBuf::from)
}

/// A pre-existing `zapret-for-mac` installation was detected (§9.5).
///
/// Informational only: it is neither an error nor a reason to block, because our label, socket,
/// anchor and guard are all our own. Adopting or stopping a foreign installation is an explicit
/// non-goal (§2.3).
#[must_use]
pub fn foreign_install_detected() -> bool {
    foreign_install_at(Path::new(UPSTREAM_PLIST), Path::new(UPSTREAM_SOCKET))
}

/// [`foreign_install_detected`] over explicit paths, so the predicate can be tested with temp files
/// instead of a machine that happens to have upstream installed.
#[must_use]
pub fn foreign_install_at(upstream_plist: &Path, upstream_socket: &Path) -> bool {
    upstream_plist.is_file() || upstream_socket.exists()
}

/// One privileged step of installing or removing the daemon.
///
/// A step is data, not an action: the program and its argv are fixed here, so the whole plan can be
/// asserted in a test and shown to a user before anything runs. The caller executes the steps in
/// order through one authorization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonStep {
    /// What this step is for, for diagnostics.
    pub what: &'static str,
    /// The program to run.
    pub program: PathBuf,
    /// Its arguments, fixed at construction.
    pub args: Vec<String>,
    /// Whether a non-zero exit means the plan failed. `false` only for the steps that must tolerate
    /// "already gone" (`launchctl bootout` of a job that is not loaded).
    pub required: bool,
}

/// The steps that install both job definitions, in order.
///
/// `staged_daemon_plist` and `staged_guard_plist` are files **we** rendered (see
/// [`daemon_plist_xml`]/[`guard_plist_xml`]) into a directory we can write; the steps copy them into
/// `/Library/LaunchDaemons` with root ownership and the mode launchd requires. Nothing is
/// interpolated through a shell: every step is a program plus a fixed argv.
///
/// Loading the jobs is deliberately **not** here — see [`bootstrap_steps`] and the module docs.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] when `zapretd` is not an absolute path or a staged plist
/// does not exist — both are wiring bugs, and discovering them after the password prompt would be
/// worse than discovering them before it.
pub fn install_steps(
    zapretd: &Path,
    paths: &ZapretSystemPaths,
    staged_daemon_plist: &Path,
    staged_guard_plist: &Path,
) -> Result<Vec<DaemonStep>, PublicError> {
    if !zapretd.is_absolute() {
        return Err(invalid("the zapretd binary path must be absolute"));
    }
    if !staged_daemon_plist.is_file() {
        return Err(invalid("the rendered daemon plist does not exist"));
    }
    if !staged_guard_plist.is_file() {
        return Err(invalid("the rendered guard plist does not exist"));
    }

    let data = text(&paths.data_dir);
    let guard_plist = paths.guard_plist_path();

    Ok(vec![
        DaemonStep {
            what: "create the daemon's data directories",
            program: PathBuf::from(INSTALL_TOOL),
            args: vec![
                "-d".into(),
                "-o".into(),
                "root".into(),
                "-g".into(),
                "wheel".into(),
                "-m".into(),
                "0755".into(),
                data.clone(),
                format!("{data}/strategies"),
                format!("{data}/lists"),
                format!("{data}/fakes"),
            ],
            required: true,
        },
        DaemonStep {
            what: "create the daemon's state directory",
            program: PathBuf::from(INSTALL_TOOL),
            args: vec![
                "-d".into(),
                "-o".into(),
                "root".into(),
                "-g".into(),
                "wheel".into(),
                "-m".into(),
                "0700".into(),
                format!("{data}/state"),
            ],
            required: true,
        },
        DaemonStep {
            what: "install the daemon job definition",
            program: PathBuf::from(INSTALL_TOOL),
            args: install_file_args(staged_daemon_plist, &paths.plist_path),
            required: true,
        },
        DaemonStep {
            what: "install the anchor-guard job definition",
            program: PathBuf::from(INSTALL_TOOL),
            args: install_file_args(staged_guard_plist, &guard_plist),
            required: true,
        },
    ])
}

/// The steps that load both jobs into the system domain.
///
/// `required` is `false` for the caller that bootstraps lazily, and that is not laxity: `launchctl
/// bootstrap` refuses a label that is already loaded, so a second attempt on a healthy installation
/// would report a failure that is not one. A caller that needs to know whether the daemon really came
/// up asks [`status`] afterwards, which is the question it actually has.
#[must_use]
pub fn bootstrap_steps(paths: &ZapretSystemPaths, required: bool) -> Vec<DaemonStep> {
    let mut steps = vec![bootstrap_step(&paths.plist_path)];
    steps.push(bootstrap_step(&paths.guard_plist_path()));
    for step in &mut steps {
        step.required = required;
    }
    steps
}

/// The steps that remove both jobs, in order.
///
/// Booting the daemon out sends `SIGTERM`, which makes the daemon run its own rollback — it flushes
/// its anchor and reverts the system changes it journalled. Nothing here has to touch pf. The data
/// directory is deliberately **left in place**: it holds the daemon's own state, and a re-install
/// should not silently forget which strategy was last active.
#[must_use]
pub fn uninstall_steps(paths: &ZapretSystemPaths) -> Vec<DaemonStep> {
    let guard_plist = paths.guard_plist_path();
    vec![
        DaemonStep {
            what: "stop the anchor guard",
            program: PathBuf::from(LAUNCHCTL),
            args: vec!["bootout".into(), format!("{DOMAIN}/{GUARD_LABEL}")],
            // A guard that is not loaded is the expected state on a second uninstall.
            required: false,
        },
        DaemonStep {
            what: "stop the daemon",
            program: PathBuf::from(LAUNCHCTL),
            args: vec!["bootout".into(), format!("{DOMAIN}/{LABEL}")],
            required: false,
        },
        DaemonStep {
            what: "remove the job definitions",
            program: PathBuf::from(RM_TOOL),
            args: vec!["-f".into(), text(&guard_plist), text(&paths.plist_path)],
            required: true,
        },
    ]
}

/// The directory the daemon loads a named strategy from.
///
/// This is the *only* directory `use` will accept a document from (see the module docs), so it is
/// the destination of [`strategy_install_step`] and the reason that step needs root.
#[must_use]
pub fn strategies_dir(paths: &ZapretSystemPaths) -> PathBuf {
    paths.data_dir.join("strategies")
}

/// Check a strategy name the way the daemon's own `use` does, before spending an authorization on it.
///
/// Upstream's `checkStrategyName` rejects a name containing a path separator, containing `..`, or
/// absolute. Reproducing the rule here rather than discovering it from a failed `use` matters because
/// the two failures look completely different to a user: this one says which character is the
/// problem, and the daemon's arrives after a password prompt as `strategy "…" looks like a path`.
///
/// The empty name is refused too, although upstream accepts it as "the default strategy": this
/// product always names the document it installs, so an empty name is a bug on our side and
/// silently activating somebody else's default is the worst way to report it.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] for every name `use` would refuse.
pub fn check_strategy_name(name: &str) -> Result<(), PublicError> {
    if name.is_empty() {
        return Err(invalid("a strategy name must not be empty"));
    }
    if name.contains('/') || name.contains('\\') {
        return Err(invalid(
            "a strategy name must not contain a path separator; the daemon refuses those on purpose",
        ));
    }
    if name.contains("..") {
        return Err(invalid("a strategy name must not contain `..`"));
    }
    if Path::new(name).is_absolute() {
        return Err(invalid("a strategy name must not be an absolute path"));
    }
    Ok(())
}

/// Where `use <name>` will look for the document, and where [`strategy_install_step`] puts it.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] when [`check_strategy_name`] refuses `name`. Never in
/// practice for [`STRATEGY_NAME`], which is a constant — but the signature is fallible so that a
/// future change to that constant cannot produce a document the daemon would refuse to load.
pub fn strategy_document_path(
    paths: &ZapretSystemPaths,
    name: &str,
) -> Result<PathBuf, PublicError> {
    check_strategy_name(name)?;
    Ok(strategies_dir(paths).join(format!("{name}.toml")))
}

/// The step that installs the strategy document, replacing any previous one.
///
/// `staged` is a file **we** wrote into a directory we can write — the strategy is rendered and
/// rebased there, next to the assets its absolute references point at. The step copies it into the
/// daemon's strategies directory under root ownership and the mode a data file needs, which is the
/// whole reason activation crosses the privilege boundary.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] when the staged document does not exist. That is checked
/// before the authorization is requested, because discovering it afterwards costs the user a
/// password prompt.
pub fn strategy_install_step(
    staged: &Path,
    paths: &ZapretSystemPaths,
) -> Result<DaemonStep, PublicError> {
    if !staged.is_absolute() {
        return Err(invalid(
            "the staged strategy document path must be absolute",
        ));
    }
    if !staged.is_file() {
        return Err(invalid("the staged strategy document does not exist"));
    }
    let destination = strategy_document_path(paths, STRATEGY_NAME)?;
    Ok(DaemonStep {
        what: "install the strategy document",
        program: PathBuf::from(INSTALL_TOOL),
        args: install_data_file_args(staged, &destination, DOCUMENT_MODE),
        required: true,
    })
}

/// Render the daemon job's plist.
///
/// The key set and the key order are upstream's (`internal/launchd/launchd.go`), because launchd's
/// schema is the contract and a reviewer comparing the two files should see the same shape. The
/// values are ours: our label, our program, our `--data`/`--socket`/`--anchor`/`--log`, our logs.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] when the label would be unmanageable or the program is not
/// an absolute path. Both are checked here rather than left to launchd, which reports them by
/// refusing to load the job with a message that does not name the field.
pub fn daemon_plist_xml(zapretd: &Path, paths: &ZapretSystemPaths) -> Result<String, PublicError> {
    check_program(zapretd)?;
    let argv = vec![
        text(zapretd),
        "--data".into(),
        text(&paths.data_dir),
        "--socket".into(),
        text(&paths.socket_path),
        "--anchor".into(),
        paths.anchor.to_owned(),
        "--log".into(),
        text(&paths.log_path()),
        // Baked in, and required: the daemon loads its strategy before it binds the control socket,
        // and the default it would otherwise fall back to is `cloud-gaming`, which this product never
        // installs. Without this flag a bootstrapped job could never come up. Upstream's own comment
        // on the flag notes the consequence — `use` still switches the running daemon, but the flag
        // wins again after a restart — and that is exactly what we want, because the file it names is
        // the document the user last activated.
        "--strategy".into(),
        STRATEGY_NAME.to_owned(),
    ];
    let mut body = String::new();
    push_string(&mut body, "Label", paths.label);
    push_string(&mut body, "Program", &text(zapretd));
    push_array(&mut body, "ProgramArguments", &argv);
    push_bool(&mut body, "RunAtLoad", true);
    push_keep_alive(&mut body);
    push_string(&mut body, "StandardOutPath", &text(&paths.log_path()));
    push_string(&mut body, "StandardErrorPath", &text(&paths.err_log_path()));
    // The datapath is latency sensitive: launchd must not throttle it the way a background job is.
    push_string(&mut body, "ProcessType", "Interactive");
    push_integer(&mut body, "ThrottleInterval", 10);
    // A long-running datapath reopens a utun, BPF descriptors, /dev/pf and the socket on every
    // restart; launchd's default soft limit of 256 turns that into fd exhaustion after a few hours.
    push_resource_limit(&mut body, 4096);
    Ok(wrap_plist(&body))
}

/// Render the anchor-guard job's plist.
///
/// `StartInterval` and no `KeepAlive`, because this job is supposed to exit immediately every time
/// it runs. Upstream's comment on its own guard states the reason the job exists at all; this
/// function exists separately from [`daemon_plist_xml`] because the two jobs have different shapes
/// and merging them would mean a boolean parameter that changes four keys.
///
/// # Errors
///
/// As [`daemon_plist_xml`].
pub fn guard_plist_xml(zapretd: &Path, paths: &ZapretSystemPaths) -> Result<String, PublicError> {
    check_program(zapretd)?;
    let argv = vec![
        text(zapretd),
        "guard".into(),
        "--data".into(),
        text(&paths.data_dir),
        "--anchor".into(),
        paths.anchor.to_owned(),
    ];
    let mut body = String::new();
    push_string(&mut body, "Label", GUARD_LABEL);
    push_string(&mut body, "Program", &text(zapretd));
    push_array(&mut body, "ProgramArguments", &argv);
    push_bool(&mut body, "RunAtLoad", true);
    push_string(&mut body, "StandardOutPath", &text(&paths.log_path()));
    push_string(&mut body, "StandardErrorPath", &text(&paths.err_log_path()));
    push_string(&mut body, "ProcessType", "Background");
    push_integer(&mut body, "StartInterval", GUARD_INTERVAL_SECS);
    push_resource_limit(&mut body, 64);
    Ok(wrap_plist(&body))
}

// ---------------------------------------------------------------------------------------------
// plist rendering helpers
// ---------------------------------------------------------------------------------------------

fn wrap_plist(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n{body}</dict>\n\
         </plist>\n"
    )
}

fn push_key(body: &mut String, key: &str) {
    body.push_str("\t<key>");
    body.push_str(&escape(key));
    body.push_str("</key>\n");
}

fn push_string(body: &mut String, key: &str, value: &str) {
    push_key(body, key);
    body.push_str("\t<string>");
    body.push_str(&escape(value));
    body.push_str("</string>\n");
}

fn push_bool(body: &mut String, key: &str, value: bool) {
    push_key(body, key);
    body.push_str(if value { "\t<true/>\n" } else { "\t<false/>\n" });
}

fn push_integer(body: &mut String, key: &str, value: u64) {
    push_key(body, key);
    let _ = writeln!(body, "\t<integer>{value}</integer>");
}

fn push_array(body: &mut String, key: &str, values: &[String]) {
    push_key(body, key);
    body.push_str("\t<array>\n");
    for value in values {
        body.push_str("\t\t<string>");
        body.push_str(&escape(value));
        body.push_str("</string>\n");
    }
    body.push_str("\t</array>\n");
}

/// `SuccessfulExit=false`: restart after a crash, stay down after a clean shutdown.
///
/// A plain `<true/>` would fight with `launchctl bootout` and with the daemon's own `stop`, by
/// restarting the job an operator has just stopped.
fn push_keep_alive(body: &mut String) {
    push_key(body, "KeepAlive");
    body.push_str("\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n");
}

fn push_resource_limit(body: &mut String, files: u64) {
    push_key(body, "SoftResourceLimits");
    body.push_str("\t<dict>\n\t\t<key>NumberOfFiles</key>\n");
    let _ = writeln!(body, "\t\t<integer>{files}</integer>");
    body.push_str("\t</dict>\n");
}

/// XML character-data escaping. Hand-rolled rather than pulling in a dependency: the only
/// characters a plist string can need are these five, and the whole point is that a path containing
/// `&` produces a plist launchd still parses.
fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// The value of a `<key>KEY</key>` / `<string>…</string>` pair in a plist **we** rendered.
///
/// Deliberately a text scan rather than a plist parser. The only plists this ever reads are the ones
/// [`daemon_plist_xml`] and [`guard_plist_xml`] write, whose shape is fixed and whose keys are one
/// per line, so a dependency that parses arbitrary plists would buy nothing. Anything it cannot read
/// — a binary plist, a file somebody hand-wrote — answers `None`, and every caller reports that as
/// "unknown" rather than as a match.
///
/// Matching on `<key>Program</key>` and not on `Program` alone is what keeps it from reading
/// `ProgramArguments`, whose value is an array rather than a string.
fn plist_string(text: &str, key: &str) -> Option<String> {
    let (_, rest) = text.split_once(&format!("<key>{key}</key>"))?;
    let (_, rest) = rest.trim_start().split_once("<string>")?;
    let (value, _) = rest.split_once("</string>")?;
    Some(unescape(value))
}

/// Reverse [`escape`], so a path containing `&` or a quote reads back as itself.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        rest = &rest[index..];
        let entity = [
            ("&amp;", '&'),
            ("&lt;", '<'),
            ("&gt;", '>'),
            ("&quot;", '"'),
            ("&apos;", '\''),
        ]
        .into_iter()
        .find(|(text, _)| rest.starts_with(text));
        match entity {
            Some((text, ch)) => {
                out.push(ch);
                rest = &rest[text.len()..];
            }
            // An `&` that begins no entity we emit is kept as itself: mangling text we did not
            // escape would be worse than reading it literally.
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn bootstrap_step(plist: &Path) -> DaemonStep {
    DaemonStep {
        what: BOOTSTRAP_STEP,
        program: PathBuf::from(LAUNCHCTL),
        args: vec!["bootstrap".into(), DOMAIN.into(), text(plist)],
        required: true,
    }
}

fn install_file_args(source: &Path, destination: &Path) -> Vec<String> {
    install_data_file_args(source, destination, PLIST_MODE)
}

/// The `install` argv for one root-owned data file.
///
/// `mode` is a parameter rather than a constant because two different files are installed this way —
/// a launchd plist and a strategy document — and giving them one shared constant would mean a future
/// change to either silently moved the other.
fn install_data_file_args(source: &Path, destination: &Path, mode: &str) -> Vec<String> {
    vec![
        "-o".into(),
        "root".into(),
        "-g".into(),
        "wheel".into(),
        "-m".into(),
        mode.to_owned(),
        text(source),
        text(destination),
    ]
}

fn check_program(program: &Path) -> Result<(), PublicError> {
    if !program.is_absolute() {
        return Err(invalid("the zapretd binary path must be absolute"));
    }
    Ok(())
}

fn invalid(message: &str) -> PublicError {
    PublicError::new(ErrorCode::InvalidArgument, message.to_owned())
}

fn text(path: &Path) -> String {
    path.display().to_string()
}

/// Whether a listener is answering on `socket`.
///
/// A refusal is counted as *alive*, not dead: the daemon creates the socket `0660` owned
/// `root:admin`, so a caller outside the admin group is refused by the kernel before a byte is
/// parsed — which is evidence of a live listener, not of an absent one. A stale socket file with no
/// listener answers `ConnectionRefused`, and a missing one answers `NotFound`; both mean "not
/// running".
#[cfg(unix)]
fn socket_is_live(socket: &Path) -> bool {
    use std::io::ErrorKind;
    match std::os::unix::net::UnixStream::connect(socket) {
        Ok(_) => true,
        Err(error) => error.kind() == ErrorKind::PermissionDenied,
    }
}

#[cfg(not(unix))]
fn socket_is_live(socket: &Path) -> bool {
    // No Unix-domain sockets: this platform has no daemon to answer, and `status_at` is only reached
    // from a caller that already knows it is on macOS.
    let _ = socket;
    false
}

/// The `plutil` path, exposed so the caller can lint a rendered plist the same way upstream does
/// before installing it.
///
/// Returned as an `Option` because the tool is part of macOS and its absence is a broken system
/// rather than a missing feature.
#[must_use]
pub fn plutil_path() -> Option<PathBuf> {
    static RESOLVED: OnceLock<Option<PathBuf>> = OnceLock::new();
    RESOLVED
        .get_or_init(|| {
            let path = PathBuf::from("/usr/bin/plutil");
            path.is_file().then_some(path)
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(root: &Path) -> ZapretSystemPaths {
        ZapretSystemPaths {
            data_dir: root.join("Application Support/NekoTUI-Zapret"),
            socket_path: root.join("nekotui-zapretd.sock"),
            plist_path: root.join("LaunchDaemons/dev.nekotui.zapretd.plist"),
            label: LABEL,
            anchor: ANCHOR,
        }
    }

    /// A short scratch root.
    ///
    /// Deliberately `/tmp` rather than `std::env::temp_dir()`. Two of the tests below bind a
    /// Unix-domain socket, and the kernel caps a socket path at `SUN_LEN` — 104 bytes on macOS. A
    /// stock macOS login already has `TMPDIR=/var/folders/xx/<28 chars>/T` (48 bytes without the
    /// trailing slash), which leaves no room for `nekotui-zapretd-<name>-<pid>/nekotui-zapretd.sock`;
    /// the tests then fail with `path must be shorter than SUN_LEN` on a machine where they would
    /// pass under `TMPDIR=/tmp`. `/tmp` is four bytes and always exists on a Unix host.
    fn scratch(name: &str) -> PathBuf {
        let root = PathBuf::from("/tmp").join(format!("nekotui-zd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch root");
        root
    }

    /// Create `path` and any missing parents, so a test can put a plist where the real one lives
    /// without needing `/Library/LaunchDaemons`.
    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent");
        }
        std::fs::write(path, b"<plist/>").expect("write");
    }

    /// Write `contents` to `path`, creating any missing parents — as [`touch`], for a plist whose
    /// bytes the test needs to control.
    fn write_file(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent");
        }
        std::fs::write(path, contents).expect("write");
    }

    #[test]
    fn the_fixed_paths_are_the_ones_the_handbook_names() {
        let resolved = ZapretSystemPaths::resolve().expect("resolve");
        assert_eq!(
            resolved.data_dir,
            PathBuf::from("/Library/Application Support/NekoTUI-Zapret")
        );
        assert_eq!(
            resolved.socket_path,
            PathBuf::from("/var/run/nekotui-zapretd.sock")
        );
        assert_eq!(
            resolved.plist_path,
            PathBuf::from("/Library/LaunchDaemons/dev.nekotui.zapretd.plist")
        );
        assert_eq!(resolved.label, "dev.nekotui.zapretd");
        assert_eq!(resolved.anchor, "nekotui-zapret");
    }

    #[test]
    fn the_guard_plist_is_ours_and_sits_next_to_ours() {
        let resolved = ZapretSystemPaths::resolve().expect("resolve");
        let guard = resolved.guard_plist_path();
        assert_eq!(
            guard,
            PathBuf::from("/Library/LaunchDaemons/dev.nekotui.zapretd.guard.plist")
        );
        assert_ne!(guard, resolved.plist_path);
        // The two labels must not collide, or one job would replace the other.
        assert_ne!(LABEL, GUARD_LABEL);
    }

    #[test]
    fn both_labels_are_ones_launchd_can_manage() {
        // launchd derives the service name from the label, so whitespace or '/' makes the job
        // unaddressable. The plist name has to match it too, or `launchctl print` is unreadable.
        for label in [LABEL, GUARD_LABEL] {
            assert!(!label.is_empty());
            assert!(!label.contains([' ', '\t', '\n', '/']), "{label}");
            assert!(label.starts_with("dev.nekotui."), "{label}");
        }
    }

    #[test]
    fn no_path_we_own_is_upstreams() {
        let resolved = ZapretSystemPaths::resolve().expect("resolve");
        // §1 п.7: isolation is the point of the whole ADR.
        for owned in [
            resolved.plist_path.display().to_string(),
            resolved.guard_plist_path().display().to_string(),
            resolved.socket_path.display().to_string(),
            resolved.data_dir.display().to_string(),
            resolved.anchor.to_owned(),
            resolved.label.to_owned(),
        ] {
            assert!(
                !owned.contains("zapret-mac") && !owned.contains("zapretmac"),
                "{owned} is upstream's, not ours"
            );
        }
    }

    #[test]
    fn an_absent_plist_is_not_installed() {
        let root = scratch("absent");
        let p = paths(&root);
        assert_eq!(
            status_at(&p.plist_path, &p.socket_path),
            DaemonStatus::NotInstalled
        );
        assert!(!status_at(&p.plist_path, &p.socket_path).is_running());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_installed_plist_with_a_dead_socket_is_installed_but_not_running() {
        let root = scratch("dead-socket");
        let p = paths(&root);
        touch(&p.plist_path);
        assert_eq!(
            status_at(&p.plist_path, &p.socket_path),
            DaemonStatus::Installed { running: false }
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_listening_socket_counts_as_running() {
        let root = scratch("live-socket");
        let p = paths(&root);
        touch(&p.plist_path);
        let listener = std::os::unix::net::UnixListener::bind(&p.socket_path).expect("bind");
        assert_eq!(
            status_at(&p.plist_path, &p.socket_path),
            DaemonStatus::Installed { running: true }
        );
        drop(listener);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_embedded_paths_set_owns_its_anchor_and_no_plist() {
        // The embed child must not share the service's anchor (the two would flush each other's
        // rules) and must carry no plist, because it installs no job.
        let root = scratch("embed-paths");
        let paths = ZapretSystemPaths::embedded(root.join("data"), root.join("zapretd.sock"));
        assert_eq!(paths.anchor, EMBED_ANCHOR);
        assert_ne!(
            paths.anchor, ANCHOR,
            "the embed anchor is not the service's"
        );
        assert!(
            paths.plist_path.as_os_str().is_empty(),
            "embeds install no job"
        );
        assert_eq!(paths.socket_path, root.join("zapretd.sock"));
        assert_eq!(paths.data_dir, root.join("data"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn socket_liveness_is_independent_of_a_plist() {
        // `status` cannot answer for an embedded daemon because it keys on the plist; this is the
        // check the embed path uses instead.
        let root = scratch("embed-listening");
        let socket = root.join("zapretd.sock");
        assert!(!socket_is_listening(&socket), "no socket file, no listener");
        let listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind");
        assert!(socket_is_listening(&socket));
        drop(listener);
        assert!(
            !socket_is_listening(&socket),
            "a stale socket file is not a listener"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stale_socket_file_is_not_running() {
        // A socket file with no listener is what a SIGKILLed daemon leaves behind, and reporting it
        // as running is exactly the lie `status` exists to avoid.
        let root = scratch("stale-socket");
        let p = paths(&root);
        touch(&p.plist_path);
        let listener = std::os::unix::net::UnixListener::bind(&p.socket_path).expect("bind");
        drop(listener);
        assert_eq!(
            status_at(&p.plist_path, &p.socket_path),
            DaemonStatus::Installed { running: false }
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_foreign_install_is_detected_from_either_marker() {
        let root = scratch("foreign");
        let plist = root.join("io.zapretmac.zapretd.plist");
        let socket = root.join("zapret-mac.sock");
        assert!(!foreign_install_at(&plist, &socket));

        touch(&plist);
        assert!(foreign_install_at(&plist, &socket));
        std::fs::remove_file(&plist).expect("remove");

        touch(&socket);
        assert!(
            foreign_install_at(&plist, &socket),
            "a hand-started daemon leaves a socket and no plist"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_foreign_markers_are_upstreams_real_paths() {
        assert_eq!(
            UPSTREAM_PLIST,
            "/Library/LaunchDaemons/io.zapretmac.zapretd.plist"
        );
        assert_eq!(UPSTREAM_SOCKET, "/var/run/zapret-mac.sock");
    }

    #[test]
    fn the_daemon_plist_names_our_label_socket_and_anchor() {
        let root = scratch("daemon-plist");
        let p = paths(&root);
        let xml =
            daemon_plist_xml(Path::new("/usr/local/libexec/nekotui-zapretd"), &p).expect("render");

        assert!(xml.contains("<key>Label</key>\n\t<string>dev.nekotui.zapretd</string>"));
        assert!(xml.contains(&format!("<string>{}</string>", p.socket_path.display())));
        assert!(xml.contains("<string>nekotui-zapret</string>"));
        assert!(xml.contains(&format!("<string>{}</string>", p.data_dir.display())));
        assert!(xml.contains("<key>ProgramArguments</key>"));
        assert!(xml.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(xml.contains("<key>SuccessfulExit</key>\n\t\t<false/>"));
        assert!(xml.contains("<key>ProcessType</key>\n\t<string>Interactive</string>"));
        assert!(xml.contains("<key>ThrottleInterval</key>\n\t<integer>10</integer>"));
        assert!(xml.contains("<key>NumberOfFiles</key>\n\t\t<integer>4096</integer>"));
        assert!(
            !xml.contains("<key>StartInterval</key>"),
            "the daemon is not periodic"
        );
        assert!(
            !xml.contains("zapretmac"),
            "upstream's label must not appear"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_guard_plist_is_periodic_and_owns_our_anchor() {
        let root = scratch("guard-plist");
        let p = paths(&root);
        let xml =
            guard_plist_xml(Path::new("/usr/local/libexec/nekotui-zapretd"), &p).expect("render");

        assert!(xml.contains("<string>dev.nekotui.zapretd.guard</string>"));
        assert!(
            xml.contains("<string>guard</string>"),
            "the guard subcommand"
        );
        assert!(xml.contains(&format!(
            "<key>StartInterval</key>\n\t<integer>{GUARD_INTERVAL_SECS}</integer>"
        )));
        assert!(xml.contains("<string>nekotui-zapret</string>"));
        assert!(
            !xml.contains("<key>KeepAlive</key>"),
            "the guard is supposed to exit every run"
        );
        assert!(xml.contains("<key>ProcessType</key>\n\t<string>Background</string>"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn both_plists_carry_the_absolute_program_twice() {
        // launchd runs `Program` with no arguments when `ProgramArguments` is absent, so argv[0]
        // has to be there as well — an argv that starts at the first flag is a job launchd starts
        // with the wrong program.
        let root = scratch("argv0");
        let p = paths(&root);
        let program = Path::new("/usr/local/libexec/nekotui-zapretd");
        for xml in [
            daemon_plist_xml(program, &p).expect("daemon"),
            guard_plist_xml(program, &p).expect("guard"),
        ] {
            assert!(xml.contains("<key>Program</key>"));
            let occurrences = xml
                .matches("<string>/usr/local/libexec/nekotui-zapretd</string>")
                .count();
            assert!(occurrences >= 2, "Program and ProgramArguments[0]: {xml}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_path_with_xml_metacharacters_cannot_produce_an_unparsable_plist() {
        let root = scratch("escape");
        let mut p = paths(&root);
        p.data_dir = PathBuf::from("/tmp/a&b/<c>\"d\"");
        let xml = daemon_plist_xml(Path::new("/usr/local/libexec/zapretd"), &p).expect("render");
        assert!(xml.contains("a&amp;b"));
        assert!(xml.contains("&lt;c&gt;"));
        assert!(!xml.contains("<c>"), "raw '<' would end the element early");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_relative_program_is_refused_before_a_password_is_asked_for() {
        let root = scratch("relative");
        let p = paths(&root);
        let error = daemon_plist_xml(Path::new("zapretd"), &p).expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_installed_jobs_program_is_read_back_out_of_the_rendered_plist() {
        // The round trip is the whole contract: a diagnostic can only say "the installed job runs
        // *this* build's engine" if what it reads back is what the renderer wrote.
        let root = scratch("installed-program");
        let p = paths(&root);
        let program = Path::new("/usr/local/libexec/nekotui-zapretd");
        let xml = daemon_plist_xml(program, &p).expect("render");
        write_file(&p.plist_path, &xml);
        assert_eq!(installed_program(&p), Some(program.to_path_buf()));

        // `ProgramArguments` begins with the same path and is an array, so a scan that matched
        // `Program` without its closing tag would find the wrong thing — or nothing.
        assert!(installed_program_at(&p.plist_path).is_some());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unreadable_or_foreign_plist_answers_unknown_rather_than_matching() {
        // "I cannot tell" must never be reported as a match: a diagnostic that claimed the installed
        // job runs this build's engine on the strength of a file it could not parse would hide the
        // exact divergence it exists to show.
        let root = scratch("unknown-program");
        assert_eq!(installed_program_at(&root.join("absent.plist")), None);

        let foreign = root.join("foreign.plist");
        write_file(
            &foreign,
            "<?xml version=\"1.0\"?><plist><dict></dict></plist>\n",
        );
        assert_eq!(installed_program_at(&foreign), None);

        // A binary plist is not something this reads; it answers `None` instead of guessing.
        let binary = root.join("binary.plist");
        std::fs::write(&binary, [0x62_u8, 0x70, 0x6c, 0x69, 0x73, 0x74, 0x30, 0x30])
            .expect("write");
        assert_eq!(installed_program_at(&binary), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_path_with_metacharacters_survives_the_round_trip() {
        // The renderer escapes; the reader has to unescape, or a program path containing `&` would be
        // reported as a different path and read as "another build installed this".
        let root = scratch("round-trip");
        let p = paths(&root);
        let program = Path::new("/Users/dev/a&b/\"c\"/<d>/zapretd");
        let xml = daemon_plist_xml(program, &p).expect("render");
        write_file(&p.plist_path, &xml);
        assert_eq!(installed_program(&p), Some(program.to_path_buf()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_install_plan_is_four_fixed_steps_that_never_touch_upstreams_paths() {
        let root = scratch("install-plan");
        let p = paths(&root);
        let staged = root.join("dev.nekotui.zapretd.plist");
        let staged_guard = root.join("dev.nekotui.zapretd.guard.plist");
        touch(&staged);
        touch(&staged_guard);

        let steps = install_steps(
            Path::new("/usr/local/libexec/nekotui-zapretd"),
            &p,
            &staged,
            &staged_guard,
        )
        .expect("plan");
        // Four, not six: loading the jobs is [`bootstrap_steps`], because the document the plist
        // names has to exist first.
        assert_eq!(steps.len(), 4);
        assert!(steps.iter().all(|step| step.required));
        assert!(steps.iter().all(|step| step.program.is_absolute()));

        let rendered = steps
            .iter()
            .flat_map(|step| step.args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(!rendered.contains("zapret-mac"), "{rendered}");
        assert!(!rendered.contains("io.zapretmac"), "{rendered}");
        assert!(!rendered.contains("install-daemon"), "{rendered}");
        assert!(!rendered.contains("uninstall-daemon"), "{rendered}");
        assert!(
            !rendered.contains("launchctl"),
            "loading is a separate step"
        );

        // The guard is installed by us, not by upstream's installer.
        assert!(rendered.contains("dev.nekotui.zapretd.guard.plist"));
        assert_eq!(steps[0].program, PathBuf::from("/usr/bin/install"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn loading_the_jobs_is_two_steps_whose_strictness_the_caller_chooses() {
        let root = scratch("bootstrap-plan");
        let p = paths(&root);
        let required = bootstrap_steps(&p, true);
        assert_eq!(required.len(), 2);
        assert_eq!(required[0].program, PathBuf::from("/bin/launchctl"));
        assert_eq!(required[0].args[0], "bootstrap");
        assert_eq!(required[0].args[1], "system");
        assert_eq!(required[0].args[2], text(&p.plist_path));
        assert_eq!(required[1].args[2], text(&p.guard_plist_path()));
        assert!(required.iter().all(|step| step.required));

        // A lazy bootstrap tolerates "already loaded", which `launchctl` reports as a failure.
        assert!(bootstrap_steps(&p, false).iter().all(|step| !step.required));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_install_plan_refuses_a_missing_staged_plist() {
        let root = scratch("install-missing");
        let p = paths(&root);
        let staged = root.join("nope.plist");
        let staged_guard = root.join("nope-guard.plist");
        touch(&staged_guard);
        let error = install_steps(
            Path::new("/usr/local/libexec/nekotui-zapretd"),
            &p,
            &staged,
            &staged_guard,
        )
        .expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_uninstall_plan_tolerates_a_job_that_is_already_gone() {
        let root = scratch("uninstall-plan");
        let p = paths(&root);
        let steps = uninstall_steps(&p);
        assert_eq!(steps.len(), 3);
        // The two bootouts are idempotent; removing the plists is not.
        assert!(!steps[0].required);
        assert!(!steps[1].required);
        assert!(steps[2].required);
        assert_eq!(steps[0].args[1], "system/dev.nekotui.zapretd.guard");
        assert_eq!(steps[1].args[1], "system/dev.nekotui.zapretd");
        assert_eq!(steps[2].program, PathBuf::from("/bin/rm"));
        // The data directory survives an uninstall on purpose.
        assert!(!steps.iter().any(|step| step.args.iter().any(|a| a == "-r")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_strategy_directory_is_the_one_use_reads_from() {
        // Not decoration: `use` refuses a document from anywhere else, so this path is the reason
        // activating a strategy crosses the privilege boundary at all.
        let root = scratch("strategies-dir");
        let p = paths(&root);
        assert_eq!(strategies_dir(&p), p.data_dir.join("strategies"));
        assert_eq!(
            strategy_document_path(&p, "nekotui-active").expect("path"),
            p.data_dir.join("strategies/nekotui-active.toml")
        );
        assert_eq!(STRATEGY_NAME, "nekotui-active");
        check_strategy_name(STRATEGY_NAME).expect("the fixed name is one `use` accepts");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_plist_names_the_strategy_because_a_daemon_without_one_cannot_boot() {
        // The measured reason this flag is not optional: `Daemon.Run` loads the active strategy
        // before it binds the control socket, and the default it falls back to is `cloud-gaming`,
        // which this installation never provides.
        let root = scratch("plist-strategy");
        let p = paths(&root);
        let xml =
            daemon_plist_xml(Path::new("/usr/local/libexec/nekotui-zapretd"), &p).expect("render");
        assert!(
            xml.contains("<key>--strategy</key>") || xml.contains("<string>--strategy</string>"),
            "{xml}"
        );
        assert!(
            xml.contains(&format!("<string>{STRATEGY_NAME}</string>")),
            "{xml}"
        );
        assert!(
            !xml.contains("cloud-gaming"),
            "we must not depend on upstream's default"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_name_the_daemon_would_refuse_is_refused_here_first() {
        // Every spelling upstream's `checkStrategyName` rejects, plus the empty name it accepts as
        // "the default" — which this product must not use, because it would activate somebody else's
        // strategy instead of reporting the bug.
        for bad in [
            "",
            "/etc/passwd",
            "sub/dir",
            "..",
            "a..b",
            "a\\b",
            "../escape",
        ] {
            let error = check_strategy_name(bad).expect_err("must refuse");
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{bad:?}");
        }
        // `.` is accepted, and so it is by upstream: it contains no separator and no `..`, and it
        // resolves to `<strategies>/..toml`, which is inside the directory rather than a traversal.
        // Listed here so that "we refuse exactly what the daemon refuses" stays a checked claim.
        for good in ["nekotui-0123456789abcdef", "general", "general-alt2", "."] {
            check_strategy_name(good).expect("must accept");
        }
    }

    #[test]
    fn the_strategy_install_step_targets_the_daemons_directory_and_not_upstreams() {
        let root = scratch("strategy-step");
        let p = paths(&root);
        let staged = root.join("active-strategy.toml");
        touch(&staged);

        let step = strategy_install_step(&staged, &p).expect("step");
        assert_eq!(step.program, PathBuf::from("/usr/bin/install"));
        assert!(step.required);
        // `install -o root -g wheel -m 0644 <staged> <destination>`.
        assert_eq!(step.args[0], "-o");
        assert_eq!(step.args[1], "root");
        assert_eq!(step.args[2], "-g");
        assert_eq!(step.args[3], "wheel");
        assert_eq!(step.args[4], "-m");
        assert_eq!(step.args[5], "0644");
        assert_eq!(step.args[6], staged.display().to_string());
        assert_eq!(
            step.args[7],
            p.data_dir
                .join(format!("strategies/{STRATEGY_NAME}.toml"))
                .display()
                .to_string()
        );
        assert!(!step.args.iter().any(|arg| arg.contains("zapret-mac")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_strategy_install_step_refuses_a_document_that_is_not_there() {
        // Checked before the authorization, because the alternative is a password prompt followed by
        // `install: No such file or directory`.
        let root = scratch("strategy-missing");
        let p = paths(&root);
        let error = strategy_install_step(&root.join("nope.toml"), &p).expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        let error = strategy_install_step(Path::new("relative.toml"), &p).expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_rendered_plists_are_what_plutil_accepts() {
        // The gate upstream applies before writing its own plist, applied to ours. Skipped when the
        // tool is absent rather than failing, because `plutil` is part of macOS.
        let Some(plutil) = plutil_path() else {
            return;
        };
        let root = scratch("plutil");
        let p = paths(&root);
        let program = Path::new("/usr/local/libexec/nekotui-zapretd");
        for (name, xml) in [
            ("daemon", daemon_plist_xml(program, &p).expect("daemon")),
            ("guard", guard_plist_xml(program, &p).expect("guard")),
        ] {
            let file = root.join(format!("{name}.plist"));
            std::fs::write(&file, &xml).expect("write");
            let output = std::process::Command::new(&plutil)
                .args(["-lint", &file.display().to_string()])
                .output()
                .expect("run plutil");
            assert!(
                output.status.success(),
                "plutil rejected the {name} plist: {}\n{xml}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
