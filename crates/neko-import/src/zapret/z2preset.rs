//! zapret2 preset (`winws2` text) → [`ZapretStrategySpec`] (handbook §10.1, `ADR-0081`).
//!
//! # What a preset is
//!
//! One flag per line, `#`-comments, blank lines ignored, `--new` separating profiles:
//!
//! ```text
//! --lua-init=@lua/zapret-lib.lua          # the boilerplate header, dropped
//! --ctrack-disable=0                      # a global
//! --blob=tls_google:@bin/tls_…google.bin  # a named blob -> content-addressed asset
//! --wf-tcp-out=80,443                     # the ONE capture window
//! --wf-raw-part=@windivert.filter/…       # dropped (no IR field)
//! --name=profile-a                        # a profile begins
//! --filter-tcp=443
//! --hostlist=lists/list-test.txt
//! --out-range=-d8
//! --lua-desync=hostfakesplit:host=ozon.ru:tcp_ts=-1000:tcp_md5:repeats=4
//! --new                                   # …and the next one
//! ```
//!
//! # Two entry points, and why there are two
//!
//! [`scan`] answers «what would this preset need?» without resolving anything: the Lua names it calls,
//! the asset file names it references, whether it asks for a direction the IR cannot express. It is
//! what the pack builder's gates read (G2/G3/G4/G6), and it has to exist separately because a gate must
//! be able to *refuse* a strategy whose assets are missing — which is precisely the case where [`parse`]
//! cannot produce a spec at all. Resolving first and gating afterwards would make G6 unreachable for
//! the files it exists to report.
//!
//! [`parse`] is the strict one: every referenced asset must resolve, or it is an error. Nothing is
//! dropped silently; the two things the handbook says to drop (`--lua-init`, `--wf-raw-part`) are
//! returned in [`ParsedPreset::dropped`] so the caller can show them.
//!
//! # The asset gate counts *reachable* blobs, not declared ones
//!
//! A preset declares ~59 `--blob=` lines and references ~8. [`scan`] therefore reports only the files
//! a `--lua-desync` argument actually references, and it knows two categories of name that are **not**
//! files — both measured, neither guessed:
//!
//! * [`neko_domain::zapret::ENGINE_PROVIDED_BLOBS`] — the three names `nfqws2` loads itself at start-up
//!   (`zapret2/nfq2/nfqws.c`, `ApplyDefaultBlobs` → `load_const_blob_to_collection`). Declaring one is
//!   an error the engine reports as `duplicate blob name`, which is why no preset declares them; the
//!   importer synthesises a [`Nfqws2BlobSource::Engine`] declaration instead, so that V5's reference
//!   check can see the name without the compiler emitting anything for it.
//! * [`LUA_DEFINED_BLOBS`] — globals created by `lua/custom_funcs.lua`, part of the mandatory
//!   `--lua-init` block of every `ZapretGUI` preset
//!   (`zapretgui-main/src/profile/preset_blob_declarations.py:46`, `LUA_DEFINED_BLOB_NAMES`). These are
//!   **refused**, not skipped: the module is not in the image's pinned `lua/`, so a strategy that
//!   refers to one would start an engine whose Lua has no such global.
//!
//! Treating either as a file would reject every preset in the corpus for a reason that is not a missing
//! file, which is the failure `ADR-0081` records.

use crate::zapret::assets::AssetResolver;
use neko_domain::{
    AssetKind, ErrorCode, FilterSet, IR_SCHEMA_VERSION, Nfqws2Blob, Nfqws2BlobSource, Nfqws2Call,
    Nfqws2Global, Nfqws2GlobalKey, Nfqws2Profile, Nfqws2Program, Nfqws2Step, PortSpec, Proto,
    PublicError, StrategyProvenance, WindowSpec, ZapretStrategyId, ZapretStrategySpec,
};
use std::collections::BTreeSet;
use thiserror::Error;

/// Blob names that `lua/custom_funcs.lua` creates as globals, which no preset declares.
///
/// `zapretgui-main/src/profile/preset_blob_declarations.py:46` names exactly these two and states that
/// the file is part of the mandatory `--lua-init` block of a `ZapretGUI` preset.
///
/// Unlike the engine's own three ([`neko_domain::zapret::ENGINE_PROVIDED_BLOBS`]), these are **not**
/// free: they are created by a Lua module the container does not carry. The image's `lua/` is the six
/// modules pinned in `upstream/zapret2.toml`, and `custom_funcs.lua` is not one of them (it lives only
/// in the `ZapretGUI` installer). A strategy that refers to one of these names would start an engine
/// whose Lua has no such global, so [`PresetRequirements::lua_defined_blobs`] records the reference and
/// the pack builder refuses the strategy rather than shipping an argv that cannot run.
pub const LUA_DEFINED_BLOBS: &[&str] = &["fake_unknown_256", "fake_zero64"];

