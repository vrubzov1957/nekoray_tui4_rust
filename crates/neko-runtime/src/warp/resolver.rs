//! Finding `usque` — **deprecated** (`ADR-0203`, iteration 74).
//!
//! MASQUE no longer runs on `usque`: the Xray sidecar renders it, and `UsqueResolver` is reached only
//! when `AppConfig::warp_masque_engine = "usque"` asks for the transitional rollback. This module is
//! kept for exactly one release and then deleted together with that flag, `AppConfig::usque_path`,
//! `neko_domain::WarpEngineKind::Usque`, and the `usque` renderer in [`crate::warp::spec`]. Until
//! then it is the deliberate mirror of [`crate::xray::XrayResolver`], and the mirror is the point: WARP
//! is the second external process this product runs alongside its own, and a *second* way of answering
//! "where is that binary and what version is it" is a second set of failure modes. The search order,
//! the release-mode rule and the error wording are the same, so a reader who knows how Xray is found
//! knows how `usque` is found, and a change to one is a change to both.
//!
//! # The search order, and why it stops where it stops
//!
//! `AppConfig::usque_path` → `<install_root>/bin/usque[.exe]` → `NEKOTUI_USQUE` **in dev mode only**.
//!
//! The `PATH` is deliberately not searched. ADR-0015 decision 7 settled this for Xray: a released
//! product must run the binary that shipped beside it, not whatever happens to be earlier in the
//! environment, because the two would differ in version and the user would be debugging a WARP tunnel
//! against a WARP client they did not install. `usque` is in the release archive for the same reason
//! Xray is (handbook §20.1): it is the binary the emergency channel is made of.
//!
//! # Missing is not an error
//!
//! [`UsqueResolver::resolve_optional`] answers `Ok(None)` when nothing is found. That is an ordinary
//! state with an ordinary remedy (`nekotui warp setup` after installing, or a `usque_path` in the
//! config), not a failure to report and never a panic. It becomes
//! [`ErrorCode::WarpEngineUnavailable`] at the moment something tries to *use* it, which is where the
//! user has an action to take. Since `ADR-0203` nothing on the default path tries: a missing `usque`
//! is not a WARP defect.
//!
//! **The whole module is deprecated.** The inner `allow` is deliberate and local: every item here is
//! about the engine being retired, so its own internals referencing that engine is the expected state,
//! not a finding. Callers outside the module still get the warning.

#![allow(deprecated)]

use neko_domain::{ErrorCode, PublicError};
use neko_platform::AppConfig;
use std::path::{Path, PathBuf};

/// The development-only override, mirroring `NEKOTUI_XRAY` (ADR-0015 decision 7).
///
/// Deprecated with the engine it names (`ADR-0203`): kept one release so a rollback recipe that sets
/// it still works, then removed with [`UsqueResolver`].
#[deprecated(
    since = "0.1.74",
    note = "the WARP engine is Xray (`ADR-0203`); NEKOTUI_USQUE is removed next release"
)]
pub const ENV_OVERRIDE: &str = "NEKOTUI_USQUE";

/// Where the engine is and what it says it is.
///
/// Deprecated (`ADR-0203`); removed with [`UsqueResolver`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[deprecated(
    since = "0.1.74",
    note = "the WARP engine is Xray (`ADR-0203`); usque resolution is removed next release"
)]
pub struct UsqueInfo {
    pub path: PathBuf,
    /// The `v`-stripped version string, as `usque version` prints it.
    pub version: String,
}

/// The ordered search for `usque`. Cheap to build, holds no state.
///
/// Deprecated (`ADR-0203`): the product's WARP engine is Xray for both transports. This resolver
/// answers only the transitional rollback question, and `doctor` treats its absence as an optional
/// capability rather than a missing engine. Scheduled for removal in the release after `0.1.74`.
#[derive(Debug, Clone)]
#[deprecated(
    since = "0.1.74",
    note = "the WARP engine is Xray (`ADR-0203`); usque resolution is removed next release"
)]
pub struct UsqueResolver {
    pub install_root: PathBuf,
    pub release_mode: bool,
}

