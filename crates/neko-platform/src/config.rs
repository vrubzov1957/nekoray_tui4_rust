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
mod tests;
