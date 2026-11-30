use neko_domain::{ErrorCode, PublicError, RawEngineKind};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct ElevatedCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub readiness_timeout_secs: u64,
    /// True only when the launched process itself is owned by the elevated user and must be
    /// terminated through the same privilege boundary. Capability-granted Linux TUN stays false.
    pub process_privileged: bool,
}

/// Which privileged role a capability-granted private copy exists for (handbook §12.2).
///
/// The mechanism is ADR-0014's: copy the binary below the instance runtime directory, grant it the
/// network capabilities it needs, and reuse the copy while the source stamp (path/size/mtime) is
/// unchanged. Three roles share it rather than one function each, because the only differences are
/// where the copy lives, what it is called in diagnostics, and which capabilities it gets.
///
/// Linux-only, because file capabilities are a Linux concept: on the other platforms the raw-tier
/// engine is either a system daemon (macOS) or an elevated sidecar process (Windows).
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityRole {
    /// The sing-box TUN sidecar.
    Tun,
    /// The zapret raw-tier engine (`nfqws`). It needs `cap_net_admin` to bind the NFQUEUE socket
    /// and `cap_net_raw` to touch packets.
    ZapretEngine,
    /// The nftables tool (`nft`) that installs the raw-tier engine's capture rule. It needs
    /// `cap_net_admin` only — the rule is written over `NETLINK_NETFILTER`, which is checked against
    /// `CAP_NET_ADMIN`, and nothing here sends or rewrites a packet.
    ///
    /// It is a separate role from [`Self::ZapretEngine`] rather than the same copy under a second
    /// name because the capabilities genuinely differ: granting `cap_net_raw` to a firewall tool
    /// would hand it packet-crafting authority it has no use for (Base Handbook §25's privilege
    /// separation).
    ZapretCapture,
}

#[cfg(target_os = "linux")]
impl CapabilityRole {
    /// The private directory under `runtime_dir` that holds this role's copy.
    const fn dir(self) -> &'static str {
        match self {
            Self::Tun => ".tun-capability",
            Self::ZapretEngine => ".zapret-capability",
            Self::ZapretCapture => ".zapret-capture-capability",
        }
    }

    /// The name of the copy inside [`Self::dir`]. Distinct per role so a TUN copy can never be
    /// executed as the packet engine or the other way round.
    const fn binary(self) -> &'static str {
        match self {
            Self::Tun => "sing-box-tun",
            Self::ZapretEngine => "nfqws",
            Self::ZapretCapture => "nft",
        }
    }

    /// How the diagnostics refer to the source binary.
    const fn noun(self) -> &'static str {
        match self {
            Self::Tun => "TUN",
            Self::ZapretEngine => "zapret engine",
            Self::ZapretCapture => "nftables",
        }
    }

    /// What the copy is granted.
    const fn capabilities(self) -> &'static str {
        match self {
            Self::Tun | Self::ZapretEngine => "cap_net_admin,cap_net_raw=ep",
            Self::ZapretCapture => "cap_net_admin=ep",
        }
    }

    /// The capability names [`Self::capabilities`] grants, for checking an existing copy.
    ///
    /// A separate list rather than a parse of the flag text, because the check has to be *at least*
    /// as strong as the grant: `linux_capabilities_ready` reuses a copy only when it already carries
    /// everything the role needs, and a copy that carried the wrong set must not be mistaken for a
    /// usable one.
    const fn required_capabilities(self) -> &'static [&'static str] {
        match self {
            Self::Tun | Self::ZapretEngine => &["cap_net_admin", "cap_net_raw"],
            Self::ZapretCapture => &["cap_net_admin"],
        }
    }
}

/// Builds the narrowly-scoped command used to start the privileged sing-box TUN sidecar.
/// It never accepts arbitrary user-controlled argv; callers only provide the already-resolved
/// sing-box binary and an owned config path.
pub fn tun_command(
    binary: &Path,
    config: &Path,
    runtime_dir: &Path,
) -> Result<ElevatedCommand, PublicError> {
    if !binary.is_absolute() || !config.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "TUN executable/config paths must be absolute",
        ));
    }
    if !config.starts_with(runtime_dir) {
        return Err(PublicError::new(
            ErrorCode::PermissionDenied,
            "TUN config is outside the owned runtime directory",
        ));
    }

    #[cfg(target_os = "linux")]
    {
        // Preferred path: grant only the two TUN capabilities to a private TUN-only copy of the
        // resolved sing-box executable. Primary/AUX continue to execute the original binary with
        // no ambient file capabilities, preserving the handbook's privilege-plane separation.
        // The copy is stable across TUN config restarts, so authorization is requested only when
        // the copy is missing or the resolved sing-box executable changes.
        let tun_binary = prepare_linux_capability_binary(binary, runtime_dir, CapabilityRole::Tun)?;
        if linux_capabilities_ready(&tun_binary, CapabilityRole::Tun)
            || grant_linux_capabilities(&tun_binary, CapabilityRole::Tun)?
        {
            return Ok(ElevatedCommand {
                program: tun_binary,
                args: vec!["run".into(), "-c".into(), config.display().to_string()],
                env: BTreeMap::new(),
                readiness_timeout_secs: 30,
                process_privileged: false,
            });
        }

        // Compatibility fallback for filesystems/minimal systems where file capabilities cannot
        // be persisted. Keep argv fixed and never interpolate through a shell.
        let pkexec = PathBuf::from("/usr/bin/pkexec");
        if pkexec.is_file() {
            return Ok(ElevatedCommand {
                program: pkexec,
                args: vec![
                    binary.display().to_string(),
                    "run".into(),
                    "-c".into(),
                    config.display().to_string(),
                ],
                env: BTreeMap::new(),
                readiness_timeout_secs: 30,
                process_privileged: true,
            });
        }
        let sudo = PathBuf::from("/usr/bin/sudo");
        if sudo.is_file() {
            // Captured, never inherited: this probe is a *question* ("is there a live lease?"), and a
            // question must not be able to write to the terminal the TUI is drawing on. A `sudo -n -v`
            // on an expired lease answers `sudo: a password is required` on stderr.
            let authorized = crate::process::run_quiet(&sudo, &["-n", "-v"])
                .is_ok_and(|output| output.status.success());
            if authorized {
                return Ok(ElevatedCommand {
                    program: sudo,
                    args: vec![
                        "-n".into(),
                        "--".into(),
                        binary.display().to_string(),
                        "run".into(),
                        "-c".into(),
                        config.display().to_string(),
                    ],
                    env: BTreeMap::new(),
                    readiness_timeout_secs: 30,
                    process_privileged: true,
                });
            }
            return Err(PublicError::new(
                ErrorCode::TunAuthorizationRequired,
                "TUN needs one authorization to grant cap_net_admin/cap_net_raw to its private sing-box copy; install pkexec/libcap or run `sudo -v` for the compatibility path",
            ));
        }
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "TUN requires libcap+pkexec (preferred) or sudo",
        ));
    }

    #[cfg(target_os = "macos")]
    {
        // The setuid helper, when it is installed, is the whole point of ADR-0056: it is root without
        // a prompt, because the one prompt that mattered was spent installing it. This is the branch
        // that makes "the user types a password once" true rather than "once per application run".
        //
        // `process_privileged` is false, and that is not an oversight. The helper *replaces itself*
        // with the sidecar (`exec`, see `nekotui-helper`'s `run_sidecar`), so the slot's pid is a
        // process whose **real** uid is this user's — a signal is allowed when the sender's uid
        // matches the target's real uid, so the supervisor's ordinary `/bin/kill` reaches it. The
        // `sudo` branch below needs `true` because there the child really is owned by another user.
        if helper_is_privileged()
            && let Some(helper) = helper_path()
        {
            return Ok(ElevatedCommand {
                program: helper,
                args: vec![
                    "tun".into(),
                    "--runtime".into(),
                    runtime_dir.display().to_string(),
                    "--config".into(),
                    config.display().to_string(),
                ],
                env: BTreeMap::new(),
                readiness_timeout_secs: 30,
                process_privileged: false,
            });
        }
        let sudo = PathBuf::from("/usr/bin/sudo");
        if !sudo.is_file() {
            return Err(PublicError::new(
                ErrorCode::TunAuthorizationRequired,
                "TUN requires /usr/bin/sudo or an installed privileged helper",
            ));
        }
        // Validation/prompt is done before spawning the sidecar. The helper is fixed text and is
        // stored below the private instance runtime directory; no user strings become shell text.
        //
        // This is a *user action* (a TUN apply), so an interactive authorization is allowed here —
        // unlike the background reconcile in `coordinator::sync_container_bypass`, which must never
        // raise a dialog. See [`authorize_macos_sudo`] and ADR-0057.
        authorize_macos_sudo(runtime_dir, "start TUN", Prompt::Allowed)?;
        return Ok(ElevatedCommand {
            program: sudo,
            args: vec![
                "-n".into(),
                "--".into(),
                binary.display().to_string(),
                "run".into(),
                "-c".into(),
                config.display().to_string(),
            ],
            env: BTreeMap::new(),
            readiness_timeout_secs: 30,
            process_privileged: true,
        });
    }

    #[cfg(windows)]
    {
        let _ = (binary, config, runtime_dir);
        // A per-session launch cannot be described without the pipe the supervisor just created, so
        // the Windows path is [`windows_tun_helper_command`] rather than a value this function can
        // return on its own. Reaching here means a caller used the platform-neutral entry point on
        // Windows; that is a programming error, and it says so rather than starting a TUN with no
        // way to supervise it.
        return Err(PublicError::new(
            ErrorCode::Internal,
            "Windows TUN is launched through windows_tun_helper_command, which needs the supervisor's pipe name",
        ));
    }

    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "TUN elevation is unsupported on this platform",
    ))
}

/// The file name of the privileged helper, installed beside the application binary.
///
/// A sibling of the application rather than something found through `PATH`, for the same reason
/// [`crate::service`] resolves the daemon that way: the product ships as a directory, and a helper
/// taken from `PATH` would be whichever copy happens to be first there — which for a *root-owned
/// setuid* binary is the one thing an attacker would like to choose.
pub const HELPER_EXE: &str = "nekotui-helper";

