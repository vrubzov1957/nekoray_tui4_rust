//! Raw-tier engine discovery (handbook §11.3, §5.1, §9.5).
//!
//! **Deprecated (ADR-0044).** Discovering the three per-platform engines is no longer on the path a
//! strategy takes: the container exit's engine ships **inside the image**, so there is nothing on
//! this host to discover, and the question "is the engine installed here?" has stopped being the
//! question. Kept because the native paths are preserved (ADR-0041 decision 2) and because
//! [`ZapretEngineInfo`] is still how the legacy path names what it is about to run.
//!
//! Structurally this mirrors [`crate::singbox::capabilities`]: one bundled path, one dev-only
//! environment override, an explicit failure instead of a silent `PATH` search, and
//! `std::fs::canonicalize` before an absolute path is handed to a supervisor.
//!
//! Two properties are specific to this plane and are load-bearing:
//!
//! * **The probe never needs privilege** (§5.1). None of the three engines checks for root before
//!   it prints its version banner, so discovery stays a plain user-level operation. Whatever
//!   privilege the *running* engine needs is requested later, at start time, through
//!   `neko_platform::elevation`.
//! * **An unusable engine is not an error** (§12.4). A host without an engine, or with an engine
//!   for a different platform, reports `available: false` plus an `unavailable_reason`. Raising
//!   `ErrorCode::ZapretEngineUnavailable` is `Enable`'s job (§9.3 step 4), because only `Enable`
//!   knows whether the strategy's tier makes the absence fatal.
//!
//! # Version banners
//!
//! `nfqws` and `winws` print `PRINT_VER` before they parse any option (`nfq/nfqws.c`), so the
//! banner comes out even for an unprivileged `--version`:
//!
//! ```text
//! github version 72.13 (abcdef1)          # built from a release tarball
//! self-built version Sep 26 2026 12:34:56 # built from source, no numeric version
//! ```
//!
//! Only the first shape carries a number, and Z3 builds `nfqws` from source on purpose, so a
//! self-built banner is the expected local case rather than an anomaly. [`ZapretEngineInfo::version`]
//! therefore keeps the build stamp verbatim when no number exists instead of inventing one.

use neko_domain::{ErrorCode, PublicError, RawEngineKind};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// How long one engine's version banner may take to arrive (handbook §5.1: 2 s per engine).
///
/// A hung engine binary must not stall startup, so the probe is bounded rather than merely
/// non-blocking.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// The dev-only override for each engine, following the `NEKOTUI_SING_BOX`/`NEKOTUI_XRAY`
/// convention already used by `scripts/run-dev.sh`. In release mode it is deliberately ignored
/// (§11.3), so a packaged product cannot be redirected to an arbitrary binary by the environment.
const ENV_NFQWS: &str = "NEKOTUI_ZAPRET_NFQWS";
const ENV_WINWS: &str = "NEKOTUI_ZAPRET_WINWS";
const ENV_ZAPRETD: &str = "NEKOTUI_ZAPRET_ZAPRETD";

/// Every engine the resolver knows about, in a stable order so `probe_all` is deterministic.
const ALL_KINDS: [RawEngineKind; 3] = [
    RawEngineKind::Winws,
    RawEngineKind::Nfqws,
    RawEngineKind::Zapretd,
];

/// What a probe learned about one engine (handbook §11.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZapretEngineInfo {
    pub kind: RawEngineKind,
    /// Absolute, canonicalized path when the engine is usable; otherwise the bundled location the
    /// engine was expected at, so an error message can name a concrete path.
    pub path: PathBuf,
    /// The engine's own version identifier. Empty when the engine was never executed.
    pub version: String,
    /// The engine is present, runnable and native to this host.
    pub available: bool,
    /// Why the engine is unusable. `None` exactly when [`Self::available`] is `true`.
    pub unavailable_reason: Option<String>,
    /// An upstream `zapret-for-mac` installation was detected that is not ours (§9.5). Informational
    /// only: it never blocks our supervisor, which uses its own label, socket and anchor.
    ///
    /// Answered by `neko-platform::zapret_daemon` (Z4) and only ever `true` on the record of the
    /// engine this host runs — see [`carries_foreign_install`]. On Linux and Windows it is `false`
    /// because the condition cannot arise there, not because it was not checked.
    pub foreign_install_detected: bool,
}

impl ZapretEngineInfo {
    fn absent(kind: RawEngineKind, path: PathBuf, reason: String) -> Self {
        Self {
            kind,
            path,
            version: String::new(),
            available: false,
            unavailable_reason: Some(reason),
            foreign_install_detected: false,
        }
    }

    /// The same record, with §9.5's answer filled in.
    ///
    /// Applied to the unavailable records as well as the usable one: the case the warning exists for
    /// is precisely "upstream is installed *and* our engine is missing", so suppressing it there
    /// would silence it exactly when a user needs it.
    fn with_foreign_install(mut self, detected: bool) -> Self {
        self.foreign_install_detected = detected;
        self
    }