/// `true` when `name` is created by the mandatory Lua header rather than supplied as a file.
#[must_use]
pub fn is_lua_defined_blob(name: &str) -> bool {
    LUA_DEFINED_BLOBS.contains(&name)
}

/// The flags a preset may contain (handbook §10.1).
///
/// A closed list, because an unknown flag is either a typo or a flag from a newer upstream, and both
/// are a refusal here rather than a strategy that quietly does less than its source.
const KNOWN_FLAGS: &[&str] = &[
    "lua-init",
    "lua-desync",
    "payload",
    "name",
    "new",
    "blob",
    "filter-tcp",
    "filter-udp",
    "filter-l3",
    "filter-l7",
    "out-range",
    "in-range",
    "ipset",
    "ipset-exclude",
    "hostlist",
    "hostlist-exclude",
    "hostlist-domains",
    "hostlist-exclude-domains",
    "ctrack-disable",
    "ipcache-lifetime",
    "ipcache-hostname",
    "wf-tcp-out",
    "wf-udp-out",
    "wf-tcp-in",
    "wf-udp-in",
    "wf-raw-part",
];

// ---------------------------------------------------------------------------------------------
// Naming (`ADR-0081`)
// ---------------------------------------------------------------------------------------------

/// The identity of a vendored preset: where it came from and what the upstream called it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetSource {
    /// The vendor token the slug starts with (`"flowseal"`, `"zapretgui"`, `"netzapret"`).
    pub source: String,
    /// The engine label the slug carries between the source and the name (`"z1"`, `"z2"`).
    ///
    /// Present in the **slug** as a disambiguation between two upstream presets of one lineage that run
    /// on different engines. It is deliberately *not* a general-purpose field: the engine of a stored
    /// strategy is `zapret_strategies.engine_family` (handbook §8.1 rule 2, `ADR-0081`).
    pub engine: String,
    /// The upstream preset name, verbatim (`"general ALT"`).
    pub upstream_name: String,
    /// The upstream reference the preset was read from (`"zapretgui@<commit>"`, `"flowseal@1.10.3"`).
    pub upstream_ref: String,
    /// The licence of the upstream the preset came from.
    pub license: String,
    /// A display name the curator chose, instead of the one [`Self::display_name`] derives.
    ///
    /// Exists for one reason: seventeen upstream names are **shipped twice**, once per engine
    /// (`general ALT11` runs on `nfqws1` and on `nfqws2`), and a bare name cannot address one of them
    /// — `nekotui zapret test "general ALT11 [flowseal]"` refuses with `names 2 strategies`. Two rows
    /// of one name is correct by design (`ADR-0086` scopes the name to `(group, name, engine)`); what
    /// was missing is a way to *say* which one is meant.
    ///
    /// The suffix therefore belongs to the **data**, not to a rule: it is set per curated entry, and
    /// only where a twin exists. A rule would have to suffix every `nfqws2` row and would rename the
    /// one strategy whose name was asked for by hand (`general ALT13 mod+TIMER [bobr]`, which has no
    /// `nfqws1` twin).
    ///
    /// Deliberately **not** part of [`Self::slug`]: the slug is the pack's reconciliation key
    /// (`ADR-0081`), so a cosmetic rename must not orphan a row that a previous install wrote.
    pub display_override: Option<String>,
}

impl PresetSource {
    /// The pack identity: `<source>-<engine>-<slugified upstream name>` (`ADR-0081` decision 1).
    ///
    /// Lowercase ASCII, `-` for every run of anything else, no leading/trailing `-`. `ZapretGUI`'s own
    /// file names carry spaces, parentheses and Cyrillic, so the upstream name cannot be used verbatim.
    #[must_use]
    pub fn slug(&self) -> String {
        format!(
            "{}-{}-{}",
            slugify(&self.source),
            slugify(&self.engine),
            slugify(&self.upstream_name)
        )
    }

    /// The name a user reads: the upstream name, then the source in brackets (`ADR-0085`).
    ///
    /// `general ALT11 [flowseal]` — not `flowseal-z2-general-alt11`. Two fields are deliberately
    /// absent. The **engine** is absent because it is a property of the strategy that the list already
    /// renders as its own column (`zapret_strategies.engine_family`, handbook §8.1 rule 2), so a name
    /// carrying `z2` says the same thing twice and would have to be rewritten on an engine upgrade.
    /// The **slug's** lowercasing and hyphenation are absent because the upstream name is what a user
    /// searches for, and `general ALT11` is what the upstream file calls it.
    ///
    /// The source stays, because it answers the one question a name cannot answer by itself — «who
    /// wrote this» — and two lineages ship strategies that differ only by source.
    ///
    /// A curator may override the whole string (`display_override`), and the reason is the one case
    /// the rule cannot serve: a name that exists twice, once per engine. The override is applied here
    /// and nowhere else, so `slug()` — the reconciliation key — never sees it.
    #[must_use]
    pub fn display_name(&self) -> String {
        if let Some(name) = &self.display_override {
            return name.clone();
        }
        format!("{} [{}]", self.upstream_name, slugify(&self.source))
    }

