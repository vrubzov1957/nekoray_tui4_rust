use crate::AppPaths;
use crate::first_run::FirstRunDefaults;
use neko_domain::{ErrorCode, PublicError};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

/// The one place this variable's name is spelled: the MASQUE TLS server name for one run.
///
/// Like `NEKOTUI_BASE_PORT`, it is **not** written into the configuration — it answers "try this
/// name now", and a support run or a CI check must not become the installation's stored policy
/// (`ADR-0203`).
pub const MASQUE_SNI_ENV: &str = "NEKOTUI_WARP_MASQUE_SNI";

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
    /// Where the `sing-box-lx` build is, for nodes that need it (`ADR-0209`).
    ///
    /// The same shape as [`Self::xray_path`]: normally unset, because the release bundle carries
    /// `bin/sing-box-lx`; a development build can point at a binary `just sing-box-lx` fetched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sing_box_lx_path: Option<String>,
    /// Where the `mieru` client is, for `mieru` nodes (`ADR-0251`).
    ///
    /// The same shape as the other two engine paths: normally unset because the release bundle
    /// carries `bin/mieru`; a development build can point at the upstream binary, or
    /// `NEKOTUI_MIERU` names one when the code is not a release build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mieru_path: Option<String>,
    /// The TLS server name a MASQUE node presents, when the node itself does not name one.
    ///
    /// One of the four levels `neko_runtime::warp::sni` documents; `auto` means "walk
    /// [`Self::warp_masque_sni_candidates`]". Empty means "not set".
    ///
    /// The bundle's `nekotui-defaults.toml` seeds this **once per installation**
    /// ([`crate::first_run::FirstRunDefaults`]): on the first start of a build that carries packaged
    /// defaults, an unset name is filled in and the file is rewritten; a name the user already wrote
    /// is never replaced. [`Self::applied_defaults_format`] is what makes the step one-shot, so
    /// deleting the name later keeps it deleted. The DB is not consulted — the configuration is the
    /// only authority (`ADR-0203`).
    #[serde(default)]
    pub warp_masque_sni: Option<String>,
    /// The names an `auto` SNI walks, in the user's order.
    ///
    /// Deliberately empty by default: the passing names are a property of the network, and shipping
    /// a list of them would be shipping one country's policy to every installation.
    #[serde(default)]
    pub warp_masque_sni_candidates: Vec<String>,
    /// Cloudflare colos the WARP acquire panel treats as **undesirable** (`ADR-0217`).
    ///
    /// A denylist, not a refusal: a `DME` endpoint still tunnels, and the laboratory measured the
    /// YouTube block moving within one day. The panel paints these rows red and sorts them below
    /// every other colo, and the server table paints the same code red. Empty (the default) means
    /// "no colo is undesirable".
    ///
    /// Part of the configuration rather than of the database because it is a policy about a
    /// network, like [`Self::warp_masque_sni`], not a fact about a device.
    #[serde(default)]
    pub warp_unwanted_colos: Vec<String>,
    /// The `format` of `nekotui-defaults.toml` already merged into this file.
    ///
    /// The marker exists so the seed happens **once per format**, not "whenever a field happens to
    /// be empty": a user who deletes `warp_masque_sni` after the upgrade must keep it deleted, and a
    /// later package must not quietly put it back. Only `None` or a value below
    /// [`crate::first_run::SUPPORTED_FORMAT`] lets an existing file be modified at all — and the
    /// merge fills empty values only, so the same deletion stays deleted after the next bump.
    ///
    /// Additive and ignorable: a binary from before iteration 74 does not know the key, keeps every
    /// field it does know, and still loads the file, so a rollback is not blocked by it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied_defaults_format: Option<u32>,
    /// `NEKOTUI_WARP_MASQUE_SNI` for this run, kept apart from the stored value so the resolver can
    /// report *which* level won. Never serialized: a launcher variable is not a configuration change.
    #[serde(skip)]
    pub warp_masque_sni_env: Option<String>,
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
            sing_box_lx_path: None,
            mieru_path: None,
            warp_masque_sni: None,
            warp_masque_sni_candidates: Vec::new(),
            warp_unwanted_colos: Vec::new(),
            applied_defaults_format: None,
            warp_masque_sni_env: None,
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
        Self::load_or_create_with(paths, FirstRunDefaults::discover())
    }

    /// [`Self::load_or_create`] with the packaged defaults supplied by the caller.
    ///
    /// Split out for tests, which cannot write the process environment (this workspace forbids
    /// `set_var`) and must not depend on whatever file happens to sit beside the test binary.
    ///
    /// Two different situations reach the seed, and both are one-shot:
    /// * the file does not exist — it is written with the defaults already in it;
    /// * the file exists but records an **older** defaults format
    ///   ([`Self::applied_defaults_format`] is `None` or below
    ///   [`crate::first_run::SUPPORTED_FORMAT`]) — the missing values are merged into it,
    ///   preserving every key the seed does not own, after a backup copy is made.
    ///
    /// A file that already carries the current marker is never rewritten, even if a value is empty:
    /// that is what keeps a deliberate deletion deleted. A failure to write the merge is a warning
    /// and no change — the same configuration is read again next start, so the behaviour never
    /// differs between two runs because of a half-applied seed.
    fn load_or_create_with(
        paths: &AppPaths,
        defaults: Option<FirstRunDefaults>,
    ) -> Result<Self, PublicError> {
        let path = paths.config_file();
        if !path.exists() {
            // The file gets the *defaults*, and the override is applied to the value that is
            // returned: the file records what the installation is configured to be, and the variable
            // moves the block for this run only.
            let cfg = Self::default().with_packaged_defaults(defaults.as_ref());
            cfg.store(paths)?;
            return cfg.with_environment_overrides();
        }
        let bytes = std::fs::read(&path).map_err(|error| io_error(&error))?;
        match serde_json::from_slice::<Self>(&bytes) {
            Ok(mut cfg) => {
                cfg.validate()?;
                // A file seeded by an **older** defaults format is upgraded once when this bundle
                // carries a newer one. `format` 2 adds the undesirable-colo list (`ADR-0217`); values
                // already present still win, and the marker records that this version has run, so a
                // list the user deletes afterwards is not resurrected.
                if cfg
                    .applied_defaults_format
                    .is_none_or(|applied| applied < crate::first_run::SUPPORTED_FORMAT)
                    && let Some(defaults) = defaults.as_ref()
                {
                    let seeded = cfg.clone().with_packaged_defaults(Some(defaults));
                    match backup_and_persist_seed(&path, &seeded) {
                        Ok(()) => cfg = seeded,
                        Err(error) => {
                            let detail = error.detail.unwrap_or_default();
                            eprintln!(
                                "warning: packaged defaults were not applied to {}: {} {detail}",
                                path.display(),
                                error.message
                            );
                        }
                    }
                }
                cfg.with_environment_overrides()
            }
            Err(err) => {
                let corrupt = path.with_extension(format!("corrupt.{}", unix_ms()));
                std::fs::rename(&path, &corrupt).map_err(|error| io_error(&error))?;
                // A quarantined file is a fresh installation by every definition the user can see:
                // the next start has no configuration either way, so it is seeded like one.
                let cfg = Self::default().with_packaged_defaults(defaults.as_ref());
                cfg.store(paths)?;
                eprintln!("warning: malformed config was quarantined: {err}");
                cfg.with_environment_overrides()
            }
        }
    }

    /// Apply the bundle's defaults to this configuration, once.
    ///
    /// Only a name that is absent or blank is filled, so a value the user wrote always wins. The
    /// candidates and the undesirable-colo list are filled only when empty. The **marker is set even
    /// when nothing was filled**, and that is deliberate: it is the evidence that this installation
    /// has seen this format's defaults, so deleting a seeded value later does not bring it back.
    ///
    /// The seeded name is a normal configuration value from that point on: the runtime's four-level
    /// priority is unchanged, and `warp status` reports it as `config`, not as a hidden fifth level.
    ///
    /// Seeded values are deliberately **not** validated here. The authority on what a TLS name may be
    /// is `neko_runtime::warp::sni::validate` (in `neko-runtime`, which this crate cannot depend on
    /// without a cycle); a bad package would be refused there with the source named, and the shipped
    /// file is pinned by `verify-static.py` and by the parser's own test.
    #[must_use]
    pub fn with_packaged_defaults(mut self, defaults: Option<&FirstRunDefaults>) -> Self {
        let Some(defaults) = defaults else {
            return self;
        };
        let has_name = self
            .warp_masque_sni
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty());
        if !has_name {
            self.warp_masque_sni.clone_from(&defaults.masque_sni);
        }
        if self.warp_masque_sni_candidates.is_empty() {
            self.warp_masque_sni_candidates
                .clone_from(&defaults.masque_sni_candidates);
        }
        if self.warp_unwanted_colos.is_empty() {
            self.warp_unwanted_colos
                .clone_from(&defaults.unwanted_colos);
        }
        self.applied_defaults_format = Some(crate::first_run::SUPPORTED_FORMAT);
        self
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
        self.with_base_port_override()?
            .with_restore_override()?
            .with_masque_sni_override(std::env::var(MASQUE_SNI_ENV).ok())
    }

    /// The configuration with `NEKOTUI_WARP_MASQUE_SNI` recorded for this run.
    ///
    /// Never written back and never merged into [`Self::warp_masque_sni`], so the resolver can say
    /// whether the name came from the environment or from the file. Takes the raw value as an
    /// argument for the reason `resolve_restore` does: this workspace forbids `set_var`, so a test
    /// supplies the value rather than mutating the process.
    ///
    /// # Errors
    ///
    /// Never; the shape matches the other overrides.
    pub fn with_masque_sni_override(mut self, raw: Option<String>) -> Result<Self, PublicError> {
        self.warp_masque_sni_env = raw
            .map(|value| value.trim().to_owned())
            .filter(|v| !v.is_empty());
        Ok(self)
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
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| {
            PublicError::new(ErrorCode::Internal, "config serialization failed")
                .detail(e.to_string())
        })?;
        write_private_config(&paths.config_file(), &bytes)
    }
}