    /// The error `Enable` raises when this engine cannot run the strategy (handbook §9.3 step 4,
    /// §9.6). `None` when the engine is usable.
    #[must_use]
    pub fn unavailable_error(&self) -> Option<PublicError> {
        if self.available {
            return None;
        }
        Some(
            PublicError::new(
                ErrorCode::ZapretEngineUnavailable,
                format!(
                    "the {} raw-tier engine is unavailable",
                    display_name(self.kind)
                ),
            )
            .detail(
                self.unavailable_reason
                    .clone()
                    .unwrap_or_else(|| "the engine is not usable on this host".to_owned()),
            ),
        )
    }
}

/// Locates the raw-tier engines an installation shipped with (handbook §11.3).
#[derive(Debug, Clone)]
pub struct ZapretEngineResolver {
    /// The directory the executables live in; `bin/` is read from under it, exactly as
    /// `SingBoxResolver` does.
    pub install_root: PathBuf,
    /// When set, the bundled path is the only accepted location and the environment override is
    /// ignored (§11.3).
    pub release_mode: bool,
}

impl ZapretEngineResolver {
    #[must_use]
    pub fn new(install_root: impl Into<PathBuf>, release_mode: bool) -> Self {
        Self {
            install_root: install_root.into(),
            release_mode,
        }
    }

    /// Probe one engine.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::ZapretEngineUnavailable`] when an engine is *present but broken* — a
    /// path that cannot be canonicalized, is not a regular file, or a binary that cannot be
    /// executed or answers no version banner. An engine that is merely missing, or that belongs to
    /// a different platform, is reported as `Ok` with `available: false` (§12.4) so that `Enable`
    /// can apply the strategy's tier before deciding whether the absence is fatal (§9.3 step 4).
    pub async fn resolve(&self, kind: RawEngineKind) -> Result<ZapretEngineInfo, PublicError> {
        let expected = self.install_root.join("bin").join(binary_name(kind));
        let host = host_kind();
        // §9.5's question is about *this machine*, so it is asked once per probe and attached to the
        // record it belongs to — the one for the engine this host runs.
        let foreign = carries_foreign_install(kind, host) && foreign_install();

        let Some(host) = host else {
            return Ok(ZapretEngineInfo::absent(
                kind,
                expected,
                "this host has no supported zapret raw-tier engine; only windows, linux and macos are"
                    .to_owned(),
            )
            .with_foreign_install(foreign));
        };
        if host != kind {
            return Ok(ZapretEngineInfo::absent(
                kind,
                expected,
                format!(
                    "{} is the raw-tier engine for {}, but this host is {}",
                    display_name(kind),
                    os_name(kind),
                    os_name(host)
                ),
            )
            .with_foreign_install(foreign));
        }
        // A raw-tier engine drives a kernel-level packet filter, so the platform that lacks a
        // signed driver cannot run one at all (§12.4) — an architectural limit, not a missing file.
        if cfg!(all(windows, target_arch = "aarch64")) {
            return Ok(ZapretEngineInfo::absent(
                kind,
                expected,
                "no signed WinDivert driver for ARM64".to_owned(),
            )
            .with_foreign_install(foreign));
        }

        let env = std::env::var_os(env_override(kind));
        let candidate =
            match candidate_path(kind, &self.install_root, self.release_mode, env.as_deref()) {
                Ok(candidate) => candidate,
                Err(reason) => {
                    return Ok(ZapretEngineInfo::absent(kind, expected, reason)
                        .with_foreign_install(foreign));
                }
            };

        let absolute = std::fs::canonicalize(&candidate).map_err(|error| {
            PublicError::new(
                ErrorCode::ZapretEngineUnavailable,
                format!("cannot resolve the {} engine path", display_name(kind)),
            )
            .detail(error.to_string())
        })?;
        let metadata = std::fs::metadata(&absolute).map_err(|error| {
            PublicError::new(
                ErrorCode::ZapretEngineUnavailable,
                format!("cannot inspect the {} engine", display_name(kind)),
            )
            .detail(error.to_string())
        })?;
        if !metadata.is_file() {
            return Err(PublicError::new(
                ErrorCode::ZapretEngineUnavailable,
                format!(
                    "the {} engine path is not a regular file",
                    display_name(kind)
                ),
            )
            .detail(absolute.display().to_string()));
        }

        let version = probe_version(&absolute, kind).await.map_err(|reason| {
            PublicError::new(
                ErrorCode::ZapretEngineUnavailable,
                format!("cannot read the {} version", display_name(kind)),
            )
            .detail(reason)
        })?;

        Ok(ZapretEngineInfo {
            kind,
            path: absolute,
            version,
            available: true,
            unavailable_reason: None,
            foreign_install_detected: foreign,
        })
    }

