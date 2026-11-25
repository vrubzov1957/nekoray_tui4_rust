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
mod tests;