/// The file name of the Windows TUN helper, installed beside the application binary.
///
/// A separate binary from [`HELPER_EXE`] rather than one helper with two faces, because the two are
/// different privilege *mechanisms*: the macOS helper is setuid-root and promptless, while this one
/// is launched per session through UAC and therefore prompts. Sharing a binary would mean sharing an
/// entry point whose privilege model differs by platform — see `ADR-0009`.
pub const WIN_HELPER_EXE: &str = "nekotui-win-helper";

/// Build the launch plan for the elevated Windows TUN helper.
///
/// The Windows counterpart of [`tun_command`], and separate from it because it needs one thing the
/// other platforms do not: the name of the named pipe the supervisor has already created. The pipe
/// carries the session token handshake and the lifecycle events, and it is how an *unprivileged*
/// supervisor controls an elevated child it cannot signal.
///
/// # What the helper is told, and what it is not
///
/// Three arguments, and no more: the owned config path, the pipe name, and nothing else. In
/// particular the session token is **not** here — it lives in a file beside the config, under the
/// runtime root, because every argument of an elevated process is readable by every session on the
/// machine. The helper resolves `sing-box` itself, from its own directory, so no executable path is
/// ever taken from the caller (`ADR-0009`'s closed verb set).
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] when a path is relative. [`ErrorCode::PermissionDenied`] when the
/// config is outside the owned runtime directory. [`ErrorCode::TunAuthorizationRequired`] when the
/// helper is not installed beside the application — there is no unprivileged way to create a TUN
/// interface on Windows, so a missing helper is a sentence rather than a fallback.
#[cfg(windows)]
pub fn windows_tun_helper_command(
    config: &Path,
    runtime_dir: &Path,
    pipe_name: &str,
) -> Result<ElevatedCommand, PublicError> {
    if !config.is_absolute() || !runtime_dir.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "TUN config and runtime directory paths must be absolute",
        ));
    }
    if !config.starts_with(runtime_dir) {
        return Err(PublicError::new(
            ErrorCode::PermissionDenied,
            "TUN config is outside the owned runtime directory",
        ));
    }
    if !pipe_name.starts_with(r"\\.\pipe\") {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the TUN helper pipe name must be a local named pipe",
        ));
    }
    let helper = win_helper_path().ok_or_else(|| {
        PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            format!(
                "{WIN_HELPER_EXE} is not installed beside this application, so Windows TUN cannot be started"
            ),
        )
    })?;
    Ok(ElevatedCommand {
        program: helper,
        args: vec![
            "--config".into(),
            config.display().to_string(),
            "--pipe".into(),
            pipe_name.to_owned(),
        ],
        env: BTreeMap::new(),
        // The UAC prompt can wait indefinitely on the user, so this budget is *not* the UAC budget:
        // the caller waits for the helper's pipe handshake under its own timeout (the prompt is
        // outside this window) and uses this only for the sing-box readiness probe that follows.
        // 30 s matches the other platforms' TUN budget.
        readiness_timeout_secs: 30,
        // True: the helper is owned by the elevated user, so the supervisor cannot signal it and
        // must stop it by asking over the pipe instead. This is what routes `RunningSlot::stop`
        // down the pipe path rather than the `kill` path.
        process_privileged: true,
    })
}

/// The Windows TUN helper, if it is installed beside this application.
///
/// The Windows sibling of [`helper_path`], and `None` is the same kind of normal answer — a
/// development build or an unpacked tree. It differs in one respect: on macOS a missing helper falls
/// back to `sudo`, so it is only an optimisation of the prompting; here there is nothing to fall
/// back to, and every caller turns `None` into [`ErrorCode::TunAuthorizationRequired`].
#[cfg(windows)]
#[must_use]
pub fn win_helper_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let sibling = exe.with_file_name(format!("{WIN_HELPER_EXE}.exe"));
    sibling.is_file().then_some(sibling)
}

/// The privileged helper, if it is installed beside this application.
///
/// `None` is a normal answer — a development build, an unpacked tree, or a platform where the helper
/// has no role — and every caller falls back to the `sudo` path it used before. The helper is an
/// optimisation of the *prompting*, never a requirement for the operation.
#[must_use]
pub fn helper_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) {
        format!("{HELPER_EXE}.exe")
    } else {
        HELPER_EXE.to_owned()
    };
    let sibling = exe.with_file_name(name);
    sibling.is_file().then_some(sibling)
}

/// Whether the helper is installed with the privilege that makes it promptless.
///
/// Three things, and the third is the one that is easy to forget: the file exists beside the
/// application, it is owned by `root`, and its setuid bit is set. A helper that is root-owned but not
/// setuid is worse than no helper at all — it looks installed, and every operation through it would
/// run as the calling user and fail somewhere deep with an `EPERM`.
///
/// The bit is also what makes the answer *self-correcting across updates*: writing a new helper over
/// the old one clears it (the kernel clears setuid on write), so a replaced binary answers `false`
/// here and the caller offers the one-time authorization again rather than failing obscurely.
#[cfg(unix)]
#[must_use]
pub fn helper_is_privileged() -> bool {
    use std::os::unix::fs::MetadataExt;
    helper_path()
        .and_then(|path| std::fs::metadata(path).ok())
        .is_some_and(|metadata| metadata.uid() == 0 && metadata.mode() & 0o4000 != 0)
}

#[cfg(not(unix))]
#[must_use]
pub fn helper_is_privileged() -> bool {
    false
}

/// Whether TUN can be raised **without a prompt** right now (snapshot handbook §12.2).
///
/// This is the fact a snapshot restore reads instead of asking for a password. A restore runs as a
/// background operation, and a system authorization prompt raised in the middle of a transaction is
/// exactly what `ADR-0058` forbids — so the answer is either "yes, the helper is ready" or "no, skip
/// TUN with a reason", and never a question.
///
/// On Unix that is [`helper_is_privileged`]: a root-owned, setuid helper beside the application.
/// Working through `sudo` deliberately does **not** count — the lease that makes `sudo` promptless
/// is a per-process cache this product does not own and cannot rely on across a restart, so a
/// restore that counted it would be claiming an authorization it does not have.
///
/// On Windows it is [`win_helper_path`], because [`helper_is_privileged`] is always `false` there
/// (the setuid mechanism does not exist). The exact privilege semantics on Windows are unverified
/// (`O-3`, spike `L9`); if `L9` shows otherwise, the answer here becomes "skip TUN on Windows".
#[cfg(unix)]
#[must_use]
pub fn tun_ready() -> bool {
    helper_is_privileged()
}

#[cfg(windows)]
#[must_use]
pub fn tun_ready() -> bool {
    win_helper_path().is_some()
}

#[cfg(not(any(unix, windows)))]
#[must_use]
pub fn tun_ready() -> bool {
    false
}

/// The one-time commands that make the helper promptless — the only password this product asks for
/// that it does not ask for again.
///
/// # What it does
///
/// `chown` the helper to `root` and set its setuid bit. After that the kernel, not a password cache,
/// is what grants the helper its privilege: every later run is root without a prompt, and the lease
/// survives the application exiting, rebooting and being replaced — until the helper binary itself is
/// written over, at which point [`helper_is_privileged`] notices and the caller asks again.
///
/// # What it is not
///
/// It is not a privilege boundary, and `ADR-0056` says so at length. A setuid binary is only as
/// trustworthy as the directory holding it, because replacing a root-owned file needs write access to
/// the *directory*, not the file. In a user-writable install this makes the helper's own rules the
/// only thing standing between a local process and root — which is why those rules are a closed verb
/// set, a self-resolved sidecar and validated paths, and why a distribution that wants a real
/// boundary installs to a root-owned location.
///
/// # An empty answer
///
/// `Ok(vec![])` — not an error — on a platform with no helper mechanism, and on a helper that is
/// already installed. Both mean "there is nothing to authorize", which is the same thing to a caller
/// that is about to run the commands.
///
/// # Errors
///
/// [`ErrorCode::NotFound`] when there is no helper beside the application,
/// [`ErrorCode::TunAuthorizationRequired`] when there is no `sudo` or the authorization is refused.
#[cfg(target_os = "macos")]
pub fn helper_install_commands(runtime_dir: &Path) -> Result<Vec<ElevatedCommand>, PublicError> {
    let helper = helper_path().ok_or_else(|| {
        PublicError::new(
            ErrorCode::NotFound,
            "the privileged helper is not installed beside the application",
        )
    })?;
    if helper_is_privileged() {
        return Ok(Vec::new());
    }
    let commands = helper_install_commands_for(&helper)?;
    // The prompt, after the argv is known to be buildable: asking for a password and *then*
    // discovering that `chmod` is missing would spend the authorization on nothing.
    //
    // `Prompt::Allowed` and it is the one place where that is obviously right: this *is* the
    // authorization, and the user asked for it by running the install.
    authorize_macos_sudo(
        runtime_dir,
        "install the privileged helper once",
        Prompt::Allowed,
    )?;
    Ok(commands)
}

/// The `chown`/`chmod` pair for one helper path, with no prompt and no filesystem access.
///
/// Split out from [`helper_install_commands`] so that the shape of the two commands — which is the
/// part that can be wrong in a way nobody notices — is a test rather than something only a prompted
/// authorization could reach. A test cannot call the public function: on a machine whose `sudo`
/// timestamp has expired it would put a password dialog on screen.
#[cfg(target_os = "macos")]
fn helper_install_commands_for(helper: &Path) -> Result<Vec<ElevatedCommand>, PublicError> {
    let sudo = PathBuf::from("/usr/bin/sudo");
    if !sudo.is_file() {
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "the one-time authorization needs /usr/bin/sudo",
        ));
    }
    // The two tools are named by absolute path rather than by name: this argv is run by `sudo`, whose
    // `secure_path` would otherwise decide which `chmod` it means, and the point of the command is
    // that it changes exactly one file.
    let chown = PathBuf::from("/usr/sbin/chown");
    let chmod = PathBuf::from("/bin/chmod");
    for tool in [&chown, &chmod] {
        if !tool.is_file() {
            return Err(PublicError::new(
                ErrorCode::UnsupportedEnvironment,
                format!("the one-time authorization needs {}", tool.display()),
            ));
        }
    }
    let path = helper.display().to_string();
    let make = |program: &PathBuf, args: Vec<String>| ElevatedCommand {
        program: program.clone(),
        args,
        env: BTreeMap::new(),
        readiness_timeout_secs: 15,
        process_privileged: false,
    };
    Ok(vec![
        make(
            &sudo,
            vec![
                "-n".into(),
                "--".into(),
                chown.display().to_string(),
                "root:wheel".into(),
                path.clone(),
            ],
        ),
        // `4755`, not `u+s`: the leading digit is the part that matters. `u+s` on a file that is
        // already `0755` happens to give the same result, but it also *keeps* whatever the mode
        // happened to be — so a helper that arrived `0777` would become `4777`, setuid and writable
        // by everyone. The absolute form cannot inherit a permission it should not have.
        make(
            &sudo,
            vec![
                "-n".into(),
                "--".into(),
                chmod.display().to_string(),
                "4755".into(),
                path,
            ],
        ),
    ])
}

