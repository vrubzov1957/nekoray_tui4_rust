//! `.bat` → [`ZapretStrategySpec`] converter (handbook §14.2).
//!
//! This is our own implementation. It reuses the upstream Go `cmd/batconv` **rules** — which flag
//! becomes which IR field, and which `--dpi-desync` mode actually consumes which knob — but not its
//! code: that converter is a Go binary, not a Rust library, and the handbook explicitly requires an
//! independent implementation whose behaviour is then cross-checked against it in golden tests
//! (§1 п.10).
//!
//! # Strictness
//!
//! Nothing is ever dropped silently. Three failure classes are distinguished, because they mean
//! different things to whoever reads the message:
//!
//! 1. **Unknown flag** — the token is not a `winws` flag at all (a typo, or a flag from a newer
//!    upstream). Reported with the file, the line and the flag.
//! 2. **Unrepresentable flag** — a real `winws` flag whose value IR v1 has no field for
//!    (`--dpi-desync-ttl`, `--dpi-desync-ipfrag-pos-tcp`, `--wssize-cutoff`, …). Reported as such,
//!    with the reason. Dropping it would produce a strategy quietly weaker than the source, which is
//!    the one outcome the handbook forbids outright.
//! 3. **Unconsumed knob** — a knob that *is* representable, but whose profile contains no
//!    `--dpi-desync` mode that reads it. This is the upstream rule, and it is what catches a profile
//!    where `--dpi-desync=multisplit` was paired with `--dpi-desync-fake-tls` by mistake.
//!
//! # Knob → op attachment
//!
//! `winws` keeps every `--dpi-desync-*` knob on the profile; the IR keeps it on the individual op
//! that consumes it. The table below is derived from `nfq/desync.c` (which desync mode actually
//! reads which field) and mirrors the upstream converter's documented table:
//!
//! | Knob | Consumed by |
//! |---|---|
//! | `--dpi-desync-repeats` | [`Technique::Fake`], [`Technique::FakeKnown`], [`Technique::FakedSplit`], [`Technique::FakedDisorder`], [`Technique::HostFakeSplit`] |
//! | `--dpi-desync-fooling` | [`Technique::Fake`], [`Technique::FakedSplit`], [`Technique::HostFakeSplit`] |
//! | `--dpi-desync-any-protocol` | every mode whose IR variant carries `any_protocol` |
//! | `--dpi-desync-badseq-increment` | [`Technique::Fake`], [`Technique::FakedSplit`] |
//! | `--dpi-desync-fake-tls-mod` | [`Technique::Fake`] |
//! | `--dpi-desync-fake-*` | [`Technique::Fake`] |
//! | `--dpi-desync-fakedsplit-pattern` | [`Technique::FakedSplit`] |
//! | `--dpi-desync-split-pos` | [`Technique::FakedSplit`], [`Technique::Multisplit`], [`Technique::Multidisorder`] |
//! | `--dpi-desync-split-seqovl[-pattern]` | [`Technique::Multisplit`], [`Technique::Multidisorder`] |
//! | `--dpi-desync-hostfakesplit-mod` | [`Technique::HostFakeSplit`] |
//! | `--dpi-desync-cutoff` | the profile, not an op |
//! | `--dpi-desync-split-tls` | [`Technique::FakedSplit`], [`Technique::Multisplit`], [`Technique::Multidisorder`] — translated into a split position, see below |
//! | `--dup`, `--dup-cutoff`, `--dup-fooling` | their own [`Technique::Dup`] op, appended after the desync modes |
//! | `--ip-id` | its own [`Technique::IpId`] op, appended after the desync modes |
//! | `--wssize` | its own [`Technique::WsSize`] op, appended after the desync modes |
//!
//! The pseudo-ops go last because `wssize` and `ip_id` only mutate a packet that a desync mode
//! already planned (`desync.Phase == PhaseModify` in `nfq/desync.c`). `winws` accepts them anywhere
//! on the command line, but the argv backend has to emit them in phase order. `--dup` is appended
//! last for a different reason: it acts on the **original** packet, which `nfq/desync.c` hands to
//! `tcp_orig_send` *after* the modes have had their say, so "after the modes" is where it belongs
//! in the emitted order too.
//!
//! Two flags are accepted and deliberately produce nothing:
//!
//! * `--comment` is inert in the engine itself — `nfqws.c`'s arm is `case IDX_COMMENT: break;` and
//!   `struct desync_profile` has no field for it. It exists so a generated command line can carry a
//!   label. Discarding it therefore loses no meaning, which is the one case where the
//!   never-drop-silently rule has nothing to protect.
//! * `--dpi-desync-split-tls` is deprecated by `nfqws` itself ("use `--dpi-desync-split-pos` with
//!   markers") and appends to the same `dp->splits[]` array, so it is a *spelling* of a split
//!   position rather than a mode. Its three accepted names are translated, not passed through —
//!   see [`split_tls_pos`].
//!
//! # Batch syntax
//!
//! A `.bat` statement is one logical line: physical lines are joined while the previous one ends
//! with a bare `^` (`cmd.exe`'s line continuation). Inside the joined line, `"` toggles quoting and,
//! outside quotes, `^` escapes the next character — which is how Flowseal writes
//! `--dpi-desync-fake-tls=^!`, where the value is a single `!`. Only the statement containing
//! `winws.exe` is read, and everything before its first `--` token is the `start "…" /min "…"`
//! prefix and is discarded.
//!
//! # The second input format
//!
//! `winws` also runs from a one-flag-per-line profile file — the shape `ZapretGUI` ships as
//! `presets/winws1_builtin/*.txt`, and the shape `nfqws2` uses natively. [`convert_profile`] reads
//! it. The two formats differ only in **lexing**: a profile file has `#` comments, no `^`
//! continuation, no `%VAR%` expansion, and one argument per line, so a value may contain spaces
//! (`--comment=Russia blacklist TCP wide`). Both formats feed the *same* [`parse_flags`], because
//! the flag vocabulary is identical — only the way the words are cut apart differs. Adding a second
//! parser would have duplicated every arm in [`apply_known_flag`] and [`apply_desync_flag`].
//!
//! `%BIN%` and `%LISTS%` expand to nothing, because the converter records the bare file name and the
//! asset store addresses bytes by digest. `%GameFilterTCP%`/`%GameFilterUDP%`/`%GameFilter%` expand
//! exactly as `service.bat`'s `load_game_filter` does — see [`GameFilter`]. Any other `%…%` that
//! survives into the flag region is a hard error rather than a literal, so an unknown variable can
//! never end up inside a hostlist path.

use crate::zapret::assets::{AssetResolver, is_safe_name};
use neko_domain::{
    AssetKind, AssetRef, ErrorCode, FakePayload, FakePayloads, FilterSet, Fooling,
    IR_SCHEMA_VERSION, IpIdMode, PortSpec, Proto, PublicError, StrategyProvenance, Technique,
    WindowSpec, ZapretProfile, ZapretStrategyId, ZapretStrategySpec,
};
use std::collections::{HashMap, HashSet};
use thiserror::Error;

/// Upstream release the golden fixtures are pinned to (handbook §1 п.10).
pub const FLOWSEAL_TAG: &str = "1.10.3";

/// `ZapretGUI` distribution the profile-format fixtures were extracted from.
///
/// Not a tag, because there is none to point at: the corpus came out of `Zapret2Setup_21_1_1_7.exe`,
/// and `upstream/zapretgui.toml` records the installer, its archive digest and the extraction date
/// instead of inventing a commit. The value here is the version a reader will recognise, and the
/// provenance record is what carries the rest.
pub const ZAPRETGUI_TAG: &str = "21.1.1.7";

/// Port `service.bat` substitutes for a game-filter side that is switched off.
///
/// `12` is deliberately a port nothing listens on, so the window and the game-filter profiles match
/// no real traffic. It is a real value, not a sentinel, and the converter records it verbatim.
pub const GAME_FILTER_DISABLED_PORTS: &str = "12";

/// Default port range `service.bat` substitutes for an enabled game-filter side.
pub const GAME_FILTER_DEFAULT_PORTS: &str = "1024-65535";

/// Longest generated profile name, in bytes.
const MAX_PROFILE_NAME_BYTES: usize = 80;

/// Largest `--dup=` the engine accepts, from `nfq/nfqws.c` (`dup-repeats must be within 0..1024`).
///
/// Shared with the compiler as a fact about the engine rather than a policy of ours: the converter
/// refuses a larger value at import and the argv backend refuses it again at compile, so a spec that
/// arrived from somewhere other than this converter cannot smuggle one past either.
pub const DUP_MAX_REPEATS: u16 = 1024;

// ---------------------------------------------------------------------------------------------
// Options and results
// ---------------------------------------------------------------------------------------------

/// How `%GameFilterTCP%` and `%GameFilterUDP%` expand.
///
/// Mirrors `service.bat`'s `load_game_filter`, including the fact that the range is user-settable
/// (`:change_game_filter_range`) — hence a pair of strings rather than an on/off flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFilter {
    tcp: String,
    udp: String,
}

impl GameFilter {
    /// Both sides off — the state a fresh checkout is in.
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            tcp: GAME_FILTER_DISABLED_PORTS.to_owned(),
            udp: GAME_FILTER_DISABLED_PORTS.to_owned(),
        }
    }

    /// TCP side on, UDP side off.
    #[must_use]
    pub fn enabled_tcp() -> Self {
        Self {
            tcp: GAME_FILTER_DEFAULT_PORTS.to_owned(),
            udp: GAME_FILTER_DISABLED_PORTS.to_owned(),
        }
    }

    /// UDP side on, TCP side off.
    #[must_use]
    pub fn enabled_udp() -> Self {
        Self {
            tcp: GAME_FILTER_DISABLED_PORTS.to_owned(),
            udp: GAME_FILTER_DEFAULT_PORTS.to_owned(),
        }
    }

    /// Both sides on.
    #[must_use]
    pub fn enabled_both() -> Self {
        Self {
            tcp: GAME_FILTER_DEFAULT_PORTS.to_owned(),
            udp: GAME_FILTER_DEFAULT_PORTS.to_owned(),
        }
    }

    /// Explicit ranges, for a user who narrowed the range in `service.bat`.
    #[must_use]
    pub fn custom(tcp: impl Into<String>, udp: impl Into<String>) -> Self {
        Self {
            tcp: tcp.into(),
            udp: udp.into(),
        }
    }

    /// Expansion of `%GameFilterTCP%` and `%GameFilter%`.
    #[must_use]
    pub fn tcp(&self) -> &str {
        &self.tcp
    }

    /// Expansion of `%GameFilterUDP%`.
    #[must_use]
    pub fn udp(&self) -> &str {
        &self.udp
    }

    /// `true` when the TCP side still carries the "switched off" placeholder port.
    #[must_use]
    pub fn tcp_is_disabled(&self) -> bool {
        self.tcp == GAME_FILTER_DISABLED_PORTS
    }

    /// `true` when the UDP side still carries the "switched off" placeholder port.
    #[must_use]
    pub fn udp_is_disabled(&self) -> bool {
        self.udp == GAME_FILTER_DISABLED_PORTS
    }
}

impl Default for GameFilter {
    fn default() -> Self {
        Self::disabled()
    }
}

/// Everything the converter needs that is not in the `.bat` itself.
#[derive(Debug, Clone)]
pub struct ConvertOptions<'a> {
    /// Name of the `.bat` file. Recorded in the provenance and used in every diagnostic.
    pub source_file: &'a str,
    /// Pinned upstream tag, recorded so a future pin bump is visible in the stored spec.
    pub upstream_tag: &'a str,
    /// Strategy name; the display name [`display_name_for`] derives from the source when `None`.
    pub name: Option<String>,
    /// Free-text description; a generated one when `None`.
    pub description: Option<String>,
    /// `%GameFilter*%` expansion.
    pub game_filter: GameFilter,
    /// Identifier to assign; a fresh one when `None`.
    pub id: Option<ZapretStrategyId>,
    /// The supplier the display name is bracketed with (ADR-0086), e.g. `flowseal`.
    ///
    /// Told to the converter rather than inferred from the file, because "who wrote this" is not
    /// recoverable from a file name: `ZapretGUI` ships presets it wrote next to ones it republished
    /// from bol-van, and both arrive in the same directory. The vendoring manifest knows which is
    /// which; the converter does not, and must not guess.
    pub source: &'a str,
}

impl<'a> ConvertOptions<'a> {
    /// Options for `source_file` pinned at `upstream_tag`, with every default applied.
    #[must_use]
    pub fn new(source_file: &'a str, upstream_tag: &'a str) -> Self {
        Self {
            source_file,
            upstream_tag,
            name: None,
            description: None,
            game_filter: GameFilter::default(),
            id: None,
            source: FLOWSEAL_SOURCE,
        }
    }
}

/// Why a conversion succeeded but is worth telling the user about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertWarningCode {
    /// A profile's only port is the game-filter placeholder, so it matches no real traffic.
    GameFilterDisabled,
    /// A knob the profile sets that no op in it reads. The engine accepts it and ignores it, so it
    /// is passed through unchanged rather than refused — but the user is told, because it usually
    /// means the profile was assembled by hand and one of the two halves is not doing what it looks
    /// like it does.
    UnconsumedKnob,
    /// A value upstream left as a fill-in placeholder. The option is a raw passthrough, so the
    /// converter cannot repair it, but the engine cannot parse it either and exits at startup.
    PlaceholderValue,
}

impl ConvertWarningCode {
    /// Stable wire spelling, for logs and for the UI.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GameFilterDisabled => "game_filter_disabled",
            Self::UnconsumedKnob => "unconsumed_knob",
            Self::PlaceholderValue => "placeholder_value",
        }
    }
}

/// A non-fatal fidelity note about a conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertWarning {
    pub code: ConvertWarningCode,
    pub message: String,
    /// 1-based line in the source `.bat`.
    pub line: usize,
}

/// A successful conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedStrategy {
    pub spec: ZapretStrategySpec,
    pub warnings: Vec<ConvertWarning>,
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// A `.bat` that could not be converted into IR.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConvertError {
    #[error("{file}: no winws.exe command line found")]
    NoCommandLine { file: String },
    #[error("{file}:{line}: unterminated quote")]
    UnterminatedQuote { file: String, line: usize },
    #[error("{file}:{line}: {token:?} is not a flag")]
    NotAFlag {
        file: String,
        line: usize,
        token: String,
    },
    #[error("{file}:{line}: {flag} needs a value")]
    FlagNeedsValue {
        file: String,
        line: usize,
        flag: String,
    },
    #[error("{file}:{line}: {flag} is not a winws flag")]
    UnknownFlag {
        file: String,
        line: usize,
        flag: String,
    },
    #[error("{file}:{line}: {flag}: {detail}")]
    BadValue {
        file: String,
        line: usize,
        flag: String,
        detail: String,
    },
    #[error("{file}:{line}: {flag} is a winws flag with no IR v1 field: {detail}")]
    Unrepresentable {
        file: String,
        line: usize,
        flag: String,
        detail: String,
    },
    #[error("{file}: profile {profile} has neither --dpi-desync nor --ip-id/--wssize")]
    EmptyProfile { file: String, profile: usize },
    #[error("{file}: profile {profile}: {detail}")]
    ProfileShape {
        file: String,
        profile: usize,
        detail: String,
    },
    #[error("{file}: {count} referenced asset(s) could not be resolved: {names}")]
    UnresolvedAssets {
        file: String,
        count: usize,
        names: String,
    },
}

impl ConvertError {
    /// The `PublicError` a caller at the API boundary should surface.
    ///
    /// Asset problems map to [`ErrorCode::ZapretAssetMissing`] so the UI can offer "install the
    /// catalog pack"; everything else is a parse failure of a user-supplied file.
    #[must_use]
    pub fn to_public(&self) -> PublicError {
        let code = match self {
            Self::UnresolvedAssets { .. } => ErrorCode::ZapretAssetMissing,
            _ => ErrorCode::ParseFailed,
        };
        PublicError::new(code, self.to_string())
    }
}

impl From<ConvertError> for PublicError {
    fn from(value: ConvertError) -> Self {
        value.to_public()
    }
}

// ---------------------------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------------------------

/// Convert a `.bat` file into a validated [`ZapretStrategySpec`].
///
/// Asset names are resolved through `assets` once each, in first-seen order, *after* the whole
/// command line has been parsed. Every unresolved name is collected and reported together, so a user
/// missing four list files is told about all four rather than one per attempt (handbook §14.1:
/// assets are "resolved or registered as materialization required").
///
/// # Errors
///
/// Returns [`ConvertError`] for any of the classes described in the module documentation.
pub fn convert(
    src: &str,
    options: &ConvertOptions<'_>,
    assets: &mut dyn AssetResolver,
) -> Result<ConvertedStrategy, ConvertError> {
    let tokens = tokenize_statement(src, options)?;
    let parsed = parse_flags(&tokens, options)?;
    let refs = resolve_assets(&parsed, options, assets)?;
    let derived_name = options
        .name
        .clone()
        .unwrap_or_else(|| display_name_for(src, options.source_file, options.source));
    project(&parsed, &refs, options, derived_name, InputFormat::Bat)
}

/// Read a `winws` **profile file** — one flag per line, `#` comments, `--new` between profiles.
///
/// This is the shape `ZapretGUI` ships as `presets/winws1_builtin/*.txt`, and the shape `nfqws2`
/// uses natively. It is a second input *format*, not a second parser: the flag vocabulary is
/// identical to the `.bat` corpus, so this shares [`parse_flags`] and every arm behind it. Only the
/// way the words are cut apart differs, which is what [`tokenize_profile`] does.
///
/// # Errors
///
/// The same classes as [`convert`], plus [`ConvertError::NotAFlag`] for a line that is neither
/// blank, nor a comment, nor a flag.
pub fn convert_profile(
    src: &str,
    options: &ConvertOptions<'_>,
    assets: &mut dyn AssetResolver,
) -> Result<ConvertedStrategy, ConvertError> {
    let tokens = tokenize_profile(src, options)?;
    let parsed = parse_flags(&tokens, options)?;
    let refs = resolve_assets(&parsed, options, assets)?;
    let derived_name = options
        .name
        .clone()
        .unwrap_or_else(|| display_name_for(src, options.source_file, options.source));
    project(&parsed, &refs, options, derived_name, InputFormat::Profile)
}

/// Which of the two z1 input formats a conversion read.
///
/// It exists so the *result* can say which it was: the two produce the same IR, and the only thing
/// that must not be lost is where the strategy came from. `BatConvert` and `ProfileConvert` are
/// different claims about the source, and a converter that emitted one for both would put a false
/// statement in the catalog — the failure the slice test `the_profile_corpus_imports_as_its_own_format`
/// exists to catch.
#[derive(Debug, Clone, Copy)]
enum InputFormat {
    /// A `winws` batch script — the Flowseal corpus.
    Bat,
    /// An `nfqws` profile file — the `ZapretGUI` corpus.
    Profile,
}

