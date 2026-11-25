//! Engine kind → binary path: one precedence for every sidecar engine.
//!
//! # Why a resolver and not a field per engine
//!
//! Until iteration 78 the actor held an `XrayResolver` and the question "which binary" was a
//! constant. With two engines it becomes a lookup, and the lookup has to answer the same way for
//! both: `=== configuration → bundled bin/ → environment ===` (the environment level is development
//! only, exactly as the sing-box and Xray resolvers already do it). A second copy of that precedence
//! is how `sing-box-lx` would come to be found in one build and not another.
//!
//! # Missing is an error, never a fallback
//!
//! A missing `sing-box-lx` must not degrade to plain `WireGuard` or to Xray: both would render a
//! config that starts and never carries traffic, which is the one failure a user cannot diagnose from
//! the outside. The refusal names the binary and the two ways to provide it (`ADR-0209`).

use crate::xray::{XrayInfo, XrayResolver};
use neko_domain::{ErrorCode, PublicError, SidecarEngineKind};
use neko_platform::AppConfig;
use std::path::{Path, PathBuf};

/// A resolved sidecar binary and the version it reported.
#[derive(Debug, Clone)]
pub struct SidecarInfo {
    pub engine: SidecarEngineKind,
    pub path: PathBuf,
    pub version: String,
}

/// Where sidecar binaries are looked up.
#[derive(Debug, Clone)]
pub struct SidecarResolver {
    pub install_root: PathBuf,
    pub release_mode: bool,
}

impl SidecarResolver {
    /// The binary for `engine`, or a refusal that names it.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::NotFound`] when no candidate exists, [`ErrorCode::ExternalProcessFailed`] when a
    /// candidate exists but cannot report its version (a truncated download is the usual cause).
    pub fn resolve(
        &self,
        engine: SidecarEngineKind,
        cfg: &AppConfig,
    ) -> Result<SidecarInfo, PublicError> {
        self.resolve_optional(engine, cfg)?
            .ok_or_else(|| missing(engine))
    }

    /// The binary for `engine`, when this installation has one.
    ///
    /// # Errors
    ///
    /// The same as [`Self::resolve`] for a candidate that exists but is unusable — "not installed" and
    /// "installed but broken" are different answers, and collapsing them would make a truncated
    /// download look like a missing one.
    pub fn resolve_optional(
        &self,
        engine: SidecarEngineKind,
        cfg: &AppConfig,
    ) -> Result<Option<SidecarInfo>, PublicError> {
        match engine {
            SidecarEngineKind::Xray => {
                let resolver = XrayResolver {
                    install_root: self.install_root.clone(),
                    release_mode: self.release_mode,
                };
                Ok(resolver
                    .resolve_optional(cfg)?
                    .map(|info: XrayInfo| SidecarInfo {
                        engine,
                        path: info.path,
                        version: info.version,
                    }))
            }
            SidecarEngineKind::SingBoxLx => self.resolve_sing_box_lx(cfg).map(Some),
            SidecarEngineKind::Mieru => self.resolve_mieru(cfg).map(Some),
        }
    }

    /// The `sing-box-lx` build.
    ///
    /// Configuration → the bundled `bin/sing-box-lx` → `NEKOTUI_SING_BOX_LX` (development only), the
    /// same order the stock binary's resolver uses. The version probe runs the binary, because the two
    /// families print different banners and a config written for one may be refused by the other; the
    /// log line carries the answer.
    fn resolve_sing_box_lx(&self, cfg: &AppConfig) -> Result<SidecarInfo, PublicError> {
        let name = if cfg!(windows) {
            "sing-box-lx.exe"
        } else {
            "sing-box-lx"
        };
        let candidate = if let Some(path) = cfg
            .sing_box_lx_path
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            PathBuf::from(path)
        } else {
            let bundled = self.install_root.join("bin").join(name);
            if bundled.exists() {
                bundled
            } else if !self.release_mode {
                std::env::var_os("NEKOTUI_SING_BOX_LX")
                    .map(PathBuf::from)
                    .ok_or_else(|| {
                        missing(SidecarEngineKind::SingBoxLx).detail(format!(
                            "no bundled {} and NEKOTUI_SING_BOX_LX is not set",
                            bundled.display()
                        ))
                    })?
            } else {
                return Err(missing(SidecarEngineKind::SingBoxLx).detail(format!(
                    "the release bundle has no {}; neither plain WireGuard nor Xray can express \
                     the obfuscation this node needs, so there is no fallback",
                    bundled.display()
                )));
            }
        };
        let absolute = std::fs::canonicalize(&candidate).map_err(|error| {
            PublicError::new(
                ErrorCode::NotFound,
                "the sing-box-lx binary cannot be resolved",
            )
            .detail(format!("{}: {error}", candidate.display()))
        })?;
        let version = inspect(&absolute)?;
        Ok(SidecarInfo {
            engine: SidecarEngineKind::SingBoxLx,
            path: absolute,
            version,
        })
    }

    /// The `mieru` client.
    ///
    /// Configuration → the bundled `bin/mieru` → `NEKOTUI_MIERU` (development only). `mieru version`
    /// prints a bare version (`3.40.0`), and the first non-empty line is kept whole for the log, the
    /// same way the sing-box families' banner is.
    fn resolve_mieru(&self, cfg: &AppConfig) -> Result<SidecarInfo, PublicError> {
        let name = if cfg!(windows) { "mieru.exe" } else { "mieru" };
        let candidate = if let Some(path) = cfg
            .mieru_path
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            PathBuf::from(path)
        } else {
            let bundled = self.install_root.join("bin").join(name);
            if bundled.exists() {
                bundled
            } else if !self.release_mode {
                std::env::var_os("NEKOTUI_MIERU")
                    .map(PathBuf::from)
                    .ok_or_else(|| {
                        missing(SidecarEngineKind::Mieru).detail(format!(
                            "no bundled {} and NEKOTUI_MIERU is not set",
                            bundled.display()
                        ))
                    })?
            } else {
                return Err(missing(SidecarEngineKind::Mieru).detail(format!(
                    "the release bundle has no {}; the pinned sing-box and Xray have no mieru \
                     outbound, so there is no fallback",
                    bundled.display()
                )));
            }
        };
        let absolute = std::fs::canonicalize(&candidate).map_err(|error| {
            PublicError::new(ErrorCode::NotFound, "the mieru binary cannot be resolved")
                .detail(format!("{}: {error}", candidate.display()))
        })?;
        let version = inspect_mieru(&absolute)?;
        Ok(SidecarInfo {
            engine: SidecarEngineKind::Mieru,
            path: absolute,
            version,
        })
    }
}