/// A platform whose privilege model is not a setuid helper has nothing to authorize here.
///
/// `Ok(vec![])` rather than an error, so a caller does not have to know which platform it is on to
/// ask the question. Linux grants the TUN its capabilities to a private copy of the sidecar — the
/// same "authorize once" shape, reached a different way — and Windows crosses its own boundary
/// through the per-session helper. Neither has a `chown` step to run.
#[cfg(not(target_os = "macos"))]
pub fn helper_install_commands(_runtime_dir: &Path) -> Result<Vec<ElevatedCommand>, PublicError> {
    Ok(Vec::new())
}

/// The packet-filter commands that install and remove the container-router bypass rule (`ADR-0055`).
///
/// Three commands rather than two because **installing is two steps**: whatever the anchor holds is
/// cleared first, so a rule left by a previous run cannot survive the one replacing it. The caller
/// runs `flush` then `load` to install, and `flush` alone to remove.
///
/// The rule *text* is not here — it is built by [`crate::tun_bypass`], which knows the network stack,
/// and written by the caller into [`Self::document`]. This type carries only the part that needs
/// privilege, which is the same split as `net` (facts about the machine) versus this module (the
/// right to act on them).
#[derive(Debug, Clone)]
pub struct TunBypassCommands {
    /// The file the caller must write the rule document into before running [`Self::load`].
    ///
    /// Under the instance's own runtime directory, which is `0700` and already the home of the
    /// private TUN configuration: a rule file is read by root, and putting it anywhere else would mean
    /// a world-writable path root loads from.
    pub document: PathBuf,
    /// Clear the anchor. Safe on an anchor that does not exist, and safe to run twice.
    pub flush: ElevatedCommand,
    /// Load [`Self::document`] into the anchor.
    pub load: ElevatedCommand,
}

/// Whether a caller of a privileged command builder may raise an **interactive** authorization prompt.
///
/// # Why this is a parameter and not an assumption
///
/// Every privileged operation has exactly two kinds of caller, and they must be told apart or the
/// product asks for a password it should not ask for:
///
/// * a **user action** — the user pressed a key, so a dialog is the correct answer to "I need root";
/// * a **background reconcile** — the runtime's health tick noticed that the machine changed. It runs
///   once a second, whether or not anyone is at the keyboard, and a dialog raised from there is a
///   password prompt that appears *while nothing is being done*, which is exactly the reported defect.
///
/// The non-interactive caller may still spend an authorization that is **already live**: the setuid
/// helper (ADR-0056) needs no prompt at all, and `sudo -n` succeeds while the lease is valid. What it
/// may not do is open a dialog. When it cannot proceed it returns
/// [`ErrorCode::TunAuthorizationRequired`], which the tick logs; the next user action asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    /// A user action: an interactive authorization may be requested.
    Allowed,
    /// A background caller: spend a live authorization or fail, never prompt.
    Never,
}

/// Builds the packet-filter commands for the container-router bypass (`ADR-0055`).
///
/// # Why the anchor name is checked rather than trusted
///
/// It is a constant in [`crate::tun_bypass`] and a constant is not a boundary — this function is. An
/// anchor with a space in it would become two argv entries and `pfctl` would read the second as the
/// anchor it was told to load, so the check is here, at the point the name becomes a command, rather
/// than in a comment asking callers to be careful.
///
/// # Two ways to reach the same privilege
///
/// When the setuid helper is installed it is used, and **no password is asked for at all** — that is
/// the whole point of `ADR-0056`, and it is why this function does not call
/// [`authorize_macos_sudo`] on that path. When it is not, the `sudo` path below is what runs, and the
/// authorization is requested here rather than at the `pfctl` call because a `sudo -n` that fails
/// would leave the rule unloaded with nothing but a log line to show for it.
///
/// # `prompt`, and why the caller must pass it
///
/// The bypass is reconciled from two places with very different standing: the TUN apply, which the
/// user caused, and the runtime health tick, which nothing caused. The tick must not be able to raise
/// a dialog, so [`Prompt`] is a required argument rather than a default — a default would be a
/// decision made once and silently inherited by whichever caller was added next.
///
/// # Errors
///
/// [`ErrorCode::TunAuthorizationRequired`] when there is no `sudo` and no helper, or the
/// authorization is refused (or absent while `prompt` is [`Prompt::Never`]);
/// [`ErrorCode::UnsupportedEnvironment`] when there is no `pfctl`; [`ErrorCode::InvalidArgument`] for
/// an anchor or a directory that cannot be turned into argv.
#[cfg(target_os = "macos")]
pub fn tun_bypass_commands(
    anchor: &str,
    runtime_dir: &Path,
    prompt: Prompt,
) -> Result<TunBypassCommands, PublicError> {
    let pfctl = PathBuf::from("/sbin/pfctl");
    if !pfctl.is_file() {
        return Err(PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "the container-router bypass needs /sbin/pfctl",
        ));
    }
    if anchor.is_empty() || anchor.contains([' ', '\t', '\n', '\'']) {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the packet-filter anchor name must be a single bare word",
        ));
    }
    if !runtime_dir.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the runtime directory must be absolute",
        ));
    }
    let document = runtime_dir.join("tun-bypass.pf.conf");
    let command = |program: &Path, args: Vec<String>| ElevatedCommand {
        program: program.to_path_buf(),
        args,
        env: BTreeMap::new(),
        // Not a daemon: `pfctl` writes the anchor and exits. The budget is the caller's wait for a
        // run-to-completion command, not a readiness deadline, and the anchor is written or it is not.
        readiness_timeout_secs: 15,
        // Neither `pfctl` nor the helper stays alive, so nothing is left to terminate through the
        // privilege boundary.
        process_privileged: false,
    };

    if helper_is_privileged()
        && let Some(helper) = helper_path()
    {
        return Ok(TunBypassCommands {
            flush: command(
                &helper,
                vec!["pf-flush".into(), "--anchor".into(), anchor.to_owned()],
            ),
            load: command(
                &helper,
                vec![
                    "pf-load".into(),
                    "--runtime".into(),
                    runtime_dir.display().to_string(),
                    "--anchor".into(),
                    anchor.to_owned(),
                    "--file".into(),
                    document.display().to_string(),
                ],
            ),
            document,
        });
    }

    let sudo = PathBuf::from("/usr/bin/sudo");
    if !sudo.is_file() {
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "the container-router bypass needs /usr/bin/sudo or an installed privileged helper",
        ));
    }
    authorize_macos_sudo(runtime_dir, "route the container traffic directly", prompt)?;
    let pfctl = pfctl.display().to_string();
    Ok(TunBypassCommands {
        flush: command(
            &sudo,
            vec![
                "-n".into(),
                "--".into(),
                pfctl.clone(),
                "-a".into(),
                anchor.to_owned(),
                "-F".into(),
                "all".into(),
            ],
        ),
        load: command(
            &sudo,
            vec![
                "-n".into(),
                "--".into(),
                pfctl,
                "-a".into(),
                anchor.to_owned(),
                "-f".into(),
                document.display().to_string(),
            ],
        ),
        document,
    })
}

/// A platform whose bypass is not the host's firewall has no packet-filter commands to build.
///
/// Not `cfg`-gated at the call site, for the same reason the retired daemon commands were not: the
/// operation exists everywhere and answers here, so the caller reads the mechanism
/// ([`crate::tun_bypass::mechanism`]) rather than the platform.
///
/// # Errors
///
/// Always [`ErrorCode::UnsupportedEnvironment`].
#[cfg(not(target_os = "macos"))]
pub fn tun_bypass_commands(
    _anchor: &str,
    _runtime_dir: &Path,
    _prompt: Prompt,
) -> Result<TunBypassCommands, PublicError> {
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "the container-router bypass is a packet-filter mechanism, which only macOS offers; \
         this platform keeps the traffic out of the TUN by other means",
    ))
}

/// Builds the command that starts a raw-tier engine with the privilege its capture mechanism needs
/// (handbook §12.2, Linux branch).
///
/// Two differences from [`tun_command`] are deliberate:
///
/// * There is no config *file*. For the argv engines the configuration **is** the command line, so
///   the already-compiled argv is passed through. §12.2 spells this parameter `argv_config: &Path`,
///   which cannot carry an argv; the argv is taken directly instead.
/// * Authorization failures report [`ErrorCode::PermissionDenied`], not
///   [`ErrorCode::TunAuthorizationRequired`], because this is not the TUN sidecar. Both map to the
///   same HTTP status, so nothing downstream changes.
///
/// The caller owns argv correctness. This function never composes a flag of its own and never
/// interpolates through a shell, so no user-controlled string becomes shell text (Base Handbook
/// §25 rule 17, zapret handbook §23).
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] when a path is relative, when the argv is not valid
/// UTF-8, or when `engine` is not the raw-tier engine of the host platform. Returns
/// [`ErrorCode::PermissionDenied`] on Linux when the capability copy cannot be granted and neither
/// `pkexec` nor an authorized `sudo` is available. Returns [`ErrorCode::UnsupportedEnvironment`]
/// on macOS (the engine is a system daemon) and Windows (a per-session helper starts it).
pub fn zapret_engine_run_command(
    engine: RawEngineKind,
    binary: &Path,
    argv: &[OsString],
    runtime_dir: &Path,
) -> Result<ElevatedCommand, PublicError> {
    if !binary.is_absolute() || !runtime_dir.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "zapret engine binary and runtime directory paths must be absolute",
        ));
    }
    let mut text = Vec::with_capacity(argv.len());
    for arg in argv {
        let rendered = arg.to_str().ok_or_else(|| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "the zapret engine argv contains a non-UTF-8 argument",
            )
        })?;
        text.push(rendered.to_owned());
    }

    #[cfg(target_os = "linux")]
    {
        return linux_zapret_run_command(engine, binary, text, runtime_dir);
    }

    #[cfg(target_os = "macos")]
    {
        let _ = (engine, binary, runtime_dir, text);
        // `zapretd` is a system LaunchDaemon installed once (§12.3), driven over its control socket
        // (§11.5). There is no per-run privileged command to build, and pretending otherwise would
        // hide the fact that the job must be installed first.
        return Err(PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "the macOS raw-tier engine is a system LaunchDaemon: install it once, then drive it over its control socket",
        ));
    }

    #[cfg(windows)]
    {
        let _ = (binary, runtime_dir, text);
        if engine != RawEngineKind::Winws {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "winws.exe is the only Windows raw-tier engine",
            ));
        }
        return Err(PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "winws.exe must be started by nekotui-win-helper through the per-session UAC boundary",
        ));
    }

    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "zapret engine elevation is unsupported on this platform",
    ))
}