    /// The provenance a packed strategy carries.
    #[must_use]
    pub fn provenance(&self, pack_id: &str) -> StrategyProvenance {
        StrategyProvenance::Pack {
            pack_id: pack_id.to_owned(),
            slug: self.slug(),
            source: self.upstream_ref.clone(),
            license: self.license.clone(),
            superseded: false,
        }
    }
}

/// Slugify `value`: lowercase ASCII `[a-z0-9-]`, every other run collapsed to one `-`.
///
/// `non_ascii` characters are transliterated away rather than kept: a slug is an identifier that ends
/// up in a pack file, a database row and a user's clipboard, and the two presets whose names are
/// Cyrillic (`Ростелеком`) would otherwise have two spellings depending on who typed them.
#[must_use]
pub fn slugify(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut pending_separator = false;
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_separator && !out.is_empty() {
                out.push('-');
            }
            pending_separator = false;
            out.push(ch.to_ascii_lowercase());
        } else {
            pending_separator = true;
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// A refusal to read a preset, with the line that caused it.
///
/// The line number is part of the error rather than a detail because every one of these is a fact about
/// one line of somebody else's text file, and a message without the line sends the reader hunting.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{file}:{line}: {message}")]
pub struct PresetError {
    pub file: String,
    pub line: usize,
    pub message: String,
}

impl PresetError {
    fn new(file: &str, line: usize, message: impl Into<String>) -> Self {
        Self {
            file: file.to_owned(),
            line,
            message: message.into(),
        }
    }

    /// The wire error a caller reports.
    #[must_use]
    pub fn to_public(&self) -> PublicError {
        PublicError::new(
            ErrorCode::InvalidArgument,
            format!("zapret2 preset {} is not readable", self.file),
        )
        .detail(self.to_string())
    }
}

/// What a preset asks for, computed without resolving anything (G2/G3/G4/G6).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresetRequirements {
    /// Every `--lua-desync` function the preset calls, deduplicated and sorted.
    pub lua_functions: Vec<String>,
    /// The **reachable** blob files: declared names that a desync argument references, mapped to the
    /// `@bin/…` file the preset points at. Engine-provided names are not here (nothing to open), and
    /// Lua-defined names are not here either — they are in [`Self::lua_defined_blobs`] and the build
    /// refuses the strategy.
    pub blob_files: Vec<String>,
    /// Blob names a desync argument references that only `lua/custom_funcs.lua` defines, deduplicated
    /// and sorted. Non-empty means the preset cannot run in this image.
    pub lua_defined_blobs: Vec<String>,
    /// Blob names a desync argument references that the engine loads itself, deduplicated and sorted.
    /// They need no file and no `--blob=` line (they are recorded so a reader can see them).
    pub engine_blobs: Vec<String>,
    /// Every list file the preset references (`--hostlist`, `--ipset`, and their `-exclude` forms).
    pub list_files: Vec<String>,
    /// `true` when some `--in-range` is anything other than the literal `x` (G3).
    pub directed_in_range: Vec<String>,
    /// The `--wf-tcp-in`/`--wf-udp-in` lines, verbatim (G3).
    pub wf_in: Vec<String>,
    /// The port count of the TCP half of the capture window (G4).
    pub window_tcp_ports: usize,
    /// The port count of the UDP half of the capture window (G4).
    pub window_udp_ports: usize,
    /// `true` when no `--wf-tcp-out`/`--wf-udp-out` was declared at all (G4/V7).
    pub window_empty: bool,
    /// The flags the parser drops, with their line numbers, for the record.
    pub dropped: Vec<String>,
}

// ---------------------------------------------------------------------------------------------
// The scan (gates read this)
// ---------------------------------------------------------------------------------------------