/// Run `<binary> version` for `mieru` and read its one-line answer.
fn inspect_mieru(path: &Path) -> Result<String, PublicError> {
    let mut command = std::process::Command::new(path);
    command.arg("version");
    neko_platform::process::no_console_window(&mut command);
    let output = command.output().map_err(|error| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "failed to execute mieru version",
        )
        .detail(format!("{}: {error}", path.display()))
    })?;
    if !output.status.success() {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "mieru version command failed",
        )
        .detail(format!("exit status {:?}", output.status.code())));
    }
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
    .lines()
    .map(str::trim)
    .find(|line| !line.is_empty())
    .map(str::to_owned)
    .ok_or_else(|| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "cannot parse mieru version output",
        )
        .detail(format!("{} printed no version line", path.display()))
    })
}

/// The refusal for an engine this installation does not have.
fn missing(engine: SidecarEngineKind) -> PublicError {
    match engine {
        SidecarEngineKind::Xray => PublicError::new(
            ErrorCode::WarpEngineUnavailable,
            "the xray engine is not installed",
        )
        .detail(
            "install the release bundle, or point `xray_path` at the binary in the configuration. \
             A node that needs xray (WARP, or an Xray-only protocol) cannot run without it",
        ),
        SidecarEngineKind::SingBoxLx => PublicError::new(
            ErrorCode::SidecarEngineUnavailable,
            "the sing-box-lx engine (AmneziaWG) is not installed",
        )
        .detail(
            "an AmneziaWG node needs the `sing-box-lx` binary from the release bundle, or \
             `sing_box_lx_path` in the configuration. It is not a fallback to plain WireGuard or to \
             Xray: neither can express the obfuscation the node's peer requires, and a tunnel that \
             starts without it never carries traffic",
        ),
        SidecarEngineKind::Mieru => PublicError::new(
            ErrorCode::SidecarEngineUnavailable,
            "the mieru engine is not installed",
        )
        .detail(
            "a mieru node needs the `mieru` binary from the release bundle, `mieru_path` in the \
             configuration, or NEKOTUI_MIERU in a development build. The pinned sing-box and Xray \
             have no mieru outbound, so there is no fallback engine",
        ),
    }
}

/// Run `<binary> version` and read the version line.
///
/// Both families print `sing-box version <v>` on the first line (lx keeps that banner and appends
/// `-lx.N`), which is why one probe serves both. The first line is returned whole rather than parsed
/// into parts: it is a diagnostic string, and trimming it would hide which fork answered.
fn inspect(path: &Path) -> Result<String, PublicError> {
    let mut command = std::process::Command::new(path);
    command.arg("version");
    // Probing `<binary> version` must not flash a console window on Windows.
    neko_platform::process::no_console_window(&mut command);
    let output = command.output().map_err(|error| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "failed to execute sing-box-lx version",
        )
        .detail(format!("{}: {error}", path.display()))
    })?;
    if !output.status.success() {
        return Err(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "sing-box-lx version command failed",
        )
        .detail(format!("exit status {:?}", output.status.code())));
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "cannot parse sing-box-lx version output",
            )
            .detail(format!("{} printed no version line", path.display()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warp::fake_engine;

    #[test]
    fn a_configured_path_wins_and_its_version_is_read() {
        let root = std::env::temp_dir().join(format!(
            "nekotui-sidecar-resolver-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let binary = fake_engine(&root, "echo 'sing-box version 1.14.4-lx.35'");
        let resolver = SidecarResolver {
            install_root: root.join("install"),
            release_mode: true,
        };
        let cfg = AppConfig {
            sing_box_lx_path: Some(binary.display().to_string()),
            ..AppConfig::default()
        };
        let info = resolver
            .resolve(SidecarEngineKind::SingBoxLx, &cfg)
            .expect("a configured binary");
        assert_eq!(info.engine, SidecarEngineKind::SingBoxLx);
        assert_eq!(info.version, "sing-box version 1.14.4-lx.35");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The missing answer names the binary and refuses to fall back: a plain `WireGuard` tunnel that
    /// starts and never carries traffic is the failure this message exists to prevent.
    #[test]
    fn a_missing_lx_binary_is_a_clear_refusal_and_not_a_fallback() {
        let resolver = SidecarResolver {
            install_root: std::env::temp_dir().join("nekotui-sidecar-resolver-absent"),
            release_mode: true,
        };
        let error = resolver
            .resolve(SidecarEngineKind::SingBoxLx, &AppConfig::default())
            .expect_err("nothing is installed");
        assert_eq!(error.code, ErrorCode::SidecarEngineUnavailable);
        let text = format!("{} {}", error.message, error.detail.unwrap_or_default());
        assert!(text.contains("sing-box-lx"), "{text}");
        assert!(
            text.contains("fallback"),
            "the refusal says what not to do: {text}"
        );
    }
}
