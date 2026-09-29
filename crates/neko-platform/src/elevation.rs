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
            let authorized = std::process::Command::new(&sudo)
                .args(["-n", "-v"])
                .status()
                .is_ok_and(|status| status.success());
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
        let sudo = PathBuf::from("/usr/bin/sudo");
        if !sudo.is_file() {
            return Err(PublicError::new(
                ErrorCode::TunAuthorizationRequired,
                "TUN requires /usr/bin/sudo",
            ));
        }
        // Validation/prompt is done before spawning the sidecar. The helper is fixed text and is
        // stored below the private instance runtime directory; no user strings become shell text.
        authorize_macos_sudo(runtime_dir, "start TUN")?;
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
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "Windows TUN must be started by nekotui-win-helper through the per-session UAC boundary",
        ));
    }

    #[allow(unreachable_code)]
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "TUN elevation is unsupported on this platform",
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
    let status = std::process::Command::new(pkexec)
        .arg(setcap)
        .arg(role.capabilities())
        .arg(binary)
        .status()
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
        ));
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
                    let _ = std::process::Command::new("/usr/bin/sudo")
                        .args(["-n", "-v"])
                        .status();
                }
            });
    });
}

#[cfg(target_os = "macos")]
fn authorize_macos_sudo(runtime_dir: &Path, purpose: &str) -> Result<(), PublicError> {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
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
    if Command::new(sudo)
        .args(["-n", "-v"])
        .status()
        .is_ok_and(|s| s.success())
    {
        start_macos_sudo_keepalive_once();
        return Ok(());
    }
    fs::create_dir_all(runtime_dir).map_err(io_error)?;
    fs::set_permissions(runtime_dir, fs::Permissions::from_mode(0o700)).map_err(io_error)?;
    let askpass = runtime_dir.join("nekotui-askpass");
    let script = format!(
        "#!/bin/sh\nexec /usr/bin/osascript -e 'display dialog \"NekoTUI needs administrator authorization to {purpose}\" default answer \"\" with hidden answer buttons {{\"Cancel\",\"OK\"}} default button \"OK\"' -e 'text returned of result'\n"
    );
    fs::write(&askpass, script).map_err(io_error)?;
    fs::set_permissions(&askpass, fs::Permissions::from_mode(0o700)).map_err(io_error)?;
    let status = Command::new(sudo)
        .args(["-A", "-v"])
        .env("SUDO_ASKPASS", &askpass)
        .status()
        .map_err(io_error)?;
    let _ = fs::remove_file(&askpass);
    if status.success() {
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
fn io_error(err: std::io::Error) -> PublicError {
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
            Ok(command) => assert_eq!(command.args, vec!["-f".to_owned(), "-".to_owned()]),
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
