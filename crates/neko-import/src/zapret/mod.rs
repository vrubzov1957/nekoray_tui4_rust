//! Zapret strategy import: `.bat` conversion, `zapret://` links, content-addressed assets.
//!
//! This module is the input half of the zapret track (handbook §14). It produces
//! [`neko_domain::ZapretStrategySpec`] values and nothing else — it knows nothing about
//! `neko-runtime`, the engines, or the store. The control layer routes a detected
//! `ImportFormat::Zapret` input here instead of through the server importer.
//!
//! ```text
//! clipboard / .bat file
//!   -> detector: zapret:// prefix, or a .bat extension
//!   -> codec::decode | batconv::convert
//!   -> ZapretStrategySpec, every Technique typed or explicitly Unknown, every AssetRef resolved
//! ```
//!
//! | Module | Responsibility |
//! |---|---|
//! | [`assets`] | content-addressed store: `materialize`/`resolve`/`verify`, and the [`assets::AssetResolver`] the converter resolves names through |
//! | [`batconv`] | own `.bat` → IR converter, strict about anything it cannot represent |
//! | [`codec`] | `zapret://v1/<b64url(deflate(json))>#name` encode/decode |

pub mod assets;
pub mod batconv;
pub mod codec;
pub mod known_bad;
/// Documentation-only registry of near-duplicate strategies; deliberately NOT a seed filter.
pub mod known_duplicates;
pub mod pack;
pub mod z2preset;

#[cfg(test)]
pub(crate) mod test_support;

use std::path::Path;

/// The three list files upstream's `service.bat` creates on first run.
///
/// The release does not ship them, and that is deliberate upstream: they are the lists the *user* is
/// meant to edit, and `service.bat`'s `load_user_lists` materialises them the first time the service
/// starts. Every strategy in the pinned Flowseal corpus references all three, so a conversion run
/// against a freshly-unpacked release fails 22 times for the same three names — which is why the
/// control layer writes them before it converts anything (see `neko_control::zapret`), and why this
/// constant is public rather than test-only.
///
/// They are created **empty**. Upstream seeds them with placeholder text, but the content is the
/// user's to choose and an empty list is the least presumptuous default; `test_support` uses empty
/// blobs for the same reason, so the product and the golden tests agree on the bytes.
pub const USER_LIST_NAMES: [&str; 3] = [
    "list-general-user.txt",
    "list-exclude-user.txt",
    "ipset-exclude-user.txt",
];

/// Which kind of zapret input a buffer or a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZapretSource {
    /// A `zapret://` link, decoded by [`codec::decode`].
    Uri,
    /// A `winws` `.bat` strategy file, converted by [`batconv::convert`].
    Bat,
    /// An `nfqws` profile file — one `--flag=value` per line — converted by
    /// [`batconv::convert_profile`].
    ///
    /// This is the second z1 input format (iteration 31). Both formats configure the same engine and
    /// name the same flags; they differ only in how they are **lexed**, so the converter shares one
    /// flag vocabulary and two front ends.
    Profile,
}

/// Classify `input` as a zapret strategy, given the path it was read from when there is one.
///
/// The handbook's pipeline (handbook §14.1) names two signals: a `zapret://` prefix, and a `.bat`
/// file extension when the path is known. The extension alone is not enough for the main UX though
/// — §15.2 routes the existing paste key through this detector, and a pasted `.bat` has no path —
/// so a buffer is also accepted as a `.bat` when it carries both `winws.exe` and a `--dpi-desync`
/// flag. Those two markers together are specific enough that no proxy subscription can produce them
/// by accident.
///
/// A profile is recognised by its opening flag instead (see [`is_profile_body`]), and is checked
/// last: a `.bat` names `winws.exe` and never opens with a `--` line, so the two rules cannot both
/// claim one input.
#[must_use]
pub fn detect_source(input: &str, path: Option<&Path>) -> Option<ZapretSource> {
    if path
        .and_then(Path::extension)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("bat"))
    {
        return Some(ZapretSource::Bat);
    }
    if codec::is_zapret_uri(input) {
        return Some(ZapretSource::Uri);
    }
    if crate::detector::contains_ascii_case_insensitive(input, "winws.exe")
        && crate::detector::contains_ascii_case_insensitive(input, "--dpi-desync")
    {
        return Some(ZapretSource::Bat);
    }
    if is_profile_body(input) {
        return Some(ZapretSource::Profile);
    }
    None
}