/// Write configuration bytes atomically and privately.
///
/// `store` is also reached long after startup — an explicit JSON export re-reads the settings to
/// embed them in the backup — so the directory is re-created here instead of failing with `ENOENT`
/// once it is gone (for example after the state directory was removed underneath a running process).
/// The temporary name carries the pid: two processes seeding the same file at start-up must not write
/// the same temporary file and rename half of each other's content into place.
fn write_private_config(path: &Path, bytes: &[u8]) -> Result<(), PublicError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| io_error(&error))?;
        crate::paths::set_private_dir(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("config-v1.json");
    let tmp = path.with_file_name(format!("{file_name}.{}.tmp", std::process::id()));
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
    file.write_all(bytes).map_err(|error| io_error(&error))?;
    file.sync_all().map_err(|error| io_error(&error))?;
    drop(file);
    std::fs::rename(tmp, path).map_err(|error| io_error(&error))
}

/// Back up an existing configuration, then merge the seed into it.
///
/// The backup is the answer to "nothing may be lost": the file already holds a user's ports, modes,
/// restore policy and whatever a newer binary wrote, and a first-start merge is still a rewrite. The
/// merged writer below works on the raw JSON rather than on [`AppConfig`], so a key this version does
/// not know survives instead of being dropped by a round-trip through the struct.
fn backup_and_persist_seed(path: &Path, cfg: &AppConfig) -> Result<(), PublicError> {
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("config-v1.json");
    let backup = path.with_file_name(format!("{file_name}.pre-defaults-{}", unix_ms()));
    std::fs::copy(path, &backup).map_err(|error| io_error(&error))?;
    persist_seed(path, cfg)
}