impl UsqueResolver {
    /// Find the engine, or answer that there is none.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] when a candidate path was named — by config or by environment — and
    /// does not exist, because a configured path that is wrong is a mistake the user wants named
    /// rather than a fallback to a different binary. [`ErrorCode::ExternalProcessFailed`] when the
    /// candidate exists but does not run, or prints nothing this function recognises as a version.
    #[deprecated(
        since = "0.1.74",
        note = "the WARP engine is Xray (`ADR-0203`); usque resolution is removed next release"
    )]
    #[allow(deprecated)]
    pub fn resolve_optional(&self, cfg: &AppConfig) -> Result<Option<UsqueInfo>, PublicError> {
        self.resolve_with_env(cfg, std::env::var_os(ENV_OVERRIDE))
    }

    /// [`Self::resolve_optional`] with the development override supplied by the caller.
    ///
    /// The environment is read exactly once, in [`Self::resolve_optional`], and threaded in here, so
    /// the *search order* — which is the part that decides which binary runs — is testable without
    /// mutating a process-global. This workspace forbids `unsafe` (so `set_var` is out), and tests
    /// that write process globals are order-dependent besides: two of them running concurrently see
    /// each other's value, and the resulting failure names neither.
    #[allow(deprecated)]
    fn resolve_with_env(
        &self,
        cfg: &AppConfig,
        override_path: Option<std::ffi::OsString>,
    ) -> Result<Option<UsqueInfo>, PublicError> {
        let candidate =
            if let Some(path) = cfg.usque_path.as_deref().filter(|v| !v.trim().is_empty()) {
                Some(PathBuf::from(path))
            } else {
                let bundled = self.install_root.join("bin").join(if cfg!(windows) {
                    "usque.exe"
                } else {
                    "usque"
                });
                if bundled.exists() {
                    Some(bundled)
                } else if !self.release_mode {
                    override_path.map(PathBuf::from)
                } else {
                    None
                }
            };
        let Some(candidate) = candidate else {
            return Ok(None);
        };
        let absolute = std::fs::canonicalize(&candidate).map_err(|error| {
            PublicError::new(
                ErrorCode::NotFound,
                "the usque binary cannot be resolved",
            )
            .detail(format!(
                "{}: {error}; set `usque_path` in the config or install `bin/usque` beside the app",
                candidate.display()
            ))
        })?;
        inspect(&absolute).map(Some)
    }

    /// [`Self::resolve_optional`], but a missing engine is the user-facing error rather than `None`.
    ///
    /// The message names all three places to look, because "WARP is unavailable" without a remedy is
    /// the kind of notice users learn to ignore.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WarpEngineUnavailable`] when nothing was found, plus whatever
    /// [`Self::resolve_optional`] returns for a candidate that exists and misbehaves.
    #[allow(deprecated)]
    pub fn require(&self, cfg: &AppConfig) -> Result<UsqueInfo, PublicError> {
        self.resolve_optional(cfg)?.ok_or_else(|| {
            PublicError::new(
                ErrorCode::WarpEngineUnavailable,
                "the WARP engine is not installed",
            )
            .detail(
                "looked for `usque_path` in the config, then bin/usque beside the app, then \
                 NEKOTUI_USQUE in a development build; install the release bundle, or point \
                 `usque_path` at the binary",
            )
        })
    }
}