/// What `text` would need: Lua names, reachable asset files, direction, window size.
///
/// # Errors
///
/// [`PresetError`] for a line that is not a known flag, a profile with no name, a `--blob` with no
/// `:`, a `--lua-desync` with no function name, or a filter flag with an empty value. A malformed
/// preset is not a strategy with fewer requirements — it is a preset whose requirements cannot be
/// computed, and the gates must not run on a guess.
pub fn scan(text: &str, file: &str) -> Result<PresetRequirements, PresetError> {
    let mut req = PresetRequirements::default();
    let mut declared: Vec<(String, String)> = Vec::new();
    let mut referenced: BTreeSet<String> = BTreeSet::new();
    let mut tcp_ports = 0usize;
    let mut udp_ports = 0usize;
    let mut window_declared = false;
    let mut profiles = 0usize;
    let mut in_profile = false;

    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((flag, value)) = split_flag(trimmed) else {
            return Err(PresetError::new(
                file,
                line,
                format!("{trimmed:?} is not a `--flag` or `--flag=value` line"),
            ));
        };
        if !KNOWN_FLAGS.contains(&flag) {
            return Err(PresetError::new(
                file,
                line,
                format!("`--{flag}` is not one of the flags a zapret2 preset may contain"),
            ));
        }
        // A profile is delimited by `--new`, not by `--name`.
        //
        // The two corpora this parser reads differ here, and the measured difference is why the rule
        // is «`--new` separates» rather than «`--name` begins»: ZapretGUI's presets name every profile
        // (often in Cyrillic, `--name=Исключения домены (RU сайты)`), while
        // our Flowseal z2 corpus's — the presets the pack is built from — name **none** of them
        // and rely on `--new` alone. Requiring a name would reject all 19 allowlisted strategies over
        // a field the engine does not need; the IR does need one, so [`parse`] synthesises a
        // positional name where the source has none. See `docs/working/…26-working.md` §1.6.
        if is_profile_flag(flag) {
            in_profile = true;
        }
        match flag {
            // The mandatory header. The compiler adds the modules the program actually uses, by index
            // (§9.2 rule 5), so a preset's own header is not data.
            "lua-init" => req.dropped.push(format!("line {line}: --lua-init={value}")),
            // A raw packet filter has no IR field; the handbook says to drop it and say so.
            "wf-raw-part" => req
                .dropped
                .push(format!("line {line}: --wf-raw-part={value}")),
            "blob" => {
                let Some((name, path)) = value.split_once(':') else {
                    return Err(PresetError::new(
                        file,
                        line,
                        format!("--blob={value} has no `name:source` separator"),
                    ));
                };
                if name.is_empty() {
                    return Err(PresetError::new(file, line, "--blob has an empty name"));
                }
                if let Some(hex) = path.strip_prefix("0x").or_else(|| path.strip_prefix("0X")) {
                    let _ = hex;
                } else {
                    declared.push((name.to_owned(), basename(path).to_owned()));
                }
            }
            "lua-desync" => {
                let function = value.split(':').next().unwrap_or("");
                if function.is_empty() {
                    return Err(PresetError::new(
                        file,
                        line,
                        "--lua-desync has no function name",
                    ));
                }
                req.lua_functions.push(function.to_owned());
                for key in BLOB_REFERENCE_ARG_KEYS {
                    for found in argument_values(value, key) {
                        referenced.insert(found);
                    }
                }
            }
            "in-range" => {
                if value != "x" {
                    req.directed_in_range.push(value.to_owned());
                }
            }
            "wf-tcp-in" | "wf-udp-in" => req.wf_in.push(format!("--{flag}={value}")),
            "wf-tcp-out" => {
                window_declared = true;
                tcp_ports += port_count(value, file, line)?;
            }
            "wf-udp-out" => {
                window_declared = true;
                udp_ports += port_count(value, file, line)?;
            }
            "name" => {
                if value.is_empty() {
                    return Err(PresetError::new(file, line, "--name is empty"));
                }
            }
            "new" => {
                // A `--new` with no profile open is a blank profile, or two separators in a row, and
                // both mean the file is not the shape its author thought it was.
                if !in_profile {
                    return Err(PresetError::new(
                        file,
                        line,
                        "--new with no profile open: two separators in a row, or a leading one",
                    ));
                }
                in_profile = false;
                profiles += 1;
            }
            "hostlist" | "ipset" | "ipset-exclude" | "hostlist-exclude" => {
                if value.is_empty() {
                    return Err(PresetError::new(file, line, format!("--{flag} is empty")));
                }
                for part in value.split(',') {
                    let name = basename(part);
                    if name.is_empty() {
                        return Err(PresetError::new(
                            file,
                            line,
                            format!("--{flag}={value} has an empty file name"),
                        ));
                    }
                    req.list_files.push(name.to_owned());
                }
            }
            _ => {}
        }
    }

    if in_profile {
        profiles += 1;
    }
    if profiles == 0 {
        return Err(PresetError::new(
            file,
            0,
            "the preset declares no profile: no filter, step or profile flag at all",
        ));
    }

    // Reachability: only a name a desync argument references needs bytes on disk.
    let mut blob_files: Vec<String> = Vec::new();
    let mut engine_blobs: Vec<String> = Vec::new();
    let mut lua_defined_blobs: Vec<String> = Vec::new();
    for name in &referenced {
        if neko_domain::zapret::is_engine_provided_blob(name) {
            engine_blobs.push(name.clone());
            continue;
        }
        if is_lua_defined_blob(name) {
            lua_defined_blobs.push(name.clone());
            continue;
        }
        if let Some((_, path)) = declared.iter().find(|(declared, _)| declared == name)
            && !blob_files.contains(path)
        {
            blob_files.push(path.clone());
        }
    }
    blob_files.sort();
    req.blob_files = blob_files;
    req.engine_blobs = engine_blobs;
    req.lua_defined_blobs = lua_defined_blobs;
    req.lua_functions.sort();
    req.lua_functions.dedup();
    req.list_files = dedup_sorted(std::mem::take(&mut req.list_files));
    req.window_tcp_ports = tcp_ports;
    req.window_udp_ports = udp_ports;
    req.window_empty = !window_declared;
    Ok(req)
}