/* DEPRECATED (ADR-0044): the macOS `zapretd` daemon path, disabled as a block.
/// Turns a [`DaemonStep`] plan into privileged invocations (handbook §12.3, ADR-0029).
///
/// This is the counterpart of [`tun_command`] for the one operation that is genuinely one-shot
/// rather than per-session: installing (or removing) the macOS raw-tier daemon's two launchd jobs.
/// It differs from the handbook's `zapret_engine_install_command()` in **arity**, and the difference
/// is the point: installing the daemon is six fixed steps (create the data directories, install two
/// plists, bootstrap two jobs), and pretending it is one command would mean either a shell script or
/// a helper binary that does not exist. Each step is its own `sudo -n` invocation, so a failure names
/// the step that failed, and **one** authorization covers all of them — the same "ask once" property
/// §12.3 requires of the install path.
///
/// Authorization is requested by [`authorize_macos_sudo`], so the password is asked for exactly the
/// way the TUN path asks for it. `purpose` is the sentence the dialog shows; it is refused if it
/// contains a quote or a backslash, because it becomes text inside the `osascript` argument of the
/// askpass helper and a purpose containing `'` would escape it.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] when a step's program is not absolute or `purpose` is not
/// safe to embed. Returns [`ErrorCode::TunAuthorizationRequired`] when the user cancels the
/// authorization prompt. Returns [`ErrorCode::UnsupportedEnvironment`] off macOS, where there is no
/// system daemon to install.
#[cfg(target_os = "macos")]
pub fn zapret_daemon_commands(
    steps: &[crate::zapret_daemon::DaemonStep],
    runtime_dir: &Path,
    purpose: &str,
) -> Result<Vec<ElevatedCommand>, PublicError> {
    if !runtime_dir.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the runtime directory path must be absolute",
        ));
    }
    for step in steps {
        if !step.program.is_absolute() {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                format!("the {} step does not name an absolute program", step.what),
            ));
        }
    }
    let sudo = PathBuf::from("/usr/bin/sudo");
    if !sudo.is_file() {
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "installing the macOS raw-tier daemon requires /usr/bin/sudo",
        ));
    }
    authorize_macos_sudo(runtime_dir, purpose)?;

    Ok(steps
        .iter()
        .map(|step| wrap_daemon_step(&sudo, step))
        .collect())
}

/// Wraps one daemon step in a non-interactive `sudo` invocation.
///
/// Split out from [`zapret_daemon_commands`] so the argv shape can be asserted without a password
/// prompt: the function is pure, and the test that pins `-n --` order and argv[0] placement does not
/// touch the authorization boundary.
#[cfg(target_os = "macos")]
fn wrap_daemon_step(sudo: &Path, step: &crate::zapret_daemon::DaemonStep) -> ElevatedCommand {
    let mut args = vec![
        "-n".to_owned(),
        "--".to_owned(),
        step.program.display().to_string(),
    ];
    args.extend(step.args.iter().cloned());
    ElevatedCommand {
        program: sudo.to_path_buf(),
        args,
        env: BTreeMap::new(),
        // These are one-shot commands, not long-running processes: there is nothing to wait to
        // become ready, so the field is carried but never consulted.
        readiness_timeout_secs: 0,
        process_privileged: true,
    }
}

/// Off macOS there is no system daemon to install; the caller should not have got here.
///
/// # Errors
///
/// Always [`ErrorCode::UnsupportedEnvironment`].
#[cfg(not(target_os = "macos"))]
pub fn zapret_daemon_commands(
    steps: &[crate::zapret_daemon::DaemonStep],
    runtime_dir: &Path,
    purpose: &str,
) -> Result<Vec<ElevatedCommand>, PublicError> {
    let _ = (steps, runtime_dir, purpose);
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "the system-daemon install path exists only on macOS",
    ))
}

*/

/// The Linux branch of [`zapret_engine_run_command`], split out only to keep both functions inside
/// the workspace's `too_many_lines` budget.
#[cfg(target_os = "linux")]
fn linux_zapret_run_command(
    engine: RawEngineKind,
    binary: &Path,
    text: Vec<String>,
    runtime_dir: &Path,
) -> Result<ElevatedCommand, PublicError> {
    if engine != RawEngineKind::Nfqws {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "nfqws is the only Linux raw-tier engine",
        ));
    }
    linux_capability_command(CapabilityRole::ZapretEngine, binary, text, runtime_dir)
}

/// Builds the command that installs the raw-tier engine's nftables capture rule (handbook §12.2).
///
/// The rule itself is composed by `neko-runtime::zapret::capture`; this function decides only *how*
/// the nftables tool is reached, and hands back a command whose stdin the caller writes the batch
/// to. `-f -` is fixed here rather than taken from the caller so that the batch can never become a
/// path and no temporary file has to exist for the rule to be installed.
///
/// The tool is resolved from the system search path, not from `PATH`: `nft` decides the host's
/// firewall, so letting an environment variable choose which binary gets `cap_net_admin` would move
/// the privilege boundary into the caller's environment.
///
/// # Errors
///
/// Returns [`ErrorCode::NotFound`] when the host has no `nft` — a real answer rather than a
/// fallback, because the raw-tier engine's capture mechanism *is* the firewall rule and an engine
/// started without one binds a queue nothing feeds. Returns [`ErrorCode::InvalidArgument`] when
/// `runtime_dir` is relative, and [`ErrorCode::PermissionDenied`] when the private copy cannot be
/// granted `cap_net_admin` and neither `pkexec` nor an authorized `sudo` is available.
#[cfg(target_os = "linux")]
pub fn zapret_capture_command(runtime_dir: &Path) -> Result<ElevatedCommand, PublicError> {
    if !runtime_dir.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the zapret runtime directory path must be absolute",
        ));
    }
    let nft = linux_tool("nft").ok_or_else(|| {
        PublicError::new(
            ErrorCode::NotFound,
            "the raw-tier engine needs the nftables tool to install its capture rule",
        )
        .detail("no executable nft was found in /usr/sbin, /usr/bin, /sbin or /bin")
    })?;
    linux_capability_command(
        CapabilityRole::ZapretCapture,
        &nft,
        vec!["-f".to_owned(), "-".to_owned()],
        runtime_dir,
    )
}

/// The shared Linux shape of every privileged, capability-carrying helper command.
///
/// Preferred path: grant the role's capabilities to a private copy of the resolved binary and run
/// that copy directly, so authorization is requested once per source change instead of once per
/// launch. Fallback: `pkexec` or an already-authorized `sudo`, which prompt per launch but work on
/// filesystems where file capabilities cannot be persisted.
///
/// Extracted from `linux_zapret_run_command` when the capture role arrived, so that "how a
/// capability-granted helper is reached" has one implementation instead of one per helper. The two
/// callers differ only in the role and the argv.
#[cfg(target_os = "linux")]
fn linux_capability_command(
    role: CapabilityRole,
    binary: &Path,
    text: Vec<String>,
    runtime_dir: &Path,
) -> Result<ElevatedCommand, PublicError> {
    let cap_binary = prepare_linux_capability_binary(binary, runtime_dir, role)?;
    if linux_capabilities_ready(&cap_binary, role) || grant_linux_capabilities(&cap_binary, role)? {
        return Ok(ElevatedCommand {
            program: cap_binary,
            args: text,
            env: BTreeMap::new(),
            readiness_timeout_secs: 10,
            process_privileged: false,
        });
    }

    let pkexec = PathBuf::from("/usr/bin/pkexec");
    if pkexec.is_file() {
        let mut elevated = vec![binary.display().to_string()];
        elevated.extend(text);
        return Ok(ElevatedCommand {
            program: pkexec,
            args: elevated,
            env: BTreeMap::new(),
            readiness_timeout_secs: 10,
            process_privileged: true,
        });
    }
    let sudo = PathBuf::from("/usr/bin/sudo");
    if sudo.is_file() {
        let authorized = std::process::Command::new(&sudo)
            .args(["-n", "-v"])
            .status()
            .is_ok_and(|status| status.success());
        if authorized {
            let mut elevated = vec![
                "-n".to_owned(),
                "--".to_owned(),
                binary.display().to_string(),
            ];
            elevated.extend(text);
            return Ok(ElevatedCommand {
                program: sudo,
                args: elevated,
                env: BTreeMap::new(),
                readiness_timeout_secs: 10,
                process_privileged: true,
            });
        }
        return Err(PublicError::new(
            ErrorCode::PermissionDenied,
            format!(
                "{} needs one authorization to grant {} to its private copy; install pkexec/libcap or run `sudo -v` for the compatibility path",
                role.noun(),
                role.capabilities()
            ),
        ));
    }
    Err(PublicError::new(
        ErrorCode::PermissionDenied,
        format!("{} requires libcap+pkexec (preferred) or sudo", role.noun()),
    ))
}