impl InputFormat {
    /// The phrase the generated description uses for this format.
    fn noun(self) -> &'static str {
        match self {
            Self::Bat => "winws strategy",
            Self::Profile => "nfqws profile",
        }
    }
}

/// Tokenise a `winws` profile file: one argument per line, with the engine's own continuation rule.
///
/// The whole trimmed line is **one token**, and that is the point of this format rather than an
/// accident of it: a value may contain spaces (`--comment=Russia blacklist TCP wide`) and there is
/// no quoting to recover them, so splitting on whitespace — which is what the `.bat` lexer has to do
/// — would corrupt it.
///
/// # The continuation rule, and why it is here rather than absent
///
/// A line that starts with neither `--` nor `-` **continues the previous token's value**:
///
/// * `--ipset-exclude-ip=1.1.1.1,` followed by `1.0.0.1,` (and four more) appends, so the value
///   becomes the comma list the author wrapped — `1.1.1.1,1.0.0.1,212.109.195.93,...`, which is
///   exactly what `nfqws`' `parse_ip_list` splits. Five `YTDisBystro_31_*` presets ship this shape.
/// * `--wssize` followed by `1:6` supplies the value the flag was missing, i.e. `--wssize=1:6` —
///   `parse_ws_scale_factor`'s own spelling. Two `*wssize.txt` presets ship this shape.
///
/// This is not a guess about upstream's intent: `winws` reads a profile by joining every line with
/// a space and word-expanding the result (`config_from_file`, `nfq/nfqws.c`), so an option and its
/// value already may live on two lines, and the wrapped comma list is one token that was written
/// across several. Appending without a separator is what makes both read the same way.
///
/// A line that starts with a single `-` is a **long option**, canonicalised to `--`: `nfqws` parses
/// with `getopt_long_only`, which accepts one dash for a long option, and
/// `original_bolvan_v2_badsum_lite.txt` writes `-dpi-desync-fake-tls=` that way. The engine runs it,
/// so refusing it here would refuse a profile the engine accepts.
///
/// A continuation with no token to continue, or any other shape, is still reported rather than
/// guessed at.
fn tokenize_profile(src: &str, options: &ConvertOptions<'_>) -> Result<Vec<Token>, ConvertError> {
    let file = options.source_file;
    let normalised = src.replace("\r\n", "\n").replace('\r', "\n");
    let mut tokens: Vec<Token> = Vec::new();
    for (offset, raw) in normalised.split('\n').enumerate() {
        let line = offset + 1;
        let text = raw.trim();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        if let Some(rest) = text.strip_prefix("--") {
            tokens.push(Token {
                text: format!("--{rest}"),
                line,
            });
            continue;
        }
        if let Some(rest) = text.strip_prefix('-') {
            // `getopt_long_only`: one dash names the same long option. `rest` cannot be empty or
            // start with another dash — the two arms above have already taken those shapes.
            tokens.push(Token {
                text: format!("--{rest}"),
                line,
            });
            continue;
        }
        let Some(previous) = tokens.last_mut() else {
            return Err(ConvertError::NotAFlag {
                file: file.to_owned(),
                line,
                token: text.to_owned(),
            });
        };
        if !previous.text.contains('=') {
            previous.text.push('=');
        }
        previous.text.push_str(text);
    }
    if tokens.is_empty() {
        return Err(ConvertError::NoCommandLine {
            file: file.to_owned(),
        });
    }
    Ok(tokens)
}

// ---------------------------------------------------------------------------------------------
// Display name (ADR-0086)
// ---------------------------------------------------------------------------------------------

/// The source token a converted strategy's display name is suffixed with.
///
/// The same bracket the z2 pack stamps: both lineages are Flowseal's, and the bracket answers
/// «who wrote this» the same way in both engines, while the engine itself stays out of the name
/// (it has a column — ADR-0085 decision 1).
pub const FLOWSEAL_SOURCE: &str = "flowseal";

/// The supplier for the `winws1` profile-format presets vendored from `ZapretGUI`'s distribution.
///
/// `ZapretGUI` **republishes** as well as writes, so this is not the supplier of every file in
/// `fixtures/zapret/profile/` — see [`BOLVAN_SOURCE`].
pub const ZAPRETGUI_SOURCE: &str = "zapretgui";

/// The supplier for the presets `ZapretGUI` ships under its `original_bolvan_*` names.
///
/// Those names state their own authorship ("original bol-van v2"), and the recipes match bol-van's
/// own published examples, so `ZapretGUI` is the *distributor* here rather than the author — which
/// is exactly the distinction ADR-0081 draws when it puts the author in the name and the
/// distribution in the provenance.
pub const BOLVAN_SOURCE: &str = "bolvan";

/// The display name of a converted strategy: `<upstream name> [<source>]`, e.g.
/// `general ALT11 [flowseal]`.
///
/// This is what the strategy list shows (ADR-0085, extended to z1 by ADR-0086). The **identity** of
/// the row is not this string alone — `zapret_insert` matches name *and* engine, and falls back to
/// [`legacy_name`] for rows written before this format existed.
///
/// Normalisation is deliberately minimal: the `.bat` extension goes, upstream's grouping
/// parentheses (`general (ALT11)`) go because the z2 twin of this strategy reads `general ALT11`,
/// and whitespace collapses. Case is upstream's own — it is what the user recognises.
///
/// # Errors
///
/// Never: an empty upstream name degrades to `"strategy"`, the same floor [`slug`] has.
#[must_use]
pub fn display_name_for(src: &str, source_file: &str, source: &str) -> String {
    format!("{} [{source}]", upstream_name(src, source_file))
}

/// The **upstream** name alone: the part [`display_name_for`] puts before the bracket.
///
/// Extracted because a second reader needs it. The seeding filter
/// (`neko_import::zapret::known_bad`) is keyed by `(source, engine, upstream name)` — the file is
/// written in the corpus's vocabulary, not in the display name's, because a display name carries the
/// source it was imported from and would have to be rewritten if that source changed.
///
/// A caller that stripped the bracket off `display_name_for` would be re-deriving a fact this
/// function already knows, and the two would drift the first time the bracket changed shape — which
/// it just did, once, for the seventeen names that exist on two engines.
///
/// Normalisation is the one [`display_name_for`] documents: the `.bat` extension goes, upstream's
/// grouping parentheses (`general (ALT11)`) go because the z2 twin of this strategy reads
/// `general ALT11`, and whitespace collapses. Case is upstream's own — it is what the user recognises.
///
/// # Errors
///
/// Never: an empty upstream name degrades to `"strategy"`, the same floor [`slug`] has.
#[must_use]
pub fn upstream_name(src: &str, source_file: &str) -> String {
    let raw = upstream_file_name(src, source_file);
    // Case-insensitive `.bat` strip. The ends-with check also proves the tail is ASCII, so the
    // byte slice below lands on a char boundary.
    let stem = if raw.len() >= 4 && raw.to_ascii_lowercase().ends_with(".bat") {
        &raw[..raw.len() - 4]
    } else {
        raw
    };
    let mut out = String::with_capacity(stem.len());
    let mut pending_space = false;
    for character in stem.chars() {
        if character.is_whitespace() || character == '(' || character == ')' {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(character);
        }
    }
    if out.is_empty() {
        out.push_str("strategy");
    }
    out
}

/// [`display_name_for`] for the Flowseal corpus, which is what the `.bat` path always is.
#[must_use]
pub fn display_name(src: &str, source_file: &str) -> String {
    display_name_for(src, source_file, FLOWSEAL_SOURCE)
}

/// The supplier spelled as the start of a sentence, for the generated description.
///
/// The bracket in the display name keeps the supplier lowercase because it is an identity token
/// (ADR-0086); prose wants a capital. Only the first character is touched, so a supplier that is
/// already capitalised — or stylised, like `bolvan` — is left alone rather than "corrected".
fn source_label(source: &str) -> String {
    let mut characters = source.chars();
    match characters.next() {
        None => "unknown".to_owned(),
        Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
    }
}

/// The upstream file name this strategy is published under, without its extension.
///
/// Three spellings of the same fact exist on disk and this reads whichever is there, in this order:
///
/// * a **profile file** (`ZapretGUI`'s `presets/winws1_builtin/*.txt`) carries its published name in
///   a `# Preset: alt1` header, and its file name is a renormalised version of it;
/// * the **golden fixtures** rename the corpus so test paths stay stable (`general-alt11.bat`) and
///   carry the published name in a `:: File:` provenance header, which the batch parser ignores;
/// * a **real Flowseal checkout** carries it in the file name itself (`general (ALT11).bat`) and has
///   no such header.
///
/// A header wins over the file name because the file name is the renormalised one. A `:: File:`
/// value that does not end in `.bat` is not this header — it is a comment that happens to start with
/// the same four characters — and falls through to the next spelling.
fn upstream_file_name<'a>(src: &'a str, source_file: &'a str) -> &'a str {
    fn ends_with_bat(value: &str) -> bool {
        // `get`, not slicing: a byte offset that lands mid-character must decline the header
        // rather than panic on it.
        value
            .get(value.len().saturating_sub(4)..)
            .is_some_and(|ext| ext.eq_ignore_ascii_case(".bat"))
    }

    let preset_header = src.lines().find_map(|line| {
        let rest = line.trim().strip_prefix('#')?.trim_start();
        let value = rest.strip_prefix("Preset:")?.trim();
        (!value.is_empty()).then_some(value)
    });
    preset_header
        .or_else(|| {
            src.lines()
                .filter_map(|line| {
                    let rest = line.trim().strip_prefix("::")?.trim_start();
                    let value = rest.strip_prefix("File:")?.trim();
                    (!value.is_empty()).then_some(value)
                })
                .find(|value| ends_with_bat(value))
        })
        .unwrap_or(source_file)
}

/// The name this strategy was catalogued under **before** ADR-0086: the slug of `source_file`
/// (`general-alt11`).
///
/// It exists so a re-import can still find the row it is replacing. Import idempotency used to be
/// keyed on the name alone («a group holds at most one strategy of a given name»), so renaming the
/// display would otherwise leave the old row behind and add a second one — a catalog of 44 rows
/// holding 22 strategies. `zapret_insert` matches this key as a fallback, scoped to the same engine,
/// and renames the row in place.
#[must_use]
pub fn legacy_name(source_file: &str) -> String {
    slug(source_file)
}

// ---------------------------------------------------------------------------------------------
// Batch tokenisation
// ---------------------------------------------------------------------------------------------

/// One tokenised batch word plus the physical line it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    text: String,
    line: usize,
}

/// Find the `winws.exe` statement, join its `^` continuations, expand variables and tokenise.
fn tokenize_statement(src: &str, options: &ConvertOptions<'_>) -> Result<Vec<Token>, ConvertError> {
    let file = options.source_file;
    let normalised = src.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalised.split('\n').collect();
    let start = lines
        .iter()
        .position(|line| line.contains("winws.exe"))
        .ok_or_else(|| ConvertError::NoCommandLine {
            file: file.to_owned(),
        })?;

    let mut tokens = Vec::new();
    for (offset, raw) in lines[start..].iter().enumerate() {
        let line_no = start + offset + 1;
        let trimmed = raw.trim_end_matches([' ', '\t']);
        let continued = trimmed.ends_with('^');
        let body = if continued {
            trimmed.strip_suffix('^').unwrap_or(trimmed)
        } else {
            trimmed
        };
        tokens.extend(tokenize_line(
            &expand_vars(body, &options.game_filter),
            line_no,
            file,
        )?);
        if !continued {
            break;
        }
    }

    let first_flag = tokens
        .iter()
        .position(|token| token.text.starts_with("--"))
        .ok_or_else(|| ConvertError::NoCommandLine {
            file: file.to_owned(),
        })?;
    Ok(tokens.split_off(first_flag))
}

/// Split one physical line into words. Quotes group; outside quotes `^` escapes the next character.
fn tokenize_line(line: &str, line_no: usize, file: &str) -> Result<Vec<Token>, ConvertError> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut has_content = false;
    let mut quoted = false;
    let mut chars = line.chars();
    while let Some(character) = chars.next() {
        if quoted {
            if character == '"' {
                quoted = false;
            } else {
                current.push(character);
            }
            has_content = true;
            continue;
        }
        match character {
            '"' => {
                quoted = true;
                has_content = true;
            }
            '^' => {
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                    has_content = true;
                }
            }
            ' ' | '\t' => {
                if has_content {
                    out.push(Token {
                        text: std::mem::take(&mut current),
                        line: line_no,
                    });
                    has_content = false;
                }
            }
            other => {
                current.push(other);
                has_content = true;
            }
        }
    }
    if quoted {
        return Err(ConvertError::UnterminatedQuote {
            file: file.to_owned(),
            line: line_no,
        });
    }
    if has_content {
        out.push(Token {
            text: current,
            line: line_no,
        });
    }
    Ok(out)
}

/// Apply the batch-variable expansions `service.bat` would have applied before `winws` ran.
fn expand_vars(line: &str, game_filter: &GameFilter) -> String {
    // The two transport-specific names must be replaced before `%GameFilter%` could match inside
    // them; `%GameFilter%` is not a prefix of either, but ordering them explicitly keeps the
    // intent obvious.
    line.replace("%GameFilterTCP%", game_filter.tcp())
        .replace("%GameFilterUDP%", game_filter.udp())
        .replace("%GameFilter%", game_filter.tcp())
        .replace("%BIN%", "")
        .replace("%LISTS%", "")
}

// ---------------------------------------------------------------------------------------------
// Flag parsing
// ---------------------------------------------------------------------------------------------

/// One `--dpi-desync` mode, canonicalised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Fake,
    FakeKnown,
    Rst,
    RstAck,
    SynData,
    SynAck,
    FakedSplit,
    FakedDisorder,
    Multisplit,
    Multidisorder,
    HostFakeSplit,
    IpFrag1,
    IpFrag2,
    HopByHop,
    DestOpt,
    Udplen,
    Tamper,
}

impl Mode {
    /// Canonicalise a `--dpi-desync` token, applying `nfq/desync.c`'s legacy aliases.
    fn from_token(token: &str) -> Option<Self> {
        Some(match token {
            "fake" => Self::Fake,
            "fakeknown" => Self::FakeKnown,
            "rst" => Self::Rst,
            "rstack" => Self::RstAck,
            "syndata" => Self::SynData,
            "synack" => Self::SynAck,
            "split" | "fakedsplit" => Self::FakedSplit,
            "disorder" | "fakeddisorder" => Self::FakedDisorder,
            "split2" | "multisplit" => Self::Multisplit,
            "disorder2" | "multidisorder" => Self::Multidisorder,
            "hostfakesplit" => Self::HostFakeSplit,
            "ipfrag1" => Self::IpFrag1,
            "ipfrag2" => Self::IpFrag2,
            "hopbyhop" => Self::HopByHop,
            "destopt" => Self::DestOpt,
            "udplen" => Self::Udplen,
            "tamper" => Self::Tamper,
            _ => return None,
        })
    }

    /// `true` when the IR variant for this mode carries `any_protocol`.
    ///
    /// `winws` gates the whole profile on `--dpi-desync-any-protocol`; the IR is per-op, so the knob
    /// is copied onto every op that has the field and is reported as unconsumed if none does.
    const fn takes_any_protocol(self) -> bool {
        matches!(
            self,
            Self::Fake
                | Self::SynData
                | Self::FakedSplit
                | Self::HostFakeSplit
                | Self::Multisplit
                | Self::Multidisorder
        )
    }

    /// Spelling used in diagnostics.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Fake => "fake",
            Self::FakeKnown => "fakeknown",
            Self::Rst => "rst",
            Self::RstAck => "rstack",
            Self::SynData => "syndata",
            Self::SynAck => "synack",
            Self::FakedSplit => "fakedsplit",
            Self::FakedDisorder => "fakeddisorder",
            Self::Multisplit => "multisplit",
            Self::Multidisorder => "multidisorder",
            Self::HostFakeSplit => "hostfakesplit",
            Self::IpFrag1 => "ipfrag1",
            Self::IpFrag2 => "ipfrag2",
            Self::HopByHop => "hopbyhop",
            Self::DestOpt => "destopt",
            Self::Udplen => "udplen",
            Self::Tamper => "tamper",
        }
    }
}

/// A `--dpi-desync-fake-*` value, in whichever of the three spellings the source used.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BlobRef {
    /// A file name to resolve through the asset store.
    File(String),
    /// winws' own template, spelled `!`.
    BuiltIn,
    /// Literal bytes, spelled `0x…`.
    Literal(String),
}

/// Fake-blob values, per traffic class, in source order.
#[derive(Debug, Default, Clone)]
struct FakeRefs {
    tls: Vec<BlobRef>,
    http: Vec<BlobRef>,
    quic: Vec<BlobRef>,
    discord: Vec<BlobRef>,
    stun: Vec<BlobRef>,
    unknown: Vec<BlobRef>,
    unknown_udp: Vec<BlobRef>,
}