// ---------------------------------------------------------------------------------------------
// The parse (resolves assets)
// ---------------------------------------------------------------------------------------------

/// A parsed preset: the spec, plus what the converter dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPreset {
    pub spec: ZapretStrategySpec,
    /// The `--lua-init` and `--wf-raw-part` lines the parse dropped, with their line numbers.
    pub dropped: Vec<String>,
}

/// Convert `text` into an [`Nfqws2`](neko_domain::EngineFamily::Nfqws2) strategy.
///
/// `source` decides the name and the slug (`ADR-0081` as amended by `ADR-0085`), `provenance` is
/// stamped on the spec, and every referenced asset is resolved through `assets`. The spec's own `name`
/// is the **display name** — `<upstream name> [<source>]`, e.g. `general ALT11 [flowseal]` — while the
/// **slug** stays the pack identity `<source>-<engine>-<slugified upstream name>`. The two are
/// deliberately different strings: the slug is what `pack install` reconciles against and must not
/// move, and the name is what a user reads and must not carry the engine twice.
///
/// # Errors
///
/// [`PresetError`] for anything [`scan`] refuses, and for an asset that does not resolve — with the
/// file name and the line that referenced it. The asset error is a `PresetError` rather than a bare
/// `PublicError` because the line is what makes it actionable.
pub fn parse(
    text: &str,
    file: &str,
    source: &PresetSource,
    provenance: StrategyProvenance,
    assets: &mut dyn AssetResolver,
) -> Result<ParsedPreset, PresetError> {
    parse_with_lua(text, file, source, provenance, assets, None)
}