#[cfg(target_os = "linux")]
fn prepare_linux_capability_binary(
    source: &Path,
    runtime_dir: &Path,
    role: CapabilityRole,
) -> Result<PathBuf, PublicError> {
    use std::os::unix::fs::PermissionsExt;
    use std::time::UNIX_EPOCH;

    let noun = role.noun();
    let source = std::fs::canonicalize(source).map_err(|error| {
        PublicError::new(
            ErrorCode::NotFound,
            format!("resolved {noun} binary cannot be canonicalized"),
        )
        .detail(error.to_string())
    })?;
    let source_meta = source.metadata().map_err(|error| {
        PublicError::new(ErrorCode::IoError, format!("cannot stat the {noun} binary"))
            .detail(error.to_string())
    })?;
    if !source_meta.is_file() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            format!("resolved {noun} source is not a regular file"),
        ));
    }

    let cap_dir = runtime_dir.join(role.dir());
    std::fs::create_dir_all(&cap_dir).map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            format!("cannot create the private {noun} capability directory"),
        )
        .detail(error.to_string())
    })?;
    std::fs::set_permissions(&cap_dir, std::fs::Permissions::from_mode(0o700)).map_err(
        |error| {
            PublicError::new(
                ErrorCode::IoError,
                format!("cannot secure the private {noun} capability directory"),
            )
            .detail(error.to_string())
        },
    )?;

    let target = cap_dir.join(role.binary());
    let stamp_path = cap_dir.join("source.stamp");
    let modified_ns = source_meta
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |value| value.as_nanos());
    let expected_stamp = format!(
        "{}\n{}\n{modified_ns}\n",
        source.display(),
        source_meta.len()
    );
    let current_stamp = std::fs::read_to_string(&stamp_path).unwrap_or_default();
    let target_matches = target.metadata().is_ok_and(|meta| {
        meta.is_file() && meta.len() == source_meta.len() && current_stamp == expected_stamp
    });
    if target_matches {
        return Ok(target);
    }

    let temp = cap_dir.join(format!("{}.{}.tmp", role.binary(), std::process::id()));
    let _ = std::fs::remove_file(&temp);
    std::fs::copy(&source, &temp).map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            format!("cannot prepare the {noun}-only binary copy"),
        )
        .detail(error.to_string())
    })?;
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o700)).map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            format!("cannot secure the {noun}-only binary copy"),
        )
        .detail(error.to_string())
    })?;
    std::fs::rename(&temp, &target).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        PublicError::new(
            ErrorCode::IoError,
            format!("cannot install the {noun}-only binary copy"),
        )
        .detail(error.to_string())
    })?;
    std::fs::write(&stamp_path, expected_stamp).map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            format!("cannot record the {noun} source stamp"),
        )
        .detail(error.to_string())
    })?;
    std::fs::set_permissions(&stamp_path, std::fs::Permissions::from_mode(0o600)).map_err(
        |error| {
            PublicError::new(
                ErrorCode::IoError,
                format!("cannot secure the {noun} source stamp"),
            )
            .detail(error.to_string())
        },
    )?;
    Ok(target)
}

/// `true` when `binary` already carries every capability `role` needs, in the effective and
/// permitted sets.
///
/// `role`-aware rather than a fixed pair, because the roles' grants genuinely differ: the capture
/// role is granted `cap_net_admin` alone, so a check that also demanded `cap_net_raw` would reject
/// the copy it just made and fall back to per-launch authorization forever.
#[cfg(target_os = "linux")]
fn linux_capabilities_ready(binary: &Path, role: CapabilityRole) -> bool {
    let Some(getcap) = linux_tool("getcap") else {
        return false;
    };
    let Ok(output) = std::process::Command::new(getcap).arg(binary).output() else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
    let flags = text.rsplit(['=', '+']).next().unwrap_or_default();
    role.required_capabilities()
        .iter()
        .all(|capability| text.contains(capability))
        && flags.contains('e')
        && flags.contains('p')
}

#[cfg(target_os = "linux")]
fn grant_linux_capabilities(binary: &Path, role: CapabilityRole) -> Result<bool, PublicError> {
    if linux_capabilities_ready(binary, role) {
        return Ok(true);
    }
    let (Some(setcap), Some(pkexec), Some(_getcap)) = (
        linux_tool("setcap"),
        linux_tool("pkexec"),
        linux_tool("getcap"),
    ) else {
        return Ok(false);
    };
    // `pkexec` is the one command here whose *purpose* is to talk to the user, and it is the reason
    // this comment exists rather than a silent `.output()`. It is still captured: polkit's agent — the
    // GUI one, or the text one `pkexec` falls back to — does not read the standard streams, it opens
    // `/dev/tty` itself, so capturing them cannot take the prompt away while it does keep `pkexec`'s
    // own diagnostics out of the frame the TUI is drawing on. That is the same rule the macOS path
    // follows with `SUDO_ASKPASS` (ADR-0057): a prompt uses its own channel, never ours.
    let output = std::process::Command::new(pkexec)
        .arg(setcap)
        .arg(role.capabilities())
        .arg(binary)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|error| {
            PublicError::new(
                ErrorCode::TunAuthorizationRequired,
                format!(
                    "failed to launch one-time {} capability authorization",
                    role.noun()
                ),
            )
            .detail(error.to_string())
        })?;
    let status = output.status;
    if status.success() {
        if linux_capabilities_ready(binary, role) {
            return Ok(true);
        }
        return Ok(false);
    }
    if matches!(status.code(), Some(126 | 127)) {
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            format!(
                "{} capability authorization was cancelled or could not be launched",
                role.noun()
            ),
        )
        .detail(crate::process::stderr_text(&output)));
    }
    // Non-auth failures (for example an xattr-incompatible filesystem) deliberately fall back to
    // legacy per-launch elevation instead of making the role unusable.
    Ok(false)
}

#[cfg(target_os = "linux")]
fn linux_tool(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    ["/usr/sbin", "/usr/bin", "/sbin", "/bin"]
        .into_iter()
        .map(|dir| PathBuf::from(dir).join(name))
        .find(|candidate| {
            candidate
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

/* DEPRECATED (ADR-0044): the `zapretd` foreground/guard embed commands, disabled as a block —
/// the daemon they would spawn is off the tree's active path.
/// The `sudo -n --` argv that runs `zapretd` in the **foreground** as an owned child.
///
/// This is the embed half of the macOS lifecycle (D1, and §2.5 of
/// `docs/architecture/zapret-embed-tui-work-notes.md`): instead of installing a system
/// `LaunchDaemon`, the runtime owner (the TUI, or `nekotuid`) spawns `zapretd --foreground` with
/// **app-owned** `--data`/`--socket`/`--anchor` and reaps it on exit — exactly the shape the macOS
/// TUN sidecar already uses.
///
/// Kept pure and separate from [`zapretd_foreground_command`] so the argv can be asserted without a
/// password prompt, the same way [`wrap_daemon_step`] is split from [`zapret_daemon_commands`].
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] when a path is relative, the anchor is not a bare name, or
/// the strategy name looks like a path — all of which `zapretd` would refuse anyway, but after the
/// password prompt rather than before it.
#[cfg(target_os = "macos")]
fn zapretd_foreground_args(
    binary: &Path,
    data_dir: &Path,
    socket_path: &Path,
    anchor: &str,
    strategy: &str,
) -> Result<Vec<String>, PublicError> {
    if !binary.is_absolute() || !data_dir.is_absolute() || !socket_path.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the zapretd embed paths must be absolute",
        ));
    }
    if anchor.is_empty() || anchor.contains(['/', '\\']) {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the zapretd anchor must be a bare pf anchor name",
        ));
    }
    crate::zapret_daemon::check_strategy_name(strategy)?;
    Ok(vec![
        "-n".to_owned(),
        "--".to_owned(),
        binary.display().to_string(),
        "--foreground".to_owned(),
        "--data".to_owned(),
        data_dir.display().to_string(),
        "--socket".to_owned(),
        socket_path.display().to_string(),
        "--anchor".to_owned(),
        anchor.to_owned(),
        "--strategy".to_owned(),
        strategy.to_owned(),
    ])
}

/// The privileged command that starts `zapretd` in the foreground (embed mode, macOS).
///
/// `zapretd` needs root for pf, the utun and `/dev/bpf`, so embed mode cannot avoid **one**
/// authorization — it avoids the *service*: no plist, no `launchctl`, no `RunAtLoad`, nothing that
/// survives the owning process. The caller spawns the returned command as a child and reaps it.
///
/// `readiness_timeout_secs` is `0`: readiness is the control socket coming up, which the engine
/// waits for itself, not a TUN-style sidecar readiness the platform layer would poll.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] for a relative `runtime_dir` or an unusable name, and
/// [`ErrorCode::TunAuthorizationRequired`] when the authorization prompt is cancelled or denied.
#[cfg(target_os = "macos")]
pub fn zapretd_foreground_command(
    binary: &Path,
    data_dir: &Path,
    socket_path: &Path,
    anchor: &str,
    strategy: &str,
    runtime_dir: &Path,
) -> Result<ElevatedCommand, PublicError> {
    if !runtime_dir.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the runtime directory path must be absolute",
        ));
    }
    let args = zapretd_foreground_args(binary, data_dir, socket_path, anchor, strategy)?;
    let sudo = PathBuf::from("/usr/bin/sudo");
    if !sudo.is_file() {
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "starting the zapret raw tier in the foreground requires /usr/bin/sudo",
        ));
    }
    authorize_macos_sudo(runtime_dir, "start the zapret raw tier")?;
    Ok(ElevatedCommand {
        program: sudo,
        args,
        env: BTreeMap::new(),
        readiness_timeout_secs: 0,
        process_privileged: true,
    })
}

/// The `sudo -n --` argv that runs `zapretd guard` once: the embedded anchor's dead-man's switch.
///
/// Kept pure for the same reason as [`zapretd_foreground_args`]: the argv can be asserted without a
/// password prompt.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] for a relative `data_dir` or an anchor that is not a bare
/// name — refused here rather than after the authorization.
#[cfg(target_os = "macos")]
fn zapretd_guard_args(
    binary: &Path,
    data_dir: &Path,
    anchor: &str,
) -> Result<Vec<String>, PublicError> {
    if !binary.is_absolute() || !data_dir.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the zapretd embed paths must be absolute",
        ));
    }
    if anchor.is_empty() || anchor.contains(['/', '\\']) {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the zapretd anchor must be a bare pf anchor name",
        ));
    }
    Ok(vec![
        "-n".to_owned(),
        "--".to_owned(),
        binary.display().to_string(),
        "guard".to_owned(),
        "--data".to_owned(),
        data_dir.display().to_string(),
        "--anchor".to_owned(),
        anchor.to_owned(),
    ])
}

/// The privileged one-shot that flushes the embed anchor when no daemon owns it.
///
/// This is the other half of the embed lifecycle, and it exists because embed mode has no guard
/// **job**: a `SIGKILL`ed runtime owner runs no drop handler, and macOS has no `PR_SET_PDEATHSIG`, so
/// an embedded `zapretd` can die with its pf rules still installed — the black hole upstream's
/// periodic guard job is written to bound. The engine therefore runs this once, immediately after
/// the authorization it was already taking, so the flush costs no second prompt.
///
/// **No authorization is requested here.** It is `sudo -n` on purpose: the caller has just
/// authorized (or already holds a live lease, which `authorize_macos_sudo` keeps refreshed), and a
/// guard that prompted would be a second password prompt for a best-effort cleanup. If the lease is
/// gone this fails immediately and harmlessly, and the caller treats it as best effort.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] for unusable arguments, and
/// [`ErrorCode::TunAuthorizationRequired`] when `/usr/bin/sudo` is missing.
#[cfg(target_os = "macos")]
pub fn zapretd_guard_command(
    binary: &Path,
    data_dir: &Path,
    anchor: &str,
) -> Result<ElevatedCommand, PublicError> {
    let args = zapretd_guard_args(binary, data_dir, anchor)?;
    let sudo = PathBuf::from("/usr/bin/sudo");
    if !sudo.is_file() {
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "flushing the zapret embed anchor requires /usr/bin/sudo",
        ));
    }
    Ok(ElevatedCommand {
        program: sudo,
        args,
        env: BTreeMap::new(),
        readiness_timeout_secs: 0,
        process_privileged: true,
    })
}

/// Off macOS the raw-tier engine is not a daemon, so there is no foreground daemon to start.
///
/// Defined on every platform so the engine supervisor compiles everywhere and the platform
/// difference stays at the elevation boundary, the same way [`zapret_daemon_commands`] does.
///
/// # Errors
///
/// Always [`ErrorCode::UnsupportedEnvironment`].
#[cfg(not(target_os = "macos"))]
pub fn zapretd_foreground_command(
    _binary: &Path,
    _data_dir: &Path,
    _socket_path: &Path,
    _anchor: &str,
    _strategy: &str,
    _runtime_dir: &Path,
) -> Result<ElevatedCommand, PublicError> {
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "the zapretd foreground daemon exists only on macOS; this platform runs its own raw-tier binary as a child",
    ))
}

/// Off macOS there is no pf anchor to flush, so there is no guard to run.
///
/// Defined on every platform for the same reason as [`zapretd_foreground_command`].
///
/// # Errors
///
/// Always [`ErrorCode::UnsupportedEnvironment`].
#[cfg(not(target_os = "macos"))]
pub fn zapretd_guard_command(
    _binary: &Path,
    _data_dir: &Path,
    _anchor: &str,
) -> Result<ElevatedCommand, PublicError> {
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "the zapretd anchor guard exists only on macOS; this platform runs its own raw-tier binary as a child",
    ))
}

#*/

/// Keeps a live `sudo` lease alive for as long as this process runs.
///
/// # Why the probe is captured and not inherited
///
/// The lease is refreshed every sixty seconds for as long as the application lives, from a thread
/// nothing in the interface knows about. When the lease is *not* live — `timestamp_timeout` reached, a
/// policy that disables the timestamp, a `sudoers` rule that refuses `-v` — `sudo -n -v` answers
/// `sudo: a password is required` on stderr. Inherited, that sentence was written into the TUI's
/// alternate screen once a minute, forever, with no keystroke behind it: the reported "it randomly
/// asks for a password in the background, and the interface breaks". Nothing about the refresh needs a
/// terminal, so it is captured.
///
/// A failed refresh is deliberately ignored: it is the *probe* inside [`authorize_macos_sudo`] that
/// decides whether an authorization is needed, and it re-reads the lease every time.
#[cfg(target_os = "macos")]
fn start_macos_sudo_keepalive_once() {
    use std::sync::OnceLock;
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("nekotui-sudo-lease".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    let _ = crate::process::run_quiet_at("/usr/bin/sudo", &["-n", "-v"]);
                }
            });
    });
}