    /// Probe every engine for the startup capability summary (handbook §5.1).
    ///
    /// Never fails: a broken engine becomes an unavailable entry, so one bad installation cannot
    /// stop the others from being reported.
    pub async fn probe_all(&self) -> Vec<ZapretEngineInfo> {
        let mut probes = Vec::with_capacity(ALL_KINDS.len());
        for kind in ALL_KINDS {
            let info = match self.resolve(kind).await {
                Ok(info) => info,
                Err(PublicError {
                    message, detail, ..
                }) => {
                    let reason = match detail {
                        Some(detail) => format!("{message} ({detail})"),
                        None => message,
                    };
                    ZapretEngineInfo::absent(
                        kind,
                        self.install_root.join("bin").join(binary_name(kind)),
                        reason,
                    )
                }
            };
            probes.push(info);
        }
        probes
    }
}

/// Whether §9.5's warning belongs on the record for `kind`.
///
/// A `zapret-for-mac` installation is a fact about the machine, not about the engine that was asked
/// about — but the field it lands in is a field of an *engine record*, and the only record whose
/// reader can act on it is the one for the engine this host runs. Attaching it to the other two
/// would report the same machine fact three times and suggest three engines are affected by it.
fn carries_foreign_install(kind: RawEngineKind, host: Option<RawEngineKind>) -> bool {
    host == Some(kind)
}

/// Whether an upstream `zapret-for-mac` installation is present on this host (§9.5).
///
/// `false` off macOS is a fact about the platform rather than a placeholder: the predicate reads the
/// two fixed Darwin paths that upstream's own installer owns, and on a host where that installer
/// cannot exist the condition cannot hold.
// DEPRECATED (ADR-0044): a foreign `zapret-for-mac` install used to be a fact worth reporting while
// that daemon was a placement this product could drive. The daemon path is off the tree, so the
// answer is now uniformly `false` — kept as a function so the call site and its doc stay in place.
const fn foreign_install() -> bool {
    false
}

/// Pick the binary to probe, or explain why there is none (handbook §11.3 lookup order).
///
/// Kept pure and separate from [`ZapretEngineResolver::resolve`] so the order — bundled first, then
/// the dev override, then an explicit failure, and no `PATH` search anywhere — is testable without
/// mutating the process environment.
fn candidate_path(
    kind: RawEngineKind,
    install_root: &Path,
    release_mode: bool,
    env: Option<&OsStr>,
) -> Result<PathBuf, String> {
    let bundled = install_root.join("bin").join(binary_name(kind));
    if bundled.exists() {
        return Ok(bundled);
    }
    if release_mode {
        return Err(format!(
            "bundled {} is missing at {}",
            display_name(kind),
            bundled.display()
        ));
    }
    match env.filter(|value| !value.is_empty()) {
        Some(value) => Ok(PathBuf::from(value)),
        None => Err(format!(
            "{} is not installed at {}; fetch it with `just zapret-dev-setup` or point {} at a binary",
            display_name(kind),
            bundled.display(),
            env_override(kind)
        )),
    }
}

/// Run the engine's version command and return its version identifier.
///
/// `Err` carries a human-readable reason, not a `PublicError`, so the caller owns the error code.
async fn probe_version(binary: &Path, kind: RawEngineKind) -> Result<String, String> {
    let flag = version_flag(kind);
    let mut command = tokio::process::Command::new(binary);
    command
        .arg(flag)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // A binary that ignores `--version` would otherwise outlive the timeout.
        .kill_on_drop(true);
    // The engine's version probe is another console child; see `neko_platform::process`. The async
    // command type re-exports `CommandExt`, so no import is needed here.
    #[cfg(windows)]
    command.creation_flags(neko_platform::process::console_hiding_flags());

    let output = match tokio::time::timeout(PROBE_TIMEOUT, command.output()).await {
        Err(_elapsed) => {
            return Err(format!(
                "`{flag}` did not answer within {} s",
                PROBE_TIMEOUT.as_secs()
            ));
        }
        Ok(Err(error)) => return Err(format!("cannot execute `{flag}`: {error}")),
        Ok(Ok(output)) => output,
    };
    if !output.status.success() {
        return Err(format!("`{flag}` exited with {}", output.status));
    }

    // `nfqws` writes the banner to stdout; `zapretd` to stdout as well. Reading both keeps the
    // probe robust against a build that redirects one of them.
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    parse_version(kind, &text).ok_or_else(|| {
        format!(
            "cannot parse the version banner: {}",
            text.lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("<empty>")
                .trim()
        )
    })
}