/// [`parse`], with a **strategy-owned Lua module** attached to the program.
///
/// A preset whose `--lua-desync` names a function the pinned Lua does not define cannot be expressed
/// without this: the compiler resolves every name against the pinned index and refuses an unknown one
/// with `ZapretLuaUnknownFunction`, which is the right answer for a typo and the wrong one for a
/// module the strategy ships. The module arrives here already resolved (name, bytes, exported
/// functions) because the pack builder is what read the file and knows what it defines.
///
/// # Errors
///
/// As [`parse`].
pub fn parse_with_lua(
    text: &str,
    file: &str,
    source: &PresetSource,
    provenance: StrategyProvenance,
    assets: &mut dyn AssetResolver,
    lua: Option<neko_domain::Nfqws2LuaModule>,
) -> Result<ParsedPreset, PresetError> {
    // The scan first: it validates the shape, so the loop below can assume well-formed lines.
    let requirements = scan(text, file)?;

    let mut globals: Vec<Nfqws2Global> = Vec::new();
    let mut blobs: Vec<Nfqws2Blob> = Vec::new();
    let mut window = WindowSpec::default();
    let mut profiles: Vec<Nfqws2Profile> = Vec::new();
    let mut current: Option<Nfqws2Profile> = None;

    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((flag, value)) = split_flag(trimmed) else {
            continue; // `scan` already refused this shape.
        };
        // Open the profile on its first flag of any kind. A named profile gets its upstream name a few
        // lines later, through the `"name"` arm below; an unnamed one keeps this positional one, which
        // is what the engine's `--name=` then carries (handbook §9.2 order).
        if is_profile_flag(flag) && current.is_none() {
            current = Some(Nfqws2Profile {
                name: format!("p{}", profiles.len() + 1),
                filter: FilterSet {
                    proto: Proto::Any,
                    ports: Vec::new(),
                    l3: None,
                    l7: Vec::new(),
                    hostlist: Vec::new(),
                    hostlist_exclude: Vec::new(),
                    hostlist_domains: Vec::new(),
                    hostlist_exclude_domains: Vec::new(),
                    ipset: Vec::new(),
                    ipset_exclude: Vec::new(),
                },
                steps: Vec::new(),
            });
        }
        match flag {
            "new" => {
                if let Some(profile) = current.take() {
                    profiles.push(profile);
                }
            }
            "name" => {
                let profile = current_profile_mut(&mut current, file, line, flag)?;
                profile.name = String::from(value);
            }
            "ctrack-disable" | "ipcache-lifetime" | "ipcache-hostname" => {
                let key = match flag {
                    "ctrack-disable" => Nfqws2GlobalKey::CtrackDisable,
                    "ipcache-lifetime" => Nfqws2GlobalKey::IpcacheLifetime,
                    _ => Nfqws2GlobalKey::IpcacheHostname,
                };
                globals.push(Nfqws2Global {
                    key,
                    value: value.to_owned(),
                });
            }
            "blob" => {
                let (name, path) = value.split_once(':').unwrap_or((value, ""));
                let blob_source = if path.starts_with("0x") || path.starts_with("0X") {
                    Nfqws2BlobSource::Hex {
                        hex: path.to_owned(),
                    }
                } else {
                    let asset = assets
                        .resolve_asset(AssetKind::Payload, basename(path))
                        .map_err(|error| asset_error(file, line, basename(path), &error))?;
                    Nfqws2BlobSource::Asset { asset }
                };
                blobs.push(Nfqws2Blob {
                    name: name.to_owned(),
                    source: blob_source,
                });
            }
            "wf-tcp-out" => {
                window.tcp = ports(value, file, line)?;
            }
            "wf-udp-out" => {
                window.udp = ports(value, file, line)?;
            }
            "filter-tcp" | "filter-udp" => {
                let Some(profile) = current.as_mut() else {
                    return Err(PresetError::new(
                        file,
                        line,
                        format!("--{flag} appears outside any profile"),
                    ));
                };
                let wanted = if flag == "filter-tcp" {
                    Proto::Tcp
                } else {
                    Proto::Udp
                };
                if profile.filter.proto != Proto::Any && profile.filter.proto != wanted {
                    return Err(PresetError::new(
                        file,
                        line,
                        format!(
                            "profile {:?} has both a TCP and a UDP filter, and the engine's flags \
                             deny each other's transport",
                            profile.name
                        ),
                    ));
                }
                profile.filter.proto = wanted;
                profile.filter.ports = ports(value, file, line)?;
            }
            "filter-l3" => {
                let profile = current_profile_mut(&mut current, file, line, flag)?;
                profile.filter.l3 = Some(value.to_owned());
            }
            "filter-l7" => {
                let profile = current_profile_mut(&mut current, file, line, flag)?;
                profile.filter.l7 = split_csv(value);
            }
            "hostlist" | "ipset" | "ipset-exclude" | "hostlist-exclude" => {
                let kind = if flag.starts_with("hostlist") {
                    AssetKind::Hostlist
                } else {
                    AssetKind::Ipset
                };
                let mut resolved = Vec::new();
                for part in value.split(',') {
                    let name = basename(part);
                    resolved.push(
                        assets
                            .resolve_asset(kind, name)
                            .map_err(|error| asset_error(file, line, name, &error))?,
                    );
                }
                let profile = current_profile_mut(&mut current, file, line, flag)?;
                // **Accumulate, never assign.** `nfqws2 --help` says «multiple hostlists allowed» and
                // «multiple ipsets allowed» for these four, and a profile matches when ANY of them
                // matches — so a second `--hostlist` adds a second way to match, it does not replace
                // the first. Assigning kept only the last one, which is how the vendored ALT11 lost 10
                // of the 11 hostlists of its p6 profile (Discord, Facebook, Instagram, Twitter, Roblox,
                // itch, soundcloud, rutracker, rutor, other — all shipped, none reachable).
                match flag {
                    "hostlist" => profile.filter.hostlist.extend(resolved),
                    "hostlist-exclude" => profile.filter.hostlist_exclude.extend(resolved),
                    "ipset" => profile.filter.ipset.extend(resolved),
                    _ => profile.filter.ipset_exclude.extend(resolved),
                }
            }
            "hostlist-domains" => {
                let profile = current_profile_mut(&mut current, file, line, flag)?;
                profile.filter.hostlist_domains = split_csv(value);
            }
            "hostlist-exclude-domains" => {
                let profile = current_profile_mut(&mut current, file, line, flag)?;
                profile.filter.hostlist_exclude_domains = split_csv(value);
            }
            "payload" => {
                let profile = current_profile_mut(&mut current, file, line, flag)?;
                profile.steps.push(Nfqws2Step::Payload {
                    types: split_csv(value),
                });
            }
            "out-range" => {
                let profile = current_profile_mut(&mut current, file, line, flag)?;
                profile.steps.push(Nfqws2Step::OutRange {
                    range: value.to_owned(),
                });
            }
            "in-range" => {
                let profile = current_profile_mut(&mut current, file, line, flag)?;
                profile.steps.push(Nfqws2Step::InRange {
                    range: value.to_owned(),
                });
            }
            "lua-desync" => {
                let call = parse_call(value, file, line)?;
                let profile = current_profile_mut(&mut current, file, line, flag)?;
                profile.steps.push(Nfqws2Step::Desync { call });
            }
            // `--lua-init` and `--wf-raw-part`, and nothing else: the two flags the handbook says to
            // drop, plus the arms that carry no IR field.
            _ => {}
        }
    }
    if let Some(profile) = current.take() {
        profiles.push(profile);
    }

    // Declare the blobs the engine already holds, so that V5 can resolve every `--lua-desync`
    // reference against `program.blobs`. Nothing is emitted for them (`compile_nfqws2` skips the
    // variant): the declaration is the IR's way of saying «this name exists», not an instruction that
    // assembles a `--blob=` line. Doing it here rather than in `validate` keeps the rule checkable
    // from the spec alone.
    for name in &requirements.engine_blobs {
        if !blobs.iter().any(|blob| &blob.name == name) {
            blobs.push(Nfqws2Blob {
                name: name.clone(),
                source: Nfqws2BlobSource::Engine,
            });
        }
    }

    // The direction half of the window, derived from the same scan the gates read: a `--in-range`
    // that is not the literal `x` is the author asking for inbound packets, and nfqws only sees the
    // packets the capture rule hands it. Deriving it here rather than in the compiler keeps one
    // writer of the fact — the parser is the only code that reads the flag.
    window.inbound = !requirements.directed_in_range.is_empty();

    let mut spec = ZapretStrategySpec {
        id: ZapretStrategyId::new(),
        name: source.display_name(),
        description: Some(format!(
            "{} ({}), converted from the zapret2 preset {:?}",
            source.upstream_name, source.upstream_ref, file
        )),
        window,
        profiles: Vec::new(),
        hostlists: Vec::new(),
        payloads: Vec::new(),
        provenance,
        engine_compat: Vec::new(),
        engine: neko_domain::EngineFamily::Nfqws2,
        nfqws2: Some(Nfqws2Program {
            lua: lua.into_iter().collect(),
            globals,
            blobs,
            profiles,
        }),
        ir_schema_version: IR_SCHEMA_VERSION,
    };
    // The top-level asset lists are the union of what the profiles reference, so a caller can see the
    // whole requirement of a strategy without walking its program (the z1 importer does the same).
    spec.hostlists = collect_assets(&spec, |filter| {
        filter
            .hostlist
            .iter()
            .chain(filter.ipset.iter())
            .cloned()
            .collect()
    });
    spec.payloads = Vec::new();
    spec.validate().map_err(|invalid| {
        PresetError::new(
            file,
            0,
            format!(
                "the converted strategy violates {}: {invalid}",
                invalid.rule.id()
            ),
        )
    })?;
    Ok(ParsedPreset {
        spec,
        dropped: requirements.dropped,
    })
}