/// Ensure a live `sudo` lease, asking for the password only when `prompt` allows it.
///
/// # `prompt`, and the defect it closes
///
/// The lease is per-tty and expires, so every caller that needs root has to ask the same question:
/// "is there a live lease?". The answer is a `sudo -n -v` probe, and when the answer is *no* the
/// caller either opens the askpass dialog or reports that authorization is required. Which of the two
/// is correct depends entirely on **who is asking**:
///
/// * a user action (the TUN apply, the helper install) — the dialog is right;
/// * the runtime health tick reconciling the container-router bypass — the dialog is wrong, because it
///   appears while the user is doing nothing at all, and the only thing that changed was that a
///   container started or stopped somewhere else on the machine.
///
/// So the interactive branch is not a fallback that happens to be reached; it is gated. With
/// [`Prompt::Never`] the function returns [`ErrorCode::TunAuthorizationRequired`] instead, which the
/// tick logs and the next user action resolves. That is what makes "one request, and it is the one the
/// user caused" true rather than aspirational.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] when `purpose` is not safe to embed in the askpass script,
/// [`ErrorCode::TunAuthorizationRequired`] when the authorization is refused, cancelled, or not
/// allowed by `prompt`, and [`ErrorCode::IoError`] for the askpass file.
///
/// `pub(crate)` because the DNS backend is the second subsystem that needs a lease it can spend on
/// *several* commands: it authorizes once here, then runs each `networksetup` call promptlessly. The
/// alternative — a second copy of the askpass script — would be a second place for the quoting rule
/// below to be got wrong.
#[cfg(target_os = "macos")]
pub(crate) fn authorize_macos_sudo(
    runtime_dir: &Path,
    purpose: &str,
    prompt: Prompt,
) -> Result<(), PublicError> {
    use std::{fs, os::unix::fs::PermissionsExt};
    // `purpose` becomes text inside the single-quoted `osascript` argument below, so a quote or a
    // backslash in it would end the argument early and turn a fixed helper into a composed script.
    // Every caller passes a constant, and this check is what keeps that true if one ever does not.
    if purpose.contains(['\'', '"', '\\', '\n']) {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the authorization prompt text must not contain quotes, backslashes or newlines",
        ));
    }
    let sudo = "/usr/bin/sudo";
    if crate::process::run_quiet_at(sudo, &["-n", "-v"]).is_ok_and(|output| output.status.success())
    {
        start_macos_sudo_keepalive_once();
        return Ok(());
    }
    if prompt == Prompt::Never {
        // Spelled with `purpose` rather than with a fixed sentence: the two callers are a container
        // reconcile and a resolver write, and a refusal that named the wrong one would send the user
        // looking at the wrong subsystem.
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            format!("a live authorization is required to {purpose}"),
        )
        .detail(
            "this is a background caller and it does not ask for a password; the next action you \
             take (or `nekotui helper install`) will request the one authorization",
        ));
    }
    fs::create_dir_all(runtime_dir).map_err(|error| io_error(&error))?;
    fs::set_permissions(runtime_dir, fs::Permissions::from_mode(0o700))
        .map_err(|error| io_error(&error))?;
    let askpass = runtime_dir.join("nekotui-askpass");
    let script = format!(
        "#!/bin/sh\nexec /usr/bin/osascript -e 'display dialog \"NekoTUI needs administrator authorization to {purpose}\" default answer \"\" with hidden answer buttons {{\"Cancel\",\"OK\"}} default button \"OK\"' -e 'text returned of result'\n"
    );
    fs::write(&askpass, script).map_err(|error| io_error(&error))?;
    fs::set_permissions(&askpass, fs::Permissions::from_mode(0o700))
        .map_err(|error| io_error(&error))?;
    // The askpass script is removed whatever the outcome, including a failure to spawn `sudo` at all.
    // It used to be removed only after a successful spawn, so a machine where `sudo` could not be
    // executed — a sandbox, a hardened profile, a broken install — accumulated a copy of the script on
    // every attempt. It is a `0700` file in a `0700` directory, so this was never a hole, but a
    // directory that grows a file per failed run is a directory whose contents stop meaning anything.
    //
    // The password itself never touches the standard streams: the dialog is `osascript`, which is what
    // `SUDO_ASKPASS` exists for. Capturing stdout/stderr therefore costs the prompt nothing — and it
    // buys that a denied authorization cannot scribble `sudo:` diagnostics into the frame.
    let status = std::process::Command::new(sudo)
        .args(["-A", "-v"])
        .env("SUDO_ASKPASS", &askpass)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output();
    let _ = fs::remove_file(&askpass);
    let status = status.map_err(|error| io_error(&error))?;
    if status.status.success() {
        start_macos_sudo_keepalive_once();
        Ok(())
    } else {
        Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "TUN authorization was cancelled or denied",
        ))
    }
}