impl FakeRefs {
    /// `(flag, values)` for every kind, in a fixed order, so diagnostics are deterministic.
    fn kinds(&self) -> [(&'static str, &Vec<BlobRef>); 7] {
        [
            ("--dpi-desync-fake-tls", &self.tls),
            ("--dpi-desync-fake-http", &self.http),
            ("--dpi-desync-fake-quic", &self.quic),
            ("--dpi-desync-fake-discord", &self.discord),
            ("--dpi-desync-fake-stun", &self.stun),
            ("--dpi-desync-fake-unknown", &self.unknown),
            ("--dpi-desync-fake-unknown-udp", &self.unknown_udp),
        ]
    }
}

/// One `--new` section, before its knobs are projected onto ops.
#[derive(Debug, Default, Clone)]
struct ProfileFlags {
    line: usize,
    proto: Option<Proto>,
    ports: Vec<PortSpec>,
    l3: Option<String>,
    l7: Vec<String>,
    hostlist: Vec<String>,
    hostlist_domains: Vec<String>,
    hostlist_exclude: Vec<String>,
    hostlist_exclude_domains: Vec<String>,
    ipset: Vec<String>,
    ipset_exclude: Vec<String>,
    modes: Vec<Mode>,
    repeats: Option<u8>,
    fooling: Vec<Fooling>,
    any_protocol: bool,
    tls_mod: Option<String>,
    badseq_increment: Option<u32>,
    host_mod: Option<String>,
    /// `--dpi-desync-fakedsplit-pattern`. A blob, not a raw string: `nfqws` reads this flag through
    /// `load_file_or_exit` (`nfq/nfqws.c:2930`), so `0x…` is bytes and a name is a file — and the
    /// difference decides whether the name has to be staged as an asset. Kept as a [`BlobRef`] until
    /// projection because the file has to be registered in [`ProfileFlags::asset_names`] first.
    faked_pattern: Option<BlobRef>,
    split_pos: Vec<String>,
    seqovl: Option<u32>,
    seqovl_pattern: Option<String>,
    cutoff: Option<String>,
    ip_id: Option<IpIdMode>,
    wssize: Option<(u32, Option<u32>)>,
    /// `--dup=N`, the flag that enables the whole technique.
    dup_repeats: Option<u16>,
    /// `--dup-cutoff`, kept as an opaque `[n|d|s]N` token exactly like [`ProfileFlags::cutoff`].
    dup_cutoff: Option<String>,
    /// `--dup-fooling`, the same vocabulary as [`ProfileFlags::fooling`].
    dup_fooling: Vec<Fooling>,
    /// Known nfqws flags for which IR v1 has no typed field. They are retained as raw engine options
    /// rather than dropped, so the Linux nfqws argv backend can still run the upstream profile. The
    /// registry/TOML backend remains conservative and refuses `Technique::Unknown`.
    raw_flags: Vec<(String, String)>,
    /// Assets referenced by a raw flag (`--hostlist-auto` or `--dpi-desync-fake-syndata`).
    raw_assets: Vec<AssetKey>,
    fakes: FakeRefs,
}

/// An asset the profile references, identified by what it is and what it is called.
type AssetKey = (AssetKind, String);

impl ProfileFlags {
    /// Every `(kind, name)` asset this profile references, in first-seen order.
    fn asset_names(&self) -> Vec<AssetKey> {
        let mut out = Vec::new();
        for name in &self.hostlist {
            out.push((AssetKind::Hostlist, name.clone()));
        }
        for name in &self.hostlist_exclude {
            out.push((AssetKind::Hostlist, name.clone()));
        }
        for name in &self.ipset {
            out.push((AssetKind::Ipset, name.clone()));
        }
        for name in &self.ipset_exclude {
            out.push((AssetKind::Ipset, name.clone()));
        }
        if let Some(name) = &self.seqovl_pattern {
            out.push((AssetKind::Payload, name.clone()));
        }
        // The fakedsplit pattern is a blob too, and the two `.bat` files that spell it as a file
        // (`bystro292_1`, `ytdisbystro-31-2`) were the ones whose strategy could not start: the name
        // never reached the asset store, so the engine was handed `bin/tls_clienthello_5.bin` with
        // nothing staged under it.
        if let Some(BlobRef::File(name)) = &self.faked_pattern {
            out.push((AssetKind::Payload, name.clone()));
        }
        for (_, values) in self.fakes.kinds() {
            for value in values {
                if let BlobRef::File(name) = value {
                    out.push((AssetKind::Payload, name.clone()));
                }
            }
        }
        out.extend(self.raw_assets.iter().cloned());
        out
    }