// ---------------------------------------------------------------------------------------------
// Internals
// ---------------------------------------------------------------------------------------------

/// Argument keys whose value names a blob (handbook §6.1 V5).
const BLOB_REFERENCE_ARG_KEYS: &[&str] = &["blob", "pattern", "seqovl_pattern"];

/// `true` when `flag` can only appear inside a profile.
///
/// The complement is the preamble: `--lua-init`, `--blob`, `--ctrack-disable`, `--ipcache-*` and the
/// four `--wf-*` capture flags. The split is exact rather than heuristic — every flag in the allowlist
/// belongs to one side or the other, and `scan` refuses anything outside it.
fn is_profile_flag(flag: &str) -> bool {
    matches!(
        flag,
        "name"
            | "filter-tcp"
            | "filter-udp"
            | "filter-l3"
            | "filter-l7"
            | "hostlist"
            | "hostlist-exclude"
            | "hostlist-domains"
            | "hostlist-exclude-domains"
            | "ipset"
            | "ipset-exclude"
            | "payload"
            | "out-range"
            | "in-range"
            | "lua-desync"
    )
}

/// Split `--flag=value` into its halves; `--flag` alone yields an empty value.
fn split_flag(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("--")?;
    Some(rest.split_once('=').unwrap_or((rest, "")))
}

