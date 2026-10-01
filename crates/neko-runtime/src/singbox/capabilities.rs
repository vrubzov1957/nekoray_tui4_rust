use neko_domain::{ErrorCode, PublicError};
use neko_platform::AppConfig;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SingBoxInfo {
    pub path: PathBuf,
    pub version: String,
    pub capabilities: SingBoxCapabilities,
}

#[derive(Debug, Clone, Default)]
pub struct SingBoxCapabilities {
    pub tun_auto_redirect: bool,
    pub hysteria2: bool,
    pub tuic: bool,
}

#[derive(Debug, Clone)]
pub struct SingBoxResolver {
    pub install_root: PathBuf,
    pub release_mode: bool,
}

impl SingBoxResolver {
    pub fn resolve(&self, cfg: &AppConfig) -> Result<SingBoxInfo, PublicError> {
        let candidate = if let Some(path) = &cfg.sing_box_path {
            PathBuf::from(path)
        } else {
            let bundled = self.install_root.join("bin").join(if cfg!(windows) {
                "sing-box.exe"
            } else {
                "sing-box"
            });
            if bundled.exists() {
                bundled
            } else if !self.release_mode {
                std::env::var_os("NEKOTUI_SING_BOX")
                    .map(PathBuf::from)
                    .ok_or_else(|| {
                        PublicError::new(
                            ErrorCode::NotFound,
                            "sing-box not found; run `just sing-box`",
                        )
                    })?
            } else {
                return Err(PublicError::new(
                    ErrorCode::NotFound,
                    "bundled sing-box is missing",
                ));
            }
        };
        let absolute = std::fs::canonicalize(&candidate).map_err(|e| {
            PublicError::new(ErrorCode::NotFound, "sing-box binary cannot be resolved")
                .detail(e.to_string())
        })?;
        inspect(&absolute)
    }
}

fn inspect(path: &Path) -> Result<SingBoxInfo, PublicError> {
    let mut command = std::process::Command::new(path);
    command.arg("version");
    // Probing `sing-box version` must not flash a console window on Windows; see
    // `neko_platform::process`.
    neko_platform::process::no_console_window(&mut command);
    let out = command.output().map_err(|e| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "failed to execute sing-box version",
        )
        .detail(e.to_string())
    })?;
    if !out.status.success() {
        return Err(PublicError::new(
            ErrorCode::SingBoxIncompatible,
            "sing-box version command failed",
        ));
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let version = text
        .split_whitespace()
        .map(|part| {
            part.trim_start_matches('v')
                .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-')
        })
        .find(|part| part.chars().next().is_some_and(|c| c.is_ascii_digit()) && part.contains('.'))
        .ok_or_else(|| {
            PublicError::new(
                ErrorCode::SingBoxIncompatible,
                "cannot parse sing-box version output",
            )
        })?
        .to_string();
    let (major, minor, _) = parse_version_triplet(&version).ok_or_else(|| {
        PublicError::new(
            ErrorCode::SingBoxIncompatible,
            format!("unsupported sing-box version string: {version}"),
        )
    })?;

    // The bootstrap compiler is intentionally written against the handbook's tested 1.13 line.
    // 1.14.x is allowed for compatibility testing, but an older major/minor or a future major is
    // rejected rather than silently emitting fields with unknown semantics.
    if major != 1 || minor < 13 {
        return Err(PublicError::new(
            ErrorCode::SingBoxIncompatible,
            format!(
                "sing-box {version} is outside the supported 1.13+ / major-1 compatibility range"
            ),
        ));
    }
    let capabilities = SingBoxCapabilities {
        tun_auto_redirect: major == 1 && minor >= 13,
        hysteria2: true,
        tuic: true,
    };
    Ok(SingBoxInfo {
        path: path.to_path_buf(),
        version,
        capabilities,
    })
}

fn parse_version_triplet(value: &str) -> Option<(u64, u64, u64)> {
    let core = value.split('-').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stable_and_rc_versions() {
        assert_eq!(parse_version_triplet("1.13.21"), Some((1, 13, 21)));
        assert_eq!(parse_version_triplet("1.14.0-rc.5"), Some((1, 14, 0)));
    }
}