/// Run the engine's own version command and parse what it prints.
///
/// `usque version` and **not** `usque --version`: measured on the pinned v4.2.1 binary, the long form
/// prints `Error: unknown flag: --version` and exits 1, while the subcommand prints
/// `usque version: v4.2.1`. `ADR-0078` decision 2 records it so it is not re-learned by running the
/// wrong flag against a resolver that would report the failure as "the engine does not work".
///
/// The parser accepts the version anywhere in the first line that carries a `v`-prefixed token, so it
/// does not break on the commit and build-date lines the banner also prints.
fn inspect(path: &Path) -> Result<UsqueInfo, PublicError> {
    let mut command = std::process::Command::new(path);
    command.arg("version");
    // Probing the engine must not flash a console window on Windows; see `neko_platform::process`.
    neko_platform::process::no_console_window(&mut command);
    let output = command.output().map_err(|error| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "failed to execute `usque version`",
        )
        .detail(format!("{}: {error}", path.display()))
    })?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        return Err(
            PublicError::new(ErrorCode::ExternalProcessFailed, "`usque version` failed")
                .detail(crate::warp::redact::redact(&text)),
        );
    }
    // The token must *both* start with `v` and continue with a digit, and the two conditions have to
    // be checked together: `find_map` commits to the first candidate its closure returns `Some` for,
    // so filtering afterwards would throw away the whole line because the banner's word `version`
    // is not a version number. This was caught by the test below against the real three-line banner,
    // where the first `v`-token is `version:`.
    let version = text.lines().find_map(|line| {
        if !line.to_ascii_lowercase().contains("usque") {
            return None;
        }
        line.split_whitespace().find_map(|field| {
            let digits = field.strip_prefix('v')?;
            if digits.starts_with(|c: char| c.is_ascii_digit()) {
                Some(digits.trim_end_matches(['.', ',']).to_owned())
            } else {
                None
            }
        })
    });
    let Some(version) = version else {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "cannot parse the usque version banner",
        )
        .detail(crate::warp::redact::redact(&text)));
    };
    Ok(UsqueInfo {
        path: path.to_path_buf(),
        version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warp::fake_usque;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nekotui-warp-resolver-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn config_with_usque(path: Option<&str>) -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.usque_path = path.map(str::to_owned);
        cfg
    }

    /// The banner's second word is `version`, which is a `v`-token that is not a version number.
    /// A parser that finds the first `v`-token and filters afterwards rejects the real banner; this
    /// is the case that made the predicate explicit.
    #[test]
    fn the_banner_is_not_confused_by_its_own_word_version() {
        let dir = scratch("word-version");
        // Unquoted on purpose: `cmd.exe`'s `echo` prints quotes literally, while `sh` does not, so a
        // quoted body would make this fixture mean two different things on the two hosts.
        let path = fake_usque(&dir, "echo usque version: v4.2.1");
        assert_eq!(
            inspect(&path).expect("the real banner parses").version,
            "4.2.1"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_line_without_a_version_number_is_refused() {
        let dir = scratch("no-version");
        for body in [
            "echo usque version: unknown",
            "echo usque version: vNext",
            "echo usque",
            "echo 4.2.1",
        ] {
            let path = fake_usque(&dir, body);
            assert!(
                inspect(&path).is_err(),
                "{body:?} must not produce a version: the banner has to name one"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_version_banner_is_parsed_and_the_v_is_stripped() {
        let dir = scratch("version");
        let path = fake_usque(
            &dir,
            "echo usque version: v4.2.1\necho Commit: 6aa03fc9\necho Build Date: 2026-07-20T06:44:04Z",
        );
        let info = inspect(&path).expect("the banner parses");
        assert_eq!(info.version, "4.2.1");
        assert!(
            !info.version.starts_with('v'),
            "the prefix is stripped once"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_configured_path_is_used_and_a_wrong_one_is_named() {
        let dir = scratch("configured");
        let path = fake_usque(&dir, "echo usque version: v4.2.1");
        let resolver = UsqueResolver {
            // Deliberately empty: the config alone must decide, or the bundled candidate wins and
            // this test would pass for the wrong reason.
            install_root: dir.join("nowhere"),
            release_mode: false,
        };
        let found = resolver
            .resolve_optional(&config_with_usque(Some(path.to_str().expect("utf-8 path"))))
            .expect("resolve")
            .expect("the configured engine exists");
        assert_eq!(found.path, std::fs::canonicalize(&path).expect("canonical"));

        let missing = resolver
            .resolve_optional(&config_with_usque(Some("/definitely/not/here/usque")))
            .expect_err("a configured path that does not exist is named");
        assert_eq!(missing.code, ErrorCode::NotFound);
        assert!(
            missing
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("usque_path"),
            "the remedy has to be in the message: {missing:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The search order is the thing that decides *which* binary runs, so it is asserted rather than
    /// assumed. The override is threaded in instead of set: this workspace forbids `unsafe`, and two
    /// tests writing one process-global would see each other's value anyway.
    #[test]
    fn the_search_order_is_config_then_bundled_then_the_dev_override() {
        let dir = scratch("precedence");
        let bundled = fake_usque(&dir.join("bin"), "echo usque version: v4.9.9");
        let elsewhere = fake_usque(&dir.join("env"), "echo usque version: v0.0.1");
        let override_value = Some(elsewhere.as_os_str().to_owned());

        // Bundled beats the override: a shipped binary is never displaced by an environment variable.
        //
        // Windows is left out of this half because the bundled slot is spelled `bin/usque.exe` there,
        // and a test can only execute a script (`.cmd`), never an image with that name. The ordering
        // itself is platform-independent; the two halves below still exercise it on every host.
        #[cfg(not(windows))]
        {
            let found = UsqueResolver {
                install_root: dir.clone(),
                release_mode: false,
            }
            .resolve_with_env(&AppConfig::default(), override_value.clone())
            .expect("resolve")
            .expect("the bundled engine exists");
            assert_eq!(found.version, "4.9.9", "the shipped binary wins");
            assert_eq!(
                found.path,
                std::fs::canonicalize(&bundled).expect("canonical")
            );
        }

        // With no bundled binary, the override is what a development build uses.
        let found = UsqueResolver {
            install_root: dir.join("no-bin-here"),
            release_mode: false,
        }
        .resolve_with_env(&AppConfig::default(), override_value)
        .expect("resolve")
        .expect("the override exists");
        assert_eq!(found.version, "0.0.1");

        // And the config beats both.
        let configured = UsqueResolver {
            install_root: dir.clone(),
            release_mode: false,
        }
        .resolve_with_env(
            &config_with_usque(Some(bundled.to_str().expect("utf-8 path"))),
            Some(elsewhere.as_os_str().to_owned()),
        )
        .expect("resolve")
        .expect("the configured engine exists");
        assert_eq!(
            configured.path,
            std::fs::canonicalize(&bundled).expect("canonical")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-0015 decision 7: a released product runs the binary that shipped beside it, never
    /// whatever the environment points at.
    #[test]
    fn release_mode_never_reads_the_environment() {
        let dir = scratch("release");
        let elsewhere = fake_usque(&dir.join("env"), "echo usque version: v0.0.1");
        let found = UsqueResolver {
            install_root: dir.join("no-bin-here"),
            release_mode: true,
        }
        .resolve_with_env(
            &AppConfig::default(),
            Some(elsewhere.as_os_str().to_owned()),
        )
        .expect("resolve");
        assert!(found.is_none(), "a release build ignores the override");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_engine_is_none_from_resolve_and_an_error_from_require() {
        let dir = scratch("absent");
        let resolver = UsqueResolver {
            install_root: dir.clone(),
            release_mode: true,
        };
        assert!(
            resolver
                .resolve_optional(&AppConfig::default())
                .expect("resolve")
                .is_none()
        );
        let error = resolver
            .require(&AppConfig::default())
            .expect_err("require turns absence into the user-facing code");
        assert_eq!(error.code, ErrorCode::WarpEngineUnavailable);
        let detail = error.detail.as_deref().unwrap_or_default().to_owned();
        assert!(
            detail.contains("usque_path") && detail.contains("NEKOTUI_USQUE"),
            "the message must name both ways to fix it, got {detail:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_engine_that_does_not_run_is_an_error_not_an_empty_table() {
        let dir = scratch("broken");
        std::fs::create_dir_all(&dir).expect("dir");
        // A file with the right name and no execute bit: the failure a truncated download leaves.
        let path = dir.join("usque");
        std::fs::write(&path, "not a program").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        }
        let error = inspect(&path).expect_err("a non-executable file is not an engine");
        assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_silent_engine_is_refused_rather_than_versioned_as_empty() {
        let dir = scratch("silent");
        let path = fake_usque(&dir, "exit 0");
        let error = inspect(&path).expect_err("no banner means no version");
        assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
        assert!(
            error.message.contains("version"),
            "the message has to say what could not be read"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