/// Extract the version identifier from an engine's banner.
///
/// `nfqws`/`winws` print `<origin> version <value>`; a release build puts a number there, a source
/// build puts a compile timestamp. `zapretd` prints `zapretd <version> (<go> <os>/<arch>)`.
fn parse_version(kind: RawEngineKind, text: &str) -> Option<String> {
    let banner = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?
        .to_owned();
    match kind {
        RawEngineKind::Winws | RawEngineKind::Nfqws => {
            let (_, rest) = banner.split_once(" version ")?;
            let rest = rest.trim();
            let first = rest.split_whitespace().next()?;
            // A release banner leads with a number (`72.13`); a source build leads with a month
            // name. Keeping the whole line in the latter case preserves the only build identity
            // the binary has, instead of fabricating a version that a floor check would then trust.
            if is_numeric_version(first) {
                Some(first.to_owned())
            } else {
                Some(banner)
            }
        }
        RawEngineKind::Zapretd => {
            let rest = banner.strip_prefix("zapretd")?.trim();
            let version = rest.split_whitespace().next()?;
            Some(version.to_owned())
        }
    }
}

/// `72.13` and `72` are versions; `dev` and `Sep` are not.
///
/// Deliberately strict: only digits and dots. A suffixed token such as `72.13-beta` is therefore
/// treated as *not* a version and the banner is kept verbatim, which is the conservative outcome —
/// a compatibility floor should refuse to read a number out of something it does not fully
/// understand rather than compare against a guess.
fn is_numeric_version(token: &str) -> bool {
    !token.is_empty()
        && token.starts_with(|ch: char| ch.is_ascii_digit())
        && token.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
}

/// The file name the engine is installed under, from the one definition on the kind itself.
///
/// Delegated rather than repeated: the CLI's status report names the same files this resolver looks
/// for, and two `match`es over one enum is how those two answers drift.
const fn binary_name(kind: RawEngineKind) -> &'static str {
    kind.binary_name()
}

/// The engine's name as diagnostics spell it. See [`binary_name`].
const fn display_name(kind: RawEngineKind) -> &'static str {
    kind.display_name()
}

const fn os_name(kind: RawEngineKind) -> &'static str {
    match kind {
        RawEngineKind::Winws => "windows",
        RawEngineKind::Nfqws => "linux",
        RawEngineKind::Zapretd => "macos",
    }
}

const fn env_override(kind: RawEngineKind) -> &'static str {
    match kind {
        RawEngineKind::Winws => ENV_WINWS,
        RawEngineKind::Nfqws => ENV_NFQWS,
        RawEngineKind::Zapretd => ENV_ZAPRETD,
    }
}

/// `zapretd` takes `version` as a bare word; the two `winws`-derived binaries take `--version`.
const fn version_flag(kind: RawEngineKind) -> &'static str {
    match kind {
        RawEngineKind::Winws | RawEngineKind::Nfqws => "--version",
        RawEngineKind::Zapretd => "version",
    }
}