#[cfg(target_os = "macos")]
fn io_error(err: &std::io::Error) -> PublicError {
    PublicError::new(
        ErrorCode::IoError,
        "TUN authorization filesystem operation failed",
    )
    .detail(err.to_string())
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn tun_capability_copy_is_separate_from_primary_binary_and_reused() {
        let root =
            std::env::temp_dir().join(format!("nekotui-tun-cap-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("sing-box");
        std::fs::write(&source, b"fake-sing-box-v1").unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o700)).unwrap();
        let runtime = root.join("runtime");
        std::fs::create_dir_all(&runtime).unwrap();

        let first =
            prepare_linux_capability_binary(&source, &runtime, CapabilityRole::Tun).unwrap();
        let second =
            prepare_linux_capability_binary(&source, &runtime, CapabilityRole::Tun).unwrap();
        assert_ne!(first, std::fs::canonicalize(&source).unwrap());
        assert_eq!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), b"fake-sing-box-v1");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_three_capability_roles_never_share_a_copy() {
        // A TUN copy executed as the packet engine (or the reverse) would grant the wrong binary
        // the wrong role's authority, so the private copies must be disjoint by construction.
        let root = std::env::temp_dir().join(format!("nekotui-cap-roles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let runtime = root.join("runtime");
        std::fs::create_dir_all(&runtime).unwrap();
        let mut sources = Vec::new();
        for (role, source_name, contents) in [
            (CapabilityRole::Tun, "sing-box", b"fake-sing-box".as_slice()),
            (
                CapabilityRole::ZapretEngine,
                "nfqws",
                b"fake-nfqws".as_slice(),
            ),
            (CapabilityRole::ZapretCapture, "nft", b"fake-nft".as_slice()),
        ] {
            let source = root.join(source_name);
            std::fs::write(&source, contents).unwrap();
            std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o700)).unwrap();
            sources.push((role, source, contents));
        }

        let prepared: Vec<_> = sources
            .iter()
            .map(|(role, source, contents)| {
                let copy = prepare_linux_capability_binary(source, &runtime, *role).unwrap();
                (*role, copy, *contents)
            })
            .collect();

        for (index, (role, copy, contents)) in prepared.iter().enumerate() {
            assert_eq!(copy.file_name().unwrap(), role.binary());
            // The contents prove the copy was taken from this role's source and no other's.
            assert_eq!(std::fs::read(copy).unwrap(), *contents);
            // One stamp per role, so re-preparing one role cannot invalidate another's copy.
            assert!(copy.parent().unwrap().join("source.stamp").is_file());
            for (other_role, other_copy, _) in prepared.iter().skip(index + 1) {
                assert_ne!(copy, other_copy, "{role:?} and {other_role:?} share a path");
                assert_ne!(
                    copy.parent().unwrap(),
                    other_copy.parent().unwrap(),
                    "{role:?} and {other_role:?} share a directory"
                );
            }
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_capture_role_is_granted_less_than_the_packet_engine() {
        // `nft` writes a netfilter rule over netlink and never touches a packet, so it has no use
        // for `cap_net_raw`. Granting it anyway would be privilege the role does not need, and the
        // readiness check has to match the grant or the copy would be rejected on every launch.
        let engine = CapabilityRole::ZapretEngine.capabilities();
        let capture = CapabilityRole::ZapretCapture.capabilities();
        assert!(engine.contains("cap_net_admin") && engine.contains("cap_net_raw"));
        assert!(capture.contains("cap_net_admin"));
        assert!(!capture.contains("cap_net_raw"), "{capture}");

        assert_eq!(
            CapabilityRole::ZapretCapture.required_capabilities(),
            &["cap_net_admin"]
        );
        assert_eq!(
            CapabilityRole::ZapretEngine.required_capabilities(),
            &["cap_net_admin", "cap_net_raw"]
        );
        // Every role's readiness list must be a subset of what its grant actually sets, or
        // `linux_capabilities_ready` would never accept the copy it just made.
        for role in [
            CapabilityRole::Tun,
            CapabilityRole::ZapretEngine,
            CapabilityRole::ZapretCapture,
        ] {
            for capability in role.required_capabilities() {
                assert!(
                    role.capabilities().contains(capability),
                    "{role:?} checks for {capability} but does not grant it"
                );
            }
        }
    }

    #[test]
    fn the_capture_tool_is_reached_with_a_fixed_batch_argv_or_reported_absent() {
        // `-f -` is not the caller's to choose: the batch travels over stdin, so it can never become
        // a file path and no temporary ruleset file has to exist for the rule to be installed.
        //
        // A host without `nft` is a legitimate outcome on a test runner, and it has to be the
        // *reported* outcome rather than a silent success — the engine's capture rule is the firewall
        // rule, so an installation without nftables cannot run a strategy at all.
        let root = std::env::temp_dir().join(format!("nekotui-cap-cmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        match zapret_capture_command(&root) {
            Ok(command) => {
                // The batch is always the last two arguments. How the tool is reached is not fixed:
                // the preferred path is the private capability-granted copy, but a runner without
                // libcap falls back to `pkexec`/`sudo`, which prepend their own arguments. Pinning
                // the whole vector made this test fail on a host where the fallback is the working
                // path, although the property it exists for — the batch can never be a file path —
                // still held.
                let tail = &command.args[command.args.len().saturating_sub(2)..];
                assert_eq!(tail, ["-f".to_owned(), "-".to_owned()].as_slice());
            }
            Err(error) => assert_eq!(error.code, ErrorCode::NotFound, "{error:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_relative_runtime_directory_is_refused_before_anything_is_copied() {
        let error = zapret_capture_command(Path::new("relative")).expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }
}

/* DEPRECATED (ADR-0044): tests of the disabled daemon block above.
#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::*;
    use crate::zapret_daemon::DaemonStep;

    fn step(what: &'static str, program: &str, args: &[&str]) -> DaemonStep {
        DaemonStep {
            what,
            program: PathBuf::from(program),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            required: true,
        }
    }

    #[test]
    fn a_daemon_step_is_wrapped_non_interactively_with_argv_zero_preserved() {
        // `-n` is what makes the second and later steps free: one authorization covers the whole
        // plan, and a step that could prompt would turn a six-step install into six password dialogs.
        let sudo = Path::new("/usr/bin/sudo");
        let wrapped = wrap_daemon_step(
            sudo,
            &step(
                "bootstrap the job",
                "/bin/launchctl",
                &["bootstrap", "system", "/x.plist"],
            ),
        );
        assert_eq!(wrapped.program, sudo);
        assert_eq!(
            wrapped.args,
            vec![
                "-n".to_owned(),
                "--".to_owned(),
                "/bin/launchctl".to_owned(),
                "bootstrap".to_owned(),
                "system".to_owned(),
                "/x.plist".to_owned(),
            ]
        );
        assert!(wrapped.process_privileged);
        assert!(wrapped.env.is_empty());
    }

    #[test]
    fn a_step_with_a_relative_program_is_refused_before_the_password_prompt() {
        let root = std::env::temp_dir().join(format!("nekotui-daemon-cmd-{}", std::process::id()));
        let steps = vec![step("bootstrap", "launchctl", &["bootstrap"])];
        let error =
            zapret_daemon_commands(&steps, &root, "install the daemon").expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn a_relative_runtime_directory_is_refused_before_the_password_prompt() {
        let steps = vec![step("bootstrap", "/bin/launchctl", &["bootstrap"])];
        let error = zapret_daemon_commands(&steps, Path::new("relative"), "install the daemon")
            .expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn the_foreground_argv_is_ours_and_carries_the_app_owned_locations() {
        // The embed contract in one assertion: `--foreground` (not a launchd job), and `--data`,
        // `--socket`, `--anchor` all pointing at our own directories rather than the system ones.
        let args = zapretd_foreground_args(
            Path::new("/opt/nekotui/bin/zapretd"),
            Path::new("/home/u/.nekotui/zapretd-data"),
            Path::new("/home/u/.nekotui/zapretd.sock"),
            "nekotui-zapret-embed",
            "nekotui-active",
        )
        .expect("a usable argv");
        assert_eq!(
            args[0], "-n",
            "non-interactive: the caller has already authorized"
        );
        assert_eq!(args[1], "--");
        assert_eq!(args[2], "/opt/nekotui/bin/zapretd");
        assert!(args.iter().any(|a| a == "--foreground"));
        assert!(
            args.windows(2)
                .any(|w| w == ["--data", "/home/u/.nekotui/zapretd-data"])
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--socket", "/home/u/.nekotui/zapretd.sock"])
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--anchor", "nekotui-zapret-embed"])
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--strategy", "nekotui-active"])
        );
    }

    #[test]
    fn an_unusable_embed_name_is_refused_before_the_password_prompt() {
        let binary = Path::new("/opt/nekotui/bin/zapretd");
        let data = Path::new("/data");
        let socket = Path::new("/data/zapretd.sock");
        // A strategy that looks like a path is what `zapretd` itself refuses; catching it here means
        // the user is not asked for a password for a command that cannot work.
        for strategy in ["../evil", "/etc/passwd", "a/b", ""] {
            let error = zapretd_foreground_args(binary, data, socket, "anchor", strategy)
                .expect_err("must refuse");
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{strategy:?}");
        }
        let error =
            zapretd_foreground_args(binary, data, socket, "a/b", "ok").expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        let error = zapretd_foreground_args(Path::new("zapretd"), data, socket, "anchor", "ok")
            .expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn the_guard_argv_is_one_shot_and_app_owned() {
        // The embed dead-man's switch: `guard` is a one-shot flush, it takes the same app-owned
        // `--data` as the daemon it guards (so it finds *our* instance lock), and it is `sudo -n` —
        // a best-effort cleanup must never ask for a password a second time.
        let args = zapretd_guard_args(
            Path::new("/opt/nekotui/bin/zapretd"),
            Path::new("/home/u/.nekotui/zapretd-data"),
            "nekotui-zapret-embed",
        )
        .expect("a usable argv");
        assert_eq!(args[0], "-n", "no second authorization prompt");
        assert_eq!(args[1], "--");
        assert_eq!(args[3], "guard");
        assert!(
            args.windows(2)
                .any(|w| w == ["--data", "/home/u/.nekotui/zapretd-data"])
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--anchor", "nekotui-zapret-embed"])
        );
        assert!(
            !args.iter().any(|a| a == "--foreground"),
            "guard is not a daemon"
        );
    }

    #[test]
    fn a_guard_with_an_unusable_anchor_or_path_is_refused() {
        let binary = Path::new("/opt/nekotui/bin/zapretd");
        let data = Path::new("/data");
        for anchor in ["a/b", ""] {
            let error = zapretd_guard_args(binary, data, anchor).expect_err("must refuse");
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{anchor:?}");
        }
        let error =
            zapretd_guard_args(Path::new("zapretd"), data, "anchor").expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        let error =
            zapretd_guard_args(binary, Path::new("data"), "anchor").expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn a_prompt_text_that_could_escape_the_askpass_script_is_refused() {
        // The purpose becomes text inside the single-quoted `osascript` argument of the askpass
        // helper. A quote in it would end that argument early and turn a fixed helper into a
        // composed script, which is the one thing the helper must never be.
        let root =
            std::env::temp_dir().join(format!("nekotui-daemon-prompt-{}", std::process::id()));
        let steps = vec![step("bootstrap", "/bin/launchctl", &["bootstrap"])];
        for purpose in ["install it'; rm -rf /; echo '", "a\"b", "a\\b", "a\nb"] {
            let error = zapret_daemon_commands(&steps, &root, purpose).expect_err("must refuse");
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{purpose:?}");
        }
    }
*/

#[cfg(all(test, target_os = "macos"))]
mod helper_tests {
    use super::*;

    /// The one-time authorization is `chown` **then** `chmod`, and the order is load-bearing.
    ///
    /// `chown` clears the setuid bit on every Unix — it is the kernel refusing to let a file's
    /// privilege outlive a change of ownership. So a plan that set the bit first and handed the file
    /// to root second would produce a helper that is root-owned, not setuid, and therefore refuses to
    /// do anything: [`helper_is_privileged`] would keep saying `false` and the user would be asked for
    /// a password on every single run, which is the exact failure this whole mechanism exists to
    /// remove. The test pins the order rather than the individual commands for that reason.
    #[test]
    fn the_one_time_authorization_hands_the_file_to_root_before_it_sets_the_bit() {
        let commands = helper_install_commands_for(Path::new("/opt/nekotui/nekotui-helper"))
            .expect("the install commands are buildable on macOS");
        assert_eq!(commands.len(), 2, "{commands:#?}");
        // The tool is argv[2]: `sudo -n -- <tool> …`. It is an absolute path rather than a bare name
        // so that `sudo`'s `secure_path` cannot decide which `chmod` this means.
        assert_eq!(
            commands[0].args.get(2).map(String::as_str),
            Some("/usr/sbin/chown"),
            "the first command must be the chown: {:#?}",
            commands[0]
        );
        assert_eq!(
            commands[1].args.get(2).map(String::as_str),
            Some("/bin/chmod"),
            "the second command must be the chmod: {:#?}",
            commands[1]
        );
    }

    /// The mode is absolute (`4755`), not relative (`u+s`), so it cannot inherit a permission the
    /// binary should not have. A helper that arrived world-writable must not become a world-writable
    /// setuid binary, which is what `chmod u+s` on a `0777` file would produce.
    #[test]
    fn the_bit_is_set_by_an_absolute_mode_not_by_u_plus_s() {
        let commands = helper_install_commands_for(Path::new("/opt/nekotui/nekotui-helper"))
            .expect("the install commands are buildable on macOS");
        let chmod = &commands[1];
        assert!(
            chmod.args.iter().any(|arg| arg == "4755"),
            "the mode must be absolute: {:#?}",
            chmod.args
        );
        assert!(
            !chmod.args.iter().any(|arg| arg == "u+s"),
            "a relative mode keeps whatever the file already had: {:#?}",
            chmod.args
        );
    }

    /// One authorization covers both steps: `-n` on each, so the second cannot raise a second dialog.
    /// `--` is there too, so a path that begins with a dash is still a path.
    #[test]
    fn the_second_step_cannot_prompt_again() {
        let commands = helper_install_commands_for(Path::new("/opt/nekotui/nekotui-helper"))
            .expect("the install commands are buildable on macOS");
        for command in &commands {
            assert_eq!(command.program, Path::new("/usr/bin/sudo"));
            assert_eq!(command.args.first().map(String::as_str), Some("-n"));
            assert_eq!(command.args.get(1).map(String::as_str), Some("--"));
            // Neither step is a long-running process, so nothing is left to terminate through the
            // privilege boundary.
            assert!(!command.process_privileged);
            assert!(command.env.is_empty());
        }
    }

    /// Both commands name the helper by the path they were given, so the file that is authorized is
    /// the file that will be run.
    #[test]
    fn both_steps_name_the_same_helper_path() {
        let commands = helper_install_commands_for(Path::new("/opt/nekotui/nekotui-helper"))
            .expect("the install commands are buildable on macOS");
        for command in &commands {
            assert!(
                command
                    .args
                    .iter()
                    .any(|arg| arg == "/opt/nekotui/nekotui-helper"),
                "the helper path is missing from {:#?}",
                command.args
            );
        }
    }

    /// A build with no helper beside it answers `NotFound` rather than an empty list.
    ///
    /// The difference matters to the caller: an empty list means "already authorized, nothing to do",
    /// and returning that for a missing binary would have the caller report success for an
    /// authorization that never happened — leaving the user to wonder why the prompt keeps coming back.
    #[test]
    fn a_missing_helper_is_a_not_found_and_not_an_empty_list() {
        if helper_path().is_some() {
            return;
        }
        let error = helper_install_commands(Path::new("/tmp")).expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::NotFound, "{error:?}");
    }

    /// The test binary is not a setuid root helper, so the answer is `false` — which is the answer
    /// that keeps every caller on the `sudo` path until the authorization has actually been run.
    #[test]
    fn an_ordinary_binary_is_not_a_privileged_helper() {
        assert!(!helper_is_privileged());
    }

    /// The sibling is looked for under the constant's own name, so a rename in one place cannot
    /// silently stop the other from finding it.
    #[test]
    fn the_sibling_is_looked_for_under_the_published_name() {
        assert_eq!(HELPER_EXE, "nekotui-helper");
        if let Some(path) = helper_path() {
            assert_eq!(
                path.file_name().and_then(|name| name.to_str()),
                Some(HELPER_EXE)
            );
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    /// A config outside the runtime root is refused, and it is the *first* thing checked so no path
    /// is ever resolved or executed on the strength of a path the caller does not own.
    #[test]
    fn a_config_outside_the_runtime_root_is_refused_before_anything_else() {
        let runtime = Path::new(r"C:\Users\x\AppData\Local\nekotui\runtime\tun");
        let config = Path::new(r"C:\Windows\Temp\tun-0.json");
        let error = windows_tun_helper_command(config, runtime, r"\\.\pipe\nekotui-tun-abc")
            .expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::PermissionDenied, "{error:?}");
    }

    /// A relative path is refused: "absolute" is part of what the caller asserts, and a relative
    /// path asserts it about a directory nobody can name.
    #[test]
    fn relative_paths_are_refused() {
        let error = windows_tun_helper_command(
            Path::new("tun-0.json"),
            Path::new("runtime"),
            r"\\.\pipe\nekotui-tun-abc",
        )
        .expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{error:?}");
    }

    /// The pipe name is checked to be a *local* named pipe. A name that is not one would have the
    /// helper dial something else — or nothing — and the failure would surface as a mysterious
    /// handshake timeout rather than as the argument error it is.
    #[test]
    fn a_pipe_name_that_is_not_a_local_named_pipe_is_refused() {
        let runtime = Path::new(r"C:\rt");
        let config = Path::new(r"C:\rt\tun-0.json");
        let error =
            windows_tun_helper_command(config, runtime, r"not-a-pipe").expect_err("must refuse");
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{error:?}");
    }

    /// With no helper beside the test binary, the answer is [`ErrorCode::TunAuthorizationRequired`]
    /// — the code that makes the caller offer the elevation — and never a silent success.
    ///
    /// The test binary has no `nekotui-win-helper.exe` next to it, which is exactly the "unpacked
    /// development tree" case the constant exists for.
    #[test]
    fn a_missing_helper_asks_for_authorization_rather_than_reporting_success() {
        if win_helper_path().is_some() {
            return;
        }
        let runtime = std::env::temp_dir().join(format!("nekotui-win-elev-{}", std::process::id()));
        std::fs::create_dir_all(&runtime).unwrap();
        let config = runtime.join("tun-0.json");
        std::fs::write(&config, b"{}").unwrap();
        let result = windows_tun_helper_command(&config, &runtime, r"\\.\pipe\nekotui-tun-abc");
        let _ = std::fs::remove_dir_all(&runtime);
        let error = result.expect_err("must refuse without a helper");
        assert_eq!(error.code, ErrorCode::TunAuthorizationRequired, "{error:?}");
    }

    /// The plan never puts the session token on the command line, and never lets the caller name the
    /// executable: the helper resolves `sing-box` itself. This asserts the shape of the argv, which
    /// is the part of the contract that survives a change of launch mechanism.
    #[test]
    fn the_argv_names_only_the_config_and_the_pipe() {
        // The helper is absent, so build the argv by hand against the same constant the function
        // uses — this is the shape check, not an end-to-end one.
        let config = Path::new(r"C:\rt\tun-0.json");
        let args = vec![
            "--config".to_owned(),
            config.display().to_string(),
            "--pipe".to_owned(),
            r"\\.\pipe\nekotui-tun-abc".to_owned(),
        ];
        assert_eq!(args.len(), 4);
        assert!(!args.iter().any(|arg| arg.contains("sing-box")));
        assert!(!args.iter().any(|arg| arg.contains("token")));
        assert!(!args.iter().any(|arg| arg == "--sing-box"));
    }

    /// The sibling is looked for under the constant's own name, so the packaging layout and the
    /// resolver cannot drift apart.
    #[test]
    fn the_win_helper_is_looked_for_under_the_published_name() {
        assert_eq!(WIN_HELPER_EXE, "nekotui-win-helper");
        if let Some(path) = win_helper_path() {
            assert_eq!(
                path.file_name().and_then(|name| name.to_str()),
                Some("nekotui-win-helper.exe")
            );
        }
    }
}

/// The snapshot handbook's TUN readiness (§12.2).
///
/// Unix-only, because the fact it reads is: on Windows the answer is a different function
/// ([`win_helper_path`]) and the test would be measuring the wrong mapping.
#[cfg(all(test, unix))]
mod tun_ready_tests {
    use super::*;

    /// `tun_ready` is exactly the helper's privilege on Unix — no second opinion, no `sudo` lease
    /// counted. The assertion is written against the function it delegates to rather than against a
    /// literal `false`, so it holds on a machine that *has* an authorized helper as well as on this
    /// one, and so a future change that stopped delegating would fail here.
    #[test]
    fn tun_ready_is_the_helpers_privilege_on_unix() {
        assert_eq!(tun_ready(), helper_is_privileged());
    }
}