/// The last path component, which is the only part of an asset path the store may use.
fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The value of every `key=` occurrence inside a `--lua-desync` body.
///
/// The body is `func[:k[=v]]…`, so the separator is `:` and a key at the start of an argument. The
/// `fallback=` key is deliberately included: it names a blob the same way `blob=` does.
fn argument_values(body: &str, key: &str) -> Vec<String> {
    let mut out = Vec::new();
    for argument in body.split(':').skip(1) {
        if let Some((found_key, value)) = argument.split_once('=')
            && found_key == key
            && !value.is_empty()
        {
            out.push(value.to_owned());
        }
        // `fallback` is a blob reference under a different name (see `fakes/public.py`
        // `BLOB_REFERENCE_ARG_NAMES`).
        if key == "blob"
            && let Some((found_key, value)) = argument.split_once('=')
            && found_key == "fallback"
            && !value.is_empty()
        {
            out.push(value.to_owned());
        }
    }
    out
}

/// Parse a `func[:k[=v]]…` body.
///
/// A bare `k` (no `=`) is an argument with no value — `tcp_md5` in
/// `hostfakesplit:host=ozon.ru:tcp_md5:repeats=4`. That distinction is kept, because the IR records
/// exactly what the source said and the compiler re-emits it (`Nfqws2Arg::value == None`).
fn parse_call(body: &str, file: &str, line: usize) -> Result<Nfqws2Call, PresetError> {
    let mut parts = body.split(':');
    let func = parts.next().unwrap_or("").to_owned();
    let mut args = Vec::new();
    for argument in parts {
        if argument.is_empty() {
            return Err(PresetError::new(
                file,
                line,
                format!("--lua-desync={body} has an empty `:` argument"),
            ));
        }
        match argument.split_once('=') {
            Some((key, value)) => {
                if key.is_empty() {
                    return Err(PresetError::new(
                        file,
                        line,
                        format!("--lua-desync={body} has an argument without a key"),
                    ));
                }
                args.push(neko_domain::Nfqws2Arg {
                    key: key.to_owned(),
                    value: Some(value.to_owned()),
                });
            }
            None => args.push(neko_domain::Nfqws2Arg {
                key: argument.to_owned(),
                value: None,
            }),
        }
    }
    Ok(Nfqws2Call { func, args })
}

/// Borrow the profile a flag belongs to, or refuse.
fn current_profile_mut<'a>(
    current: &'a mut Option<Nfqws2Profile>,
    file: &str,
    line: usize,
    flag: &str,
) -> Result<&'a mut Nfqws2Profile, PresetError> {
    current.as_mut().ok_or_else(|| {
        PresetError::new(file, line, format!("--{flag} appears outside any profile"))
    })
}

/// Parse a comma-separated port list into [`PortSpec`]s.
fn ports(value: &str, file: &str, line: usize) -> Result<Vec<PortSpec>, PresetError> {
    value
        .split(',')
        .filter(|part| !part.is_empty())
        .map(|part| {
            PortSpec::new(part).map_err(|_| {
                PresetError::new(
                    file,
                    line,
                    format!("{part:?} is not a port or a port range"),
                )
            })
        })
        .collect()
}

/// The number of ports a half of the capture window covers, for gate G4.
fn port_count(value: &str, file: &str, line: usize) -> Result<usize, PresetError> {
    let mut total = 0usize;
    for spec in ports(value, file, line)? {
        total += match spec.as_str().split_once('-') {
            Some((from, to)) => {
                let from: usize = from.parse().unwrap_or(0);
                let to: usize = to.parse().unwrap_or(0);
                to.saturating_sub(from) + 1
            }
            None => 1,
        };
    }
    Ok(total)
}

fn split_csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .filter(|part| !part.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn dedup_sorted(items: Vec<String>) -> Vec<String> {
    let mut set: BTreeSet<String> = items.into_iter().collect();
    std::mem::take(&mut set).into_iter().collect()
}

/// Turn an asset-resolution failure into a located [`PresetError`].
fn asset_error(file: &str, line: usize, name: &str, error: &PublicError) -> PresetError {
    PresetError::new(
        file,
        line,
        format!(
            "asset {name:?} could not be resolved ({:?}){}",
            error.code,
            error
                .detail
                .as_deref()
                .map(|detail| format!(": {detail}"))
                .unwrap_or_default()
        ),
    )
}

/// Collect the union of every profile's assets, deduplicated, in first-seen order.
fn collect_assets(
    spec: &ZapretStrategySpec,
    select: impl Fn(&FilterSet) -> Vec<neko_domain::AssetRef>,
) -> Vec<neko_domain::AssetRef> {
    let Some(program) = &spec.nfqws2 else {
        return Vec::new();
    };
    let mut seen: Vec<neko_domain::AssetRef> = Vec::new();
    for profile in &program.profiles {
        for asset in select(&profile.filter) {
            if !seen.contains(&asset) {
                seen.push(asset.clone());
            }
        }
    }
    seen
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests;
