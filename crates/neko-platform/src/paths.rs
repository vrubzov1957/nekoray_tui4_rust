use neko_domain::{AssetRef, ErrorCode, PublicError};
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

    /// The five directories under `root`, with the root borrowed rather than taken.
    ///
    /// `impl AsRef<Path>` because every caller already has the root in some form — an owned
    /// `PathBuf`, a `&Path`, an `entry.path()` from a directory walk — and none of them needs the
    /// value back: the five paths are all this function makes from it.
    fn under(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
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
            std::fs::create_dir_all(dir).map_err(|error| io_error(&error))?;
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
    /// The daemon's discovery record: the address, the pid and the instance to authenticate against.
    ///
    /// In [`Self::data_dir`], together with [`Self::token_file`], and **not** in
    /// [`Self::runtime_dir`] where it lived until iteration 73 (`ADR-0202`). The record is per-process
    /// state, which is what `runtime_dir` is for, but it has to survive while the process it names is
    /// alive, and `runtime_dir` on macOS is the OS-managed `$TMPDIR` tree, which is swept by age.
    /// A daemon that outlived the sweep therefore lost the record — or, worse, lost only the token
    /// beside it — while still owning the runtime, and the next TUI could neither find it nor
    /// authenticate to it. Keeping the pair together in a directory nothing sweeps removes that whole
    /// class of disagreement; a record left behind by a killed daemon is already handled by the
    /// process-identity check every reader applies.
    #[must_use]
    pub fn daemon_file(&self) -> PathBuf {
        self.data_dir.join("daemon.json")
    }
    /// The bearer token every client of the daemon API presents.
    ///
    /// `0600`, in [`Self::data_dir`], for the reason [`Self::daemon_file`] gives, and because the
    /// token is not derived state: it is generated once and then only read, so unlike a rendered
    /// engine config it cannot be rebuilt by the next start without invalidating every client.
    #[must_use]
    pub fn token_file(&self) -> PathBuf {
        self.data_dir.join("daemon.token")
    }
    /// Where [`Self::daemon_file`] lived before iteration 73: `<runtime_dir>/daemon.json`.
    ///
    /// Read-only compatibility. A daemon started by a build from before the move still advertises
    /// itself here, and this path is the only way a client can reach it; the daemon removes the
    /// record on its own graceful shutdown, so the file disappears by itself once such a process is
    /// restarted. Nothing writes it.
    #[must_use]
    pub fn legacy_daemon_file(&self) -> PathBuf {
        self.runtime_dir.join("daemon.json")
    }
    /// Where [`Self::token_file`] lived before iteration 73.
    ///
    /// Read once, by the daemon: the first start after the move adopts the token found here instead
    /// of minting a new one, so clients that paired with the previous daemon are not locked out by an
    /// upgrade. The file is then removed, because a credential must have one location.
    #[must_use]
    pub fn legacy_token_file(&self) -> PathBuf {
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

    /// Where the list files upstream's `service.bat` creates on first run are written, so that a
    /// conversion of a freshly-unpacked release resolves them (see
    /// `neko_import::zapret::USER_LIST_NAMES`).
    ///
    /// A directory of its own rather than `lists/` beside the scripts, because it is *ours*: the
    /// upstream tree belongs to the user, and writing into it would put files in a checkout we do not
    /// own. It is searched **after** the script's own neighbourhood and after any caller-supplied
    /// directory, so a user who has edited their own `lists/list-general-user.txt` keeps it.
    #[must_use]
    pub fn zapret_user_lists_dir(&self) -> PathBuf {
        self.zapret_catalog_dir().join("user-lists")
    }

    /// Filesystem location of `asset`'s bytes inside the catalog.
    ///
    /// The digest spelling comes from [`AssetRef::store_file_name`], so this path and
    /// `neko_import::zapret::assets::asset_path` cannot disagree about the file name. `neko-runtime`
    /// needs it to find an asset's bytes, and `neko-import` must not be its only caller: the runtime
    /// is deliberately not allowed to depend on the importer (handbook §3.1), and duplicating the
    /// `<hex(sha256)>` rule in two crates is how the two would eventually drift.
    #[must_use]
    pub fn zapret_asset_path(&self, asset: &AssetRef) -> PathBuf {
        self.zapret_assets_dir().join(asset.store_file_name())
    }

    /// The raw-tier engine's working directory: where a strategy's assets are materialised under the
    /// names its compiled configuration refers to (handbook §12.2).
    ///
    /// Under [`Self::runtime_dir`] rather than `data_dir`, because it holds *derived* state: the
    /// bytes are copies of content-addressed catalog files and are rebuilt from the strategy on every
    /// activation, so losing the directory costs nothing and keeping it out of `data_dir` keeps a
    /// backup of the catalog from carrying two copies of every asset.
    #[must_use]
    pub fn zapret_run_dir(&self) -> PathBuf {
        self.runtime_dir.join("zapret")
    }

    /// The **embedded** raw-tier daemon's data directory (D1 / §2.5 of the notes).
    ///
    /// App-owned and writable, unlike the installed service's root-owned
    /// `/Library/Application Support/NekoTUI-Zapret`: the embedded daemon is an ordinary child of the
    /// runtime owner, so its `--data` has to be somewhere this process can create.
    #[must_use]
    pub fn zapret_embed_dir(&self) -> PathBuf {
        self.zapret_run_dir().join("daemon")
    }

    /// The embedded daemon's control socket, beside its data directory under [`Self::runtime_dir`].
    ///
    /// Under `runtime_dir` rather than `/var/run` because it is per-installation and derived: losing
    /// it costs nothing, and the `0660` permissions the daemon applies to it are the daemon's
    /// business, not this path's.
    #[must_use]
    pub fn zapret_embed_socket(&self) -> PathBuf {
        self.zapret_run_dir().join("zapretd.sock")
    }

    /// Where a **container exit** keeps its bundles, one subdirectory per exit
    /// (`<exit dir>/exits/<host port>`), and where the ecosystem script writes its receipts
    /// (handbook §4, §5).
    ///
    /// Under `data_dir`, next to the catalog and for the same reason: a bundle is not derived state
    /// that can be rebuilt for free — it is the thing the container mounts, and the image it is
    /// mounted into is built by a separate tier. Keeping the two under one root is also what makes
    /// the two tiers agree without a shared configuration file: `NEKOTUI_HOME` moves both, and the
    /// environment axis of ADR-0038 then keeps the container tier's state out of the developer's.
    ///
    /// Note that this is **not** where the ecosystem script's build receipts live by accident: the
    /// script's `NEKOTUI_CTR_STATE` defaults to this same directory, so `nekotui zapret exit status`
    /// and `zapret-ctr.sh status` describe one machine rather than two.
    #[must_use]
    pub fn zapret_ctr_dir(&self) -> PathBuf {
        self.data_dir.join("zapret-ctr")
    }

    /// Where one bundle per exit lives, keyed by the exit's published host port.
    ///
    /// Keyed by the **host port** rather than by the strategy, because the port is the exit's
    /// identity: it is what the runtime publishes, what nekotui registers as a server, and what
    /// survives a strategy change on the same exit.
    #[must_use]
    pub fn zapret_ctr_exits_dir(&self) -> PathBuf {
        self.zapret_ctr_dir().join("exits")
    }

    /// The bundle directory for the exit published on `host_port`.
    #[must_use]
    pub fn zapret_ctr_exit_dir(&self, host_port: u16) -> PathBuf {
        self.zapret_ctr_exits_dir().join(host_port.to_string())
    }

    /// The image build context the ecosystem script assembles before `docker build`.
    #[must_use]
    pub fn zapret_ctr_image_dir(&self) -> PathBuf {
        self.zapret_ctr_dir().join("image")
    }

    /// The ProtonVPN account and catalog directory.
    ///
    /// Under `data_dir`, because both files outlive a `runtime_dir` sweep: the account carries the
    /// seed and tokens that make every Proton node reachable, and the catalog is the last snapshot
    /// that lets the panel open before the API answers (or while the network is hostile). The
    /// account file is written with [`crate::fs_private::write_private`]; the catalog is public.
    #[must_use]
    pub fn proton_dir(&self) -> PathBuf {
        self.data_dir.join("proton")
    }

    /// The one guest/account record this install owns.
    #[must_use]
    pub fn proton_account_file(&self) -> PathBuf {
        self.proton_dir().join("account.json")
    }

    /// The last catalog snapshot the API returned.
    #[must_use]
    pub fn proton_catalog_file(&self) -> PathBuf {
        self.proton_dir().join("catalog.json")
    }

    /// The **mirror** of the DNS subsystem's applied state, for the boot guard (§D8).
    ///
    /// In `state_dir` rather than in the database because it must be readable *before* the store is
    /// open and by a process that is not the daemon: `nekotui dns guard --once` runs from launchd /
    /// systemd / Task Scheduler at boot and rolls the applied state back **immediately**, which is what
    /// removes the blackout window while Colima is still starting. It is written `0600` because it
    /// records the exact resolver configuration the machine had.
    #[must_use]
    pub fn dns_snapshot_file(&self) -> PathBuf {
        self.state_dir.join("dns-snapshot.json")
    }

    /// Where the DNS subsystem's container state lives (§D4).
    ///
    /// Under `data_dir`, next to the zapret container's own directory and for the same reason: these
    /// are the files the *container* mounts, so they have to survive a `runtime_dir` wipe and have to
    /// sit on a path the carrier can share with the daemon. `NEKOTUI_HOME` moves both.
    #[must_use]
    pub fn dns_dir(&self) -> PathBuf {
        self.data_dir.join("dns")
    }

    /// The directory mounted at `/opt/adguardhome/conf`, holding `AdGuardHome.yaml`.
    ///
    /// A **directory** rather than a single file, because the resolver rewrites its own config on
    /// startup and on every settings change: a file mount would be either read-only — and the daemon
    /// would fail to write — or replaced wholesale by the daemon's own `rename`, which on some
    /// carriers leaves the container holding the old inode.
    #[must_use]
    pub fn dns_conf_dir(&self) -> PathBuf {
        self.dns_dir().join("conf")
    }

    /// The seed config the resolver is given.
    #[must_use]
    pub fn dns_conf_file(&self) -> PathBuf {
        self.dns_conf_dir().join("AdGuardHome.yaml")
    }

    /// The directory mounted at `/opt/adguardhome/work`.
    ///
    /// Apart from the config because the two have different owners in the resolver's own model: the
    /// config is a decision *we* made and rewrite on every activation, the working directory is
    /// scratch the resolver owns. Nothing here reads it back.
    #[must_use]
    pub fn dns_work_dir(&self) -> PathBuf {
        self.dns_dir().join("work")
    }

    /// The password the resolver's control interface is protected with (§D9), mode `0600`.
    ///
    /// Generated once and kept, rather than derived from anything: it exists so that a local process
    /// cannot drive the resolver's API, and a value that could be recomputed by another program would
    /// not be a secret at all.
    ///
    /// In `state_dir` and not in `dns_dir()`, and that placement is the point: `dns_dir()` is mounted
    /// into the container, so a file there is a file the container can read — and the container
    /// already holds the bcrypt hash of this value in the config it is given, which is all it needs.
    /// Keeping the plaintext outside the mount is what makes "the container cannot read the password"
    /// a property of the layout rather than of nobody looking.
    #[must_use]
    pub fn dns_ui_password_file(&self) -> PathBuf {
        self.state_dir.join("dns-ui-password")
    }

    /// The WARP account file's directory — the **only** place a WARP secret is ever stored.
    ///
    /// Under `data_dir`, and the placement is the security argument rather than a convention
    /// (handbook W4, rule §22.11). `data_dir` is already the owner-only tree this file's mode assumes,
    /// so a new file inside it is `0600` by the same mechanism as `config.json` and
    /// `owner-lock.json`, and — unlike a file under `state_dir` — it is not something a backup of
    /// *machine state* sweeps up. `backup.rs` copies `warp_state` as an ordinary table and never
    /// touches this directory, and the export path walks the database, so the secrets are absent from
    /// both by construction rather than by a filter somebody can forget to extend.
    #[must_use]
    pub fn warp_data_dir(&self) -> PathBuf {
        self.data_dir.join("warp")
    }

    /// The sidecar's log file name, shared with `neko-runtime::sidecar::process::LOG_NAME`.
    ///
    /// Engine-neutral, and duplicated in the runtime crate rather than imported because
    /// `neko-platform` does not depend on it. The two are pinned to each other by a test in
    /// `neko-runtime::sidecar::process`; see [`AppPaths::warp_sidecar_log_file`] for why the name is not
    /// the engine's own.
    pub const WARP_SIDECAR_LOG_NAME: &str = "engine.log";

    /// The WARP account file itself, mode `0600`.
    ///
    /// The name `account.json` is the previous client's, because the file is not ours to read: its
    /// field names are the wire format this product has to reproduce exactly (`ADR-0078` decision 1).
    /// It is the **legacy** single-account file — the iteration-39 fold reads it once and deletes it.
    #[must_use]
    pub fn warp_account_file(&self) -> PathBuf {
        self.warp_data_dir().join("account.json")
    }

    /// The per-profile secrets directory: `<data_dir>/warp/profiles`.
    ///
    /// One file per catalogue row (`ADR-0100`), each mode `0600` like [`AppPaths::warp_account_file`]
    /// and for the same reason: the directory is inside the owner-only `data_dir` tree, is never
    /// copied by a database backup and never walked by an export. The legacy single `account.json`
    /// stays where it is, because the fold and older builds look for that exact path.
    #[must_use]
    pub fn warp_profiles_dir(&self) -> PathBuf {
        self.warp_data_dir().join("profiles")
    }

    /// The secrets file for one profile: `<data_dir>/warp/profiles/<id>.json`, mode `0600`.
    ///
    /// `id` is the ULID the row carries, so the file name is also the row's key and the two cannot
    /// drift. Nothing here validates the id — a store that wrote a row with an id this path could not
    /// name is a defect the caller (the one that minted the id) prevents.
    #[must_use]
    pub fn warp_profile_file(&self, id: &str) -> PathBuf {
        self.warp_profiles_dir().join(format!("{id}.json"))
    }

    /// Where the endpoint transport's ephemeral Xray keeps its `config.json`, pid record and log.
    ///
    /// Under `runtime_dir`, not `data_dir`: the config is derived from the request, holds no
    /// long-lived secret, and is removed when the acquire ends. One unique subdirectory per attempt
    /// is created under this root, so two acquires cannot overwrite each other's pid record.
    #[must_use]
    pub fn api_transport_runtime_dir(&self) -> PathBuf {
        self.runtime_dir.join("api-transport")
    }

    /// Where the WARP sidecar's **transient** files live: the rendered `config.json`, the pid file and
    /// the engine's own log.
    ///
    /// Under `runtime_dir`, and the split from [`AppPaths::warp_data_dir`] is the point. Everything
    /// here is derived from the account and can be thrown away and re-rendered (handbook §13.4:
    /// `config.json` exists only while the sidecar lives); everything there cannot be re-derived without
    /// a network round trip that may be exactly what is unavailable. Mixing them would mean either
    /// throwing away the account on a routine wipe or shipping a secret in a runtime directory that
    /// diagnostics copy around.
    #[must_use]
    pub fn warp_runtime_dir(&self) -> PathBuf {
        self.runtime_dir.join("warp")
    }

    /// The `config.json` handed to the sidecar, mode `0600`.
    ///
    /// A fixed name in a runtime directory rather than a per-run name: the engine is given an
    /// explicit path, so the file's name is ours to choose, and a stable one means an orphaned file
    /// from a killed process is recognisable instead of accumulating.
    #[must_use]
    pub fn warp_sidecar_config_file(&self) -> PathBuf {
        self.warp_runtime_dir().join("config.json")
    }

    /// The sidecar's recorded process identity, mode `0600`.
    ///
    /// A pid *and* a start identity, not a pid alone — an operating system recycles pids, and a
    /// file that carried only the number would let a start-up sweep kill whatever now holds it.
    /// Written by `neko-runtime::sidecar::process` and read only by the same module's reconciliation.
    #[must_use]
    pub fn warp_run_pid_file(&self) -> PathBuf {
        self.warp_runtime_dir().join("run.pid")
    }

    /// The sidecar's own output, mode `0600`, written through redaction.
    ///
    /// Deliberately **not** the main journal: the engine can echo a token from a failed handshake,
    /// and the main journal is copied around by diagnostics and support bundles in a way this file is
    /// not. `neko-runtime::sidecar::process` redacts every line on the way in (handbook §15.1).
    ///
    /// Named for the **sidecar**, not for the binary: the engine is `xray` for both transports since
    /// `ADR-0203`, and a name tied to one engine would outlive it. The name is a const here and in
    /// `neko-runtime::sidecar::process::LOG_NAME` rather than a string literal in both, because the two
    /// paths must agree and a disagreement is a diagnostic that cannot find its log.
    ///
    /// Handbook §8.4 named the file after the engine of that time; the rename is a deliberate,
    /// recorded deviation (iteration 35), for the reason above.
    #[must_use]
    pub fn warp_sidecar_log_file(&self) -> PathBuf {
        self.warp_runtime_dir().join(Self::WARP_SIDECAR_LOG_NAME)
    }
}

#[cfg(unix)]
fn current_uid() -> Result<u32, PublicError> {
    use std::os::unix::fs::MetadataExt;

    let dirs = directories::BaseDirs::new()
        .ok_or_else(|| PublicError::new(ErrorCode::IoError, "cannot resolve user directories"))?;
    std::fs::metadata(dirs.home_dir())
        .map(|metadata| metadata.uid())
        .map_err(|error| io_error(&error))
}

fn absolute_without_io(path: PathBuf) -> Result<PathBuf, PublicError> {
    if path.is_absolute() {
        return Ok(path);
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .map_err(|error| io_error(&error))
}

/// Restrict a NekoTUI-owned directory to the current user where the platform supports it. Shared by
/// every writer that may have to re-create a directory outside startup, so permissions never depend
/// on which module happened to create it.
#[cfg(unix)]
pub(crate) fn set_private_dir(path: &Path) -> Result<(), PublicError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| io_error(&error))
}
/// The Windows half: the caller's ACL already restricts the directory, so there is nothing to set.
///
/// The `Result` is kept so the signature matches the Unix half and every caller keeps its `?`;
/// clippy would otherwise read an always-`Ok` body as an unnecessary wrapper.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
pub(crate) fn set_private_dir(_path: &Path) -> Result<(), PublicError> {
    Ok(())
}
fn io_error(err: &std::io::Error) -> PublicError {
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

    #[test]
    fn the_daemon_control_files_are_persistent_and_not_in_the_swept_runtime_dir() {
        let paths = AppPaths::under(PathBuf::from("/tmp/nekotui"));
        assert_eq!(paths.daemon_file(), paths.data_dir.join("daemon.json"));
        assert_eq!(paths.token_file(), paths.data_dir.join("daemon.token"));
        // The whole point of `ADR-0202`: neither file is under the directory the OS may empty.
        assert!(!paths.daemon_file().starts_with(&paths.runtime_dir));
        assert!(!paths.token_file().starts_with(&paths.runtime_dir));
        // The pre-iteration-73 spellings stay available, read-only, for a daemon still running on them.
        assert_eq!(
            paths.legacy_daemon_file(),
            paths.runtime_dir.join("daemon.json")
        );
        assert_eq!(
            paths.legacy_token_file(),
            paths.runtime_dir.join("daemon.token")
        );
    }

    #[test]
    fn the_asset_store_path_is_addressed_by_digest_and_the_run_dir_is_derived_state() {
        let paths = AppPaths::under(PathBuf::from("/tmp/nekotui"));
        let asset = AssetRef {
            sha256: [0xab; 32],
            name: "../../escape.txt".to_owned(),
            size: 3,
        };
        let resolved = paths.zapret_asset_path(&asset);
        assert_eq!(resolved, paths.zapret_assets_dir().join("ab".repeat(32)));
        // The untrusted display name must not reach the store path at all.
        assert!(!resolved.to_string_lossy().contains("escape"));
        // The run directory is derived state under `runtime_dir`, not part of the catalog.
        assert_eq!(paths.zapret_run_dir(), paths.runtime_dir.join("zapret"));
        assert!(
            !paths
                .zapret_run_dir()
                .starts_with(paths.zapret_catalog_dir())
        );
    }

    #[test]
    fn the_api_transport_sidecar_is_derived_state_under_runtime() {
        let paths = AppPaths::under(PathBuf::from("/tmp/nekotui"));
        assert_eq!(
            paths.api_transport_runtime_dir(),
            paths.runtime_dir.join("api-transport")
        );
        assert!(
            !paths
                .api_transport_runtime_dir()
                .starts_with(&paths.data_dir)
        );
    }
}
