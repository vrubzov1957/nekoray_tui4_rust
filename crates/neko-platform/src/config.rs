use crate::AppPaths;
use neko_domain::{ErrorCode, PublicError};
use serde::{Deserialize, Serialize};
use std::io::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectsMode {
    Auto,
    On,
    Off,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileLogMode {
    Full,
    Lite,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    Stable,
    Nightly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub socks_port: u16,
    pub controller_port: u16,
    pub effects: EffectsMode,
    pub file_log_mode: FileLogMode,
    pub update_channel: UpdateChannel,
    pub sing_box_path: Option<String>,
    pub xray_path: Option<String>,
    pub linux_tun_auto_redirect: bool,
    pub subscription_http_warning: bool,
}
impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            socks_port: 2080,
            controller_port: 9097,
            effects: EffectsMode::Auto,
            file_log_mode: FileLogMode::Full,
            update_channel: UpdateChannel::Stable,
            sing_box_path: None,
            xray_path: None,
            linux_tun_auto_redirect: true,
            subscription_http_warning: true,
        }
    }
}
impl AppConfig {
    pub fn load_or_create(paths: &AppPaths) -> Result<Self, PublicError> {
        let path = paths.config_file();
        if !path.exists() {
            let cfg = Self::default();
            cfg.store(paths)?;
            return Ok(cfg);
        }
        let bytes = std::fs::read(&path).map_err(io_error)?;
        match serde_json::from_slice::<Self>(&bytes) {
            Ok(cfg) => {
                cfg.validate()?;
                Ok(cfg)
            }
            Err(err) => {
                let corrupt = path.with_extension(format!("corrupt.{}", unix_ms()));
                std::fs::rename(&path, corrupt).map_err(io_error)?;
                let cfg = Self::default();
                cfg.store(paths)?;
                eprintln!("warning: malformed config was quarantined: {err}");
                Ok(cfg)
            }
        }
    }
    pub fn validate(&self) -> Result<(), PublicError> {
        if self.schema_version != 1 || self.socks_port == 0 || self.controller_port == 0 {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "config-v1 contains unsupported or unsafe values",
            ));
        }
        Ok(())
    }

    pub fn store(&self, paths: &AppPaths) -> Result<(), PublicError> {
        let path = paths.config_file();
        // `store` is also reached long after startup — an explicit JSON export re-reads the settings
        // to embed them in the backup — so the configuration directory is re-created here instead of
        // failing with `ENOENT` once it is gone (for example after the state directory was removed
        // underneath a running process).
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io_error)?;
            crate::paths::set_private_dir(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| {
            PublicError::new(ErrorCode::Internal, "config serialization failed")
                .detail(e.to_string())
        })?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp)
            .map_err(io_error)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(io_error)?;
        }
        file.write_all(&bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        std::fs::rename(tmp, path).map_err(io_error)
    }
}
fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |v| i64::try_from(v.as_millis()).unwrap_or(i64::MAX))
}
fn io_error(err: std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "config filesystem operation failed")
        .detail(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_paths(label: &str) -> (AppPaths, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("nekotui-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = AppPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            state_dir: root.join("state"),
            runtime_dir: root.join("runtime"),
            log_dir: root.join("logs"),
        };
        (paths, root)
    }

    /// A long-running process re-reads the settings during an explicit JSON export, which is the
    /// only reason `store` can be reached after the configuration directory disappeared. It must
    /// re-create the directory instead of failing with `ENOENT`.
    #[test]
    fn store_recreates_a_missing_configuration_directory() {
        let (paths, root) = scratch_paths("config-store-missing-dir");
        assert!(!paths.config_dir.exists());

        AppConfig::default()
            .store(&paths)
            .expect("store must create its own configuration directory");

        assert!(paths.config_file().exists());
        let restored =
            AppConfig::load_or_create(&paths).expect("the freshly stored config must load again");
        assert_eq!(restored, AppConfig::default());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The same path is hit when a running process loses its whole state directory: `load_or_create`
    /// quarantines nothing here, it simply writes a fresh default configuration.
    #[test]
    fn load_or_create_rebuilds_a_default_configuration_after_the_directory_is_removed() {
        let (paths, root) = scratch_paths("config-load-recreate");
        AppConfig::default().store(&paths).expect("seed config");
        std::fs::remove_dir_all(&paths.config_dir).expect("remove config dir");

        let config = AppConfig::load_or_create(&paths).expect("default config must be recreated");

        assert_eq!(config, AppConfig::default());
        assert!(paths.config_file().exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