/// Merge the seeded keys into the file that is actually on disk.
fn persist_seed(path: &Path, cfg: &AppConfig) -> Result<(), PublicError> {
    let raw = std::fs::read(path).map_err(|error| io_error(&error))?;
    let mut value: serde_json::Value = serde_json::from_slice(&raw).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "the configuration file changed while the packaged defaults were being applied",
        )
        .detail(error.to_string())
    })?;
    let object = value.as_object_mut().ok_or_else(|| {
        PublicError::new(
            ErrorCode::Internal,
            "the configuration file is not a JSON object",
        )
    })?;
    if let Some(name) = &cfg.warp_masque_sni {
        object.insert(
            "warp_masque_sni".to_owned(),
            serde_json::Value::String(name.clone()),
        );
    }
    if !cfg.warp_masque_sni_candidates.is_empty() {
        object.insert(
            "warp_masque_sni_candidates".to_owned(),
            serde_json::to_value(&cfg.warp_masque_sni_candidates).map_err(|error| {
                PublicError::new(ErrorCode::Internal, "config serialization failed")
                    .detail(error.to_string())
            })?,
        );
    }
    if !cfg.warp_unwanted_colos.is_empty() {
        object.insert(
            "warp_unwanted_colos".to_owned(),
            serde_json::to_value(&cfg.warp_unwanted_colos).map_err(|error| {
                PublicError::new(ErrorCode::Internal, "config serialization failed")
                    .detail(error.to_string())
            })?,
        );
    }
    if let Some(format) = cfg.applied_defaults_format {
        object.insert(
            "applied_defaults_format".to_owned(),
            serde_json::Value::from(format),
        );
    }
    let bytes = serde_json::to_vec_pretty(&value).map_err(|error| {
        PublicError::new(ErrorCode::Internal, "config serialization failed")
            .detail(error.to_string())
    })?;
    write_private_config(path, &bytes)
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

    /// The MASQUE SNI has one persistent home (the configuration file) and one per-run override
    /// (the environment), and the two are separable so the resolver can name which level won.
    ///
    /// This is the platform half of `ADR-0203`: a daemon reads `config-v1.json` at its own start, so
    /// the file is the only setting that survives a TUI restart; the environment is recorded apart
    /// and never written back.
    #[test]
    fn the_masque_sni_loads_from_the_file_and_the_environment_is_a_separate_level() {
        let (paths, root) = scratch_paths("config-masque-sni");
        let stored = AppConfig {
            warp_masque_sni: Some("yandex.ru".to_owned()),
            warp_masque_sni_candidates: vec!["ozon.ru".to_owned()],
            ..AppConfig::default()
        };
        stored.store(&paths).expect("store the configured name");

        let loaded = AppConfig::load_or_create(&paths).expect("the file loads");
        assert_eq!(loaded.warp_masque_sni.as_deref(), Some("yandex.ru"));
        assert_eq!(loaded.warp_masque_sni_candidates, ["ozon.ru"]);
        assert_eq!(
            loaded.warp_masque_sni_env, None,
            "the file does not invent an environment level"
        );

        let overridden = loaded
            .with_masque_sni_override(Some("  ozon.ru  ".to_owned()))
            .expect("the override never refuses");
        assert_eq!(overridden.warp_masque_sni_env.as_deref(), Some("ozon.ru"));
        assert_eq!(
            overridden.warp_masque_sni.as_deref(),
            Some("yandex.ru"),
            "the override is recorded aside; the file is not rewritten"
        );
        assert_eq!(
            overridden
                .with_masque_sni_override(Some("   ".to_owned()))
                .expect("blank is not a name")
                .warp_masque_sni_env,
            None,
            "a blank variable means 'not set', not an empty name"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The upgrade path from a build that still carried the second WARP engine (`ADR-0207`).
    ///
    /// `0.1.74` and `0.1.75` could write `usque_path` and `warp_masque_engine`. Both keys are gone
    /// from the struct, and the loader deliberately does not deny unknown fields: refusing to start
    /// over a setting that described a removed rollback would trade a wrong preference for a product
    /// that does not open. The rest of the file must still load, and the two keys must be the **only**
    /// thing that changed — a forgotten field would silently reset a port or a mode.
    ///
    /// The second half is the type-level removal: `AppConfig` no longer serializes either key, so a
    /// build that writes the file cannot reintroduce a setting nothing reads.
    #[test]
    fn a_configuration_from_the_release_with_the_second_engine_loads() {
        let (paths, root) = scratch_paths("config-second-engine");
        AppConfig {
            socks_port: 3055,
            effects: EffectsMode::Off,
            warp_masque_sni: Some("yandex.ru".to_owned()),
            ..AppConfig::default()
        }
        .store(&paths)
        .expect("store a configuration written by the previous release");
        let mut raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(paths.config_file()).expect("read back"))
                .expect("valid JSON");
        raw["usque_path"] = serde_json::json!("/opt/nekotui/bin/usque");
        raw["warp_masque_engine"] = serde_json::json!("usque");
        std::fs::write(
            paths.config_file(),
            serde_json::to_vec_pretty(&raw).expect("encode"),
        )
        .expect("write the two removed keys");

        let loaded = AppConfig::load_or_create(&paths).expect("a file from 0.1.75 must load");
        assert_eq!(
            loaded.socks_port, 3055,
            "the removed keys cost nothing else"
        );
        assert_eq!(loaded.effects, EffectsMode::Off);
        assert_eq!(loaded.warp_masque_sni.as_deref(), Some("yandex.ru"));

        let written = serde_json::to_value(AppConfig::default()).expect("serialize");
        assert!(
            written.get("usque_path").is_none() && written.get("warp_masque_engine").is_none(),
            "the removed settings must not be written back: {written}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn packaged(label: &str) -> (FirstRunDefaults, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("nekotui-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let path = dir.join(crate::DEFAULTS_FILE_NAME);
        std::fs::write(
            &path,
            "format = 2\n[warp]\nunwanted_colos = [\"DME\"]\n[warp.masque]\nsni = \"yandex.ru\"\ncandidates = [\"yandex.ru\"]\n",
        )
        .expect("write packaged defaults");
        let defaults = FirstRunDefaults::from_path(&path).expect("packaged defaults parse");
        (defaults, dir)
    }

    /// A fresh installation copies the bundle's name into its own configuration **once**, and from
    /// then on the seed is indistinguishable from a name the user typed (`ADR-0203`): it is stored in
    /// `config-v1.json`, it is what `warp status` calls `config`, and removing the packaged file
    /// afterwards changes nothing.
    #[test]
    fn a_new_configuration_is_seeded_from_the_packaged_defaults() {
        let (paths, root) = scratch_paths("config-first-run-seed");
        let (defaults, packaged_root) = packaged("config-first-run-seed-file");

        let created =
            AppConfig::load_or_create_with(&paths, Some(defaults.clone())).expect("first run");
        assert_eq!(created.warp_masque_sni.as_deref(), Some("yandex.ru"));
        assert_eq!(created.warp_masque_sni_candidates, ["yandex.ru"]);
        assert_eq!(created.warp_unwanted_colos, ["DME"]);
        assert_eq!(
            created.applied_defaults_format,
            Some(crate::first_run::SUPPORTED_FORMAT),
            "the file records that the seed ran"
        );
        assert_eq!(
            created.warp_masque_sni_env, None,
            "a seed is not an environment override"
        );

        let stored: AppConfig = serde_json::from_slice(
            &std::fs::read(paths.config_file()).expect("the seed was written to disk"),
        )
        .expect("the file is valid JSON");
        assert_eq!(stored.warp_masque_sni.as_deref(), Some("yandex.ru"));

        // The file is gone, the installation keeps the name: the seed is not a live level.
        std::fs::remove_dir_all(&packaged_root).expect("remove packaged defaults");
        let reloaded = AppConfig::load_or_create_with(&paths, None).expect("reload");
        assert_eq!(reloaded.warp_masque_sni.as_deref(), Some("yandex.ru"));

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The upgrade path: an installation that already has a configuration is seeded **once**, and
    /// every value it already holds is preserved.
    ///
    /// The fixture is the shape the maintainer's machine is in: a `config-v1.json` written by an
    /// earlier release, a catalog that exists, and no SNI field. The merge must fill the name without
    /// moving the ports, the modes or a key this build does not know, and must leave a backup behind.
    #[test]
    fn an_existing_configuration_is_seeded_once_and_keeps_every_other_value() {
        let (paths, root) = scratch_paths("config-seed-existing");
        AppConfig {
            socks_port: 3055,
            effects: EffectsMode::Off,
            ..AppConfig::default()
        }
        .store(&paths)
        .expect("store an existing config");
        // A key this build does not know: the merge must not drop it.
        let mut raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(paths.config_file()).expect("read back"))
                .expect("valid JSON");
        raw["future_setting"] = serde_json::json!({"enabled": true});
        std::fs::write(
            paths.config_file(),
            serde_json::to_vec_pretty(&raw).expect("encode"),
        )
        .expect("write the unknown key");
        let (defaults, packaged_root) = packaged("config-seed-existing-file");

        let first = AppConfig::load_or_create_with(&paths, Some(defaults.clone())).expect("load");
        assert_eq!(first.warp_masque_sni.as_deref(), Some("yandex.ru"));
        assert_eq!(
            first.applied_defaults_format,
            Some(crate::first_run::SUPPORTED_FORMAT)
        );
        assert_eq!(
            first.socks_port, 3055,
            "the seed owns two keys, not the file"
        );
        assert_eq!(first.effects, EffectsMode::Off);

        let on_disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(paths.config_file()).expect("read"))
                .expect("JSON");
        assert_eq!(on_disk["warp_masque_sni"], "yandex.ru");
        assert_eq!(
            on_disk["applied_defaults_format"],
            crate::first_run::SUPPORTED_FORMAT
        );
        assert_eq!(
            on_disk["future_setting"]["enabled"], true,
            "an unknown key survives the merge"
        );

        let backups = std::fs::read_dir(&paths.config_dir)
            .expect("config dir")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .contains(".pre-defaults-")
            })
            .count();
        assert_eq!(backups, 1, "the pre-seed file is kept");

        // A second start neither seeds again nor rewrites the file.
        let before = std::fs::read(paths.config_file()).expect("bytes");
        let second = AppConfig::load_or_create_with(&paths, Some(defaults)).expect("second load");
        assert_eq!(second.warp_masque_sni.as_deref(), Some("yandex.ru"));
        assert_eq!(std::fs::read(paths.config_file()).expect("bytes"), before);

        let _ = std::fs::remove_dir_all(&packaged_root);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The undesirable-colo list is part of the configuration, beside the MASQUE name, and survives
    /// a round trip (`ADR-0217`). Empty is the default and means "no colo is undesirable".
    #[test]
    fn the_undesirable_colo_list_round_trips_beside_the_masque_name() {
        let (paths, root) = scratch_paths("config-unwanted-colos");
        assert!(AppConfig::default().warp_unwanted_colos.is_empty());
        AppConfig {
            warp_masque_sni: Some("yandex.ru".to_owned()),
            warp_unwanted_colos: vec!["DME".to_owned(), "WAW".to_owned()],
            ..AppConfig::default()
        }
        .store(&paths)
        .expect("store the policy");
        let loaded = AppConfig::load_or_create(&paths).expect("the file loads");
        assert_eq!(loaded.warp_unwanted_colos, ["DME", "WAW"]);
        assert_eq!(loaded.warp_masque_sni.as_deref(), Some("yandex.ru"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A `format` 1 installation is upgraded **once**: the list arrives, the marker moves to 2, and a
    /// list the user then empties stays empty. The same one-shot property the SNI has, applied to the
    /// setting `ADR-0217` added later.
    #[test]
    fn an_older_defaults_format_is_upgraded_once_with_the_colo_list() {
        let (paths, root) = scratch_paths("config-seed-format-upgrade");
        AppConfig {
            applied_defaults_format: Some(1),
            ..AppConfig::default()
        }
        .store(&paths)
        .expect("store a format 1 configuration");
        let (defaults, packaged_root) = packaged("config-seed-format-upgrade-file");

        let upgraded =
            AppConfig::load_or_create_with(&paths, Some(defaults.clone())).expect("upgrade");
        assert_eq!(upgraded.warp_unwanted_colos, ["DME"]);
        assert_eq!(
            upgraded.applied_defaults_format,
            Some(crate::first_run::SUPPORTED_FORMAT)
        );
        let on_disk: serde_json::Value = serde_json::from_slice(
            &std::fs::read(paths.config_file()).expect("read the merged file"),
        )
        .expect("JSON");
        assert_eq!(
            on_disk["warp_unwanted_colos"],
            serde_json::json!(["DME"]),
            "the merge writes the list into the file, not only into memory"
        );

        let mut cleared = AppConfig::load_or_create_with(&paths, None).expect("load without seed");
        cleared.warp_unwanted_colos.clear();
        cleared.store(&paths).expect("the user empties the list");

        let after = AppConfig::load_or_create_with(&paths, Some(defaults)).expect("load again");
        assert!(
            after.warp_unwanted_colos.is_empty(),
            "the marker, not the empty list, decides that the seed already ran"
        );

        let _ = std::fs::remove_dir_all(&packaged_root);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A user's own name always wins, and the seed still records that it ran — so deleting that name
    /// later does **not** bring the packaged one back.
    #[test]
    fn a_users_name_wins_and_is_not_resurrected_after_deletion() {
        let (paths, root) = scratch_paths("config-seed-user-name");
        AppConfig {
            warp_masque_sni: Some("ozon.ru".to_owned()),
            ..AppConfig::default()
        }
        .store(&paths)
        .expect("store the user's choice");
        let (defaults, packaged_root) = packaged("config-seed-user-name-file");

        let loaded = AppConfig::load_or_create_with(&paths, Some(defaults.clone())).expect("load");
        assert_eq!(loaded.warp_masque_sni.as_deref(), Some("ozon.ru"));
        assert_eq!(
            loaded.applied_defaults_format,
            Some(crate::first_run::SUPPORTED_FORMAT)
        );

        let mut cleared = AppConfig::load_or_create_with(&paths, None).expect("load without seed");
        cleared.warp_masque_sni = None;
        cleared.store(&paths).expect("the user deletes the name");

        let after = AppConfig::load_or_create_with(&paths, Some(defaults)).expect("load again");
        assert_eq!(
            after.warp_masque_sni, None,
            "the marker, not the empty field, decides that the seed already ran"
        );

        let _ = std::fs::remove_dir_all(&packaged_root);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A build without packaged defaults does not touch an existing file — no marker, no rewrite.
    #[test]
    fn no_packaged_defaults_leaves_an_existing_configuration_byte_identical() {
        let (paths, root) = scratch_paths("config-seed-none");
        AppConfig::default().store(&paths).expect("store");
        let before = std::fs::read(paths.config_file()).expect("bytes");

        let loaded = AppConfig::load_or_create_with(&paths, None).expect("load");

        assert_eq!(loaded.applied_defaults_format, None);
        assert_eq!(std::fs::read(paths.config_file()).expect("bytes"), before);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Seeding fills only what is unset — a defensive property, because the caller may hand this a
    /// configuration that came from somewhere else in a future refactor.
    #[test]
    fn seeding_does_not_overwrite_a_name_the_configuration_already_has() {
        let (defaults, packaged_root) = packaged("config-seed-no-overwrite");
        let cfg = AppConfig {
            warp_masque_sni: Some("ozon.ru".to_owned()),
            warp_masque_sni_candidates: vec!["ozon.ru".to_owned()],
            ..AppConfig::default()
        }
        .with_packaged_defaults(Some(&defaults));
        assert_eq!(cfg.warp_masque_sni.as_deref(), Some("ozon.ru"));
        assert_eq!(cfg.warp_masque_sni_candidates, ["ozon.ru"]);
        assert_eq!(
            cfg.applied_defaults_format,
            Some(crate::first_run::SUPPORTED_FORMAT),
            "the marker is recorded even when the user's name wins"
        );
        let _ = std::fs::remove_dir_all(&packaged_root);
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
