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
            let root = absolute_without_io(PathBuf::from(home))?;
            return Ok(Self::under(root));
        }
        #[cfg(target_os = "linux")]
        {
            let base = directories::BaseDirs::new().ok_or_else(|| {
                PublicError::new(ErrorCode::IoError, "cannot resolve user directories")
            })?;
            let config = absolute_without_io(
                std::env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| base.home_dir().join(".config")),
            )?;
            let data = absolute_without_io(
                std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| base.home_dir().join(".local/share")),
            )?;
            let state = absolute_without_io(
                std::env::var_os("XDG_STATE_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| base.home_dir().join(".local/state")),
            )?;
            let runtime = match std::env::var_os("XDG_RUNTIME_DIR") {
                Some(value) => absolute_without_io(PathBuf::from(value))?,
                None => absolute_without_io(
                    std::env::temp_dir().join(format!("nekotui-{}", current_uid()?)),
                )?,
            };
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
            let app =
                absolute_without_io(base.home_dir().join("Library/Application Support/NekoTUI"))?;
            return Ok(Self {
                config_dir: app.clone(),
                data_dir: app.clone(),
                state_dir: app.clone(),
                runtime_dir: absolute_without_io(
                    std::env::temp_dir().join(format!("NekoTUI-{}", current_uid()?)),
                )?,
                log_dir: absolute_without_io(base.home_dir().join("Library/Logs/NekoTUI"))?,
            });
        }
        #[cfg(windows)]
        {
            let roaming =
                absolute_without_io(std::env::var_os("APPDATA").map(PathBuf::from).ok_or_else(
                    || PublicError::new(ErrorCode::IoError, "APPDATA is not defined"),
                )?)?;
            let local = absolute_without_io(
                std::env::var_os("LOCALAPPDATA")
                    .map(PathBuf::from)
                    .ok_or_else(|| {
                        PublicError::new(ErrorCode::IoError, "LOCALAPPDATA is not defined")
                    })?,
            )?;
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

    /// Where the zapret strategy catalog and its content-addressed assets live (handbook §14.3,
    /// §20.1).
    ///
    /// §20.1's tree places this under the *install root* next to `bin/`. It is placed under
    /// `data_dir` instead, because the install root is read-only for a packaged install while
    /// importing a `.bat` must be able to write the assets it references. Every other
    /// [`AppPaths`] field is a user-writable directory for the same reason.
    #[must_use]
    pub fn zapret_catalog_dir(&self) -> PathBuf {
        self.data_dir.join("zapret-catalog")
    }

    /// Where [`Self::zapret_catalog_dir`] keeps asset bytes: `<hex(sha256)>`, never the asset's own
    /// name, so a hostile `.bat` cannot choose where a write lands.
    #[must_use]
    pub fn zapret_assets_dir(&self) -> PathBuf {
        self.zapret_catalog_dir().join("assets")
    }
}

#[cfg(unix)]
fn current_uid() -> Result<u32, PublicError> {
    use std::os::unix::fs::MetadataExt;

    let dirs = directories::BaseDirs::new()
        .ok_or_else(|| PublicError::new(ErrorCode::IoError, "cannot resolve user directories"))?;
    std::fs::metadata(dirs.home_dir())
        .map(|metadata| metadata.uid())
        .map_err(io_error)
}

fn absolute_without_io(path: PathBuf) -> Result<PathBuf, PublicError> {
    if path.is_absolute() {
        return Ok(path);
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .map_err(io_error)
}

/// Restrict a NekoTUI-owned directory to the current user where the platform supports it. Shared by
/// every writer that may have to re-create a directory outside startup, so permissions never depend
/// on which module happened to create it.
#[cfg(unix)]
pub(crate) fn set_private_dir(path: &Path) -> Result<(), PublicError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(io_error)
}
#[cfg(not(unix))]
pub(crate) fn set_private_dir(_path: &Path) -> Result<(), PublicError> {
    Ok(())
}
fn io_error(err: std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "filesystem operation failed").detail(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_runtime_root_is_made_absolute_before_tun_paths_are_built() {
        let root = absolute_without_io(PathBuf::from("relative-nekotui-home")).unwrap();
        assert!(root.is_absolute());
        assert!(AppPaths::under(root).runtime_dir.is_absolute());
    }
}
