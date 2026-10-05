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
    /// The **base port**: the Primary's listener, and the number every other distribution port is
    /// derived from.
    ///
    /// A zapret exit publishes on one of the AUX ports above it too (`ADR-0047`), so this field is not
    /// "the SOCKS port" — it is the origin of one block of ports that the runtime and the exit allocator
    /// share. The arithmetic lives in [`neko_domain::ports`] and nowhere else; a second place that
    /// computed an AUX port from a literal is the defect that module was written to remove.
    ///
    /// [`Self::load_or_create`] may override this in memory from `NEKOTUI_BASE_PORT` for one run. The
    /// override is deliberately **not** written back: a launcher flag is not a configuration change.
    pub socks_port: u16,
    pub controller_port: u16,
    pub effects: EffectsMode,
    pub file_log_mode: FileLogMode,
    pub update_channel: UpdateChannel,
    pub sing_box_path: Option<String>,
    pub xray_path: Option<String>,
    /// Where the WARP engine (`usque`) is, when it is not the bundled one.
    ///
    /// `serde-default`, so a configuration file written before WARP existed loads unchanged. The
    /// resolution order is this field, then `<install_root>/bin/usque[.exe]`, then — in development
    /// builds only — `NEKOTUI_USQUE`; a release build does not search `PATH`, for the same reason
    /// ADR-0015 decision 7 gives for Xray: a binary that happens to be on `PATH` is not a binary whose
    /// digest was pinned in `upstream/usque.toml`.
    #[serde(default)]
    pub usque_path: Option<String>,
    pub linux_tun_auto_redirect: bool,
    pub subscription_http_warning: bool,
}
impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            socks_port: neko_domain::ports::DEFAULT_BASE_PORT,
            controller_port: 9097,
            effects: EffectsMode::Auto,
            file_log_mode: FileLogMode::Full,
            update_channel: UpdateChannel::Stable,
            sing_box_path: None,
            xray_path: None,
            usque_path: None,
            linux_tun_auto_redirect: true,
            subscription_http_warning: true,
        }
    }
}
impl AppConfig {
    /// Load the configuration, or write a default one and return it.
    ///
    /// # The base-port override
    ///
    /// The environment's base port is applied here, at the one point every binary passes through before
    /// it owns a runtime, and it wins over the file's value. Applying it in the binary instead would be
    /// a step two binaries have to remember — and the failure mode of forgetting it is not a crash but
    /// two subsystems reading two different blocks, which is exactly the drift
    /// [`neko_domain::ports`] exists to prevent.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`] when the file holds unsupported or unsafe values, or when
    /// `NEKOTUI_BASE_PORT` is set to something that is not a usable base port. A malformed *variable* is
    /// a refusal rather than a fallback to the default: a user who asked for 3055 and silently got 2080
    /// would read the wrong ports off a screen that looks like it is working.
    pub fn load_or_create(paths: &AppPaths) -> Result<Self, PublicError> {
        let path = paths.config_file();
        if !path.exists() {
            // The file gets the *default*, and the override is applied to the value that is returned:
            // the file records what the installation is configured to be, and the variable moves the
            // block for this run only.
            let cfg = Self::default();
            cfg.store(paths)?;
            return cfg.with_base_port_override();
        }
        let bytes = std::fs::read(&path).map_err(io_error)?;
        match serde_json::from_slice::<Self>(&bytes) {
            Ok(cfg) => {
                cfg.validate()?;
                cfg.with_base_port_override()
            }
            Err(err) => {
                let corrupt = path.with_extension(format!("corrupt.{}", unix_ms()));
                std::fs::rename(&path, &corrupt).map_err(io_error)?;
                let cfg = Self::default();
                cfg.store(paths)?;
                eprintln!("warning: malformed config was quarantined: {err}");
                cfg.with_base_port_override()
            }
        }
    }

    /// The configuration with `NEKOTUI_BASE_PORT` applied, if the environment sets it.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`] when the variable is set but does not name a usable base port.
    pub fn with_base_port_override(mut self) -> Result<Self, PublicError> {
        let Ok(raw) = std::env::var(neko_domain::ports::BASE_PORT_ENV) else {
            return Ok(self);
        };
        let port = neko_domain::ports::parse_base_port(&raw).map_err(|message| {
            PublicError::new(ErrorCode::InvalidArgument, message).detail(
                "unset it to use the port stored in the configuration, or give it a number that \
                 leaves room for the AUX block above it",
            )
        })?;
        self.socks_port = port;
        Ok(self)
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
