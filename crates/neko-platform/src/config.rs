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
    /// Whether a start brings the previous runtime back, and how much of it (iteration 63).
    ///
    /// Stored here rather than in the service registration, and that is the one decision this field
    /// exists to record: the three platforms express "environment for a background unit" in three
    /// incompatible ways (a plist dictionary, a unit `Environment=`, and — on Windows — not at all,
    /// because a Task Scheduler action carries no environment). A policy written into three
    /// registrations would be three sources of truth, and the one platform that cannot hold it would
    /// silently disagree with the other two. One field in the configuration is read by whichever
    /// process ends up owning the runtime, on every platform.
    ///
    /// [`Self::load_or_create`] overrides it in memory from `NEKOTUI_RESTORE` for one run, and the
    /// **install** path is what writes the override back — so the value given at `d` survives the
    /// reboot and the launches that do not carry the variable.
    #[serde(default)]
    pub restore_on_start: neko_domain::RestoreOnStart,
    /// The `NEKOTUI_RESTORE` value this run could not read, as a sentence for the log.
    ///
    /// Not a setting: never serialized (`serde(skip)`), never written back, and `None` on every run
    /// that either did not set the variable or set it to something that parses. It exists because the
    /// configuration is loaded **before** logging is initialised — every binary calls
    /// [`Self::load_or_create`] and only then `init_logging` — so a `warn!` emitted at the point of
    /// the refusal would go to a process with no subscriber and be lost. A mistyped variable must not
    /// have silence as its only symptom: the binary logs this once the subscriber exists.
    #[serde(skip)]
    pub restore_note: Option<String>,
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
            restore_on_start: neko_domain::RestoreOnStart::Off,
            restore_note: None,
        }
    }
}
/// The policy a given `NEKOTUI_RESTORE` value resolves to, and the note it deserves.
///
/// Split out of [`AppConfig::with_restore_override`] because the environment cannot be written from a
/// test in this workspace (`std::env::set_var` is `unsafe` in edition 2024, and `unsafe_code` is
/// forbidden), and because "what does this value mean" is the question worth pinning: an unreadable
/// value keeps the stored policy **and** leaves a note, and neither half is allowed to be silent.
fn resolve_restore(
    stored: neko_domain::RestoreOnStart,
    raw: Option<&str>,
) -> (neko_domain::RestoreOnStart, Option<String>) {
    let Some(raw) = raw else {
        return (stored, None);
    };
    match neko_domain::RestoreOnStart::parse(raw) {
        Some(policy) => (policy, None),
        None => (
            stored,
            Some(format!(
                "{}={raw:?} is not a restore policy (expected off, containers or full); the stored \
                 policy, {}, is used",
                neko_domain::RESTORE_ON_START_ENV,
                stored.as_str()
            )),
        ),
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
            return cfg.with_environment_overrides();
        }
        let bytes = std::fs::read(&path).map_err(|error| io_error(&error))?;
        match serde_json::from_slice::<Self>(&bytes) {
            Ok(cfg) => {
                cfg.validate()?;
                cfg.with_environment_overrides()
            }
            Err(err) => {
                let corrupt = path.with_extension(format!("corrupt.{}", unix_ms()));
                std::fs::rename(&path, &corrupt).map_err(|error| io_error(&error))?;
                let cfg = Self::default();
                cfg.store(paths)?;
                eprintln!("warning: malformed config was quarantined: {err}");
                cfg.with_environment_overrides()
            }
        }
    }

    /// The configuration with every environment override applied.
    ///
    /// Two variables, one pass, and the order is not a preference: both are "the environment says
    /// something for this run", and a caller that remembered one and forgot the other is exactly the
    /// drift the module docs warn about.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`] when `NEKOTUI_BASE_PORT` names an unusable port.
    pub fn with_environment_overrides(self) -> Result<Self, PublicError> {
        self.with_base_port_override()?.with_restore_override()
    }

    /// The configuration with `NEKOTUI_RESTORE` applied, if the environment sets it.
    ///
    /// An **unparseable** value keeps the stored policy and is not an error: refusing to start the
    /// interface over a mistyped policy variable would trade a wrong preference for a product that
    /// does not open. The refusal is recorded in [`Self::restore_note`] instead — the binaries log it
    /// after `init_logging`, because the configuration is read before there is a subscriber to log to
    /// — and the stored policy, which is `off` unless somebody asked, is what a start then uses.
    ///
    /// # Errors
    ///
    /// Never; the signature matches [`Self::with_base_port_override`] so the caller has one shape.
    pub fn with_restore_override(mut self) -> Result<Self, PublicError> {
        let raw = std::env::var(neko_domain::RESTORE_ON_START_ENV).ok();
        let (policy, note) = resolve_restore(self.restore_on_start, raw.as_deref());
        self.restore_on_start = policy;
        self.restore_note = note;
        Ok(self)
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

    /// Record the restore policy in the configuration file, and nowhere else.
    ///
    /// # Why this is not `load_or_create` + `store`
    ///
    /// The configuration in memory is the file **plus** this run's environment overrides, and those
    /// overrides are deliberately never written back (`NEKOTUI_BASE_PORT`'s doc says so: a launcher
    /// flag is not a configuration change). Storing the in-memory value would persist the base port
    /// of whatever shell happened to install the service. So the file is read as it is, one field is
    /// changed, and it is written back — which is exactly the one field that *is* meant to persist.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when the file cannot be read or written, and whatever
    /// [`Self::load_or_create`] refuses for a file it has to rebuild.
    pub fn persist_restore_on_start(
        paths: &AppPaths,
        policy: neko_domain::RestoreOnStart,
    ) -> Result<(), PublicError> {
        let path = paths.config_file();
        let mut stored = if path.exists() {
            let bytes = std::fs::read(&path).map_err(|error| io_error(&error))?;
            // A file that does not parse is **refused**, not replaced: `load_or_create` quarantines a
            // malformed file at startup, so reaching this arm means something changed the file
            // underneath a running product, and overwriting it here would throw away settings this
            // call never looked at.
            serde_json::from_slice::<Self>(&bytes).map_err(|error| {
                PublicError::new(
                    ErrorCode::Internal,
                    "the configuration file could not be read while recording the restore policy",
                )
                .detail(error.to_string())
            })?
        } else {
            Self::default()
        };
        stored.restore_on_start = policy;
        stored.store(paths)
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
            std::fs::create_dir_all(parent).map_err(|error| io_error(&error))?;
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
            .map_err(|error| io_error(&error))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|error| io_error(&error))?;
        }
        file.write_all(&bytes).map_err(|error| io_error(&error))?;
        file.sync_all().map_err(|error| io_error(&error))?;
        drop(file);
        std::fs::rename(tmp, path).map_err(|error| io_error(&error))
    }
}
fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |v| i64::try_from(v.as_millis()).unwrap_or(i64::MAX))
}
fn io_error(err: &std::io::Error) -> PublicError {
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

    /// The variable is a **one-run override of a stored policy**, and a value that is not a policy is
    /// neither a crash nor a silent fallback: the stored policy stays and a note is left for the
    /// binary to log once it owns a subscriber.
    #[test]
    fn the_restore_variable_overrides_the_stored_policy_and_never_refuses() {
        use neko_domain::RestoreOnStart;
        assert_eq!(
            resolve_restore(RestoreOnStart::Off, None),
            (RestoreOnStart::Off, None)
        );
        assert_eq!(
            resolve_restore(RestoreOnStart::Off, Some("full")),
            (RestoreOnStart::Full, None)
        );
        assert_eq!(
            resolve_restore(RestoreOnStart::Full, Some("containers")),
            (RestoreOnStart::Containers, None)
        );
        // A later launch without the variable keeps what was recorded at the install.
        assert_eq!(
            resolve_restore(RestoreOnStart::Full, None),
            (RestoreOnStart::Full, None)
        );
        let (policy, note) = resolve_restore(RestoreOnStart::Containers, Some("fulll"));
        assert_eq!(
            policy,
            RestoreOnStart::Containers,
            "a typo must not change the policy"
        );
        let note = note.expect("a rejected value leaves a note");
        assert!(
            note.contains("NEKOTUI_RESTORE"),
            "the note must name the variable: {note}"
        );
        assert!(
            note.contains("containers"),
            "the note must say what is used instead: {note}"
        );
    }

    /// The default is **off**: a configuration nobody configured, and a run with no variable, restore
    /// nothing.
    ///
    /// Asserted here rather than in `neko-domain` because the question is about *this* structure: the
    /// enum's own `#[default]` could stay `Off` while `AppConfig::default` grew a different value, and
    /// "off unless something else was said" is the promise a user reads in the docs. The second half
    /// goes through the pure resolver for the reason the test above gives — the environment is not
    /// writable from a test in this workspace, so "no variable" is passed rather than produced.
    ///
    /// The file's own spelling is pinned too: a fresh installation's configuration records `off`, so
    /// the quiet policy survives being read by a build that has no idea this field exists.
    ///
    /// The upgrade direction is the last case, and it is the one a user actually has: a file written
    /// before this field existed must load as `off` rather than as "unset means connect". That is the
    /// `#[serde(default)]` on the field, and it is asserted through `serde` rather than through
    /// `load_or_create` so no environment can be involved.
    #[test]
    fn the_default_configuration_restores_nothing() {
        use neko_domain::RestoreOnStart;
        let config = AppConfig::default();
        assert_eq!(config.restore_on_start, RestoreOnStart::Off);
        assert_eq!(
            config.restore_note, None,
            "a default run has nothing to report"
        );
        assert_eq!(
            resolve_restore(config.restore_on_start, None),
            (RestoreOnStart::Off, None),
            "a run that says nothing keeps the quiet policy"
        );

        // An older file: the same configuration with the key removed, which is what every
        // installation that predates iteration 63 holds.
        let mut older = serde_json::to_value(&config).expect("serialise");
        let removed = older
            .as_object_mut()
            .expect("a configuration is an object")
            .remove("restore_on_start");
        assert!(removed.is_some(), "the field must be serialised at all");
        let older: AppConfig =
            serde_json::from_value(older).expect("an older file must still load");
        assert_eq!(
            older.restore_on_start,
            RestoreOnStart::Off,
            "a file without the field is not a request to connect"
        );

        let (paths, root) = scratch_paths("config-default-restore");
        config.store(&paths).expect("seed config");
        let written = std::fs::read_to_string(paths.config_file()).expect("read the file back");
        assert!(
            written.contains("\"restore_on_start\": \"off\""),
            "the stored configuration must spell the quiet policy: {written}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The install path writes **one** field and nothing else, and the note is never written at all.
    #[test]
    fn persisting_the_restore_policy_touches_nothing_else() {
        let (paths, root) = scratch_paths("config-persist-restore");
        let seeded = AppConfig {
            socks_port: 3055,
            file_log_mode: FileLogMode::Lite,
            ..AppConfig::default()
        };
        seeded.store(&paths).expect("seed config");

        AppConfig::persist_restore_on_start(&paths, neko_domain::RestoreOnStart::Full)
            .expect("record the policy");

        let stored = AppConfig::load_or_create(&paths).expect("load");
        assert_eq!(stored.restore_on_start, neko_domain::RestoreOnStart::Full);
        assert_eq!(stored.socks_port, 3055, "the base port must not have moved");
        assert_eq!(stored.file_log_mode, FileLogMode::Lite);
        assert_eq!(stored.restore_note, None, "a note is not a setting");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A file that does not parse is **refused**, never replaced: it holds settings this call never
    /// looked at, and overwriting it would be the data loss the whole method exists to avoid.
    #[test]
    fn persisting_the_restore_policy_refuses_a_file_it_cannot_read() {
        let (paths, root) = scratch_paths("config-persist-corrupt");
        std::fs::create_dir_all(&paths.config_dir).expect("config dir");
        std::fs::write(paths.config_file(), b"{ not json").expect("write a corrupt file");

        let error = AppConfig::persist_restore_on_start(&paths, neko_domain::RestoreOnStart::Full)
            .expect_err("a corrupt file is a refusal");
        assert_eq!(error.code, ErrorCode::Internal);
        assert_eq!(
            std::fs::read(paths.config_file()).expect("read back"),
            b"{ not json",
            "the file must be left exactly as it was"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
