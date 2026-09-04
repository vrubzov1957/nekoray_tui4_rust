use neko_domain::{ErrorCode, PublicError};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub state_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub log_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self, PublicError> {
        if let Some(home) = std::env::var_os("NEKOTUI_HOME") {
            let root = PathBuf::from(home);
            return Ok(Self::under(root));
        }
        #[cfg(target_os = "linux")]
        {
            let base = directories::BaseDirs::new().ok_or_else(|| {
                PublicError::new(ErrorCode::IoError, "cannot resolve user directories")
            })?;
            let config = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| base.home_dir().join(".config"));
            let data = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| base.home_dir().join(".local/share"));
            let state = std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| base.home_dir().join(".local/state"));
            // Discovery/token/owner-lock files must be shared by the daemon and every TUI
            // process for this user. A PID-scoped fallback would make each process see a
            // different backend and can violate the single-runtime-owner invariant.
            let uid = unix_uid(base.home_dir())?;
            let runtime = std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join(format!("nekotui-{uid}")));
            return Ok(Self {
                config_dir: config.join("nekotui"),
                data_dir: data.join("nekotui"),
                state_dir: state.join("nekotui"),
                runtime_dir: runtime.join("nekotui"),
                log_dir: state.join("nekotui/logs"),
            });
        }
        #[cfg(target_os = "macos")]
        {
            let base = directories::BaseDirs::new().ok_or_else(|| {
                PublicError::new(ErrorCode::IoError, "cannot resolve user directories")
            })?;
            let app = base.home_dir().join("Library/Application Support/NekoTUI");
            let uid = unix_uid(base.home_dir())?;
            return Ok(Self {
                config_dir: app.clone(),
                data_dir: app.clone(),
                state_dir: app.clone(),
                // Per-user, not per-process: LaunchAgent daemon and interactive TUI must
                // resolve the same discovery/token/owner-lock directory.
                runtime_dir: std::env::temp_dir().join(format!("NekoTUI-{uid}")),
                log_dir: base.home_dir().join("Library/Logs/NekoTUI"),
            });
        }
        #[cfg(windows)]
        {
            let roaming = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .ok_or_else(|| PublicError::new(ErrorCode::IoError, "APPDATA is not defined"))?;
            let local = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .ok_or_else(|| {
                    PublicError::new(ErrorCode::IoError, "LOCALAPPDATA is not defined")
                })?;
            let config = roaming.join("NekoTUI");
            let data = local.join("NekoTUI");
            return Ok(Self {
                config_dir: config,
                data_dir: data.clone(),
                state_dir: data.clone(),
                runtime_dir: data.join("runtime"),
                log_dir: data.join("logs"),
            });
        }
        #[allow(unreachable_code)]
        Err(PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "unsupported platform",
        ))
    }

    fn under(root: PathBuf) -> Self {
        Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            state_dir: root.join("state"),
            runtime_dir: root.join("runtime"),
            log_dir: root.join("logs"),
        }
    }

    pub fn ensure(&self) -> Result<(), PublicError> {
        for dir in [
            &self.config_dir,
            &self.data_dir,
            &self.state_dir,
            &self.runtime_dir,
            &self.log_dir,
        ] {
            std::fs::create_dir_all(dir).map_err(io_error)?;
            set_private_dir(dir)?;
        }
        Ok(())
    }
    #[must_use]
    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config-v1.json")
    }
    #[must_use]
    pub fn db_file(&self) -> PathBuf {
        self.data_dir.join("catalog-v1.sqlite3")
    }
    #[must_use]
    pub fn daemon_file(&self) -> PathBuf {
        self.runtime_dir.join("daemon.json")
    }
    #[must_use]
    pub fn token_file(&self) -> PathBuf {
        self.runtime_dir.join("daemon.token")
    }
    #[must_use]
    pub fn owner_file(&self) -> PathBuf {
        self.runtime_dir.join("runtime-owner.json")
    }
    #[must_use]
    pub fn runtime_instance_dir(&self, id: &str) -> PathBuf {
        self.runtime_dir.join(id)
    }
}

#[cfg(unix)]
fn unix_uid(home: &Path) -> Result<u32, PublicError> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(home)
        .map(|metadata| metadata.uid())
        .map_err(io_error)
}

#[cfg(unix)]
fn set_private_dir(path: &Path) -> Result<(), PublicError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(io_error)
}
#[cfg(not(unix))]
fn set_private_dir(_path: &Path) -> Result<(), PublicError> {
    Ok(())
}
fn io_error(err: std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "filesystem operation failed").detail(err.to_string())
}