/// Whether `input` opens with an `nfqws` profile flag.
///
/// The signal is the **first meaningful line**: blank lines and `#` comments are skipped, and what
/// remains must start with `--`. That is deliberately narrow, because the alternatives are all too
/// loose: a `.txt` extension is not enough (half the files a user might point at are `.txt`), and
/// "contains `--dpi-desync`" would also match a pasted fragment of a `.bat`, which the marker check
/// in [`detect_source`] has already claimed.
///
/// The line-oriented shape is the format's own contract rather than a convenience: a profile has no
/// continuation rule, so a line that does not begin with `--` is a defect to report, not a token to
/// join to the previous one.
#[must_use]
fn is_profile_body(input: &str) -> bool {
    input
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .is_some_and(|line| line.starts_with("--"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_bat_extension_is_enough_even_without_reading_the_file() {
        assert_eq!(
            detect_source("", Some(&PathBuf::from("general (ALT11).BAT"))),
            Some(ZapretSource::Bat)
        );
    }

    #[test]
    fn a_pasted_bat_body_is_recognised_by_its_markers() {
        let body = "@echo off\nstart /min \"%BIN%winws.exe\" --wf-tcp=443 --dpi-desync=fake\n";
        assert_eq!(detect_source(body, None), Some(ZapretSource::Bat));
    }

    #[test]
    fn a_profile_is_recognised_by_its_opening_flag() {
        let body = "# Preset: original_bolvan_v2_badsum_test\n# IconColor: #60cdff\n\n\
                    --wf-tcp=80,443\n\n--filter-tcp=443\n--dpi-desync=multisplit\n";
        assert_eq!(detect_source(body, None), Some(ZapretSource::Profile));
    }

    #[test]
    fn leading_comments_and_blank_lines_do_not_hide_a_profile() {
        // The header block is arbitrary: `#` comments and blank lines are skipped until the first
        // meaningful line, so a preset whose comments grow stays detectable.
        let body = "\n\n# a\n\n# b\n\n--wf-udp=443\n";
        assert_eq!(detect_source(body, None), Some(ZapretSource::Profile));
    }

    #[test]
    fn a_txt_path_alone_is_not_a_profile() {
        // The extension must not decide: a domain list is also `.txt`, and treating one as a
        // strategy would import a file whose every line is a hostname.
        assert_eq!(
            detect_source(
                "example.com\nyoutube.com\n",
                Some(&PathBuf::from("list.txt"))
            ),
            None
        );
    }

    #[test]
    fn a_bat_body_is_not_mistaken_for_a_profile() {
        // The marker check runs first, so the shared `--dpi-desync` flag cannot pull a `.bat`
        // into the profile branch.
        let body = "start /min \"%BIN%winws.exe\" --wf-tcp=443 --dpi-desync=fake\n";
        assert_eq!(detect_source(body, None), Some(ZapretSource::Bat));
    }

    #[test]
    fn a_zapret_link_is_recognised_without_a_path() {
        assert_eq!(
            detect_source("zapret://v1/AAAA#x", None),
            Some(ZapretSource::Uri)
        );
    }

    #[test]
    fn proxy_inputs_and_unrelated_text_are_not_zapret() {
        for input in [
            "vless://00000000-0000-0000-0000-000000000001@example.com:443",
            "proxies:\n  - name: a\n",
            "just some text with a --dpi-desync flag but no engine",
            "winws.exe mentioned without any strategy flags",
        ] {
            assert_eq!(detect_source(input, None), None, "for {input:?}");
        }
        assert_eq!(
            detect_source("vless://x", Some(&PathBuf::from("sub.txt"))),
            None
        );
    }
}