    /// `--dpi-desync` modes as they appear in a diagnostic.
    fn modes_text(&self) -> String {
        self.modes
            .iter()
            .map(|mode| mode.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// The whole parsed command line.
#[derive(Debug, Default, Clone)]
struct Parsed {
    window: WindowSpec,
    profiles: Vec<ProfileFlags>,
}

/// The profile-level knobs a profile's ops actually claimed, so a leftover knob can be reported.
///
/// A list of flag names rather than one bool per knob: [`check_consumed`] asks about the same names,
/// so a knob cannot be renamed on one side and forgotten on the other. The names are the `winws`
/// flags themselves, which is what the diagnostic has to print anyway.
#[derive(Debug, Default)]
struct Consumed {
    claimed: Vec<&'static str>,
}

impl Consumed {
    const REPEATS: &'static str = "--dpi-desync-repeats";
    const FOOLING: &'static str = "--dpi-desync-fooling";
    const ANY_PROTOCOL: &'static str = "--dpi-desync-any-protocol";
    const BADSEQ: &'static str = "--dpi-desync-badseq-increment";
    const TLS_MOD: &'static str = "--dpi-desync-fake-tls-mod";
    const FAKED_PATTERN: &'static str = "--dpi-desync-fakedsplit-pattern";
    const SPLIT_POS: &'static str = "--dpi-desync-split-pos";
    const SEQOVL: &'static str = "--dpi-desync-split-seqovl";
    const SEQOVL_PATTERN: &'static str = "--dpi-desync-split-seqovl-pattern";
    const HOST_MOD: &'static str = "--dpi-desync-hostfakesplit-mod";
    const DUP_REPEATS: &'static str = "--dup";
    const DUP_CUTOFF: &'static str = "--dup-cutoff";
    const DUP_FOOLING: &'static str = "--dup-fooling";

    fn claim(&mut self, knob: &'static str) {
        if !self.claimed(knob) {
            self.claimed.push(knob);
        }
    }

    /// Whether `knob` was claimed. Takes the name by `&str` rather than `&'static str` because the
    /// passthrough path asks about the fake-payload flags, whose names come from the flag table and
    /// not from a constant here.
    fn claimed(&self, knob: &str) -> bool {
        self.claimed.contains(&knob)
    }
}

fn parse_flags(tokens: &[Token], options: &ConvertOptions<'_>) -> Result<Parsed, ConvertError> {
    let mut parsed = Parsed::default();
    let mut current = ProfileFlags::default();
    for token in tokens {
        if token.text == "--new" {
            parsed.profiles.push(std::mem::take(&mut current));
            continue;
        }
        apply_flag(&mut parsed.window, &mut current, token, options)?;
    }
    parsed.profiles.push(current);
    Ok(parsed)
}

/// Which port list a `--wf-*`/`--filter-*` value feeds, and whether `*` is meaningful there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PortScope {
    /// The global capture window: `*` cannot be expressed, because an empty window list and an
    /// unbounded one would look identical in the IR.
    Window,
    /// A profile filter: `*` means every port of the transport.
    Filter,
}

fn apply_flag(
    window: &mut WindowSpec,
    profile: &mut ProfileFlags,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<(), ConvertError> {
    let file = options.source_file;
    if profile.line == 0 {
        profile.line = token.line;
    }
    let (flag, value) = match token.text.split_once('=') {
        Some((flag, value)) => (flag, Some(value)),
        None => (token.text.as_str(), None),
    };
    if !flag.starts_with("--") {
        return Err(ConvertError::NotAFlag {
            file: file.to_owned(),
            line: token.line,
            token: token.text.clone(),
        });
    }
    let Some(value) = value else {
        // nfqws treats the optional `--dpi-desync-any-protocol` argument as enabled when omitted.
        // Preserve the engine's meaning instead of demanding an artificial `=1` in the source.
        if flag == "--dpi-desync-any-protocol" {
            return apply_known_flag(window, profile, flag, "1", token, options);
        }
        // Known options with no typed IR field are retained as a bare raw engine option. `--skip`
        // is different: it is ZapretGUI's converter directive, not an nfqws flag, so dropping a
        // profile because of it remains the honest behaviour.
        if flag == "--skip" {
            return Err(classify_unhandled(flag, token, options));
        }
        if UNREPRESENTABLE.iter().any(|(name, _)| *name == flag) {
            profile.raw_flags.push((flag.to_owned(), String::new()));
            return Ok(());
        }
        return Err(ConvertError::FlagNeedsValue {
            file: file.to_owned(),
            line: token.line,
            flag: flag.to_owned(),
        });
    };
    apply_known_flag(window, profile, flag, value, token, options)
}

/// One arm per `winws` flag that decides *what* a profile matches: the capture window, the protocol,
/// the port and address filters, and the host/ip lists.
///
/// The desync knobs — *how* a matched stream is broken up — are a separate group in
/// [`apply_desync_flag`], which is where every flag this function does not recognise is sent.
fn apply_known_flag(
    window: &mut WindowSpec,
    profile: &mut ProfileFlags,
    flag: &str,
    value: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<(), ConvertError> {
    // `--comment` carries a label and nothing else: `nfqws`'s own arm is `case IDX_COMMENT: break;`
    // and `struct desync_profile` has no field to hold it. Recognised here rather than left to fall
    // through to `classify_unhandled`, so a profile file carrying one is not reported as a typo —
    // and discarding it is faithful rather than lossy, because the engine discards it too.
    if flag == "--comment" {
        return Ok(());
    }
    match flag {
        "--wf-tcp" => push_ports(
            &mut window.tcp,
            value,
            flag,
            token,
            options,
            PortScope::Window,
        )?,
        "--wf-udp" => push_ports(
            &mut window.udp,
            value,
            flag,
            token,
            options,
            PortScope::Window,
        )?,
        "--filter-tcp" => {
            set_proto(profile, Proto::Tcp, token, options)?;
            push_ports(
                &mut profile.ports,
                value,
                flag,
                token,
                options,
                PortScope::Filter,
            )?;
        }
        "--filter-udp" => {
            set_proto(profile, Proto::Udp, token, options)?;
            push_ports(
                &mut profile.ports,
                value,
                flag,
                token,
                options,
                PortScope::Filter,
            )?;
        }
        "--filter-l3" => profile.l3 = Some(value.to_owned()),
        "--filter-l7" => profile.l7.extend(csv(value)),
        "--hostlist" => {
            let (file_name, domains) = split_hostlist_value(value);
            profile
                .hostlist
                .push(asset_name(&file_name, flag, token, options)?);
            profile.hostlist_domains.extend(domains);
        }
        "--hostlist-auto" => {
            let name = asset_name(value, flag, token, options)?;
            profile.raw_assets.push((AssetKind::Hostlist, name.clone()));
            profile.raw_flags.push((flag.to_owned(), name));
        }
        "--hostlist-exclude" => {
            let (file_name, domains) = split_hostlist_value(value);
            profile
                .hostlist_exclude
                .push(asset_name(&file_name, flag, token, options)?);
            profile.hostlist_exclude_domains.extend(domains);
        }
        "--hostlist-domains" => profile.hostlist_domains.extend(csv(value)),
        "--hostlist-exclude-domains" => profile.hostlist_exclude_domains.extend(csv(value)),
        "--ipset" => profile.ipset.push(asset_name(value, flag, token, options)?),
        "--ipset-exclude" => profile
            .ipset_exclude
            .push(asset_name(value, flag, token, options)?),
        _ => return apply_desync_flag(profile, flag, value, token, options),
    }
    Ok(())
}

/// One arm per `winws` flag that says *how* a matched stream is desynchronised, plus the two
/// pseudo-ops (`--ip-id`, `--wssize`) that become ops of their own.
fn apply_desync_flag(
    profile: &mut ProfileFlags,
    flag: &str,
    value: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<(), ConvertError> {
    let file = options.source_file;
    match flag {
        "--dpi-desync" => parse_modes(profile, value, token, options)?,
        "--dpi-desync-cutoff" => {
            check_counter(value, flag, token, options)?;
            profile.cutoff = Some(value.to_owned());
        }
        "--dpi-desync-repeats" => {
            profile.repeats = Some(parse_repeats(value, token, options)?);
        }
        "--dpi-desync-any-protocol" => match value {
            "0" => profile.any_protocol = false,
            "1" => profile.any_protocol = true,
            _ => {
                return Err(ConvertError::BadValue {
                    file: file.to_owned(),
                    line: token.line,
                    flag: flag.to_owned(),
                    detail: format!("{value:?} is neither 0 nor 1"),
                });
            }
        },
        "--dpi-desync-fooling" => parse_fooling(profile, value, token, options)?,
        "--dpi-desync-badseq-increment" => {
            profile.badseq_increment = Some(parse_positive_u32(value, flag, token, options)?);
        }
        "--dpi-desync-fake-tls-mod" => profile.tls_mod = Some(value.to_owned()),
        "--dpi-desync-hostfakesplit-mod" => profile.host_mod = Some(value.to_owned()),
        "--dpi-desync-fakedsplit-pattern" => {
            profile.faked_pattern = Some(pattern_ref(value, flag, token, options)?);
        }
        "--dpi-desync-split-pos" => profile.split_pos.extend(csv(value)),
        // Deprecated in `nfqws` itself, and it appends to the same `dp->splits[]` array that
        // `--dpi-desync-split-pos` does — so it is a *spelling* of a split position, not a mode.
        // Translated rather than passed through, because the marker vocabulary is what the IR and
        // the argv backend both speak.
        "--dpi-desync-split-tls" => profile
            .split_pos
            .push(split_tls_pos(value, token, options)?),
        // The duplicate-packet family. `--dup` enables it and the other two qualify it; all three
        // become one `Technique::Dup` op, because that is how the engine stores them (one
        // `dup_*` group in `struct desync_profile`).
        "--dup" => profile.dup_repeats = Some(parse_dup_repeats(value, token, options)?),
        "--dup-cutoff" => {
            check_counter(value, flag, token, options)?;
            profile.dup_cutoff = Some(value.to_owned());
        }
        "--dup-fooling" => parse_dup_fooling(profile, value, token, options)?,
        "--dpi-desync-split-seqovl" => {
            profile.seqovl = Some(parse_positive_u32(value, flag, token, options)?);
        }
        "--dpi-desync-split-seqovl-pattern" => {
            profile.seqovl_pattern = Some(asset_name(value, flag, token, options)?);
        }
        "--dpi-desync-fake-tls" => profile
            .fakes
            .tls
            .push(blob_ref(value, flag, token, options)?),
        "--dpi-desync-fake-syndata" => {
            let name = asset_name(value, flag, token, options)?;
            profile.raw_assets.push((AssetKind::Payload, name.clone()));
            profile.raw_flags.push((flag.to_owned(), name));
        }
        "--dpi-desync-fake-http" => profile
            .fakes
            .http
            .push(blob_ref(value, flag, token, options)?),
        "--dpi-desync-fake-quic" => profile
            .fakes
            .quic
            .push(blob_ref(value, flag, token, options)?),
        "--dpi-desync-fake-discord" => profile
            .fakes
            .discord
            .push(blob_ref(value, flag, token, options)?),
        "--dpi-desync-fake-stun" => profile
            .fakes
            .stun
            .push(blob_ref(value, flag, token, options)?),
        "--dpi-desync-fake-unknown" => profile
            .fakes
            .unknown
            .push(blob_ref(value, flag, token, options)?),
        "--dpi-desync-fake-unknown-udp" => profile
            .fakes
            .unknown_udp
            .push(blob_ref(value, flag, token, options)?),
        "--ip-id" => profile.ip_id = Some(parse_ip_id(value, token, options)?),
        "--wssize" => profile.wssize = Some(parse_wssize(value, token, options)?),
        _ if UNREPRESENTABLE.iter().any(|(name, _)| *name == flag) => {
            // Preserve the exact engine option for the nfqws argv backend. It is deliberately an
            // `Unknown` IR op rather than a fake typed field: the value is faithful, but the generic
            // zapretd registry cannot claim to understand it.
            profile.raw_flags.push((flag.to_owned(), value.to_owned()));
        }
        _ => return Err(classify_unhandled(flag, token, options)),
    }
    Ok(())
}

/// Every `winws` flag the typed IR does not model, with the reason a typed field would need.
///
/// These are now preserved as [`Technique::Unknown`] raw options for the real nfqws argv backend, so
/// the source command is not silently changed. The reason remains useful documentation and is still
/// used for `--skip`, the one converter directive that is not an engine option. Anything not listed
/// here and not handled by [`apply_flag`] is an unknown flag.
const UNREPRESENTABLE: &[(&str, &str)] = &[
    (
        "--dpi-desync-ttl",
        "the IR has no TTL field, so a strategy relying on a TTL fake would silently lose it",
    ),
    (
        "--dpi-desync-autottl",
        "the IR has no TTL field, so a strategy relying on autottl would silently lose it",
    ),
    (
        "--dpi-desync-ts-increment",
        "the IR has no TCP-timestamp field",
    ),
    (
        "--dpi-desync-badack-increment",
        "the IR has no bad-ack field",
    ),
    (
        "--dpi-desync-start",
        "the IR carries a cutoff but no start counter",
    ),
    (
        "--dpi-desync-fake-syndata",
        "the IR has no syndata payload field",
    ),
    (
        "--dpi-desync-hostfakesplit-midhost",
        "the IR carries one raw host_mod string and no separate midhost field",
    ),
    (
        "--dpi-desync-fakedsplit-mod",
        "the IR attaches host_mod to hostfakesplit only",
    ),
    (
        "--dpi-desync-udplen-increment",
        "the IR models udplen without its increment",
    ),
    (
        "--dpi-desync-udplen-pattern",
        "the IR models udplen without its pattern",
    ),
    (
        "--dpi-desync-ipfrag-pos-tcp",
        "the IR models ipfrag without its split position",
    ),
    (
        "--dpi-desync-ipfrag-pos-udp",
        "the IR models ipfrag without its split position",
    ),
    (
        "--wssize-cutoff",
        "the IR carries a wssize value but no wssize cutoff",
    ),
    ("--hostlist-auto", "the IR has no auto-hostlist field"),
    (
        "--dup-autottl",
        "the IR has no TTL field, so a strategy whose duplicates die on the way to the server would \
         silently keep the original TTL and reach it instead",
    ),
    (
        "--dup-autottl6",
        "the IR has no TTL field, so a strategy whose duplicates die on the way to the server would \
         silently keep the original TTL and reach it instead",
    ),
    (
        "--dpi-desync-autottl6",
        "the IR has no TTL field, so a strategy relying on an IPv6 autottl would silently lose it",
    ),
    (
        "--ipset-ip",
        "the IR addresses IP sets by asset, and an inline address list has no file to point at",
    ),
    (
        "--ipset-exclude-ip",
        "the IR addresses IP sets by asset, and an inline address list has no file to point at",
    ),
    (
        "--ipcache-hostname",
        "it is a global engine setting (`params.cache_hostname`), not a profile knob, and the IR \
         has no global section to carry it",
    ),
    (
        "--skip",
        "upstream's --skip is a converter directive rather than a winws flag; this converter refuses to drop a profile silently",
    ),
];

fn classify_unhandled(flag: &str, token: &Token, options: &ConvertOptions<'_>) -> ConvertError {
    let file = options.source_file;
    if let Some((_, reason)) = UNREPRESENTABLE.iter().find(|(name, _)| *name == flag) {
        return ConvertError::Unrepresentable {
            file: file.to_owned(),
            line: token.line,
            flag: flag.to_owned(),
            detail: (*reason).to_owned(),
        };
    }
    ConvertError::UnknownFlag {
        file: file.to_owned(),
        line: token.line,
        flag: flag.to_owned(),
    }
}

fn set_proto(
    profile: &mut ProfileFlags,
    proto: Proto,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<(), ConvertError> {
    match profile.proto {
        None => {
            profile.proto = Some(proto);
            Ok(())
        }
        Some(existing) if existing == proto => Ok(()),
        Some(_) => Err(ConvertError::ProfileShape {
            file: options.source_file.to_owned(),
            profile: 0,
            detail: format!(
                "line {} sets both --filter-tcp and --filter-udp, but FilterSet::proto holds one",
                token.line
            ),
        }),
    }
}

fn push_ports(
    target: &mut Vec<PortSpec>,
    value: &str,
    flag: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
    scope: PortScope,
) -> Result<(), ConvertError> {
    if value == "*" {
        if scope == PortScope::Window {
            return Err(ConvertError::Unrepresentable {
                file: options.source_file.to_owned(),
                line: token.line,
                flag: flag.to_owned(),
                detail: "the IR cannot distinguish an unbounded capture window from an empty one"
                    .to_owned(),
            });
        }
        return Ok(());
    }
    for item in csv(value) {
        if item.starts_with('~') {
            return Err(ConvertError::BadValue {
                file: options.source_file.to_owned(),
                line: token.line,
                flag: flag.to_owned(),
                detail: format!("negated port filter {item:?} is not representable"),
            });
        }
        let spec = PortSpec::new(&item).map_err(|error| ConvertError::BadValue {
            file: options.source_file.to_owned(),
            line: token.line,
            flag: flag.to_owned(),
            detail: error.to_string(),
        })?;
        target.push(spec);
    }
    Ok(())
}

/// `--dpi-desync=<mode>[,<mode>[,<mode>]]`.
///
/// # Assignment, not accumulation
///
/// `nfqws` **assigns** `dp->desync_mode0`/`desync_mode`/`desync_mode2` every time it sees the flag
/// (`nfq/nfqws.c:2602-2615`), so a second `--dpi-desync` in one profile replaces the first. This
/// used to append, which turned the corpus's `--dpi-desync=multidisorder` followed by
/// `--dpi-desync=multisplit` into `multidisorder,multisplit` — a two-stage combination the engine
/// refuses with `invalid desync combo`, while the source's own argv ran `multisplit` alone.
///
/// # `none` is not a mode
///
/// `desync_mode_from_string` (`nfq/desync.c:187-225`) has no `none` arm and returns
/// `DESYNC_INVALID`, which `nfqws` turns into `invalid dpi-desync mode` + `exit_clean(1)`
/// (`nfq/nfqws.c:2611`). A profile that spells it therefore cannot start at all. It used to be
/// skipped, which shipped the *earlier* mode for a source that says "none" — a strategy the source
/// never described, running a desync it had switched off. Refused now, with the reason.
fn parse_modes(
    profile: &mut ProfileFlags,
    value: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<(), ConvertError> {
    let mut modes = Vec::with_capacity(3);
    for item in csv(value) {
        let mode = Mode::from_token(&item).ok_or_else(|| ConvertError::BadValue {
            file: options.source_file.to_owned(),
            line: token.line,
            flag: "--dpi-desync".to_owned(),
            detail: if item == "none" {
                "`none` is not a desync mode — `desync_mode_from_string` (nfq/desync.c) has no such \
                 arm, so nfqws exits at startup with `invalid dpi-desync mode`"
                    .to_owned()
            } else {
                format!("{item:?} is not a desync mode")
            },
        })?;
        modes.push(mode);
    }
    if modes.is_empty() {
        return Err(ConvertError::BadValue {
            file: options.source_file.to_owned(),
            line: token.line,
            flag: "--dpi-desync".to_owned(),
            detail: "the value names no desync mode, and nfqws exits at startup rather than \
                     running the profile without one"
                .to_owned(),
        });
    }
    // Assignment, which is what makes the last `--dpi-desync` in a profile the one that counts.
    profile.modes = modes;
    Ok(())
}

fn parse_fooling(
    profile: &mut ProfileFlags,
    value: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<(), ConvertError> {
    let parsed = fooling_list(value, "--dpi-desync-fooling", token, options)?;
    profile.fooling.extend(parsed);
    Ok(())
}

/// `--dup-fooling`: the same vocabulary as `--dpi-desync-fooling`, aimed at the copies instead.
///
/// A separate field rather than a reuse of [`ProfileFlags::fooling`], because the engine keeps them
/// apart too — `dp->dup_fooling_mode` and `dp->desync_fooling_mode` are two members of
/// `struct desync_profile` and a profile may legitimately set both to different values.
fn parse_dup_fooling(
    profile: &mut ProfileFlags,
    value: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<(), ConvertError> {
    let parsed = fooling_list(value, "--dup-fooling", token, options)?;
    profile.dup_fooling.extend(parsed);
    Ok(())
}

/// The fooling vocabulary, shared by `--dpi-desync-fooling` and `--dup-fooling`.
///
/// One table rather than two, because the engine has one: both are parsed by `parse_fooling` in
/// `nfq/nfqws.c` into the same bit vocabulary, and a value accepted by one and refused by the other
/// would be a difference that does not exist.
fn fooling_list(
    value: &str,
    flag: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<Vec<Fooling>, ConvertError> {
    let mut out = Vec::new();
    for item in csv(value) {
        if item == "none" {
            continue;
        }
        let fooling = match item.as_str() {
            "ts" => Fooling::Timestamp,
            "md5sig" => Fooling::Md5Sig,
            "badseq" => Fooling::BadSeq,
            "badsum" => Fooling::BadSum,
            "datanoack" => Fooling::DataNoAck,
            "hopbyhop" => Fooling::HopByHop,
            "hopbyhop2" => Fooling::HopByHop2,
            _ => {
                return Err(ConvertError::BadValue {
                    file: options.source_file.to_owned(),
                    line: token.line,
                    flag: flag.to_owned(),
                    detail: format!("{item:?} is not a fooling mode"),
                });
            }
        };
        out.push(fooling);
    }
    Ok(out)
}

/// `--dup=N`. `nfqws` accepts `0..=1024` and exits above it (`dup-repeats must be within 0..1024`).
///
/// Zero is accepted because the engine accepts it — it means "no duplicates" and is inert, not an
/// error. The bound is `u16` rather than `u8` for the same reason: 1024 does not fit in a byte, and
/// narrowing here would refuse a command line the engine runs happily.
fn parse_dup_repeats(
    value: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<u16, ConvertError> {
    value
        .parse::<u16>()
        .ok()
        .filter(|count| *count <= DUP_MAX_REPEATS)
        .ok_or_else(|| ConvertError::BadValue {
            file: options.source_file.to_owned(),
            line: token.line,
            flag: "--dup".to_owned(),
            detail: format!("{value:?} is not a duplicate count in 0..={DUP_MAX_REPEATS}"),
        })
}

/// `--dpi-desync-split-tls=<marker>`, translated into `--dpi-desync-split-pos` vocabulary.
///
/// `nfqws` parses this with `parse_tlspos`, which accepts exactly three names and writes a
/// `struct proto_pos` into the same `dp->splits[]` array `--dpi-desync-split-pos` fills. Each
/// result is therefore byte-identical to a split-position marker `parse_posmarker` understands:
///
/// | `--dpi-desync-split-tls` | `parse_tlspos` | equivalent split position |
/// |---|---|---|
/// | `sni` | `{PM_HOST, 1}` | `host+1` |
/// | `sniext` | `{PM_SNI_EXT, 1}` | `sniext+1` |
/// | `snisld` | `{PM_HOST_MIDSLD, 0}` | `midsld` |
///
/// Translating rather than preserving the raw spelling keeps one marker vocabulary in the IR, so
/// the argv backend has nothing to special-case. Every one of the 85 uses in the vendored `ZapretGUI`
/// corpus is `sniext`.
fn split_tls_pos(
    value: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<String, ConvertError> {
    match value {
        "sni" => Ok("host+1".to_owned()),
        "sniext" => Ok("sniext+1".to_owned()),
        "snisld" => Ok("midsld".to_owned()),
        other => Err(ConvertError::BadValue {
            file: options.source_file.to_owned(),
            line: token.line,
            flag: "--dpi-desync-split-tls".to_owned(),
            detail: format!(
                "{other:?} is not a TLS split position; nfqws accepts sni, sniext and snisld, and \
                 it deprecates this flag in favour of --dpi-desync-split-pos"
            ),
        }),
    }
}

fn parse_repeats(
    value: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<u8, ConvertError> {
    value
        .parse::<u8>()
        .ok()
        .filter(|count| *count >= 1)
        .ok_or_else(|| ConvertError::BadValue {
            file: options.source_file.to_owned(),
            line: token.line,
            flag: "--dpi-desync-repeats".to_owned(),
            detail: format!("{value:?} is not a repeat count in 1..=255"),
        })
}

fn parse_ip_id(
    value: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<IpIdMode, ConvertError> {
    match value {
        "zero" => Ok(IpIdMode::Zero),
        "seq" => Ok(IpIdMode::Seq),
        other => Err(ConvertError::BadValue {
            file: options.source_file.to_owned(),
            line: token.line,
            flag: "--ip-id".to_owned(),
            detail: format!("{other:?} is not an IP id mode the IR can hold (want zero or seq)"),
        }),
    }
}

/// `--wssize=<size>[:<second>]`.
///
/// The IR stores the two numbers positionally, so the argv backend can re-emit them in the order the
/// source wrote them without the IR having to commit to what the second number means.
fn parse_wssize(
    value: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<(u32, Option<u32>), ConvertError> {
    let mut parts = value.split(':');
    let size = parse_positive_u32(parts.next().unwrap_or_default(), "--wssize", token, options)?;
    match parts.next() {
        None => Ok((size, None)),
        Some(second) => Ok((
            size,
            Some(parse_positive_u32(second, "--wssize", token, options)?),
        )),
    }
}

fn parse_positive_u32(
    value: &str,
    flag: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<u32, ConvertError> {
    if value.starts_with('-') || value.starts_with('+') || value.starts_with("0x") {
        return Err(ConvertError::BadValue {
            file: options.source_file.to_owned(),
            line: token.line,
            flag: flag.to_owned(),
            detail: format!("{value:?} is not a plain unsigned decimal number"),
        });
    }
    value.parse::<u32>().map_err(|_| ConvertError::BadValue {
        file: options.source_file.to_owned(),
        line: token.line,
        flag: flag.to_owned(),
        detail: format!("{value:?} is not a number the IR can hold"),
    })
}

/// Validate `--dpi-desync-cutoff`'s `[n|d|s]N` shape without interpreting it.
fn check_counter(
    value: &str,
    flag: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<(), ConvertError> {
    let digits = value.strip_prefix(['n', 'd', 's']).unwrap_or(value);
    if digits.is_empty() || digits.parse::<u64>().is_err() {
        return Err(ConvertError::BadValue {
            file: options.source_file.to_owned(),
            line: token.line,
            flag: flag.to_owned(),
            detail: format!("{value:?} is not a counter of the form [n|d|s]N"),
        });
    }
    Ok(())
}

/// Reduce a `%LISTS%`-relative value to a bare, safe file name.
///
/// A *qualified* path is reduced to its last component, because the loader resolves list and blob
/// names against its own directories: `C:\zapret\lists\list-general.txt` is the name
/// `list-general.txt`. Two shapes are refused rather than reduced, because reducing them would turn
/// an authoring mistake into a plausible-looking asset name that later fails as "not available":
///
/// - a path that walks upward (`../../etc/passwd`), which escapes the asset directory; and
/// - a value that still contains a `%…%` batch variable, which means [`expand_vars`] did not know
///   it and no file on disk can carry that name.
fn asset_name(
    value: &str,
    flag: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<String, ConvertError> {
    let bad = |detail: String| ConvertError::BadValue {
        file: options.source_file.to_owned(),
        line: token.line,
        flag: flag.to_owned(),
        detail,
    };
    let normalised = value.replace('\\', "/");
    if normalised.split('/').any(|part| part == "..") {
        return Err(bad(format!("{value:?} escapes the asset directory")));
    }
    let name = normalised
        .rsplit('/')
        .next()
        .unwrap_or(&normalised)
        .to_owned();
    if name.contains('%') {
        return Err(bad(format!(
            "{value:?} still contains a batch variable after expansion"
        )));
    }
    if !is_safe_name(&name) {
        return Err(bad(format!("{value:?} does not name a plain file")));
    }
    Ok(name)
}

/// Classify a `--dpi-desync-fake-*` value into one of winws' three spellings.
fn blob_ref(
    value: &str,
    flag: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<BlobRef, ConvertError> {
    if value == "!" {
        return Ok(BlobRef::BuiltIn);
    }
    if value.starts_with("0x") || value.starts_with("0X") {
        return Ok(BlobRef::Literal(value.to_owned()));
    }
    if value.starts_with('+') {
        return Err(ConvertError::Unrepresentable {
            file: options.source_file.to_owned(),
            line: token.line,
            flag: flag.to_owned(),
            detail: format!(
                "the blob offset prefix in {value:?} has no IR field; the IR addresses whole assets"
            ),
        });
    }
    let stripped = value.strip_prefix('@').unwrap_or(value);
    Ok(BlobRef::File(asset_name(stripped, flag, token, options)?))
}

/// `--dpi-desync-fakedsplit-pattern`: a blob, but never the engine's built-in template.
///
/// `load_file_or_exit` (`nfq/nfqws.c:751`) understands exactly two spellings — `0x…` bytes and a
/// file name — and `!` is special-cased only for `--dpi-desync-fake-tls` (`nfq/nfqws.c:3024`). For
/// this flag `!` would be a *file* called `!`, so accepting it as [`BlobRef::BuiltIn`] would produce
/// a strategy that dies in `load_file_nonempty`. Refused here instead, where the diagnostic can name
/// the flag and the line.
fn pattern_ref(
    value: &str,
    flag: &str,
    token: &Token,
    options: &ConvertOptions<'_>,
) -> Result<BlobRef, ConvertError> {
    let blob = blob_ref(value, flag, token, options)?;
    if matches!(blob, BlobRef::BuiltIn) {
        return Err(ConvertError::Unrepresentable {
            file: options.source_file.to_owned(),
            line: token.line,
            flag: flag.to_owned(),
            detail:
                "`!` is the built-in ClientHello only for --dpi-desync-fake-tls; here the engine \
                     would read it as a file name and fail to open it"
                    .to_owned(),
        });
    }
    Ok(blob)
}

fn csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `--hostlist=<file>,<domain>,<domain>` — a merged spelling the corpus ships, split back apart.
///
/// `nfqws` reads a `--hostlist` value as **one file name** (`RegisterHostlist`, `tpws/hostlist.c`)
/// and `--hostlist-domains` as a comma-separated domain list. A value carrying both would make the
/// engine open a file named after the whole string and — because a hostlist that cannot be loaded is
/// fatal to `nfqws` — exit instead of running the strategy. Four `YTDisBystro_34_*` presets ship
/// `--hostlist=lists/discord-updates.txt,stable.dl2.discordapp.net,...`, and the intent is not
/// ambiguous: the path-shaped token is the file, every other token is a domain.
///
/// The value is returned unchanged when the shape does not apply — no comma, no path-shaped token, or
/// more than one — so an ordinary `--hostlist=list-general.txt` is untouched and a value this rule
/// cannot read stays exactly what the source said instead of being silently reorganised: the asset
/// resolver then reports it by name.
fn split_hostlist_value(value: &str) -> (String, Vec<String>) {
    if !value.contains(',') {
        return (value.to_owned(), Vec::new());
    }
    let parts = csv(value);
    let file_index = parts.iter().position(|part| looks_like_list_file(part));
    let Some(file_index) = file_index else {
        return (value.to_owned(), Vec::new());
    };
    if parts
        .iter()
        .filter(|part| looks_like_list_file(part))
        .count()
        != 1
    {
        return (value.to_owned(), Vec::new());
    }
    let file = parts[file_index].clone();
    let domains = parts
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != file_index)
        .map(|(_, part)| part.clone())
        .collect();
    (file, domains)
}

/// Whether a comma-separated `--hostlist` token names a list file rather than a domain.
fn looks_like_list_file(token: &str) -> bool {
    token.contains('/')
        || token.contains('\\')
        || ends_with_ignore_ascii_case(token, ".txt")
        || ends_with_ignore_ascii_case(token, ".gz")
        || ends_with_ignore_ascii_case(token, ".list")
}

/// `token.ends_with(suffix)`, ASCII-case-insensitively.
///
/// The command lines this reads come from a `.bat` written on Windows, where `HOSTLIST.TXT` and
/// `hostlist.Txt` are the same file and `str::ends_with` says they are not (`iteration 66`).
fn ends_with_ignore_ascii_case(token: &str, suffix: &str) -> bool {
    token
        .len()
        .checked_sub(suffix.len())
        .is_some_and(|start| token[start..].eq_ignore_ascii_case(suffix))
}

// ---------------------------------------------------------------------------------------------
// Asset resolution
// ---------------------------------------------------------------------------------------------

/// Resolve every asset the parsed command line references, once each, in first-seen order.
fn resolve_assets(
    parsed: &Parsed,
    options: &ConvertOptions<'_>,
    assets: &mut dyn AssetResolver,
) -> Result<HashMap<AssetKey, AssetRef>, ConvertError> {
    let mut resolved: HashMap<AssetKey, AssetRef> = HashMap::new();
    let mut seen: HashSet<AssetKey> = HashSet::new();
    let mut missing: Vec<String> = Vec::new();

    for profile in &parsed.profiles {
        for key in profile.asset_names() {
            if !seen.insert(key.clone()) {
                continue;
            }
            match assets.resolve_asset(key.0, &key.1) {
                Ok(asset) => {
                    resolved.insert(key, asset);
                }
                Err(error) => missing.push(format!("{} ({})", key.1, error.message)),
            }
        }
    }

    if missing.is_empty() {
        return Ok(resolved);
    }
    Err(ConvertError::UnresolvedAssets {
        file: options.source_file.to_owned(),
        count: missing.len(),
        names: missing.join(", "),
    })
}

// ---------------------------------------------------------------------------------------------
// Projection onto the IR
// ---------------------------------------------------------------------------------------------

/// Turn the parsed command line plus resolved assets into the IR.
fn project(
    parsed: &Parsed,
    refs: &HashMap<AssetKey, AssetRef>,
    options: &ConvertOptions<'_>,
    derived_name: String,
    format: InputFormat,
) -> Result<ConvertedStrategy, ConvertError> {
    let mut profiles = Vec::with_capacity(parsed.profiles.len());
    let mut warnings = Vec::new();
    for (index, flags) in parsed.profiles.iter().enumerate() {
        let (profile, profile_warnings) =
            build_profile(options.source_file, index + 1, flags, refs)?;
        warnings.extend(profile_warnings);
        profiles.push(profile);
    }

    let mut hostlists = Vec::new();
    let mut payloads = Vec::new();
    let mut seen = HashSet::new();
    for flags in &parsed.profiles {
        for key in flags.asset_names() {
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Some(asset) = refs.get(&key) {
                match key.0 {
                    AssetKind::Payload => payloads.push(asset.clone()),
                    AssetKind::Hostlist | AssetKind::Ipset => hostlists.push(asset.clone()),
                }
            }
        }
    }

    let spec = ZapretStrategySpec {
        id: options.id.unwrap_or_default(),
        name: derived_name,
        description: Some(options.description.clone().unwrap_or_else(|| {
            format!(
                "Converted from the {} {} {:?} (tag {}).",
                source_label(options.source),
                format.noun(),
                options.source_file,
                options.upstream_tag
            )
        })),
        window: parsed.window.clone(),
        profiles,
        hostlists,
        payloads,
        provenance: match format {
            InputFormat::Bat => StrategyProvenance::BatConvert {
                source_file: options.source_file.to_owned(),
                upstream_tag: options.upstream_tag.to_owned(),
            },
            InputFormat::Profile => StrategyProvenance::ProfileConvert {
                source_file: options.source_file.to_owned(),
                upstream_tag: options.upstream_tag.to_owned(),
            },
        },
        engine: neko_domain::EngineFamily::Nfqws1,
        nfqws2: None,
        engine_compat: Vec::new(),
        ir_schema_version: IR_SCHEMA_VERSION,
    };
    Ok(ConvertedStrategy { spec, warnings })
}

fn build_profile(
    file: &str,
    index: usize,
    flags: &ProfileFlags,
    refs: &HashMap<AssetKey, AssetRef>,
) -> Result<(ZapretProfile, Vec<ConvertWarning>), ConvertError> {
    let filter = build_filter(flags, refs)?;
    let mut consumed = Consumed::default();
    let mut ops = Vec::with_capacity(flags.modes.len() + 2);
    for mode in &flags.modes {
        ops.push(project_mode(*mode, flags, refs, &mut consumed)?);
    }
    if let Some((size, shift)) = flags.wssize {
        ops.push(Technique::WsSize { size, shift });
    }
    if let Some(mode) = flags.ip_id {
        // `--ip-id` always becomes its own op, so it is never an unconsumed knob.
        ops.push(Technique::IpId { mode });
    }
    // Last, because it acts on the original packet that the modes hand to the kernel afterwards.
    // `--dup` is what brings the op into existence, so it is also what makes its two qualifiers
    // consumed: a `--dup-fooling` with no `--dup` fools nothing, and `check_consumed` reports it.
    if let Some(repeats) = flags.dup_repeats {
        consumed.claim(Consumed::DUP_REPEATS);
        if flags.dup_cutoff.is_some() {
            consumed.claim(Consumed::DUP_CUTOFF);
        }
        if !flags.dup_fooling.is_empty() {
            consumed.claim(Consumed::DUP_FOOLING);
        }
        ops.push(Technique::Dup {
            repeats,
            cutoff: flags.dup_cutoff.clone(),
            fooling: flags.dup_fooling.clone(),
        });
    }
    // Keep every known nfqws option that IR v1 does not yet model. This is not a claim that the
    // registry/TOML backend understands it — that backend still refuses Unknown — but it means the
    // actual Linux nfqws argv path does not silently lose TTL, UDP-length, inline-ipset or global
    // cache options from a source profile.
    for (key, value) in &flags.raw_flags {
        ops.push(Technique::Unknown {
            key: key.trim_start_matches('-').to_owned(),
            value: value.clone(),
        });
    }
    if ops.is_empty() {
        return Err(ConvertError::EmptyProfile {
            file: file.to_owned(),
            profile: index,
        });
    }

    let mut warnings = Vec::new();
    let modes = flags.modes_text();
    for (flag, value) in unconsumed_knobs(flags, &consumed) {
        warnings.push(ConvertWarning {
            code: ConvertWarningCode::UnconsumedKnob,
            message: format!(
                "{flag} is not read by any op in --dpi-desync={modes}; the engine accepts and \
                 ignores it, so it is passed through unchanged"
            ),
            line: flags.line,
        });
        ops.push(Technique::Unknown {
            key: flag.trim_start_matches('-').to_owned(),
            value,
        });
    }
    if let Some(warning) = game_filter_warning(flags, &filter) {
        warnings.push(warning);
    }
    if let Some(warning) = placeholder_warning(flags) {
        warnings.push(warning);
    }
    Ok((
        ZapretProfile {
            name: profile_name(index, &filter),
            filter,
            ops,
            cutoff: flags.cutoff.clone(),
        },
        warnings,
    ))
}

fn build_filter(
    flags: &ProfileFlags,
    refs: &HashMap<AssetKey, AssetRef>,
) -> Result<FilterSet, ConvertError> {
    Ok(FilterSet {
        proto: flags.proto.unwrap_or(Proto::Any),
        ports: flags.ports.clone(),
        l3: flags.l3.clone(),
        l7: flags.l7.clone(),
        hostlist: lookup_all(flags.hostlist.iter(), AssetKind::Hostlist, refs)?,
        hostlist_exclude: lookup_all(flags.hostlist_exclude.iter(), AssetKind::Hostlist, refs)?,
        hostlist_domains: flags.hostlist_domains.clone(),
        hostlist_exclude_domains: flags.hostlist_exclude_domains.clone(),
        ipset: lookup_all(flags.ipset.iter(), AssetKind::Ipset, refs)?,
        ipset_exclude: lookup_all(flags.ipset_exclude.iter(), AssetKind::Ipset, refs)?,
    })
}

fn lookup_all<'a>(
    names: impl Iterator<Item = &'a String>,
    kind: AssetKind,
    refs: &HashMap<AssetKey, AssetRef>,
) -> Result<Vec<AssetRef>, ConvertError> {
    names
        .map(|name| lookup(kind, name, refs))
        .collect::<Result<Vec<_>, _>>()
}

/// Fetch an already-resolved asset.
///
/// A miss here means [`resolve_assets`] did not see a name the projection needs, which would be a
/// bug in this module rather than something the user did. It is still reported as an unresolved
/// asset, because that is exactly what it is from the outside.
fn lookup(
    kind: AssetKind,
    name: &str,
    refs: &HashMap<AssetKey, AssetRef>,
) -> Result<AssetRef, ConvertError> {
    refs.get(&(kind, name.to_owned()))
        .cloned()
        .ok_or_else(|| ConvertError::UnresolvedAssets {
            file: String::new(),
            count: 1,
            names: name.to_owned(),
        })
}

fn project_mode(
    mode: Mode,
    flags: &ProfileFlags,
    refs: &HashMap<AssetKey, AssetRef>,
    consumed: &mut Consumed,
) -> Result<Technique, ConvertError> {
    if flags.any_protocol && mode.takes_any_protocol() {
        consumed.claim(Consumed::ANY_PROTOCOL);
    }
    let technique = match mode {
        Mode::Fake => Technique::Fake {
            repeats: take(flags.repeats.as_ref(), consumed, Consumed::REPEATS),
            fooling: take_vec(&flags.fooling, consumed, Consumed::FOOLING),
            any_protocol: flags.any_protocol,
            tls_mod: take(flags.tls_mod.as_ref(), consumed, Consumed::TLS_MOD),
            badseq_increment: take(flags.badseq_increment.as_ref(), consumed, Consumed::BADSEQ),
            fake: project_fakes(flags, refs, consumed)?,
        },
        Mode::FakeKnown => Technique::FakeKnown {
            repeats: take(flags.repeats.as_ref(), consumed, Consumed::REPEATS),
        },
        Mode::Rst => Technique::Rst { ack: false },
        Mode::RstAck => Technique::Rst { ack: true },
        Mode::SynData => Technique::SynData {
            any_protocol: flags.any_protocol,
        },
        // `nfqws` accepts `synack`, but IR v1 has no variant for it. Preserved verbatim through the
        // forward-compatibility escape hatch instead of being dropped; `Unknown` is raw-required, so
        // the capability tier stays conservative.
        Mode::SynAck => Technique::Unknown {
            key: "dpi-desync".to_owned(),
            value: "synack".to_owned(),
        },
        Mode::FakedSplit => Technique::FakedSplit {
            repeats: take(flags.repeats.as_ref(), consumed, Consumed::REPEATS),
            fooling: take_vec(&flags.fooling, consumed, Consumed::FOOLING),
            any_protocol: flags.any_protocol,
            badseq_increment: take(flags.badseq_increment.as_ref(), consumed, Consumed::BADSEQ),
            pattern: project_faked_pattern(flags, refs, consumed)?,
            split_pos: take_vec(&flags.split_pos, consumed, Consumed::SPLIT_POS),
        },
        Mode::FakedDisorder => Technique::FakedDisorder {
            repeats: take(flags.repeats.as_ref(), consumed, Consumed::REPEATS),
        },
        Mode::Multisplit => Technique::Multisplit {
            split_pos: take_vec(&flags.split_pos, consumed, Consumed::SPLIT_POS),
            seqovl: take(flags.seqovl.as_ref(), consumed, Consumed::SEQOVL),
            seqovl_pattern: project_seqovl_pattern(flags, refs, consumed)?,
            any_protocol: flags.any_protocol,
        },
        Mode::Multidisorder => Technique::Multidisorder {
            split_pos: take_vec(&flags.split_pos, consumed, Consumed::SPLIT_POS),
            seqovl: take(flags.seqovl.as_ref(), consumed, Consumed::SEQOVL),
            seqovl_pattern: project_seqovl_pattern(flags, refs, consumed)?,
            any_protocol: flags.any_protocol,
        },
        Mode::HostFakeSplit => Technique::HostFakeSplit {
            repeats: take(flags.repeats.as_ref(), consumed, Consumed::REPEATS),
            fooling: take_vec(&flags.fooling, consumed, Consumed::FOOLING),
            any_protocol: flags.any_protocol,
            host_mod: take(flags.host_mod.as_ref(), consumed, Consumed::HOST_MOD),
        },
        Mode::IpFrag1 => Technique::IpFrag1,
        Mode::IpFrag2 => Technique::IpFrag2,
        Mode::HopByHop => Technique::HopByHop,
        Mode::DestOpt => Technique::DestOpt,
        Mode::Udplen => Technique::Udplen,
        Mode::Tamper => Technique::Tamper,
    };
    Ok(technique)
}

/// Copy a knob onto the op that consumes it, claiming it for [`check_consumed`].
///
/// The value is taken by reference and cloned, because a later mode in the same profile may be
/// another valid consumer — `--dpi-desync=fake,fakedsplit` legitimately puts `repeats` on both.
fn take<T: Clone>(value: Option<&T>, consumed: &mut Consumed, knob: &'static str) -> Option<T> {
    let taken = value.cloned();
    if taken.is_some() {
        consumed.claim(knob);
    }
    taken
}

fn take_vec<T: Clone>(value: &[T], consumed: &mut Consumed, knob: &'static str) -> Vec<T> {
    if value.is_empty() {
        return Vec::new();
    }
    consumed.claim(knob);
    value.to_vec()
}

fn project_fakes(
    flags: &ProfileFlags,
    refs: &HashMap<AssetKey, AssetRef>,
    consumed: &mut Consumed,
) -> Result<FakePayloads, ConvertError> {
    let mut payloads = FakePayloads::default();
    for (flag, values) in flags.fakes.kinds() {
        if values.is_empty() {
            continue;
        }
        consumed.claim(flag);
        let projected = values
            .iter()
            .map(|value| project_blob(value, refs))
            .collect::<Result<Vec<_>, _>>()?;
        // Keyed by the flag rather than by position, so the order of [`FakeRefs::kinds`] is not a
        // hidden contract. The `_` arm is `--dpi-desync-fake-unknown-udp`, the last kind.
        match flag {
            "--dpi-desync-fake-tls" => payloads.tls = projected,
            "--dpi-desync-fake-http" => payloads.http = projected,
            "--dpi-desync-fake-quic" => payloads.quic = projected,
            "--dpi-desync-fake-discord" => payloads.discord = projected,
            "--dpi-desync-fake-stun" => payloads.stun = projected,
            "--dpi-desync-fake-unknown" => payloads.unknown = projected,
            _ => payloads.unknown_udp = projected,
        }
    }
    Ok(payloads)
}

fn project_blob(
    value: &BlobRef,
    refs: &HashMap<AssetKey, AssetRef>,
) -> Result<FakePayload, ConvertError> {
    Ok(match value {
        BlobRef::BuiltIn => FakePayload::BuiltIn,
        BlobRef::Literal(bytes) => FakePayload::Literal {
            bytes: bytes.clone(),
        },
        BlobRef::File(name) => FakePayload::Asset {
            asset: lookup(AssetKind::Payload, name, refs)?,
        },
    })
}

fn project_seqovl_pattern(
    flags: &ProfileFlags,
    refs: &HashMap<AssetKey, AssetRef>,
    consumed: &mut Consumed,
) -> Result<Option<AssetRef>, ConvertError> {
    match &flags.seqovl_pattern {
        None => Ok(None),
        Some(name) => {
            consumed.claim(Consumed::SEQOVL_PATTERN);
            Ok(Some(lookup(AssetKind::Payload, name, refs)?))
        }
    }
}

/// `--dpi-desync-fakedsplit-pattern` as the IR's [`FakePayload`].
///
/// The flag is a blob like any `--dpi-desync-fake-*`, so it projects through the same
/// [`project_blob`] the seven fake lists use. That is what puts the file through the asset store
/// (and therefore strips the corpus's `bin/` prefix) while leaving `0x00` a literal.
fn project_faked_pattern(
    flags: &ProfileFlags,
    refs: &HashMap<AssetKey, AssetRef>,
    consumed: &mut Consumed,
) -> Result<Option<FakePayload>, ConvertError> {
    match &flags.faked_pattern {
        None => Ok(None),
        Some(blob) => {
            consumed.claim(Consumed::FAKED_PATTERN);
            Ok(Some(project_blob(blob, refs)?))
        }
    }
}

/// Every knob this profile sets that no op in it reads, as `(flag, value)`.
///
/// # Why this is passed through instead of refused
///
/// The engine accepts all of them. `nfqws` parses the whole profile before anything looks at which
/// op reads which knob, so `--dpi-desync=multisplit --dpi-desync-fooling=badseq` runs — with the
/// fooling set and never used. Refusing such a profile made this converter stricter than the engine
/// it targets and dropped eight vendored presets the container can run; dropping the knob silently,
/// which is the failure the old strictness existed to prevent, is still wrong. Passing it through
/// solves both: nothing is lost, the warning says the knob does nothing here, and the emitted argv
/// is identical to upstream's own.
///
/// The value is rendered back from the typed field, in the spelling the engines read: `!` for a
/// built-in blob (`nfqws.c` `IDX_DPI_DESYNC_FAKE_TLS`), the comma list for fooling and split
/// positions, the asset name for a file blob — which is what the argv backend emits for those ops
/// too, so the passthrough cannot drift from the typed path.
fn unconsumed_knobs(flags: &ProfileFlags, consumed: &Consumed) -> Vec<(String, String)> {
    let mut candidates: Vec<(String, Option<String>)> = vec![
        (
            Consumed::REPEATS.to_owned(),
            flags.repeats.map(|value| value.to_string()),
        ),
        (Consumed::FOOLING.to_owned(), render_fooling(&flags.fooling)),
        (
            Consumed::ANY_PROTOCOL.to_owned(),
            flags.any_protocol.then(|| "1".to_owned()),
        ),
        (
            Consumed::BADSEQ.to_owned(),
            flags.badseq_increment.map(|value| value.to_string()),
        ),
        (Consumed::TLS_MOD.to_owned(), flags.tls_mod.clone()),
        (
            Consumed::FAKED_PATTERN.to_owned(),
            flags.faked_pattern.as_ref().map(render_blob),
        ),
        (
            Consumed::SPLIT_POS.to_owned(),
            (!flags.split_pos.is_empty()).then(|| flags.split_pos.join(",")),
        ),
        (
            Consumed::SEQOVL.to_owned(),
            flags.seqovl.map(|value| value.to_string()),
        ),
        (
            Consumed::SEQOVL_PATTERN.to_owned(),
            flags.seqovl_pattern.clone(),
        ),
        (Consumed::HOST_MOD.to_owned(), flags.host_mod.clone()),
        (
            Consumed::DUP_REPEATS.to_owned(),
            flags.dup_repeats.map(|value| value.to_string()),
        ),
        (Consumed::DUP_CUTOFF.to_owned(), flags.dup_cutoff.clone()),
        (
            Consumed::DUP_FOOLING.to_owned(),
            render_fooling(&flags.dup_fooling),
        ),
    ];
    candidates.extend(
        flags
            .fakes
            .kinds()
            .map(|(flag, values)| (flag.to_owned(), render_blobs(values))),
    );
    candidates
        .into_iter()
        .filter_map(|(flag, value)| {
            let value = value?;
            (!consumed.claimed(&flag)).then_some((flag, value))
        })
        .collect()
}

/// A non-empty fooling list as the engine's comma-separated spelling.
fn render_fooling(fooling: &[Fooling]) -> Option<String> {
    (!fooling.is_empty()).then(|| {
        fooling
            .iter()
            .map(|value| value.as_str())
            .collect::<Vec<_>>()
            .join(",")
    })
}

/// Non-empty fake-payload values as the engine's spelling: `!`, literal bytes or an asset name.
/// One blob in the spelling the engines read, which is also what the passthrough has to print.
fn render_blob(value: &BlobRef) -> String {
    match value {
        BlobRef::BuiltIn => "!".to_owned(),
        BlobRef::Literal(bytes) => bytes.clone(),
        BlobRef::File(name) => name.clone(),
    }
}

fn render_blobs(values: &[BlobRef]) -> Option<String> {
    (!values.is_empty()).then(|| values.iter().map(render_blob).collect::<Vec<_>>().join(","))
}

/// A note when a profile exists only to serve a switched-off game filter.
fn game_filter_warning(flags: &ProfileFlags, filter: &FilterSet) -> Option<ConvertWarning> {
    let placeholder = PortSpec::new(GAME_FILTER_DISABLED_PORTS).ok()?;
    if filter.ports.len() != 1 || filter.ports[0] != placeholder {
        return None;
    }
    Some(ConvertWarning {
        code: ConvertWarningCode::GameFilterDisabled,
        message: format!(
            "profile matches only port {GAME_FILTER_DISABLED_PORTS} (the game-filter placeholder), because that game-filter side is switched off; enable it in service.bat or pass GameFilter::enabled_*"
        ),
        line: flags.line,
    })
}

/// A value upstream left as a fill-in placeholder, which the engine rejects before it starts.
///
/// bolvan's `bystro292_*` presets ship `--ipset-ip=XXX.XXX.XXX.XXX/XX` and expect the user to
/// substitute the addresses their `googlevideo` CDN nodes resolve to. The option is a raw
/// passthrough (IR v1 has no field for an inline address list), so nothing here can repair it —
/// but `parse_ip_list` in nfqws cannot parse `XXX` either: the process exits 1 with "failed to add
/// subnets to anonymous ipset" before it touches a packet. A strategy that cannot start has to say
/// so when it is imported, not when the user presses start.
///
/// Three consecutive `X` is the whole test. It is deliberately narrow: every hex payload
/// (`0x0F0F`), every `sni=` value and every file name is free of it, and the placeholder spelling
/// upstream uses is exactly this.
fn placeholder_warning(flags: &ProfileFlags) -> Option<ConvertWarning> {
    let (flag, value) = flags
        .raw_flags
        .iter()
        .find(|(_, value)| value.contains("XXX"))?;
    Some(ConvertWarning {
        code: ConvertWarningCode::PlaceholderValue,
        message: format!(
            "{flag}={value} is a fill-in placeholder rather than an address: the engine cannot \
             parse it and exits at startup, so this strategy needs the real value before it can run"
        ),
        line: flags.line,
    })
}

/// `p{index}-{proto}-{ports or l7 or all}`, capped so a long port list cannot produce a huge name.
fn profile_name(index: usize, filter: &FilterSet) -> String {
    let tag = match filter.proto {
        Proto::Tcp => "tcp",
        Proto::Udp => "udp",
        Proto::Any => "any",
    };
    let detail = if !filter.ports.is_empty() {
        filter
            .ports
            .iter()
            .map(PortSpec::as_str)
            .collect::<Vec<_>>()
            .join("_")
    } else if !filter.l7.is_empty() {
        filter.l7.join("_")
    } else {
        "all".to_owned()
    };
    let mut name = format!("p{index}-{tag}-{detail}");
    truncate_chars(&mut name, MAX_PROFILE_NAME_BYTES);
    name
}

/// Truncate on a character boundary, so a name can never be split mid-codepoint.
fn truncate_chars(value: &mut String, max_bytes: usize) {
    if value.len() <= max_bytes {
        return;
    }
    let mut boundary = max_bytes;
    while boundary > 0 && !value.is_char_boundary(boundary) {
        boundary -= 1;
    }
    value.truncate(boundary);
}

/// `general (ALT11).bat` → `general-alt11`.
fn slug(source_file: &str) -> String {
    let stem = source_file.strip_suffix(".bat").unwrap_or(source_file);
    let mut out = String::with_capacity(stem.len());
    let mut pending_dash = false;
    for character in stem.chars() {
        if character.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(character.to_ascii_lowercase());
        } else {
            pending_dash = true;
        }
    }
    if out.is_empty() {
        "strategy".to_owned()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zapret::test_support::{
        all_bat_fixtures, all_corpus_profiles, all_profile_fixtures, convert_corpus_profile,
        convert_fixture, convert_profile_fixture, fixture_assets, golden_assets, profile_supplier,
        upstream_name,
    };

    #[test]
    fn display_name_prefers_the_provenance_header_over_the_renamed_fixture_file() {
        // The fixtures are committed as `general-alt11.bat` so test paths stay stable; the header
        // is what upstream published the file as, and it is what a reader of the list knows.
        let src = ":: Golden fixture\n:: File:      general (ALT11).bat\n@echo off\n";
        assert_eq!(
            display_name(src, "general-alt11.bat"),
            "general ALT11 [flowseal]"
        );
    }

    #[test]
    fn display_name_falls_back_to_the_file_name_and_drops_upstreams_parentheses() {
        // A real Flowseal checkout has no header: the file name *is* the upstream name.
        let checkout = "@echo off\ncall service.bat status_zapret\n";
        assert_eq!(
            display_name(checkout, "general (FAKE TLS AUTO).bat"),
            "general FAKE TLS AUTO [flowseal]"
        );
        // A `:: File:` that is not a `.bat` name is a comment, not this header.
        assert_eq!(
            display_name(":: File:      C:\\logs\\run.log\n", "general (EXP).bat"),
            "general EXP [flowseal]"
        );
        // A nameless floor: never an empty string, the same floor `slug` has.
        assert_eq!(display_name("", ".bat"), "strategy [flowseal]");
    }

    #[test]
    fn legacy_name_is_the_pre_adr_0086_slug_of_the_source_file() {
        // Both spellings of one strategy — the fixture's renormalised file name and upstream's
        // own — must produce the key rows written before ADR-0086 are stored under, or a
        // re-import leaves the old row behind and adds a second one.
        assert_eq!(legacy_name("general (ALT11).bat"), "general-alt11");
        assert_eq!(legacy_name("general-alt11.bat"), "general-alt11");
    }

    /// Convert a one-line `winws` command line built from `flags`.
    fn inline(flags: &str) -> Result<ConvertedStrategy, ConvertError> {
        let source = format!("@echo off\nstart \"zapret\" /min \"winws.exe\" {flags}\n");
        let mut assets = golden_assets();
        convert(
            &source,
            &ConvertOptions::new("inline.bat", FLOWSEAL_TAG),
            &mut assets,
        )
    }

    /// Convert a profile-format source built from `flags`, one flag per line.
    fn inline_profile(flags: &str) -> Result<ConvertedStrategy, ConvertError> {
        let source = format!("# Preset: inline\n# IconColor: #60cdff\n\n{flags}\n");
        let mut assets = golden_assets();
        convert_profile(
            &source,
            &ConvertOptions {
                source: ZAPRETGUI_SOURCE,
                ..ConvertOptions::new("inline.txt", ZAPRETGUI_TAG)
            },
            &mut assets,
        )
    }

    #[test]
    fn every_profile_fixture_converts_under_its_own_supplier() {
        // The whole point of the second format is that the corpus behind it is usable, so this is
        // the test that catches a parser gap: typed knobs and known raw nfqws options must survive
        // conversion rather than being silently discarded.
        let fixtures = all_profile_fixtures();
        assert!(
            !fixtures.is_empty(),
            "the profile corpus is committed, so this cannot pass vacuously"
        );
        // Both suppliers must be represented, or the corpus could quietly shrink to one of them and
        // the `[supplier]` bracket would look correct while proving nothing about the second.
        for supplier in ["bolvan", "zapretgui"] {
            assert!(
                fixtures.iter().any(|name| name.starts_with(supplier)),
                "no preset is published under {supplier}; corpus: {fixtures:?}"
            );
        }
        for name in &fixtures {
            let converted = convert_profile_fixture(name)
                .unwrap_or_else(|error| panic!("{name} should convert: {error}"));
            assert_eq!(converted.spec.engine, neko_domain::EngineFamily::Nfqws1);
            assert!(
                converted
                    .spec
                    .name
                    .ends_with(&format!("[{}]", profile_supplier(name))),
                "{name}: expected the {} supplier, got {:?}",
                profile_supplier(name),
                converted.spec.name
            );
            assert!(
                !converted.spec.profiles.is_empty(),
                "{name}: a converted strategy has profiles"
            );
        }
    }

    #[test]
    fn the_badsum_test_profile_carries_the_duplicate_layer() {
        // `--dup=2 --dup-cutoff=n3` beside a `multisplit`, which is the combination that makes this
        // preset worth vendoring: it is the recorded tunnel-safe recipe plus a duplicate layer that
        // copies a *real* packet rather than fabricating one.
        let converted =
            convert_profile_fixture("bolvan/original_bolvan_v2_badsum_test.txt").expect("converts");
        let dup = converted
            .spec
            .profiles
            .iter()
            .flat_map(|profile| profile.ops.iter())
            .find_map(|op| match op {
                Technique::Dup {
                    repeats,
                    cutoff,
                    fooling,
                } => Some((*repeats, cutoff.clone(), fooling.clone())),
                _ => None,
            })
            .expect("the preset sets --dup, so a Dup op exists");
        assert_eq!(dup.0, 2);
        assert_eq!(dup.1.as_deref(), Some("n3"));
        assert!(dup.2.is_empty(), "this preset sets no --dup-fooling");
    }

    #[test]
    fn a_profile_file_keeps_a_value_that_contains_spaces() {
        // One argument per line is what makes this format readable without quoting: a `--comment`
        // value is free text and would be shredded by the `.bat` lexer's whitespace split.
        let converted = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--comment=Russia blacklist TCP wide\n\
             --dpi-desync=multisplit\n--dpi-desync-split-pos=1\n",
        )
        .expect("converts");
        assert_eq!(converted.spec.profiles.len(), 1);
        // The comment leaves no trace, which is the contract: the engine discards it too.
        assert_eq!(converted.spec.profiles[0].ops.len(), 1);
    }

    #[test]
    fn a_continuation_with_no_token_to_continue_is_reported_rather_than_guessed_at() {
        // The rule is "a line that is neither a comment, nor a flag, nor the continuation of one".
        // A file that *opens* with a bare value has nothing to continue, so it is still an error
        // rather than a value invented for a flag that is not there.
        let error = inline_profile("1.0.0.1,\n--wf-tcp=443\n").expect_err("not a flag");
        assert!(matches!(error, ConvertError::NotAFlag { .. }), "{error:?}");
    }

    #[test]
    fn a_wrapped_value_is_rejoined_and_a_one_dash_flag_is_canonicalised() {
        // Both shapes are in the vendored ZapretGUI corpus, and both are things the engine runs:
        // `winws` reads a profile by joining its lines and word-expanding the result
        // (`config_from_file`), and it parses with `getopt_long_only`, where one dash names the same
        // long option. Reading them as errors made this converter stricter than the engine.
        let wrapped = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=fake\n\
             --ipset-exclude-ip=1.1.1.1,\n1.0.0.1,\n212.109.195.93\n",
        )
        .expect("the wrapped list is one value");
        assert!(
            wrapped.spec.profiles[0].ops.iter().any(|op| matches!(
                op,
                Technique::Unknown { key, value }
                    if key == "ipset-exclude-ip"
                        && value == "1.1.1.1,1.0.0.1,212.109.195.93"
            )),
            "{:?}",
            wrapped.spec.profiles[0].ops
        );

        // `--wssize` with its value on the next line: the flag had none, so the line supplies it.
        let wssize =
            inline_profile("--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=fake\n--wssize\n1:6\n")
                .expect("the value is on the next line");
        assert!(
            wssize.spec.profiles[0].ops.iter().any(|op| matches!(
                op,
                Technique::WsSize {
                    size: 1,
                    shift: Some(6)
                }
            )),
            "{:?}",
            wssize.spec.profiles[0].ops
        );

        let one_dash = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=fake\n-dpi-desync-repeats=6\n",
        )
        .expect("getopt_long_only accepts one dash");
        assert!(
            one_dash.spec.profiles[0].ops.iter().any(|op| matches!(
                op,
                Technique::Fake {
                    repeats: Some(6),
                    ..
                }
            )),
            "{:?}",
            one_dash.spec.profiles[0].ops
        );
    }

    #[test]
    fn a_hostlist_value_carrying_inline_domains_is_split_back_apart() {
        // `--hostlist=lists/discord-updates.txt,a.com,b.org` cannot work as one value: `nfqws` opens
        // a `--hostlist` value as a single file and a failed load is fatal, so the strategy would
        // not start at all. The path-shaped token stays the hostlist asset and the rest become the
        // `--hostlist-domains` list the engine already speaks — which is what the four
        // `YTDisBystro_34_*` presets that ship this shape mean.
        let converted = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--hostlist=lists/discord-updates.txt,a.com,b.org\n\
             --dpi-desync=fake\n",
        )
        .expect("converts");
        let filter = &converted.spec.profiles[0].filter;
        assert_eq!(filter.hostlist.len(), 1);
        assert_eq!(filter.hostlist[0].name, "discord-updates.txt");
        assert_eq!(
            filter.hostlist_domains,
            vec!["a.com".to_owned(), "b.org".to_owned()]
        );

        // An ordinary single-file value is untouched, and a value with no path-shaped token is left
        // exactly as written for the asset resolver to report by name.
        let single = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--hostlist=lists/discord-updates.txt\n\
             --dpi-desync=fake\n",
        )
        .expect("converts");
        assert_eq!(
            single.spec.profiles[0].filter.hostlist[0].name,
            "discord-updates.txt"
        );
        assert!(single.spec.profiles[0].filter.hostlist_domains.is_empty());
    }

    /// The property the install pipeline depends on: every file the pipeline walks converts.
    ///
    /// `import-suppliers` installs what converts and reports the rest, so a file that stops
    /// converting is a strategy that quietly disappears from a user's catalog. Fourteen files were
    /// rejected when this rule was written and each had a reason the engine does not share; this test
    /// is what keeps the number at zero without anyone reading the log.
    #[test]
    fn the_whole_installer_corpus_converts() {
        let names = all_corpus_profiles();
        assert_eq!(
            names.len(),
            149,
            "the vendored winws1 corpus changed size; update this and the report"
        );
        let mut failures: Vec<String> = Vec::new();
        for name in &names {
            if let Err(error) = convert_corpus_profile(name) {
                failures.push(format!("{name}: {error}"));
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {} corpus files did not convert:\n{}",
            failures.len(),
            names.len(),
            failures.join("\n")
        );
    }

    #[test]
    fn a_profile_with_no_flags_is_not_a_strategy() {
        let error = inline_profile("# only a header\n").expect_err("no flags");
        assert!(
            matches!(error, ConvertError::NoCommandLine { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn split_tls_is_translated_into_the_split_position_it_equals() {
        // `nfqws` parses `--dpi-desync-split-tls` with `parse_tlspos` into the same `dp->splits[]`
        // array `--dpi-desync-split-pos` fills, so each accepted name is byte-identical to a marker
        // the IR already speaks. `sniext` is the only spelling the vendored corpus uses.
        for (source, expected) in [
            ("sniext", "sniext+1"),
            ("sni", "host+1"),
            ("snisld", "midsld"),
        ] {
            let converted = inline_profile(&format!(
                "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n\
                 --dpi-desync-split-tls={source}\n"
            ))
            .unwrap_or_else(|error| panic!("{source}: {error}"));
            let positions = match &converted.spec.profiles[0].ops[0] {
                Technique::Multisplit { split_pos, .. } => split_pos.clone(),
                other => panic!("{source}: expected a multisplit, got {other:?}"),
            };
            assert_eq!(positions, vec![expected.to_owned()], "for {source}");
        }
    }

    #[test]
    fn a_split_tls_value_the_engine_rejects_is_refused() {
        let error = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n\
             --dpi-desync-split-tls=host\n",
        )
        .expect_err("host is not a TLS position");
        assert!(matches!(error, ConvertError::BadValue { .. }), "{error:?}");
    }

    #[test]
    fn the_duplicate_family_maps_onto_one_op() {
        let converted = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n\
             --dpi-desync-split-pos=1\n--dup=2\n--dup-cutoff=n3\n--dup-fooling=md5sig\n",
        )
        .expect("converts");
        let ops = &converted.spec.profiles[0].ops;
        assert_eq!(ops.len(), 2, "the mode, then the duplicate layer: {ops:?}");
        assert!(matches!(ops[0], Technique::Multisplit { .. }));
        match &ops[1] {
            Technique::Dup {
                repeats,
                cutoff,
                fooling,
            } => {
                assert_eq!(*repeats, 2);
                assert_eq!(cutoff.as_deref(), Some("n3"));
                assert_eq!(fooling, &vec![Fooling::Md5Sig]);
            }
            other => panic!("expected Dup last, got {other:?}"),
        }
    }

    #[test]
    fn a_duplicate_knob_without_the_count_that_enables_it_is_passed_through_with_a_warning() {
        // `--dup-fooling` with no `--dup` fools nothing: the engine has no copies to apply it to.
        // It is the same "unconsumed knob" class as `--dpi-desync-fake-tls` beside a `multisplit`,
        // and it is passed through for the same reason — the engine accepts it, so refusing the
        // profile would refuse something the container can run.
        let converted = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n--dup-fooling=md5sig\n",
        )
        .expect("the engine accepts dup-fooling with no dup");
        assert!(
            converted.warnings.iter().any(|warning| {
                warning.code == ConvertWarningCode::UnconsumedKnob
                    && warning.message.contains("--dup-fooling")
            }),
            "{:?}",
            converted.warnings
        );
        assert!(
            converted.spec.profiles[0].ops.iter().any(|op| matches!(
                op,
                Technique::Unknown { key, value } if key == "dup-fooling" && value == "md5sig"
            )),
            "{:?}",
            converted.spec.profiles[0].ops
        );
    }

    #[test]
    fn the_duplicate_count_is_bounded_by_what_the_engine_accepts() {
        // `nfqws` rejects `--dup` above 1024 outright. Accepting it here would produce a spec that
        // cannot start, and 1024 is why the IR field is `u16` rather than the `u8` of
        // `--dpi-desync-repeats`.
        let ok = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n--dup=1024\n--dup-cutoff=n3\n",
        )
        .expect("1024 is the inclusive upper bound");
        assert!(matches!(
            ok.spec.profiles[0].ops[1],
            Technique::Dup { repeats: 1024, .. }
        ));

        let error = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n--dup=1025\n--dup-cutoff=n3\n",
        )
        .expect_err("1025 is above the bound");
        assert!(matches!(error, ConvertError::BadValue { .. }), "{error:?}");
    }

    #[test]
    fn ttl_shaped_duplicate_knobs_are_preserved_for_the_nf_qws_backend() {
        // These are still not typed IR fields, but the raw argv backend must not lose them. The
        // registry/TOML backend remains conservative because it cannot model the options.
        for flag in [
            "--dup-autottl",
            "--dup-autottl6=1",
            "--dpi-desync-autottl6=1",
        ] {
            let converted = inline_profile(&format!(
                "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n{flag}\n"
            ))
            .expect("raw nfqws option is preserved");
            assert!(
                converted.spec.profiles[0].ops.iter().any(|op| matches!(
                    op,
                    Technique::Unknown { key, .. } if flag.starts_with(&format!("--{key}"))
                )),
                "{flag}: {:?}",
                converted.spec.profiles[0].ops
            );
        }
    }

    #[test]
    fn inline_asset_lists_are_preserved_as_raw_nf_qws_options() {
        // `--ipset-ip` builds an anonymous set from addresses on the command line. It cannot be a
        // typed `AssetRef`, but the engine can still run it as an exact raw option.
        for flag in [
            "--ipset-ip=1.1.1.1",
            "--ipset-exclude-ip=1.1.1.1",
            "--ipcache-hostname=1",
        ] {
            let converted = inline_profile(&format!(
                "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n{flag}\n"
            ))
            .expect("raw nfqws option is preserved");
            assert!(
                converted.spec.profiles[0].ops.iter().any(|op| matches!(
                    op,
                    Technique::Unknown { key, .. } if flag.starts_with(&format!("--{key}"))
                )),
                "{flag}: {:?}",
                converted.spec.profiles[0].ops
            );
        }
    }

    #[test]
    fn a_placeholder_address_is_reported_rather_than_discovered_at_launch() {
        // `bystro292_*` ships `--ipset-ip=XXX.XXX.XXX.XXX/XX`, which nfqws exits 1 on. The option
        // stays a raw passthrough — there is nothing to repair it with — so the only honest thing
        // the converter can do is say so at import time.
        let converted = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n\
             --ipset-ip=XXX.XXX.XXX.XXX/XX,XXX.XXX.XXX.XXX/XX\n",
        )
        .expect("the placeholder is representable, just not runnable");
        let warning = converted
            .warnings
            .iter()
            .find(|warning| warning.code == ConvertWarningCode::PlaceholderValue)
            .expect("a placeholder value is reported");
        assert!(
            warning.message.contains("--ipset-ip") && warning.message.contains("XXX"),
            "{}",
            warning.message
        );
        assert!(
            converted.spec.profiles[0]
                .ops
                .iter()
                .any(|op| matches!(op, Technique::Unknown { key, .. } if key == "ipset-ip")),
            "the option is still emitted verbatim: {:?}",
            converted.spec.profiles[0].ops
        );
    }

    #[test]
    fn an_ordinary_address_list_is_not_mistaken_for_a_placeholder() {
        // The rule keys on three consecutive `X`. Hex payloads, `sni=` values and asset names are
        // the neighbours it must not touch.
        let converted = inline_profile(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=fake\n\
             --dpi-desync-fake-tls=0x0F0F0F0F\n--ipset-ip=1.1.1.1/32\n",
        )
        .expect("converts");
        assert!(
            converted
                .warnings
                .iter()
                .all(|warning| warning.code != ConvertWarningCode::PlaceholderValue),
            "{:?}",
            converted.warnings
        );
    }

    #[test]
    fn the_shipped_bystro_preset_carries_the_placeholder() {
        // The unit test above proves the rule; this proves the corpus actually contains the value
        // it exists for. `bystro292_1` and `_2` are the only two files in the pinned corpus with a
        // placeholder, and they are imported, so a re-pin that drops the line should be noticed.
        for name in ["bystro292_1.txt", "bystro292_2.txt"] {
            let converted = convert_corpus_profile(name).expect("converts");
            assert!(
                converted
                    .warnings
                    .iter()
                    .any(|warning| warning.code == ConvertWarningCode::PlaceholderValue),
                "{name} no longer reports a placeholder: {:?}",
                converted.warnings
            );
        }
    }

    #[test]
    fn a_profile_file_names_its_strategy_from_its_preset_header() {
        // The `.txt` corpus states its published name in a header rather than in the file name,
        // which is a renormalised version of it — the same relationship the `.bat` fixtures have.
        let converted =
            convert_profile_fixture("zapretgui/discord_voice_dtls.txt").expect("converts");
        assert_eq!(
            converted.spec.name, "discord_voice_dtls [zapretgui]",
            "the file name and the header agree, and the supplier says who published it"
        );
    }

    #[test]
    fn the_two_lexers_agree_on_a_command_line_they_can_both_read() {
        // The formats differ only in lexing, so the same flags must project to the same IR. If a
        // future arm is added to only one path, this is what notices.
        let flags = "--wf-tcp=443 --filter-tcp=443 --dpi-desync=multisplit \
                     --dpi-desync-split-pos=1 --dup=2 --dup-cutoff=n3";
        let from_bat = inline(flags).expect("converts");
        let per_line = flags.replace(' ', "\n");
        let from_profile = inline_profile(&per_line).expect("converts");
        assert_eq!(from_bat.spec.profiles, from_profile.spec.profiles);
        assert_eq!(from_bat.spec.window, from_profile.spec.window);
    }

    fn ops_of(converted: &ConvertedStrategy, profile: usize) -> &[Technique] {
        &converted.spec.profiles[profile].ops
    }

    // -----------------------------------------------------------------------------------------
    // Golden corpus
    // -----------------------------------------------------------------------------------------

    /// Every one of the 22 pinned strategies converts. This is the load-bearing test of the Z1
    /// converter: it is what caught that IR v1 could not represent `0x…` and `!` fakes, and it is
    /// the input the Z2 TOML golden test will reuse.
    #[test]
    fn every_pinned_strategy_converts_with_the_expected_profile_count() {
        let fixtures = all_bat_fixtures();
        assert_eq!(fixtures.len(), 22, "the pinned corpus has 22 strategies");
        for name in fixtures {
            let converted =
                convert_fixture(&name).unwrap_or_else(|error| panic!("{name}: {error}"));
            // `general (ALT5).bat` is the only strategy with 6 `--new` sections; the rest have 9.
            let expected = if name == "general-alt5.bat" { 6 } else { 9 };
            assert_eq!(
                converted.spec.profiles.len(),
                expected,
                "profile count for {name}"
            );
            assert_eq!(
                converted.spec.provenance,
                StrategyProvenance::BatConvert {
                    source_file: upstream_name(&name),
                    upstream_tag: FLOWSEAL_TAG.to_owned(),
                },
                "provenance for {name}"
            );
            assert_eq!(converted.spec.ir_schema_version, IR_SCHEMA_VERSION);
            assert!(
                !converted.spec.hostlists.is_empty(),
                "{name} references at least one list file"
            );
        }
    }

    /// The handbook's Z1 exit criterion, as a test: `.bat` → IR → `zapret://` → IR is the identity.
    #[test]
    fn a_converted_strategy_survives_the_zapret_link_round_trip() {
        let converted = convert_fixture("general-alt11.bat").expect("convert ALT11");
        let link = crate::zapret::codec::encode(&converted.spec).expect("encode");
        assert!(crate::zapret::codec::is_zapret_uri(&link));
        let decoded = crate::zapret::codec::decode(&link).expect("decode");
        assert_eq!(decoded, converted.spec);
    }

    #[test]
    fn alt11_converts_the_whole_command_line_faithfully() {
        let converted = convert_fixture("general-alt11.bat").expect("convert ALT11");
        let spec = &converted.spec;

        // ADR-0086: `<upstream name> [flowseal]`, read from the `:: File:` provenance header.
        assert_eq!(spec.name, "general ALT11 [flowseal]");
        assert_eq!(
            spec.description.as_deref(),
            Some(
                "Converted from the Flowseal winws strategy \"general (ALT11).bat\" (tag 1.10.3)."
            )
        );

        // `--wf-tcp=80,443,2053,2083,2087,2096,8443,%GameFilterTCP%` with the game filter off.
        assert_eq!(
            spec.window
                .tcp
                .iter()
                .map(PortSpec::as_str)
                .collect::<Vec<_>>(),
            [
                "80",
                "443",
                "2053",
                "2083",
                "2087",
                "2096",
                "8443",
                GAME_FILTER_DISABLED_PORTS
            ]
        );
        assert_eq!(
            spec.window
                .udp
                .iter()
                .map(PortSpec::as_str)
                .collect::<Vec<_>>(),
            [
                "443",
                "19294-19344",
                "50000-50100",
                GAME_FILTER_DISABLED_PORTS
            ]
        );

        // Profile 1: UDP/443, general lists, a QUIC fake repeated 11 times.
        let first = &spec.profiles[0];
        assert_eq!(first.name, "p1-udp-443");
        assert_eq!(first.filter.proto, Proto::Udp);
        assert_eq!(first.filter.hostlist.len(), 2);
        assert_eq!(first.filter.hostlist_exclude.len(), 2);
        assert_eq!(first.filter.ipset_exclude.len(), 2);
        assert_eq!(
            ops_of(&converted, 0),
            [Technique::Fake {
                repeats: Some(11),
                fooling: Vec::new(),
                any_protocol: false,
                tls_mod: None,
                badseq_increment: None,
                fake: FakePayloads {
                    quic: vec![FakePayload::Asset {
                        asset: payload_asset("quic_initial_www_google_com.bin", 1200)
                    }],
                    ..FakePayloads::default()
                },
            }]
        );

        // Profile 2: the Discord/STUN UDP window, selected by `--filter-l7`.
        let second = &spec.profiles[1];
        assert_eq!(second.filter.l7, ["discord", "stun"]);
        assert_eq!(
            second
                .filter
                .ports
                .iter()
                .map(PortSpec::as_str)
                .collect::<Vec<_>>(),
            ["19294-19344", "50000-50100"]
        );

        // Profile 3: `--hostlist-domains` plus a `fake,multisplit` pair sharing seqovl 681.
        let third = &spec.profiles[2];
        assert_eq!(third.filter.hostlist_domains, ["discord.media"]);
        assert!(third.filter.hostlist.is_empty());
        assert_eq!(third.ops.len(), 2);
        assert!(matches!(
            &third.ops[0],
            Technique::Fake { repeats: Some(8), fooling, .. } if fooling == &[Fooling::Timestamp]
        ));
        assert_eq!(
            third.ops[1],
            Technique::Multisplit {
                split_pos: vec!["1".into()],
                seqovl: Some(681),
                seqovl_pattern: Some(payload_asset("tls_clienthello_www_google_com.bin", 681)),
                any_protocol: false,
            }
        );

        // Profile 8 is the inert one: `--filter-tcp=%GameFilterTCP%` with the filter switched off.
        let eighth = &spec.profiles[7];
        assert_eq!(eighth.name, "p8-tcp-12");
        assert_eq!(eighth.cutoff.as_deref(), Some("n4"));
        assert!(eighth.ops.iter().all(Technique::any_protocol));

        // Profile 9: the UDP game-filter window with a `fake-unknown-udp` payload.
        assert_eq!(spec.profiles[8].name, "p9-udp-12");
        assert_eq!(spec.profiles[8].cutoff.as_deref(), Some("n4"));
    }

    /// `--ip-id` is a `PhaseModify` op: winws accepts it anywhere, but the argv backend has to emit
    /// it after the desync modes that plan the packet.
    #[test]
    fn ip_id_is_emitted_after_the_desync_modes_that_precede_it_in_the_source() {
        let converted = convert_fixture("general-alt9.bat").expect("convert ALT9");
        let fourth = &converted.spec.profiles[3];
        assert_eq!(fourth.name, "p4-tcp-443");
        assert!(matches!(fourth.ops[0], Technique::HostFakeSplit { .. }));
        assert_eq!(
            fourth.ops[1],
            Technique::IpId {
                mode: IpIdMode::Zero
            }
        );
    }

    /// `general (ALT11).bat` passes `--dpi-desync-fake-tls` and `--dpi-desync-fake-unknown` twice in
    /// one profile. winws sends every blob in order, so a scalar-shaped IR would silently weaken the
    /// strategy; the `Vec` keeps both, in source order.
    #[test]
    fn repeated_fake_blobs_survive_in_source_order() {
        let converted = convert_fixture("general-alt11.bat").expect("convert ALT11");
        let Technique::Fake { fake, .. } = &converted.spec.profiles[7].ops[0] else {
            panic!("expected a fake op");
        };
        assert_eq!(
            fake.tls,
            vec![
                FakePayload::Asset {
                    asset: payload_asset("stun2.bin", 120)
                },
                FakePayload::Asset {
                    asset: payload_asset("tls_clienthello_max_ru.bin", 664)
                },
            ]
        );
        assert_eq!(
            fake.unknown,
            vec![
                FakePayload::Asset {
                    asset: payload_asset("stun2.bin", 120)
                },
                FakePayload::Asset {
                    asset: payload_asset("tls_clienthello_max_ru.bin", 664)
                },
            ]
        );
        assert_eq!(
            fake.http,
            vec![FakePayload::Asset {
                asset: payload_asset("tls_clienthello_max_ru.bin", 664)
            }]
        );
    }

    /// `general (FAKE TLS AUTO).bat` is the only strategy that spells a fake as winws' built-in
    /// template (`=^!`), and one of two that spells one as literal bytes (`=0x00000000`).
    #[test]
    fn the_builtin_and_literal_fake_spellings_are_preserved() {
        let converted = convert_fixture("general-fake-tls-auto.bat").expect("convert");
        // Both spellings sit on the third profile (`--filter-tcp=2053,2083,2087,2096,8443`), which
        // is the first one to carry a `--dpi-desync-fake-tls` at all.
        let Technique::Fake { fake, .. } = &converted.spec.profiles[2].ops[0] else {
            panic!("expected a fake op");
        };
        assert_eq!(
            fake.tls,
            vec![
                FakePayload::Literal {
                    bytes: "0x00000000".into()
                },
                FakePayload::BuiltIn,
            ],
            "the escaped `^!` must tokenise to a single `!`"
        );
        // The same strategy also mixes a literal and a file in one `--dpi-desync-fake-unknown` pair,
        // on the eighth profile (`--filter-tcp=%GameFilterTCP%`, `--dpi-desync-any-protocol=1`).
        let Technique::Fake { fake, .. } = &converted.spec.profiles[7].ops[0] else {
            panic!("expected a fake op");
        };
        assert_eq!(
            fake.unknown,
            vec![
                FakePayload::Literal {
                    bytes: "0x00000000".into()
                },
                FakePayload::Asset {
                    asset: payload_asset("tls_clienthello_max_ru.bin", 664)
                },
            ]
        );
        // The ninth profile keeps its own `--dpi-desync-fake-unknown-udp`, a different field.
        let Technique::Fake { fake, .. } = &converted.spec.profiles[8].ops[0] else {
            panic!("expected a fake op");
        };
        assert_eq!(fake.unknown.len(), 0);
        assert_eq!(fake.unknown_udp.len(), 1);
    }

    /// `general (ALT).bat` carries `--dpi-desync-fakedsplit-pattern=0x00`, which is a byte pattern
    /// rather than a file, so it lands on `FakedSplit::pattern` as a literal and not in the asset
    /// store.
    #[test]
    fn a_fakedsplit_pattern_stays_a_literal() {
        let converted = convert_fixture("general-alt.bat").expect("convert");
        let pattern = converted
            .spec
            .profiles
            .iter()
            .flat_map(|profile| &profile.ops)
            .find_map(|op| match op {
                Technique::FakedSplit { pattern, .. } => pattern.clone(),
                _ => None,
            })
            .expect("a fakedsplit pattern");
        assert_eq!(
            pattern,
            FakePayload::Literal {
                bytes: "0x00".into()
            }
        );
    }

    /// The same flag spelled as a **file** (`bystro292_1` writes `bin/tls_clienthello_5.bin`) has to
    /// resolve through the asset store. It used to stay a raw string, so the `bin/` prefix survived
    /// into the argv, nothing was staged under that name, and `nfqws` exited at startup with
    /// `could not read bin/tls_clienthello_5.bin` — the `unusable` verdict on 3 catalog rows.
    #[test]
    fn a_fakedsplit_pattern_that_names_a_file_becomes_an_asset() {
        let source = "\
--wf-tcp=443
--dpi-desync=fakedsplit
--dpi-desync-fakedsplit-pattern=bin/tls_clienthello_11.bin
";
        let mut assets = golden_assets();
        let converted = convert_profile(
            source,
            &ConvertOptions::new("probe.txt", FLOWSEAL_TAG),
            &mut assets,
        )
        .expect("convert");
        let Technique::FakedSplit { pattern, .. } = &converted.spec.profiles[0].ops[0] else {
            panic!("expected a fakedsplit op");
        };
        let Some(FakePayload::Asset { asset }) = pattern else {
            panic!("expected an asset reference, got {pattern:?}");
        };
        assert_eq!(
            asset.name, "tls_clienthello_11.bin",
            "the corpus's `bin/` prefix is a path into the release, not part of the name"
        );
        assert!(
            converted
                .spec
                .payloads
                .iter()
                .any(|listed| listed.name == "tls_clienthello_11.bin"),
            "an asset missing from the manifest is an asset nothing stages"
        );
    }

    #[test]
    fn the_top_level_asset_manifest_rolls_up_every_referenced_file() {
        let converted = convert_fixture("general-alt11.bat").expect("convert ALT11");
        let hostlists: Vec<&str> = converted
            .spec
            .hostlists
            .iter()
            .map(|asset| asset.name.as_str())
            .collect();
        assert_eq!(
            hostlists,
            [
                "list-general.txt",
                "list-general-user.txt",
                "list-exclude.txt",
                "list-exclude-user.txt",
                "ipset-exclude.txt",
                "ipset-exclude-user.txt",
                "list-google.txt",
                "ipset-all.txt",
            ]
        );
        let payloads: Vec<&str> = converted
            .spec
            .payloads
            .iter()
            .map(|asset| asset.name.as_str())
            .collect();
        assert_eq!(
            payloads,
            [
                "quic_initial_www_google_com.bin",
                "ACTIVE_DISCORD_UDP.bin",
                "tls_clienthello_www_google_com.bin",
                "tls_clienthello_max_ru.bin",
                "stun2.bin",
                "ACTIVE_GAME_UDP.bin",
            ]
        );
    }

    // -----------------------------------------------------------------------------------------
    // Assets
    // -----------------------------------------------------------------------------------------

    /// The three `*-user.txt` lists are genuinely absent from the upstream release. The converter
    /// must name every missing file at once rather than failing on the first.
    #[test]
    fn every_unresolved_asset_is_reported_together() {
        let source = crate::zapret::test_support::bat_source("general-alt9.bat");
        let mut assets = fixture_assets();
        let error = convert(
            &source,
            &ConvertOptions::new("general (ALT9).bat", FLOWSEAL_TAG),
            &mut assets,
        )
        .expect_err("the user lists are missing");
        let ConvertError::UnresolvedAssets { count, names, .. } = &error else {
            panic!("expected UnresolvedAssets, got {error:?}");
        };
        assert_eq!(*count, 3);
        for name in crate::zapret::test_support::USER_LIST_NAMES {
            assert!(names.contains(name), "{names} must mention {name}");
        }
        assert_eq!(error.to_public().code, ErrorCode::ZapretAssetMissing);
    }

    #[test]
    fn asset_refs_carry_the_digest_of_the_committed_bytes() {
        let converted = convert_fixture("general-alt9.bat").expect("convert ALT9");
        let list = converted
            .spec
            .hostlists
            .iter()
            .find(|asset| asset.name == "list-general.txt")
            .expect("list-general.txt");
        let bytes = std::fs::read(
            crate::zapret::test_support::fixture_root()
                .join("assets")
                .join("list-general.txt"),
        )
        .expect("fixture bytes");
        assert_eq!(list.sha256, crate::zapret::assets::digest(&bytes));
        assert_eq!(list.size, u64::try_from(bytes.len()).expect("size"));
    }

    // -----------------------------------------------------------------------------------------
    // Strictness
    // -----------------------------------------------------------------------------------------

    #[test]
    fn an_unknown_flag_names_the_file_line_and_flag() {
        let error = inline("--wf-tcp=443 --dpi-desync=fake --dpi-desync-frobnicate=1")
            .expect_err("unknown flag");
        let ConvertError::UnknownFlag { file, line, flag } = &error else {
            panic!("expected UnknownFlag, got {error:?}");
        };
        assert_eq!(file, "inline.bat");
        assert_eq!(line, &2, "the flag is on the second physical line");
        assert_eq!(flag, "--dpi-desync-frobnicate");
        assert_eq!(error.to_public().code, ErrorCode::ParseFailed);
        assert!(error.to_string().contains("inline.bat:2"));
    }

    #[test]
    fn unrepresentable_flags_are_preserved_except_converter_directives() {
        for (flags, flag) in [
            (
                "--wf-tcp=443 --dpi-desync=fake --dpi-desync-ttl=3",
                "--dpi-desync-ttl",
            ),
            (
                "--wf-tcp=443 --dpi-desync=fake --dpi-desync-autottl=1",
                "--dpi-desync-autottl",
            ),
            (
                "--wf-tcp=443 --dpi-desync=multisplit --dpi-desync-ipfrag-pos-tcp=32",
                "--dpi-desync-ipfrag-pos-tcp",
            ),
            (
                "--wf-tcp=443 --dpi-desync=fake --wssize-cutoff=n2",
                "--wssize-cutoff",
            ),
        ] {
            let converted = inline(flags).expect(flags);
            assert!(
                converted.spec.profiles[0].ops.iter().any(|op| matches!(
                    op,
                    Technique::Unknown { key, .. } if flag == format!("--{key}")
                )),
                "{flag}: {:?}",
                converted.spec.profiles[0].ops
            );
        }
        let error = inline("--wf-tcp=443 --dpi-desync=fake --skip")
            .expect_err("--skip is a converter directive, not an engine option");
        assert!(matches!(error, ConvertError::Unrepresentable { flag, .. } if flag == "--skip"));
    }

    /// The upstream rule, kept as a warning: a representable knob whose profile has no op that reads
    /// it is passed through unchanged and reported, rather than dropped silently or refused.
    ///
    /// Refusing was this converter being stricter than the engine it targets — `nfqws` parses the
    /// whole profile before anything asks which op reads which knob — and it cost eight vendored
    /// presets the container can run.
    #[test]
    fn a_knob_with_no_consuming_op_is_passed_through_with_a_warning() {
        let converted = inline(
            "--wf-tcp=443 --filter-tcp=443 --dpi-desync=multisplit --dpi-desync-fake-tls=stun2.bin",
        )
        .expect("the engine accepts a blob the mode does not read");
        assert!(
            converted.warnings.iter().any(|warning| {
                warning.code == ConvertWarningCode::UnconsumedKnob
                    && warning.message.contains("--dpi-desync-fake-tls")
                    && warning.message.contains("multisplit")
            }),
            "{:?}",
            converted.warnings
        );
        assert!(
            converted.spec.profiles[0].ops.iter().any(|op| matches!(
                op,
                Technique::Unknown { key, value }
                    if key == "dpi-desync-fake-tls" && value == "stun2.bin"
            )),
            "{:?}",
            converted.spec.profiles[0].ops
        );

        // The same knob on a profile that *does* read it stays a typed op and warns about nothing.
        let typed = inline(
            "--wf-tcp=443 --filter-tcp=443 --dpi-desync=fake --dpi-desync-fake-tls=stun2.bin",
        )
        .expect("fake consumes the blob");
        assert!(
            typed
                .warnings
                .iter()
                .all(|warning| warning.code != ConvertWarningCode::UnconsumedKnob),
            "{:?}",
            typed.warnings
        );
    }

    #[test]
    fn a_profile_mixing_filter_tcp_and_filter_udp_is_refused() {
        let error = inline("--wf-tcp=443 --filter-tcp=443 --filter-udp=443 --dpi-desync=fake")
            .expect_err("one proto per profile");
        assert!(matches!(error, ConvertError::ProfileShape { .. }));
        assert!(error.to_string().contains("--filter-tcp and --filter-udp"));
    }

    #[test]
    fn a_profile_with_no_desync_at_all_is_refused() {
        let error = inline("--wf-tcp=443 --filter-tcp=443").expect_err("empty profile");
        assert_eq!(
            error,
            ConvertError::EmptyProfile {
                file: "inline.bat".into(),
                profile: 1,
            }
        );
    }

    #[test]
    fn a_bat_without_a_winws_line_is_refused() {
        let mut assets = golden_assets();
        let error = convert(
            "@echo off\necho nothing here\n",
            &ConvertOptions::new("empty.bat", FLOWSEAL_TAG),
            &mut assets,
        )
        .expect_err("no winws");
        assert_eq!(
            error,
            ConvertError::NoCommandLine {
                file: "empty.bat".into()
            }
        );
    }

    #[test]
    fn bad_values_are_reported_with_the_flag_that_carried_them() {
        for (flags, flag) in [
            (
                "--wf-tcp=443 --dpi-desync=fake --dpi-desync-repeats=0",
                "--dpi-desync-repeats",
            ),
            (
                "--wf-tcp=443 --dpi-desync=fake --dpi-desync-repeats=99999",
                "--dpi-desync-repeats",
            ),
            (
                "--wf-tcp=443 --dpi-desync=fake --dpi-desync-any-protocol=2",
                "--dpi-desync-any-protocol",
            ),
            (
                "--wf-tcp=443 --dpi-desync=fake --dpi-desync-fooling=nonsense",
                "--dpi-desync-fooling",
            ),
            ("--wf-tcp=443 --dpi-desync=notamode", "--dpi-desync"),
            ("--wf-tcp=443 --dpi-desync=fake --ip-id=random", "--ip-id"),
            (
                "--wf-tcp=443 --dpi-desync=fake --dpi-desync-cutoff=zz",
                "--dpi-desync-cutoff",
            ),
            (
                "--wf-tcp=443 --dpi-desync=fake --dpi-desync-badseq-increment=-5",
                "--dpi-desync-badseq-increment",
            ),
            ("--wf-tcp=99999 --dpi-desync=fake", "--wf-tcp"),
            (
                "--wf-tcp=443 --dpi-desync=fake --dpi-desync-fake-tls=../../etc/passwd",
                "--dpi-desync-fake-tls",
            ),
        ] {
            let error = inline(flags).expect_err(flags);
            let ConvertError::BadValue { flag: found, .. } = &error else {
                panic!("expected BadValue for {flags}, got {error:?}");
            };
            assert_eq!(found, flag, "for {flags}");
        }
    }

    #[test]
    fn an_unterminated_quote_is_refused() {
        let mut assets = golden_assets();
        let error = convert(
            "@echo off\nstart /min \"winws.exe\" --wf-tcp=443 --hostlist=\"unclosed\n",
            &ConvertOptions::new("quote.bat", FLOWSEAL_TAG),
            &mut assets,
        )
        .expect_err("unterminated quote");
        assert!(matches!(error, ConvertError::UnterminatedQuote { .. }));
    }

    // -----------------------------------------------------------------------------------------
    // Batch syntax
    // -----------------------------------------------------------------------------------------

    /// A statement joined by `^`, quoted values, and the `^!` escape, all in one command line.
    #[test]
    fn continuations_quotes_and_escapes_are_tokenised_like_cmd_exe() {
        let source = concat!(
            "@echo off\r\n",
            "set \"BIN=%~dp0bin\\\"\r\n",
            "start \"zapret: %~n0\" /min \"%BIN%winws.exe\" --wf-tcp=443,8443 ^\r\n",
            "--filter-tcp=443 --hostlist=\"%LISTS%list-google.txt\" ^\r\n",
            "--dpi-desync=fake --dpi-desync-fake-tls=^! --dpi-desync-repeats=3\r\n",
        );
        let mut assets = golden_assets();
        let converted = convert(
            source,
            &ConvertOptions::new("general (X).bat", FLOWSEAL_TAG),
            &mut assets,
        )
        .expect("convert");

        assert_eq!(
            converted
                .spec
                .window
                .tcp
                .iter()
                .map(PortSpec::as_str)
                .collect::<Vec<_>>(),
            ["443", "8443"]
        );
        assert_eq!(converted.spec.profiles.len(), 1);
        assert_eq!(
            converted.spec.profiles[0].filter.hostlist[0].name,
            "list-google.txt"
        );
        assert_eq!(
            converted.spec.profiles[0].ops,
            [Technique::Fake {
                repeats: Some(3),
                fooling: Vec::new(),
                any_protocol: false,
                tls_mod: None,
                badseq_increment: None,
                fake: FakePayloads {
                    tls: vec![FakePayload::BuiltIn],
                    ..FakePayloads::default()
                },
            }]
        );
        // `%~n0` appears only in the discarded `start` prefix, so it is not an unknown variable.
        assert_eq!(converted.spec.name, "general X [flowseal]");
    }

    /// An unknown `%…%` in the flag region must not end up inside a hostlist path: it is refused at
    /// the flag that carried it, instead of being reduced to an asset name that can never resolve.
    #[test]
    fn an_unknown_variable_in_the_flag_region_cannot_reach_a_path() {
        let error =
            inline("--wf-tcp=443 --filter-tcp=443 --hostlist=%MYSTERY%list.txt --dpi-desync=fake")
                .expect_err("unknown variable");
        let ConvertError::BadValue { flag, detail, .. } = &error else {
            panic!("expected BadValue, got {error:?}");
        };
        assert_eq!(flag, "--hostlist");
        assert!(detail.contains("%MYSTERY%"), "{detail}");
        assert!(detail.contains("batch variable"), "{detail}");
    }

    /// A qualified path is reduced, but a path that walks *upward* is refused: reducing
    /// `../../etc/passwd` to `passwd` would turn a traversal attempt into a plausible asset name
    /// that later fails as merely "not available".
    #[test]
    fn a_path_that_escapes_the_asset_directory_is_refused() {
        for value in [
            "../../etc/passwd",
            "..\\..\\windows\\system32\\drivers\\etc\\hosts",
        ] {
            let error = inline(&format!(
                "--wf-tcp=443 --filter-tcp=443 --hostlist={value} --dpi-desync=fake"
            ))
            .expect_err("traversal");
            let ConvertError::BadValue { flag, detail, .. } = &error else {
                panic!("expected BadValue for {value}, got {error:?}");
            };
            assert_eq!(flag, "--hostlist");
            assert!(detail.contains("escapes the asset directory"), "{detail}");
        }
    }

    #[test]
    fn a_path_qualified_asset_value_is_reduced_to_its_file_name() {
        let converted = inline(
            "--wf-tcp=443 --filter-tcp=443 --hostlist=C:\\zapret\\lists\\list-general.txt --dpi-desync=fake",
        )
        .expect("convert");
        assert_eq!(
            converted.spec.profiles[0].filter.hostlist[0].name,
            "list-general.txt"
        );
    }

    #[test]
    fn legacy_desync_aliases_are_canonicalised() {
        let converted =
            inline("--wf-tcp=443 --filter-tcp=443 --dpi-desync=split2 --dpi-desync-split-pos=1")
                .expect("convert");
        assert_eq!(
            converted.spec.profiles[0].ops,
            [Technique::Multisplit {
                split_pos: vec!["1".into()],
                seqovl: None,
                seqovl_pattern: None,
                any_protocol: false,
            }],
            "`split2` is nfqws' legacy spelling of multisplit"
        );
    }

    /// `nfqws` assigns the three desync slots on every `--dpi-desync` (`nfq/nfqws.c:2602-2615`), so
    /// a second flag replaces the first rather than extending it. Appending produced
    /// `multidisorder,multisplit`, which the engine refuses with `invalid desync combo` — one
    /// catalog row, and it was the only profile in the corpus that spells the flag twice.
    #[test]
    fn the_last_dpi_desync_in_a_profile_wins() {
        let converted = inline(
            "--wf-tcp=443 --filter-tcp=443 --dpi-desync=multidisorder --dpi-desync=multisplit",
        )
        .expect("convert");
        assert_eq!(
            converted.spec.profiles[0].ops,
            [Technique::Multisplit {
                split_pos: Vec::new(),
                seqovl: None,
                seqovl_pattern: None,
                any_protocol: false,
            }],
            "the engine keeps the last assignment, so the IR must too"
        );
    }

    /// `none` looks like "switch desync off", but `desync_mode_from_string` (`nfq/desync.c:187-225`)
    /// has no arm for it and returns `DESYNC_INVALID`, which `nfqws` turns into
    /// `invalid dpi-desync mode` + `exit_clean(1)`. A source that spells it cannot start, so skipping
    /// it — which is what this converter used to do — shipped the *earlier* mode instead: a desync
    /// the source had switched off.
    #[test]
    fn a_none_desync_mode_is_refused_because_the_engine_rejects_it() {
        let error = inline("--wf-tcp=443 --filter-tcp=443 --dpi-desync=fake --dpi-desync=none")
            .expect_err("`none` is not a mode");
        let ConvertError::BadValue { flag, detail, .. } = &error else {
            panic!("expected a bad value, got {error:?}");
        };
        assert_eq!(flag, "--dpi-desync");
        assert!(
            detail.contains("desync_mode_from_string"),
            "the diagnostic has to cite the reason: {detail}"
        );
    }

    /// `--ip-id` or `--wssize` alone is a valid profile, because both become their own op.
    #[test]
    fn a_profile_of_pseudo_ops_only_is_valid() {
        let converted =
            inline("--wf-tcp=443 --filter-tcp=443 --ip-id=seq --wssize=1:6").expect("convert");
        assert_eq!(
            converted.spec.profiles[0].ops,
            [
                Technique::WsSize {
                    size: 1,
                    shift: Some(6)
                },
                Technique::IpId {
                    mode: IpIdMode::Seq
                },
            ]
        );
    }

    #[test]
    fn a_filter_wildcard_means_every_port_of_that_transport() {
        let converted = inline("--wf-tcp=443 --filter-tcp=* --dpi-desync=fake").expect("convert");
        assert!(converted.spec.profiles[0].filter.ports.is_empty());
        assert_eq!(converted.spec.profiles[0].filter.proto, Proto::Tcp);

        let error = inline("--wf-tcp=* --dpi-desync=fake").expect_err("window wildcard");
        assert!(matches!(error, ConvertError::Unrepresentable { .. }));
    }

    // -----------------------------------------------------------------------------------------
    // Game filter
    // -----------------------------------------------------------------------------------------

    #[test]
    fn the_disabled_game_filter_is_reported_per_inert_profile() {
        let converted = convert_fixture("general-alt9.bat").expect("convert ALT9");
        let codes: Vec<&str> = converted
            .warnings
            .iter()
            .map(|warning| warning.code.as_str())
            .collect();
        assert_eq!(codes, ["game_filter_disabled", "game_filter_disabled"]);
        assert!(
            converted.warnings.iter().all(|warning| warning.line > 0),
            "every warning points at a line"
        );
        // Profiles 1..7 match real traffic and must not be flagged.
        assert_eq!(converted.spec.profiles[7].name, "p8-tcp-12");
        assert_eq!(converted.spec.profiles[8].name, "p9-udp-12");
    }

    #[test]
    fn enabling_the_game_filter_replaces_the_placeholder_ports() {
        let source = crate::zapret::test_support::bat_source("general-alt9.bat");
        let mut assets = golden_assets();
        let mut options = ConvertOptions::new("general (ALT9).bat", FLOWSEAL_TAG);
        options.game_filter = GameFilter::enabled_both();
        let converted = convert(&source, &options, &mut assets).expect("convert");

        assert!(
            converted.warnings.is_empty(),
            "nothing is inert once the filter is on"
        );
        assert_eq!(converted.spec.profiles[7].name, "p8-tcp-1024-65535");
        assert_eq!(converted.spec.profiles[8].name, "p9-udp-1024-65535");
        assert_eq!(
            converted.spec.profiles[7]
                .filter
                .ports
                .iter()
                .map(PortSpec::as_str)
                .collect::<Vec<_>>(),
            [GAME_FILTER_DEFAULT_PORTS]
        );
        assert!(
            converted
                .spec
                .window
                .tcp
                .iter()
                .any(|port| port.as_str() == GAME_FILTER_DEFAULT_PORTS)
        );
    }

    #[test]
    fn the_game_filter_helpers_match_service_bat() {
        assert_eq!(GameFilter::disabled().tcp(), GAME_FILTER_DISABLED_PORTS);
        assert!(GameFilter::disabled().tcp_is_disabled());
        assert!(GameFilter::disabled().udp_is_disabled());

        let tcp_only = GameFilter::enabled_tcp();
        assert_eq!(tcp_only.tcp(), GAME_FILTER_DEFAULT_PORTS);
        assert_eq!(tcp_only.udp(), GAME_FILTER_DISABLED_PORTS);
        assert!(!tcp_only.tcp_is_disabled() && tcp_only.udp_is_disabled());

        let udp_only = GameFilter::enabled_udp();
        assert!(udp_only.tcp_is_disabled() && !udp_only.udp_is_disabled());

        let custom = GameFilter::custom("1024-1934", "1936-65535");
        assert_eq!(custom.tcp(), "1024-1934");
        assert_eq!(custom.udp(), "1936-65535");
        assert_eq!(GameFilter::default(), GameFilter::disabled());
    }

    // -----------------------------------------------------------------------------------------
    // Naming
    // -----------------------------------------------------------------------------------------

    #[test]
    fn the_strategy_slug_is_stable_and_shell_friendly() {
        assert_eq!(slug("general (ALT11).bat"), "general-alt11");
        assert_eq!(slug("general.bat"), "general");
        assert_eq!(
            slug("general (FAKE TLS AUTO ALT2).bat"),
            "general-fake-tls-auto-alt2"
        );
        assert_eq!(slug("...bat"), "strategy");
        assert_eq!(slug("general (ALT11).BAT"), "general-alt11-bat");
    }

    #[test]
    fn a_generated_name_is_bounded_and_never_split_mid_codepoint() {
        let mut name = "p1-tcp-".to_owned() + &"1_".repeat(200);
        truncate_chars(&mut name, MAX_PROFILE_NAME_BYTES);
        assert!(name.len() <= MAX_PROFILE_NAME_BYTES);

        let mut unicode = "я".repeat(100);
        truncate_chars(&mut unicode, 5);
        assert_eq!(unicode.chars().count(), 2);
    }

    #[test]
    fn the_generated_name_can_be_overridden() {
        let mut assets = golden_assets();
        let mut options = ConvertOptions::new("general (ALT9).bat", FLOWSEAL_TAG);
        options.name = Some("my strategy".into());
        options.description = Some("hand-tuned".into());
        let id = ZapretStrategyId::new();
        options.id = Some(id);
        let converted = convert(
            &crate::zapret::test_support::bat_source("general-alt9.bat"),
            &options,
            &mut assets,
        )
        .expect("convert");
        assert_eq!(converted.spec.name, "my strategy");
        assert_eq!(converted.spec.description.as_deref(), Some("hand-tuned"));
        assert_eq!(converted.spec.id, id);
    }

    /// A `Payload` asset ref built from the committed fixture bytes, so the assertion is anchored to
    /// real data rather than to a hand-written digest.
    fn payload_asset(name: &str, size: u64) -> AssetRef {
        let bytes = std::fs::read(
            crate::zapret::test_support::fixture_root()
                .join("assets")
                .join(name),
        )
        .unwrap_or_else(|error| panic!("fixture {name}: {error}"));
        assert_eq!(u64::try_from(bytes.len()).expect("size"), size);
        AssetRef {
            sha256: crate::zapret::assets::digest(&bytes),
            name: name.to_owned(),
            size,
        }
    }
}