/// The raw-tier engine this host would run, or `None` on an unsupported OS.
const fn host_kind() -> Option<RawEngineKind> {
    if cfg!(windows) {
        Some(RawEngineKind::Winws)
    } else if cfg!(target_os = "macos") {
        Some(RawEngineKind::Zapretd)
    } else if cfg!(target_os = "linux") {
        Some(RawEngineKind::Nfqws)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::future::Future;
    use std::sync::Mutex;

    /// The engine this test host runs; every test that touches the disk needs it.
    fn host() -> RawEngineKind {
        host_kind().expect("the test host is one of the three supported platforms")
    }

    /// A kind that is *not* native here, for the wrong-platform branch.
    fn foreign() -> RawEngineKind {
        ALL_KINDS
            .into_iter()
            .find(|kind| *kind != host())
            .expect("at least two kinds exist")
    }

    /// The banner shapes the host engine can print, each paired with the version it must yield.
    ///
    /// The probe is per-engine — `nfqws`/`winws` print `<origin> version <value>` while `zapretd`
    /// prints `zapretd <version> (...)` — so the fixtures travel with the host. Hardcoding one shape
    /// would make the suite pass on Linux and fail on macOS for an unrelated reason.
    ///
    /// Every probe that runs a stand-in engine is `#[cfg(unix)]` (it needs a shell script that can
    /// be marked executable), and these two are the fixtures those probes read, so they are gated
    /// with them rather than left as dead code on Windows.
    #[cfg(unix)]
    fn host_banners() -> Vec<(&'static str, &'static str)> {
        match host() {
            RawEngineKind::Nfqws | RawEngineKind::Winws => vec![
                ("github version 72.13 (abcdef1)", "72.13"),
                (
                    "self-built version Sep 26 2026 12:34:56",
                    "self-built version Sep 26 2026 12:34:56",
                ),
            ],
            RawEngineKind::Zapretd => vec![
                ("zapretd 0.2.0 (go1.24 darwin/arm64)", "0.2.0"),
                ("zapretd dev (go1.24 darwin/arm64)", "dev"),
            ],
        }
    }

    /// The host engine's release-shaped banner and the version it must yield.
    #[cfg(unix)]
    fn host_release_banner() -> (&'static str, &'static str) {
        host_banners()[0]
    }

    fn temp_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "nekotui-zapret-caps-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp root");
        root
    }

    /// Write an executable stand-in for an engine whose only behaviour is the given shell body.
    #[cfg(unix)]
    fn fake_engine(root: &Path, kind: RawEngineKind, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let dir = root.join("bin");
        std::fs::create_dir_all(&dir).expect("bin dir");
        let path = dir.join(binary_name(kind));
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("fake engine");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    /// Write a stand-in for the *host* engine that prints `banner` and exits successfully.
    #[cfg(unix)]
    fn fake_host_engine(root: &Path, banner: &str) -> PathBuf {
        fake_engine(root, host(), &format!("printf '{banner}\\n\\n'"))
    }

    /// Guards every test in this module that drives a tokio runtime.
    ///
    /// tokio reaps child processes through a process-wide mechanism, so when the test harness runs
    /// several `#[tokio::test]` runtimes at once and more than one of them spawns a child, a
    /// child-exit notification can be delivered to the wrong runtime. The observable effect is not
    /// a wrong answer but a *missing* one: `output()` never resolves and only the probe's own
    /// timeout ends the wait, which makes the suite slow and intermittently red. Production has a
    /// single runtime per process, so this is a property of the harness, not of the probe; running
    /// one runtime at a time here removes it. Verified: 25/25 pass serially and the failures are
    /// non-deterministic in both identity and count when run in parallel.
    static SPAWN_LOCK: Mutex<()> = Mutex::new(());

    /// Drive one probe scenario to completion on a private runtime, alone in the process.
    fn probe<F: Future>(future: F) -> F::Output {
        let _guard = SPAWN_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a current-thread runtime")
            .block_on(future)
    }

    // ---------------------------------------------------------------------------------------
    // Static tables
    // ---------------------------------------------------------------------------------------

    #[test]
    fn every_kind_has_a_distinct_binary_a_distinct_override_and_a_version_command() {
        let names: Vec<&str> = ALL_KINDS.iter().copied().map(binary_name).collect();
        let envs: Vec<&str> = ALL_KINDS.iter().copied().map(env_override).collect();
        let flags: Vec<&str> = ALL_KINDS.iter().copied().map(version_flag).collect();
        assert_eq!(names, vec!["winws.exe", "nfqws", "zapretd"]);
        assert_eq!(envs, vec![ENV_WINWS, ENV_NFQWS, ENV_ZAPRETD]);
        // `zapretd` is a Go CLI with subcommands, the other two are zapret's getopt binaries.
        assert_eq!(flags, vec!["--version", "--version", "version"]);
        assert_eq!(
            names
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            ALL_KINDS.len()
        );
    }

    #[test]
    fn the_host_engine_matches_this_platform() {
        let expected = if cfg!(windows) {
            RawEngineKind::Winws
        } else if cfg!(target_os = "macos") {
            RawEngineKind::Zapretd
        } else {
            RawEngineKind::Nfqws
        };
        assert_eq!(host_kind(), Some(expected));
    }

    // ---------------------------------------------------------------------------------------
    // §9.5 — a foreign installation is reported, never adopted
    // ---------------------------------------------------------------------------------------

    #[test]
    fn only_the_host_engines_record_carries_the_foreign_install_warning() {
        // The warning is a fact about the machine, so a naive implementation would set it on all
        // three records and a user would read "a foreign install affects nfqws, winws and zapretd".
        assert!(carries_foreign_install(host(), Some(host())));
        assert!(
            !carries_foreign_install(foreign(), Some(host())),
            "a foreign install is not a fact about the engine this host does not run"
        );
        assert!(
            !carries_foreign_install(host(), None),
            "a host with no supported engine has no engine record to warn about"
        );
    }

    #[test]
    fn the_host_engines_record_reports_the_machines_own_answer() {
        // Asserts the *wiring*, not the machine's state: whether upstream is installed is a property
        // of whoever runs the suite, so the claim has to be "the resolver reports what §9.5's
        // predicate says" rather than a hard-coded `false` that would pass on a clean machine and
        // fail on a developer's.
        probe(async {
            let root = temp_root("foreign-install");
            let resolver = ZapretEngineResolver::new(&root, true);
            let info = resolver.resolve(host()).await.expect("not an error");
            assert_eq!(info.foreign_install_detected, foreign_install());
        });
    }

    #[test]
    fn an_absent_engine_still_reports_a_foreign_install() {
        // The case the warning exists for is "upstream is installed *and* our engine is missing", so
        // suppressing it on the unavailable paths would silence it exactly when it matters. This
        // asserts the flag survives `absent`, independently of what the machine actually has.
        let info = ZapretEngineInfo::absent(
            RawEngineKind::Zapretd,
            PathBuf::from("/opt/zapretd"),
            "gone".to_owned(),
        )
        .with_foreign_install(true);
        assert!(!info.available);
        assert!(info.foreign_install_detected);
    }

    // ---------------------------------------------------------------------------------------
    // The lookup order (§11.3)
    // ---------------------------------------------------------------------------------------

    #[test]
    fn the_bundled_binary_wins_over_the_dev_override() {
        let root = temp_root("bundled-wins");
        let bundled = root.join("bin").join(binary_name(RawEngineKind::Nfqws));
        std::fs::create_dir_all(bundled.parent().expect("bin")).expect("bin dir");
        std::fs::write(&bundled, b"x").expect("bundled");
        let override_path = root.join("elsewhere");
        std::fs::write(&override_path, b"y").expect("override");

        let chosen = candidate_path(
            RawEngineKind::Nfqws,
            &root,
            false,
            Some(override_path.as_os_str()),
        )
        .expect("a candidate");
        assert_eq!(chosen, bundled);
    }

    #[test]
    fn a_dev_override_is_used_only_when_the_bundle_is_absent() {
        let root = temp_root("dev-override");
        let override_path = root.join("elsewhere");
        std::fs::write(&override_path, b"y").expect("override");

        let chosen = candidate_path(
            RawEngineKind::Nfqws,
            &root,
            false,
            Some(override_path.as_os_str()),
        )
        .expect("the override is a candidate");
        assert_eq!(chosen, override_path);
    }

    #[test]
    fn release_mode_ignores_the_dev_override_and_never_searches_the_path() {
        let root = temp_root("release-mode");
        let override_path = root.join("elsewhere");
        std::fs::write(&override_path, b"y").expect("override");

        let reason = candidate_path(
            RawEngineKind::Nfqws,
            &root,
            true,
            Some(override_path.as_os_str()),
        )
        .expect_err("a release build must not honour an environment override");
        assert!(reason.contains("bundled nfqws is missing"), "{reason}");
    }

    #[test]
    fn an_empty_override_is_treated_as_absent() {
        let root = temp_root("empty-override");
        let reason = candidate_path(RawEngineKind::Nfqws, &root, false, Some(OsStr::new("")))
            .expect_err("an empty override names no binary");
        assert!(reason.contains("NEKOTUI_ZAPRET_NFQWS"), "{reason}");
        // The bundled location is spelled with the host's separators (`bin/nfqws` where the
        // engine runs, `bin\nfqws` on Windows), so it is rebuilt the way `candidate_path`
        // builds it instead of being written out with one platform's separator.
        let bundled = root.join("bin").join(binary_name(RawEngineKind::Nfqws));
        assert!(reason.contains(&bundled.display().to_string()), "{reason}");
    }

    // ---------------------------------------------------------------------------------------
    // Unusable engines are facts, not errors (§12.4)
    // ---------------------------------------------------------------------------------------

    #[test]
    fn an_engine_for_another_platform_is_unavailable_without_touching_the_disk() {
        probe(async {
            let root = temp_root("wrong-platform");
            let resolver = ZapretEngineResolver::new(&root, false);
            let info = resolver.resolve(foreign()).await.expect("not an error");
            assert!(!info.available);
            assert!(info.version.is_empty(), "an unprobed engine has no version");
            let reason = info.unavailable_reason.as_deref().expect("a reason");
            assert!(reason.contains(os_name(foreign())), "{reason}");
            assert!(reason.contains(os_name(host())), "{reason}");
            assert!(info.unavailable_error().is_some());
        });
    }

    #[test]
    fn a_missing_engine_names_its_expected_path_and_how_to_get_it() {
        probe(async {
            let root = temp_root("missing");
            let resolver = ZapretEngineResolver::new(&root, false);
            let info = resolver.resolve(host()).await.expect("not an error");
            assert!(!info.available);
            assert_eq!(info.path, root.join("bin").join(binary_name(host())));
            let reason = info.unavailable_reason.expect("a reason");
            assert!(reason.contains("just zapret-dev-setup"), "{reason}");
            assert!(reason.contains(env_override(host())), "{reason}");
        });
    }

    #[test]
    fn a_release_build_reports_the_missing_bundle_rather_than_the_override() {
        probe(async {
            let root = temp_root("release-missing");
            let resolver = ZapretEngineResolver::new(&root, true);
            let info = resolver.resolve(host()).await.expect("not an error");
            assert!(!info.available);
            let reason = info.unavailable_reason.expect("a reason");
            assert!(reason.contains("bundled"), "{reason}");
            assert!(
                !reason.contains(env_override(host())),
                "release mode must not advertise a dev override: {reason}"
            );
        });
    }

    #[test]
    fn the_unavailable_error_is_the_contract_code_and_carries_the_reason() {
        probe(async {
            let root = temp_root("error-code");
            let resolver = ZapretEngineResolver::new(&root, false);
            let info = resolver.resolve(host()).await.expect("not an error");
            let error = info
                .unavailable_error()
                .expect("an error for an unusable engine");
            assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
            assert!(
                !error.retryable,
                "§9.6: unavailable engines are not retryable"
            );
            assert_eq!(error.detail.as_deref(), info.unavailable_reason.as_deref());
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_usable_engine_reports_no_error() {
        probe(async {
            let root = temp_root("no-error");
            let (banner, _) = host_release_banner();
            fake_host_engine(&root, banner);
            let resolver = ZapretEngineResolver::new(&root, true);
            let info = resolver.resolve(host()).await.expect("probe");
            assert!(info.available);
            assert!(info.unavailable_error().is_none());
        });
    }

    // ---------------------------------------------------------------------------------------
    // The probe itself
    // ---------------------------------------------------------------------------------------

    #[cfg(unix)]
    #[test]
    fn a_release_banner_yields_the_engines_own_version_and_an_absolute_path() {
        probe(async {
            let root = temp_root("release-banner");
            let (banner, expected) = host_release_banner();
            fake_host_engine(&root, banner);
            let resolver = ZapretEngineResolver::new(&root, true);
            let info = resolver.resolve(host()).await.expect("probe");
            assert!(info.available);
            assert_eq!(info.version, expected);
            assert!(info.path.is_absolute());
            assert!(info.path.ends_with(binary_name(host())));
            assert!(info.unavailable_reason.is_none());
        });
    }

    /// Only `nfqws`/`winws` can be built without a version stamp, so this shape exists on the two
    /// platforms that compile zapret from source. The pure `parse_version` test below covers it
    /// everywhere regardless.
    #[cfg(all(unix, any(target_os = "linux", windows)))]
    #[test]
    fn a_source_build_keeps_its_build_stamp_instead_of_a_number() {
        probe(async {
            let root = temp_root("self-built");
            let (banner, expected) = host_banners()[1];
            fake_host_engine(&root, banner);
            let resolver = ZapretEngineResolver::new(&root, true);
            let info = resolver.resolve(host()).await.expect("probe");
            assert!(info.available);
            // Z3 builds `nfqws` from source, so this is the expected local shape. It must stay
            // identifiable as a build stamp: a floor check that read "Sep" as a version would be
            // wrong.
            assert_eq!(info.version, expected);
            assert!(info.version.contains("self-built"), "{}", info.version);
            assert!(info.version.contains("Sep 26 2026"), "{}", info.version);
            assert!(!is_numeric_version(&info.version));
        });
    }

    #[cfg(unix)]
    #[test]
    fn the_banner_may_arrive_on_stderr() {
        probe(async {
            let root = temp_root("stderr-banner");
            let (banner, expected) = host_release_banner();
            fake_engine(&root, host(), &format!("printf '{banner}\\n\\n' >&2"));
            let resolver = ZapretEngineResolver::new(&root, true);
            let info = resolver.resolve(host()).await.expect("probe");
            assert_eq!(info.version, expected);
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_binary_that_fails_its_version_command_is_an_error() {
        probe(async {
            let root = temp_root("nonzero");
            fake_engine(&root, host(), "exit 3");
            let resolver = ZapretEngineResolver::new(&root, true);
            let error = resolver
                .resolve(host())
                .await
                .expect_err("a broken engine is an error, not a silent absence");
            assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
            assert!(
                error
                    .detail
                    .as_deref()
                    .unwrap_or_default()
                    .contains("exited"),
                "{error:?}"
            );
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_binary_that_answers_nothing_is_an_error() {
        probe(async {
            let root = temp_root("garbage");
            fake_engine(&root, host(), "printf 'not a version banner\\n'");
            let resolver = ZapretEngineResolver::new(&root, true);
            let error = resolver
                .resolve(host())
                .await
                .expect_err("unparseable banner");
            assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
            assert!(
                error
                    .detail
                    .as_deref()
                    .unwrap_or_default()
                    .contains("cannot parse the version banner"),
                "{error:?}"
            );
        });
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_that_never_answers_is_bounded_by_the_probe_timeout() {
        probe(async {
            let root = temp_root("hang");
            // `exec` so the timeout kills the sleeper itself rather than orphaning it.
            fake_engine(&root, host(), "exec sleep 30");
            let resolver = ZapretEngineResolver::new(&root, true);
            let started = std::time::Instant::now();
            let error = resolver
                .resolve(host())
                .await
                .expect_err("a hang is an error");
            assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the probe must be bounded, took {:?}",
                started.elapsed()
            );
            assert!(
                error
                    .detail
                    .as_deref()
                    .unwrap_or_default()
                    .contains("did not answer"),
                "{error:?}"
            );
        });
    }

    #[test]
    fn a_path_that_is_not_a_regular_file_is_an_error() {
        probe(async {
            let root = temp_root("directory");
            std::fs::create_dir_all(root.join("bin").join(binary_name(host())))
                .expect("a directory");
            let resolver = ZapretEngineResolver::new(&root, true);
            let error = resolver
                .resolve(host())
                .await
                .expect_err("a directory is not an engine");
            assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
            assert!(error.message.contains("not a regular file"), "{error:?}");
        });
    }

    // ---------------------------------------------------------------------------------------
    // probe_all (§5.1)
    // ---------------------------------------------------------------------------------------

    #[test]
    fn probe_all_reports_every_engine_in_a_stable_order() {
        probe(async {
            let root = temp_root("probe-all");
            let resolver = ZapretEngineResolver::new(&root, true);
            let probes = resolver.probe_all().await;
            let kinds: Vec<RawEngineKind> = probes.iter().map(|info| info.kind).collect();
            assert_eq!(kinds, ALL_KINDS.to_vec());
            for info in &probes {
                assert!(
                    !info.available,
                    "{:?} cannot exist in an empty root",
                    info.kind
                );
                assert!(info.unavailable_reason.is_some());
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn probe_all_still_lists_a_broken_engine_instead_of_failing() {
        probe(async {
            let root = temp_root("probe-all-broken");
            fake_engine(&root, host(), "exit 1");
            let resolver = ZapretEngineResolver::new(&root, true);
            let probes = resolver.probe_all().await;
            assert_eq!(probes.len(), ALL_KINDS.len());
            let broken = probes
                .iter()
                .find(|info| info.kind == host())
                .expect("the host engine is listed");
            // `probe_all` must not propagate: one broken binary cannot hide the other two engines.
            assert!(!broken.available);
            assert!(
                broken
                    .unavailable_reason
                    .as_deref()
                    .unwrap_or_default()
                    .contains("cannot read the"),
                "{broken:?}"
            );
        });
    }

    // ---------------------------------------------------------------------------------------
    // Version parsing
    // ---------------------------------------------------------------------------------------

    #[test]
    fn the_two_nfqws_banner_shapes_are_told_apart() {
        assert_eq!(
            parse_version(RawEngineKind::Nfqws, "github version 72.13 (abcdef1)\n\n").as_deref(),
            Some("72.13")
        );
        assert_eq!(
            parse_version(RawEngineKind::Nfqws, "github version 72 (abcdef1)\n").as_deref(),
            Some("72")
        );
        assert_eq!(
            parse_version(
                RawEngineKind::Nfqws,
                "self-built version Sep 26 2026 12:34:56\n\n"
            )
            .as_deref(),
            Some("self-built version Sep 26 2026 12:34:56")
        );
    }

    #[test]
    fn a_zapretd_banner_yields_the_build_version() {
        assert_eq!(
            parse_version(
                RawEngineKind::Zapretd,
                "zapretd 0.2.0 (go1.24 darwin/arm64)\n"
            )
            .as_deref(),
            Some("0.2.0")
        );
        // Upstream's unstamped default; it is not a number and must not be treated as one.
        assert_eq!(
            parse_version(
                RawEngineKind::Zapretd,
                "zapretd dev (go1.24 darwin/arm64)\n"
            )
            .as_deref(),
            Some("dev")
        );
    }

    #[test]
    fn a_banner_that_is_not_a_banner_is_rejected() {
        assert!(parse_version(RawEngineKind::Nfqws, "").is_none());
        assert!(parse_version(RawEngineKind::Nfqws, "\n\n").is_none());
        assert!(parse_version(RawEngineKind::Nfqws, "Usage: nfqws [options]\n").is_none());
        assert!(parse_version(RawEngineKind::Zapretd, "zaprctl 0.2.0\n").is_none());
        assert!(parse_version(RawEngineKind::Zapretd, "").is_none());
    }

    #[test]
    fn the_numeric_version_test_accepts_digits_and_rejects_words() {
        for good in ["72", "72.13", "0.2.0", "1.13.21"] {
            assert!(is_numeric_version(good), "{good} should be numeric");
        }
        for bad in ["", "dev", "Sep", "version", "-1", "v72", "72.13-beta"] {
            assert!(!is_numeric_version(bad), "{bad} should not be numeric");
        }
    }

    #[test]
    fn an_absent_engine_carries_no_version_and_a_reason() {
        let info = ZapretEngineInfo::absent(
            RawEngineKind::Nfqws,
            PathBuf::from("/opt/nfqws"),
            "gone".to_owned(),
        );
        assert!(!info.available);
        assert!(info.version.is_empty());
        assert_eq!(info.unavailable_reason.as_deref(), Some("gone"));
        assert_eq!(info.path, PathBuf::from("/opt/nfqws"));
        assert!(!info.foreign_install_detected);
    }

    #[test]
    fn the_constructor_is_the_only_place_the_two_fields_come_from() {
        let resolver = ZapretEngineResolver::new(OsString::from("/opt/nekotui"), true);
        assert_eq!(resolver.install_root, PathBuf::from("/opt/nekotui"));
        assert!(resolver.release_mode);
    }
}
