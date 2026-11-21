//! The defaults a fresh installation starts with, shipped beside the bundle's binaries.
//!
//! A package carries `nekotui-defaults.toml`. When `config-v1.json` does not exist yet,
//! [`crate::AppConfig::load_or_create`] copies the values in that file into the new configuration and
//! then never reads it again — a **seed**, not a live priority level. That distinction is the whole
//! point (`ADR-0203`):
//!
//! * the seeded value lives in the same file the user already edits, so it is visible, editable and
//!   survives every start without the packaged file having to stay where it was;
//! * an existing installation is **never** rewritten, so upgrading the bundle cannot silently move a
//!   working tunnel to a different name;
//! * the runtime priority stays the four documented levels (`node → env → config → compiled
//!   default`), because the seed lands in `config`, not in a fifth level nobody can find.
//!
//! # Where the file is looked for
//!
//! 1. `NEKOTUI_DEFAULTS_FILE`, when set — a path for development and tests, not a value override;
//! 2. `<exe_dir>/nekotui-defaults.toml` — the bundle root, which is the same anchor the tool resolvers
//!    already use (`current_exe`), so no new directory convention is introduced;
//! 3. `<exe_dir>/../Resources/nekotui-defaults.toml` — for a future macOS `.app`, whose executables
//!    live in `Contents/MacOS` and whose resources belong in `Contents/Resources`.
//!
//! Nothing is read from the working directory: a daemon started by launchd or systemd has `/` as its
//! cwd, and a relative lookup would silently find the wrong file or none.
//!
//! # Failure policy
//!
//! A missing file is not an error — a build without one simply starts from the compiled defaults. A
//! malformed file, an unreadable one, or one written for a newer `format` is reported on stderr (the
//! configuration is loaded before logging exists, which is the same channel the corrupt-config
//! quarantine uses) and ignored. A packaged default must never be able to prevent the application from
//! starting.

use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The path to the packaged defaults file, for development and tests.
///
/// It names **where** the seeded file is read from; it does not override a value and it is not
/// consulted after the first run.
pub const DEFAULTS_FILE_ENV: &str = "NEKOTUI_DEFAULTS_FILE";

/// The file name a bundle stages beside `nekotui` and `nekotuid`.
pub const DEFAULTS_FILE_NAME: &str = "nekotui-defaults.toml";

/// The highest `format` this binary understands.
///
/// `2` is the release that also seeds the undesirable-colo list (`ADR-0217`). A `format` 1 file is
/// still read; the seed's fields are merged, and the marker distinguishes an installation that has
/// seen this version from one that has not.
pub const SUPPORTED_FORMAT: u32 = 2;

/// What a fresh installation is seeded with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FirstRunDefaults {
    /// `[warp.masque].sni`, when present and non-empty.
    pub masque_sni: Option<String>,
    /// `[warp.masque].candidates`, when present and non-empty.
    pub masque_sni_candidates: Vec<String>,
    /// `[warp].unwanted_colos`, when present and non-empty.
    pub unwanted_colos: Vec<String>,
}

impl FirstRunDefaults {
    /// Read the packaged defaults, if this installation has any.
    ///
    /// Best-effort by design: every problem is a warning and a `None`, never an error the caller has
    /// to handle before the application can start.
    #[must_use]
    pub fn discover() -> Option<Self> {
        let path = defaults_file_path()?;
        Self::from_path(&path)
    }

