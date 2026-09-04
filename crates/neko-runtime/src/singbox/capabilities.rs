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
        inspect(&candidate)
    }
}
fn inspect(path: &Path) -> Result<SingBoxInfo, PublicError> {
    let out = std::process::Command::new(path)
        .arg("version")
        .output()
        .map_err(|e| {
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
    let text = String::from_utf8_lossy(&out.stdout);
    let version = text
        .split_whitespace()
        .find(|v| v.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .unwrap_or("unknown")
        .to_string();
    let caps = SingBoxCapabilities {
        tun_auto_redirect: true,
        hysteria2: true,
        tuic: true,
    };
    Ok(SingBoxInfo {
        path: path.to_path_buf(),
        version,
        capabilities: caps,
    })
}