    /// Read one file. Separated from [`Self::discover`] so a test can name a scratch file instead of
    /// mutating the process environment (this workspace forbids `set_var`).
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => {
                eprintln!(
                    "warning: cannot read packaged defaults {}: {error}",
                    path.display()
                );
                return None;
            }
        };
        match Self::parse(&text) {
            Ok(defaults) if !defaults.is_empty() => Some(defaults),
            Ok(_) => None,
            Err(reason) => {
                eprintln!(
                    "warning: ignoring packaged defaults {}: {reason}",
                    path.display()
                );
                None
            }
        }
    }

    /// Parse the TOML. Unknown keys are ignored, so a newer bundle's extra settings do not stop an
    /// older binary from seeding the ones it understands.
    fn parse(text: &str) -> Result<Self, String> {
        let file: DefaultsFile = toml::from_str(text).map_err(|error| error.to_string())?;
        if let Some(format) = file.format
            && format > SUPPORTED_FORMAT
        {
            return Err(format!(
                "format {format} is newer than the supported {SUPPORTED_FORMAT}"
            ));
        }
        let sni = file
            .warp
            .masque
            .sni
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let candidates = file
            .warp
            .masque
            .candidates
            .into_iter()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .collect();
        let unwanted_colos = file
            .warp
            .unwanted_colos
            .into_iter()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .collect();
        Ok(Self {
            masque_sni: sni,
            masque_sni_candidates: candidates,
            unwanted_colos,
        })
    }

    /// Whether this file names anything to seed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.masque_sni.is_none()
            && self.masque_sni_candidates.is_empty()
            && self.unwanted_colos.is_empty()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DefaultsFile {
    format: Option<u32>,
    warp: WarpDefaults,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct WarpDefaults {
    masque: MasqueDefaults,
    /// Cloudflare colos the acquire panel treats as undesirable (`ADR-0217`).
    unwanted_colos: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct MasqueDefaults {
    sni: Option<String>,
    candidates: Vec<String>,
}

fn defaults_file_path() -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os(DEFAULTS_FILE_ENV) {
        let path = PathBuf::from(raw);
        if path.is_file() {
            return Some(path);
        }
        eprintln!(
            "warning: {DEFAULTS_FILE_ENV} points at {}, which is not a file",
            path.display()
        );
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let beside = dir.join(DEFAULTS_FILE_NAME);
    if beside.is_file() {
        return Some(beside);
    }
    let resources = dir.parent()?.join("Resources").join(DEFAULTS_FILE_NAME);
    resources.is_file().then_some(resources)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("nekotui-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch root");
        root
    }

    #[test]
    fn the_documented_sections_are_read_and_trimmed() {
        let dir = scratch("defaults-parse");
        let path = dir.join(DEFAULTS_FILE_NAME);
        std::fs::write(
            &path,
            "format = 2\n[warp.masque]\nsni = \"  yandex.ru  \"\ncandidates = [\" ozon.ru \", \"\"]\n[warp]\nunwanted_colos = [\" dme \", \"\", \"WAW\"]\n",
        )
        .expect("write");
        let defaults = FirstRunDefaults::from_path(&path).expect("defaults");
        assert_eq!(defaults.masque_sni.as_deref(), Some("yandex.ru"));
        assert_eq!(defaults.masque_sni_candidates, ["ozon.ru"]);
        assert_eq!(defaults.unwanted_colos, ["dme", "WAW"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_key_does_not_stop_the_known_ones_from_being_seeded() {
        let dir = scratch("defaults-unknown-key");
        let path = dir.join(DEFAULTS_FILE_NAME);
        std::fs::write(
            &path,
            "format = 2\n[warp.masque]\nsni = \"yandex.ru\"\n[warp.other]\nfuture = true\n",
        )
        .expect("write");
        let defaults = FirstRunDefaults::from_path(&path).expect("defaults");
        assert_eq!(defaults.masque_sni.as_deref(), Some("yandex.ru"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_format_is_ignored_rather_than_guessed_at() {
        let dir = scratch("defaults-newer-format");
        let path = dir.join(DEFAULTS_FILE_NAME);
        std::fs::write(&path, "format = 3\n[warp.masque]\nsni = \"yandex.ru\"\n").expect("write");
        assert_eq!(FirstRunDefaults::from_path(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_toml_is_ignored_and_does_not_panic() {
        let dir = scratch("defaults-malformed");
        let path = dir.join(DEFAULTS_FILE_NAME);
        std::fs::write(&path, "[warp.masque\nsni = ").expect("write");
        assert_eq!(FirstRunDefaults::from_path(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_file_is_not_an_error() {
        let dir = scratch("defaults-missing");
        assert_eq!(FirstRunDefaults::from_path(&dir.join("nope.toml")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_file_seeds_nothing() {
        let dir = scratch("defaults-empty");
        let path = dir.join(DEFAULTS_FILE_NAME);
        std::fs::write(&path, "format = 1\n").expect("write");
        assert_eq!(FirstRunDefaults::from_path(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The file the package actually ships must be parseable by the code that seeds it. Reading it
    /// from the repository is the point: a typo in `packaging/defaults` would otherwise only show up
    /// as a silently unseeded fresh installation.
    #[test]
    fn the_shipped_file_names_yandex_ru() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packaging/defaults/nekotui-defaults.toml");
        let defaults = FirstRunDefaults::from_path(&path).expect("the shipped defaults parse");
        assert_eq!(defaults.masque_sni.as_deref(), Some("yandex.ru"));
        assert_eq!(defaults.masque_sni_candidates, ["yandex.ru"]);
        assert_eq!(
            defaults.unwanted_colos,
            ["DME"],
            "the measured bad colo reaches a fresh or upgraded installation"
        );
    }
}
