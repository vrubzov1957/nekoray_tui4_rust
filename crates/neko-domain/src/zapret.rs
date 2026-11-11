//! Neutral, engine-agnostic IR for zapret-style DPI-bypass strategies.
//!
//! This module is the single source of truth for a strategy: `neko-import` produces it from a
//! `.bat` file or a `zapret://` link, `neko-store` persists it, and `neko-runtime` compiles it into
//! `winws`/`nfqws` argv or `zapretd` TOML. No other crate may define an alternative strategy model.
//!
//! # Relationship to the handbook
//!
//! The field set is the one fixed by `zaprs-implementation-foundation-handbook-v1.md` §6.3. While
//! grounding that contract against the two golden sources required by §1 п.10 — the Flowseal
//! `general*.bat` corpus pinned at release `1.10.3` (22 strategies, 33 distinct `--flags`) and the
//! published `zapret-for-mac` `strategies/*.toml` files at tag `v0.2.0` (22 files) — the §6.3 field
//! list turned out to be **incomplete**: knobs that the pinned corpus actually uses had nowhere to
//! go, which would have made the §26 golden-parity requirement unreachable. Every extension below
//! is additive; no field from §6.3 was silently dropped, and the two places where a §6.3 type was
//! widened are marked.
//!
//! | Extension | Evidence in the pinned corpus |
//! |---|---|
//! | [`ZapretStrategySpec::window`] | every one of the 22 `.bat` files opens `winws.exe` with `--wf-tcp=`/`--wf-udp=`, and every reference TOML carries a `[window]` table; §6.3 has no home for it |
//! | [`FilterSet::l3`] | `--filter-l3=ipv4` in `general (ALT5).bat` |
//! | [`FilterSet::hostlist_exclude_domains`] | `--hostlist-exclude-domains` in `general (EXP).bat` |
//! | [`FakePayloads::unknown`] | `--dpi-desync-fake-unknown` in 15 of 22 `.bat` files (the reference TOML schema has no key for it and drops it) |
//! | [`FakePayloads`] scalar kinds widened to `Vec` | `general (ALT11).bat` passes `--dpi-desync-fake-tls` twice in one profile; the reference `batconv` collapses that to one value and says so in a generated comment, so a `Option`-shaped IR would silently lose data that the Windows argv backend must still emit |
//! | [`FakePayload`] | 2 of 22 `.bat` files spell a fake as literal bytes (`--dpi-desync-fake-tls=0x00000000`) or as winws' built-in template (`=^!`); a bare [`AssetRef`] covers only the `@file` spelling |
//! | [`Technique::Fake`] `fooling`/`tls_mod`/`badseq_increment` | `--dpi-desync-fooling`, `--dpi-desync-fake-tls-mod`, `--dpi-desync-badseq-increment` all attach to `op = "fake"` in the reference TOML |
//! | [`Technique::FakedSplit`] `pattern`/`split_pos`/`fooling`/`badseq_increment`/`any_protocol` | `--dpi-desync-fakedsplit-pattern=0x00` and friends in `general (ALT).bat`; the reference TOML puts all five on `op = "fakedsplit"` |
//! | [`Technique::FakedSplit::pattern`] as a [`FakePayload`], not a `String` | the same flag is spelled `0x00` in `general (ALT).bat` and `bin/tls_clienthello_5.bin` in `bystro292_1.bat`; the engine reads both through `load_file_or_exit`, so the IR has to say which one it holds |
//! | [`Technique::SynData`] `any_protocol` | `op = "syndata"` in the reference TOML always carries it |
//! | [`Technique::Multisplit`] `split_pos` as tokens | `--dpi-desync-split-pos` takes `1`, `2`, `midsld`, `sniext+1` — not a `u32` |
//! | [`Proto::Any`] | `proto = "any"` in one reference profile |
//!
//! `cutoff` stays an opaque string and `host_mod` stays a raw knob value, exactly as §6.3 requires:
//! the IR does not invent semantics it cannot confirm by line-by-line reading of the source.

use crate::{GroupId, ServerSummary, ZapretStrategyId};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// IR schema version carried by every [`ZapretStrategySpec`].
///
/// A change that breaks deserialization of a previously persisted spec must increment this and add
/// an IR migration (handbook §6.5); additive optional fields do not.
pub const IR_SCHEMA_VERSION: u32 = 1;

// ---------------------------------------------------------------------------------------------
// Engine family (zapret2 foundation)
// ---------------------------------------------------------------------------------------------

/// Which engine family executes a strategy.
///
/// The engine is a property of the **strategy**, not of the machine (handbook §2.3 X2): an exit __TEXT__ running a strategy
/// whose `engine` is [`EngineFamily::Nfqws2`] starts `nfqws2`, and one running an [`EngineFamily::Nfqws1`]
/// strategy starts `nfqws`. There is no global engine switch.
///
/// The variant is additive in the JSON: a spec persisted before this field existed carries no
/// `engine` key and deserialises as [`EngineFamily::Nfqws1`], which is exactly what it was
/// (`IR_SCHEMA_VERSION` is deliberately unchanged, handbook §6.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineFamily {
    /// The original zapret engine: `nfqws` on Linux, `winws` on Windows.
    #[default]
    Nfqws1,
    /// The Lua-scripted zapret2 engine: `nfqws2`.
    Nfqws2,
}

impl EngineFamily {
    /// The engine's name as the diagnostics and the container's `engine` file spell it.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Nfqws1 => "nfqws",
            Self::Nfqws2 => "nfqws2",
        }
    }

    /// The badge the strategy list shows in the strategy column (`1`/`2`).
    #[must_use]
    pub const fn badge(self) -> char {
        match self {
            Self::Nfqws1 => '1',
            Self::Nfqws2 => '2',
        }
    }

    /// [`Self::display_name`] read back — the one place the two spellings are tied together.
    ///
    /// It exists because an exit carries its engine in a **container label**, which is a string, and
    /// the way back in has to be the exact inverse of the way out (`ADR-0086`): a container is
    /// matched on `(strategy, engine)`, so an engine that parsed to the wrong variant would answer a
    /// question about one engine with the other engine's container — which is the defect this pair
    /// exists to make unrepresentable. Anything else is `None` rather than a default: a label this
    /// build does not know is "unknown engine", not "the engine you had in mind".
    #[must_use]
    pub fn from_display_name(value: &str) -> Option<Self> {
        match value {
            "nfqws" => Some(Self::Nfqws1),
            "nfqws2" => Some(Self::Nfqws2),
            _ => None,
        }
    }

    /// The value stored in the `zapret_strategies.engine_family` column.
    #[must_use]
    pub const fn column_value(self) -> &'static str {
        match self {
            Self::Nfqws1 => "nfqws1",
            Self::Nfqws2 => "nfqws2",
        }
    }
}

// ---------------------------------------------------------------------------------------------
// zapret2 program (IR v2)
// ---------------------------------------------------------------------------------------------

/// A global flag accepted at the top of a `nfqws2` command line.
///
/// A closed enum rather than a free string, because the pack builder has to reject any global it
/// does not recognise (handbook §6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Nfqws2GlobalKey {
    /// `--ctrack-disable`.
    CtrackDisable,
    /// `--ipcache-lifetime`.
    IpcacheLifetime,
    /// `--ipcache-hostname`.
    IpcacheHostname,
}

/// One global flag and its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Global {
    pub key: Nfqws2GlobalKey,
    pub value: String,
}

/// Blob names `nfqws2` loads itself at start-up, so no `--blob=` may declare them.
///
/// Read out of the engine rather than recalled: `nfq2/nfqws.c` `ApplyDefaultBlobs` calls
/// `load_const_blob_to_collection` for exactly these three, named literally in the source
/// (`fake_tls_clienthello_default`, `fake_http_request_default`, and a 620-byte QUIC buffer).
///
/// The list lives in the domain, and not only in the importer that reads the presets, because it is a
/// fact about the **engine the IR targets** — the same kind of fact as [`EngineFamily`]. Two
/// consequences follow, and both are the reason for the move: `Nfqws2BlobSource::Engine` can only be
/// spelled for one of these names (checked by `validate`), and the compiler can emit nothing for them
/// without having to know where the IR came from.
///
/// Declaring one is an error the engine reports as `duplicate blob name`, which is why no upstream
/// preset declares them and why the importer has to synthesise the declaration ([`Nfqws2BlobSource::Engine`]
/// exists for precisely that).
pub const ENGINE_PROVIDED_BLOBS: [&str; 3] =
    ["fake_default_tls", "fake_default_http", "fake_default_quic"];

/// `true` when `name` is one of the blobs [`ENGINE_PROVIDED_BLOBS`] names.
#[must_use]
pub fn is_engine_provided_blob(name: &str) -> bool {
    ENGINE_PROVIDED_BLOBS.contains(&name)
}

/// Where a named `nfqws2` blob comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Nfqws2BlobSource {
    /// Content-addressed bytes, materialised under `AssetRef::name` next to the argv (decision Z7).
    Asset { asset: AssetRef },
    /// Literal bytes spelled `0x…` (up to 64 bytes).
    Hex { hex: String },
    /// Bytes the engine itself holds ([`ENGINE_PROVIDED_BLOBS`]); nothing is emitted for the name.
    ///
    /// A third variant rather than a missing declaration, because the IR's blob list is what
    /// `StrategyRule::BlobReference` checks every `--lua-desync` argument against: a preset such as
    /// `general SIMPLE FAKE` references `fake_default_http` and declares nothing, and an IR that
    /// simply omitted the name would be rejected by V5 for a reference upstream considers valid.
    ///
    /// It is also the honest spelling. «The engine has this already» is a different claim from «here
    /// are the bytes», and it is the claim the strategy actually makes: after the measurement that all
    /// 21 vendorable presets pass every gate, the alternative readings were a silent drop (a reference
    /// the compiler would then have to ignore anyway) or an exemption inside `validate` (a rule that
    /// cannot be read off the spec). This one is a rule the spec states.
    Engine,
}

/// A named blob declared once and referenced by name from `--lua-desync` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Blob {
    pub name: String,
    pub source: Nfqws2BlobSource,
}

/// One argument of a `--lua-desync` call: `key` or `key=value`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Arg {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// A single `--lua-desync=func[:k[=v]]…` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Call {
    pub func: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<Nfqws2Arg>,
}

/// One ordered token of a `nfqws2` profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Nfqws2Step {
    /// `--payload=a,b` — strings, not a closed enum, for forward compatibility.
    Payload { types: Vec<String> },
    /// `--out-range=` — an opaque token validated against the manual's grammar (V6).
    OutRange { range: String },
    /// `--in-range=` — an opaque token; only the literal `x` survives the MVP direction gate (G3).
    InRange { range: String },
    /// `--lua-desync=<call>`.
    Desync { call: Nfqws2Call },
}

/// One `--new`-separated profile of a `nfqws2` program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Profile {
    /// `--name=`.
    pub name: String,
    /// Reuses the z1 [`FilterSet`] unchanged.
    pub filter: FilterSet,
    /// Ordered steps; the order is the order the source wrote them in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Nfqws2Step>,
}

/// A Lua module a **strategy brings with it**, as opposed to one the pinned image ships.
///
/// The pinned modules are a closed set ([`crate::zapret::LuaModule`] in the runtime): the image
/// carries six files, the compiler emits `--lua-init` for the ones a program uses, and the function
/// index is generated from exactly those files. A strategy that needs a function of its own — a
/// stall detector, a bespoke splitter — has nowhere to put it in that model, and the engine's failure
/// mode is the silent one: `nfqws2` resolves `--lua-desync=<func>` at start and, for a name no loaded
/// module defines, starts anyway, holds the queue and desynchronises nothing.
///
/// So the module is **data**, in three parts that have to travel together:
///
/// * `name` — the file stem. The file is `<name>.lua` and the compiler emits
///   `--lua-init=@<asset dir>/<name>.lua` for it, which is the same directory the blobs are
///   materialised into (the container's working directory, `/zapret`).
/// * `asset` — the bytes, content-addressed like every other asset, so a pack carries them and a
///   fixture import writes them.
/// * `functions` — the global names the module defines, **extracted when the module was vendored**
///   rather than parsed at compile time. This is what lets the compiler keep its one guarantee: a
///   name in `--lua-desync` resolves to a module that will actually define it, or the strategy is
///   refused with [`crate::ErrorCode::ZapretLuaUnknownFunction`].
///
/// The alternative — making this a new variant of the pinned [`LuaModule`] enum — cannot work: the
/// enum is `Copy`, is a `BTreeSet` key, and every variant maps to one file the image ships at a fixed
/// path. A strategy-owned module is per-strategy by definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2LuaModule {
    /// The file stem, `[A-Za-z0-9_]+`; the asset is `<name>.lua`.
    pub name: String,
    /// The module's bytes.
    pub asset: AssetRef,
    /// The global function names the module defines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<String>,
}

impl Nfqws2LuaModule {
    /// The file name the compiler and the materialiser agree on.
    #[must_use]
    pub fn file_name(&self) -> String {
        format!("{}.lua", self.name)
    }
}

/// A whole `nfqws2` program: globals, blobs, strategy-owned Lua and an ordered `--new` chain of
/// profiles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nfqws2Program {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub globals: Vec<Nfqws2Global>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blobs: Vec<Nfqws2Blob>,
    /// Modules this strategy brings, loaded after the pinned ones and before `--lua-desync` steps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lua: Vec<Nfqws2LuaModule>,
    /// Order is the order of the `--new` chain.
    pub profiles: Vec<Nfqws2Profile>,
}

/// Argument keys whose value is a blob name or a `0x…` literal (V5).
///
/// The parser and the pack builder both need this set, so it lives with the type rather than in
/// either consumer, where a second copy could drift.
pub const BLOB_ARG_KEYS: &[&str] = &["blob", "pattern", "seqovl_pattern"];

/// Validation rule identifiers, named so a caller can point at the rule rather than at a sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrategyRule {
    /// V1: engine and shape agree.
    EngineShape,
    /// V2: identifiers are `[A-Za-z0-9_]+`.
    Identifier,
    /// V3: argument values carry no whitespace, `:` or `"`.
    ArgumentValue,
    /// V4: blob names are unique.
    BlobUnique,
    /// V5: blob-referencing arguments resolve to a declared blob or `0x…`.
    BlobReference,
    /// V6: `--out-range`/`--in-range` match the manual's grammar.
    RangeGrammar,
    /// V9: a strategy-owned Lua module is well formed — a file name of its own, identifier function
    /// names, and no function it defines that the pinned Lua already defines.
    ///
    /// Numbered above V7/V8 because those two are the window rule and the tier derivation, which are
    /// not rejections; this one is new in iteration 69 and is a rejection.
    LuaModule,
}

impl StrategyRule {
    /// The rule's number as the handbook spells it (`V1`…`V9`).
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::EngineShape => "V1",
            Self::Identifier => "V2",
            Self::ArgumentValue => "V3",
            Self::BlobUnique => "V4",
            Self::BlobReference => "V5",
            Self::RangeGrammar => "V6",
            Self::LuaModule => "V9",
        }
    }

    /// A short human name for the rule.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::EngineShape => "engine/shape",
            Self::Identifier => "identifier",
            Self::ArgumentValue => "argument value",
            Self::BlobUnique => "blob uniqueness",
            Self::BlobReference => "blob reference",
            Self::RangeGrammar => "range grammar",
            Self::LuaModule => "lua module",
        }
    }
}

impl std::fmt::Display for StrategyRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// A rejected strategy, with the rule that rejected it and a human-readable reason.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("strategy violates {} ({}): {}", .rule, .rule.id(), .reason)]
pub struct SpecInvalid {
    pub rule: StrategyRule,
    pub reason: String,
}

/// `true` when `value` is a non-empty `[A-Za-z0-9_]+` identifier (V2).
#[must_use]
pub fn is_identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// `true` when `value` is a `0x…` literal of at most 64 bytes (V5).
#[must_use]
pub fn is_hex_bytes(value: &str) -> bool {
    let Some(digits) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    else {
        return false;
    };
    !digits.is_empty() && digits.len() <= 128 && digits.chars().all(|ch| ch.is_ascii_hexdigit())
}

/// `true` when `value` matches zapret2's `--out-range`/`--in-range` grammar (V6).
///
/// **The separator is mandatory unless the whole token is the literal `a` or `x`.** That is the one
/// point the manual's grammar is easy to read wrong, and it is the difference between a strategy
/// that runs and one that dies at start:
///
/// ```
/// use neko_domain::zapret::is_range_token;
/// assert!(!is_range_token("d1-d"));  // refused: `d` carries no counter
/// assert!(!is_range_token("d1"));    // refused: no separator, so no range
/// assert!(is_range_token("d1-"));    // open upper bound
/// assert!(is_range_token("-d10"));   // open lower bound
/// assert!(is_range_token("a"));      // the one literal that needs no separator
/// ```
///
/// The rule was read out of `nfq2/filter.c` (`packet_range_parse` / `packet_pos_parse`) and then
/// confirmed token by token against the pinned binary, because the cost of getting it backwards is
/// not a compile error: a token we accept and the engine rejects produces a strategy that passes
/// every gate, is written to a bundle, and then exits at container start with
/// `invalid packet range value` — a strategy that is enabled and does nothing.
///
/// What the engine accepts, measured on `v1.0.5.2`:
///
/// | token | engine | note |
/// |---|---|---|
/// | `a`, `x` | accepted | the two standalone literals; `x` means "from here on" |
/// | `d1-d1`, `d5<d25`, `n5-s2` | accepted | both sides carry a letter and a counter |
/// | `d1-`, `-d1` | accepted | an absent side means "unbounded" |
/// | `d1`, `d`, `d-d`, `d1-d`, `n-d` | **rejected** | a single `dN` is not a range; a bare letter is not a counter |
/// | `1` | rejected | a side must start with a direction letter |
/// | `b1-d2` | accepted | `b` is a valid direction letter, though the manual omits it |
///
/// The letter set is therefore `n a d s p b x`, one wider than the manual's `n|a|d|s|p`, because
/// `packet_pos_parse` accepts `b` and a strategy using it would otherwise be refused at compile time
/// for a token the engine runs.
#[must_use]
pub fn is_range_token(value: &str) -> bool {
    let value = value.trim();
    if value == "a" || value == "x" {
        return true;
    }
    if value.is_empty() {
        return false;
    }
    // `packet_range_parse` splits on `-` first and `<` second, and a token may carry only one
    // separator; `d1-d2-d3` reaches the parser as `from=d1`, separator `-`, `to=d2-d3`, and the
    // trailing text makes `packet_pos_parse` fail.
    let (left, right) = if let Some((left, right)) = value.split_once('<') {
        (left, Some(right))
    } else if let Some(index) = value.find('-') {
        (&value[..index], Some(&value[index + 1..]))
    } else {
        (value, None)
    };
    // No separator at all: only the two literals above survive `packet_range_parse`, which returns
    // `false` for every other single side.
    let Some(right) = right else {
        return false;
    };
    if left.is_empty() {
        // `-d10` / `<d10`: an open lower bound, where the whole token begins with the separator.
        return right.is_empty() || is_range_side(right);
    }
    is_range_side(left) && (right.is_empty() || is_range_side(right))
}

/// One side of a range token: a direction letter and the counter it applies to.
///
/// A bare letter is **not** a side. `packet_pos_parse` requires `sscanf(s+1, "%u") == 1`, so `d`
/// parses as no counter and fails — which is why `d-d` and `d1-d` are refused by the engine and must
/// be refused here too.
fn is_range_side(side: &str) -> bool {
    let mut chars = side.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, 'n' | 'a' | 'd' | 's' | 'p' | 'b' | 'x') {
        return false;
    }
    let digits = &side[first.len_utf8()..];
    !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit())
}

// ---------------------------------------------------------------------------------------------
// Capability model
// ---------------------------------------------------------------------------------------------

/// How much of the raw-tier machinery a strategy needs (handbook §6.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityTier {
    /// Executable by the deferred Mode A proxy engine; no shipped strategy has this tier.
    ProxyOnly,
    /// Can degrade to the proxy class of operations without losing its key technique.
    RawSupported,
    /// Contains fake/seqovl/hostfakesplit/UDP-fake and therefore requires a raw-tier engine.
    RawRequired,
}

/// Bit set of the platforms a strategy can run on (handbook §6.4).
///
/// Implemented as a plain `u8` newtype rather than through the `bitflags` crate: `bitflags` is not a
/// workspace dependency, the handbook explicitly leaves the choice to the implementer (§11.4), and
/// adding a dependency for four constants is not justified. The public surface mirrors the
/// `bitflags` API (`contains`, `intersects`, `|`, `|=`) so call sites read the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PlatformMask(u8);

impl PlatformMask {
    /// No platform.
    pub const NONE: Self = Self(0);
    /// Windows through the vendored `winws.exe`.
    pub const WINDOWS: Self = Self(0b0001);
    /// Linux through the vendored `nfqws`.
    pub const LINUX: Self = Self(0b0010);
    /// macOS through `zapretd`'s `divert` transport — full parity.
    pub const MACOS_DIVERT: Self = Self(0b0100);
    /// macOS through `zapretd`'s degraded `proxy` transport — TCP byte tricks only.
    pub const MACOS_PROXY: Self = Self(0b1000);
    /// Every bit this version knows about.
    pub const ALL: Self = Self(0b1111);

    /// Raw bits.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Keep only the bits this version knows about.
    #[must_use]
    pub const fn from_bits_truncate(bits: u8) -> Self {
        Self(bits & Self::ALL.0)
    }

    /// `true` when `other` is fully contained in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// `true` when `self` and `other` share at least one bit.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    /// `true` when no bit is set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Union of two masks.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl std::ops::BitOr for PlatformMask {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl std::ops::BitOrAssign for PlatformMask {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Raw-tier engine that can execute a strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RawEngineKind {
    /// Windows: vendored `winws.exe` plus the `WinDivert` driver.
    Winws,
    /// Linux: vendored `nfqws` plus an nftables rule.
    Nfqws,
    /// macOS: vendored `zapretd` launchd daemon plus a pf anchor.
    Zapretd,
}

impl RawEngineKind {
    /// The engine's name as diagnostics spell it, and as the strategy IR's `engine` field is
    /// documented to read.
    ///
    /// The names live here rather than next to the resolver because they are properties of the kind:
    /// the resolver, the CLI's status report and the compiler's diagnostics all name the same three
    /// engines, and three `match`es over the same enum is how they drift apart.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Winws => "winws",
            Self::Nfqws => "nfqws",
            Self::Zapretd => "zapretd",
        }
    }

    /// The file name the engine is installed under.
    ///
    /// Differs from [`Self::display_name`] for one kind only: `winws` is a Windows executable and is
    /// installed as `winws.exe`. Kept separate rather than derived, because the `.exe` suffix is a
    /// fact about the platform's loader and not a formatting rule.
    #[must_use]
    pub const fn binary_name(self) -> &'static str {
        match self {
            Self::Winws => "winws.exe",
            Self::Nfqws => "nfqws",
            Self::Zapretd => "zapretd",
        }
    }
}

/// Engine/version pair a strategy claims compatibility with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineCompat {
    pub engine: RawEngineKind,
    /// Semver-like requirement as a string (`"1"`, `">=72"`); not parsed by the IR.
    pub version_req: String,
}

// ---------------------------------------------------------------------------------------------
// Assets
// ---------------------------------------------------------------------------------------------

/// Content-addressed reference to a hostlist, ipset or fake-payload blob.
///
/// The bytes never live in the IR: `sha256` points at
/// `<catalog_dir>/assets/<hex(sha256)>`, and [`AssetRef::name`] is display metadata only — it is
/// never used to build a filesystem path (handbook §23, path-traversal rule).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetRef {
    /// Raw SHA-256 digest, serialized as 64 lowercase hex characters.
    #[serde(with = "sha256_hex")]
    pub sha256: [u8; 32],
    /// Original file name, for display and for the argv/TOML backends.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
}

impl AssetRef {
    /// `true` when [`Self::name`] is a plain file name that cannot escape a directory.
    ///
    /// The name arrives from an untrusted `.bat` file or `zapret://` link, and **two** crates
    /// eventually join it onto a directory: the importer when it stages a referenced file, and the
    /// runtime when it materialises the asset under that name so the engine can open it. A name such
    /// as `../../etc/passwd` must not be able to escape either one (handbook §23).
    #[must_use]
    pub fn has_safe_name(&self) -> bool {
        is_safe_asset_name(&self.name)
    }

    /// The file name these bytes are stored under in the content-addressed store: `<hex(sha256)>`.
    ///
    /// Derived from the digest alone, so it is a pure function of *trusted* data — unlike
    /// [`Self::name`], which is untrusted display metadata and is never used to build a store path.
    /// Every store layout in the workspace composes this with its own directory rather than
    /// formatting the digest a second time.
    #[must_use]
    pub fn store_file_name(&self) -> String {
        hex_encode(&self.sha256)
    }
}

/// `true` when `name` is a plain file name that cannot escape a directory when joined onto one.
///
/// Rejects anything with a path separator, a parent-directory component, a Windows drive or UNC
/// prefix, a leading dot, or a NUL byte.
///
/// This lives beside [`AssetRef`] rather than in the importer that first needed it, because the rule
/// is a property of the type that carries the name. Two crates apply it — `neko-import` when staging
/// an asset into the catalog, `neko-runtime` when materialising one for the engine — and a second
/// copy would be free to drift from this one, which is exactly the failure mode the rule exists to
/// prevent.
#[must_use]
pub fn is_safe_asset_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 255 || name.contains('\0') {
        return false;
    }
    if name.starts_with('.') {
        return false;
    }
    if name.contains('/') || name.contains('\\') || name.contains(':') {
        return false;
    }
    // `Path::file_name` returning something other than the input means the input carried a path
    // component that `join` would have honoured.
    std::path::Path::new(name)
        .file_name()
        .is_some_and(|file_name| file_name == name)
}

/// What an asset is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    /// Domain list.
    Hostlist,
    /// Address list.
    Ipset,
    /// Fake payload template.
    Payload,
}

/// Where an asset came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetSource {
    /// Shipped with the versioned catalog pack.
    CatalogPack,
    /// Created inline by the user (for example a short domain list).
    CustomInline,
    /// Brought in by an import.
    Imported,
}

// ---------------------------------------------------------------------------------------------
// Filters
// ---------------------------------------------------------------------------------------------

/// Transport protocol a profile matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Proto {
    Tcp,
    Udp,
    /// `--dpi-desync-any-protocol` style match: the profile is not restricted to one transport.
    /// Always raw-tier: the degraded macOS `proxy` transport never sees UDP.
    Any,
}

/// A single port or an inclusive range, kept as the literal token from the source
/// (`"443"`, `"50000-50100"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PortSpec(String);

impl PortSpec {
    /// Validate and keep `value`.
    ///
    /// # Errors
    ///
    /// Returns [`PortSpecError`] when the token is not `<port>` or `<from>-<to>` with both bounds
    /// in `1..=65535` and `from <= to`.
    pub fn new(value: impl Into<String>) -> Result<Self, PortSpecError> {
        let value = value.into();
        if is_valid_port_spec(&value) {
            Ok(Self(value))
        } else {
            Err(PortSpecError(value))
        }
    }

    /// The literal token.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for PortSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for PortSpec {
    type Error = PortSpecError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<PortSpec> for String {
    fn from(value: PortSpec) -> Self {
        value.0
    }
}

/// Rejected [`PortSpec`] token.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid port specification {0:?}: expected <port> or <from>-<to> within 1..=65535")]
pub struct PortSpecError(String);

fn parse_port(value: &str) -> Option<u16> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse::<u16>().ok().filter(|port| *port != 0)
}

fn is_valid_port_spec(value: &str) -> bool {
    match value.split_once('-') {
        None => parse_port(value).is_some(),
        Some((from, to)) => match (parse_port(from), parse_port(to)) {
            (Some(from), Some(to)) => from <= to,
            _ => false,
        },
    }
}

/// Everything a profile matches on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterSet {
    pub proto: Proto,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<PortSpec>,
    /// `--filter-l3` value (`"ipv4"`, `"ipv6"`); kept raw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub l3: Option<String>,
    /// `--filter-l7` values (`"discord"`, `"stun"`); strings, not a closed enum, for forward
    /// compatibility.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub l7: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hostlist: Vec<AssetRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hostlist_exclude: Vec<AssetRef>,
    /// Inline domains from `--hostlist-domains` (short list, not a file).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hostlist_domains: Vec<String>,
    /// Inline exclusion domains from `--hostlist-exclude-domains`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hostlist_exclude_domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ipset: Vec<AssetRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ipset_exclude: Vec<AssetRef>,
}

/// The global `--wf-tcp`/`--wf-udp` window every strategy declares once.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSpec {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tcp: Vec<PortSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub udp: Vec<PortSpec>,
    /// `true` when the strategy processes packets **arriving from the peer** as well as the ones it
    /// sends, on the same port set.
    ///
    /// This is the direction half of the window, and it exists because a strategy can ask for it:
    /// `--in-range=<r>` with anything but the literal `x` makes a step run on inbound packets, and
    /// nfqws only ever sees the packets a firewall rule hands it. A strategy that asks for inbound
    /// packets while the capture steers outbound only is not a strategy with one dead instance — its
    /// *inbound* instances never run at all, silently, with a clean startup log.
    ///
    /// The measured case is the idle watchdog in the vendored `bobr` strategy: `stall_arm` starts a
    /// timer on the outgoing `ClientHello` and `stall_progress` can only cancel it on inbound bytes.
    /// With the inbound half missing, the timer is never cancelled and every healthy connection is
    /// reset three seconds in — a strategy that works worse than not being installed.
    ///
    /// # Why one bit and not two port sets
    ///
    /// Upstream distinguishes `--wf-tcp-in` from `--wf-tcp-out`. This IR does not, deliberately: the
    /// ports a strategy intercepts are the same set in both directions in every corpus preset we
    /// import, and a second set would need a second `WindowSpec`, a second cap (G4) and a second
    /// rendering path — machinery for a case no shipped strategy has. A preset whose inbound window
    /// differs from its outbound one is therefore refused by the pack builder (G3) rather than
    /// silently steered on the wrong ports.
    ///
    /// Absent in every spec persisted before this field existed, where it defaults to `false` — which
    /// is what those specs were: the capture steered outbound only. `false` is also **not written**,
    /// so the golden IR of every outbound-only strategy is byte-identical to what it was before the
    /// field existed; a flag that says "the default" is noise in a fixture that is a contract.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inbound: bool,
}

impl WindowSpec {
    /// `true` when the strategy declared no capture window at all.
    ///
    /// Not the same as "the window is the whole port space": a window is a *set of ports to capture*
    /// and there is no spelling for "all of them" in the `.bat` corpus. An empty window therefore
    /// means the author declared none, and on the targets where the window becomes a firewall rule
    /// (Linux) or a driver filter (Windows) the engine would end up capturing nothing. Every one of
    /// the 22 pinned Flowseal strategies declares both halves, so this predicate exists to name a
    /// degenerate case rather than to describe the common one.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tcp.is_empty() && self.udp.is_empty()
    }
}

// ---------------------------------------------------------------------------------------------
// Techniques
// ---------------------------------------------------------------------------------------------

/// TCP/IP-level trick applied to a matched connection (handbook §6.3).
///
/// Variant order inside [`ZapretProfile::ops`] is significant and repeats are allowed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Technique {
    /// Send a fabricated payload before the real one.
    Fake {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeats: Option<u8>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fooling: Vec<Fooling>,
        #[serde(default)]
        any_protocol: bool,
        /// Raw `--dpi-desync-fake-tls-mod` knob value; not interpreted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tls_mod: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        badseq_increment: Option<u32>,
        #[serde(default)]
        fake: FakePayloads,
    },
    /// Send a payload taken from the operating system's own known-good templates.
    FakeKnown {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeats: Option<u8>,
    },
    /// Answer with RST.
    Rst { ack: bool },
    /// Send a SYN with data.
    SynData {
        #[serde(default)]
        any_protocol: bool,
    },
    /// Drop the connection.
    Block,
    /// Split with fake segments.
    FakedSplit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeats: Option<u8>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fooling: Vec<Fooling>,
        #[serde(default)]
        any_protocol: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        badseq_increment: Option<u32>,
        /// `--dpi-desync-fakedsplit-pattern` — the bytes the fake segments carry.
        ///
        /// Typed as [`FakePayload`] rather than a `String` because `nfqws` reads this flag through
        /// the very same `load_file_or_exit` (`nfq/nfqws.c:2930`) it reads every
        /// `--dpi-desync-fake-*` through: `0x…` is literal bytes and anything else is a **file
        /// name**. A bare `String` could not say which of the two it held, so the corpus's
        /// `bin/tls_clienthello_5.bin` reached the engine with the repository prefix still on it and
        /// the strategy died at startup with `could not read bin/tls_clienthello_5.bin` — measured,
        /// 3 catalog rows, iteration 70. [`AssetRef`] alone would not do either: `general (ALT).bat`
        /// spells this flag `0x00`, and that has to survive as a literal.
        ///
        /// [`FakePayload::BuiltIn`] cannot occur here. `!` is special-cased only for
        /// `--dpi-desync-fake-tls` (`nfq/nfqws.c:3024`); for this flag it would be a file name, so
        /// `neko-import` refuses it instead of emitting a strategy that cannot start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<FakePayload>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        split_pos: Vec<String>,
    },
    /// Split with fake segments sent out of order.
    FakedDisorder {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeats: Option<u8>,
    },
    /// Split the host name into a fake and a real part.
    HostFakeSplit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeats: Option<u8>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fooling: Vec<Fooling>,
        #[serde(default)]
        any_protocol: bool,
        /// Raw `--dpi-desync-hostfakesplit-mod` knob value; the TOML backend splits it into the
        /// reference `mod` table, the IR does not.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_mod: Option<String>,
    },
    /// Split into several segments.
    Multisplit {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        split_pos: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seqovl: Option<u32>,
        /// `--dpi-desync-split-seqovl-pattern` payload template.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seqovl_pattern: Option<AssetRef>,
        #[serde(default)]
        any_protocol: bool,
    },
    /// Split into several segments sent out of order.
    Multidisorder {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        split_pos: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seqovl: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seqovl_pattern: Option<AssetRef>,
        #[serde(default)]
        any_protocol: bool,
    },
    /// Byte-level tampering.
    Tamper,
    /// `--tlsrec` record splitting.
    TlsRec,
    /// UDP length padding.
    Udplen,
    /// First IP fragmentation scheme.
    IpFrag1,
    /// Second IP fragmentation scheme.
    IpFrag2,
    /// Hop-by-hop `IPv6` header.
    HopByHop,
    /// Destination-options `IPv6` header.
    DestOpt,
    /// Window-size hint.
    WsSize {
        size: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shift: Option<u32>,
    },
    /// IP identification field control.
    IpId { mode: IpIdMode },
    /// Send copies of the **real** packet before the desync modes hand the original to the kernel.
    ///
    /// Not a desync mode, and deliberately not one: `nfqws` reads `--dup` as its own flag on the
    /// profile's original-send path (`nfq/desync.c`, `tcp_orig_send`), where `dp->dup_repeats` gates
    /// the whole branch. It is therefore emitted *beside* the modes rather than as one, which is the
    /// same shape as [`Technique::IpId`] and [`Technique::WsSize`].
    ///
    /// It earns its own variant — rather than a trip through [`Technique::Unknown`] — because of what
    /// it does to the bytes: every packet it sends is a copy of one the connection would have sent
    /// anyway. Nothing is fabricated, so it is one of the few tricks in the vendored Windows corpora
    /// that is not expected to break under our tunnel exit (`ADR-0041`), where a fake packet's
    /// forged TTL no longer dies at an intermediate hop. That is a hypothesis about *behaviour* and
    /// is measured per strategy, not assumed here (`ADR-0089`); what the IR records is only that the
    /// copies exist and what was asked of them.
    ///
    /// `--dup` without `--dup-cutoff` makes the engine duplicate **every** packet it processes, which
    /// its own `check_dp` warns about as a "TRASH FLOOD". The cutoff is therefore kept as a real
    /// field rather than an optional nicety: dropping it would turn a bounded strategy into a flood.
    Dup {
        /// `--dup=N`. The engine accepts `0..=1024` (`nfq/nfqws.c`), so this is wider than
        /// [`Technique::Fake::repeats`], which is the `1..=255` of `--dpi-desync-repeats`.
        repeats: u16,
        /// `--dup-cutoff`, the same opaque `[n|d|s]N` counter shape as
        /// [`ZapretProfile::cutoff`], and never parsed into a number here either.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cutoff: Option<String>,
        /// `--dup-fooling`, the same vocabulary as [`Technique::Fake::fooling`].
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fooling: Vec<Fooling>,
    },
    /// Forward-compatibility escape hatch: an unrecognised option is preserved verbatim and the
    /// compiler must either pass it through or report it as incompatible — never drop it silently
    /// (handbook §6.3).
    Unknown { key: String, value: String },
}

impl Technique {
    /// `true` when the technique claims the whole protocol rather than one transport.
    #[must_use]
    pub const fn any_protocol(&self) -> bool {
        match self {
            Self::Fake { any_protocol, .. }
            | Self::SynData { any_protocol }
            | Self::FakedSplit { any_protocol, .. }
            | Self::HostFakeSplit { any_protocol, .. }
            | Self::Multisplit { any_protocol, .. }
            | Self::Multidisorder { any_protocol, .. } => *any_protocol,
            Self::FakeKnown { .. }
            | Self::Rst { .. }
            | Self::Block
            | Self::FakedDisorder { .. }
            | Self::Tamper
            | Self::TlsRec
            | Self::Udplen
            | Self::IpFrag1
            | Self::IpFrag2
            | Self::HopByHop
            | Self::DestOpt
            | Self::WsSize { .. }
            | Self::IpId { .. }
            | Self::Dup { .. }
            | Self::Unknown { .. } => false,
        }
    }

    /// `true` when the technique needs packet injection or TCP sequence manipulation, which the
    /// degraded macOS `proxy` transport cannot provide (handbook §6.4 plus the parity table in
    /// `zapret-for-mac/docs/limits.md`).
    ///
    /// [`Technique::Unknown`] is treated as raw-required on purpose: an option the IR does not
    /// understand cannot be proven proxy-safe.
    #[must_use]
    pub fn needs_raw_tier(&self) -> bool {
        match self {
            Self::Fake { .. }
            | Self::FakeKnown { .. }
            | Self::Rst { .. }
            | Self::SynData { .. }
            | Self::FakedSplit { .. }
            | Self::FakedDisorder { .. }
            | Self::HostFakeSplit { .. }
            // Duplicating a packet means `rawsend`ing it, which the degraded macOS `proxy`
            // transport cannot do for the same reason it cannot inject a fake.
            | Self::Dup { .. }
            | Self::Unknown { .. } => true,
            Self::Multisplit { seqovl, .. } | Self::Multidisorder { seqovl, .. } => {
                seqovl.is_some()
            }
            Self::Block
            | Self::Tamper
            | Self::TlsRec
            | Self::Udplen
            | Self::IpFrag1
            | Self::IpFrag2
            | Self::HopByHop
            | Self::DestOpt
            | Self::WsSize { .. }
            | Self::IpId { .. } => false,
        }
    }

    /// `true` when the technique is available in the macOS `divert` transport but not in its
    /// degraded `proxy` transport.
    #[must_use]
    pub const fn divert_only(&self) -> bool {
        matches!(
            self,
            Self::Udplen
                | Self::IpFrag1
                | Self::IpFrag2
                | Self::HopByHop
                | Self::DestOpt
                | Self::WsSize { .. }
                | Self::IpId { .. }
        )
    }
}

/// One fake-payload template, in whichever spelling the source used.
///
/// `winws` accepts four spellings for a `--dpi-desync-fake-*` value, and the pinned Flowseal corpus
/// uses three of them:
///
/// | Spelling | Meaning | In the pinned corpus |
/// |---|---|---|
/// | `!` | the engine's own built-in template | `general (FAKE TLS AUTO).bat` |
/// | `0x…` | literal bytes | `general (ALT).bat`, `general (FAKE TLS AUTO).bat` |
/// | `@file` / `file` | bytes read from a file | 22 of 22 files |
/// | `+offset@file` | bytes read from a file at an offset | never |
///
/// Z0 modelled this as a bare [`AssetRef`], which covers only the third row — so 2 of the 22 golden
/// strategies could not be represented at all. The variant list below is the fix; `+offset@file` is
/// still not representable and is reported as such by the converter rather than dropped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum FakePayload {
    /// The engine's own template, spelled `!`; `winws` synthesises the bytes.
    BuiltIn,
    /// Literal bytes, spelled `0x…`. Kept verbatim rather than decoded, because the argv backend
    /// has to re-emit exactly what the source wrote.
    Literal { bytes: String },
    /// Bytes read from the content-addressed asset store.
    Asset { asset: AssetRef },
}

/// Fake payload templates, keyed by the traffic class they imitate.
///
/// Every kind is a list because winws accepts each `--dpi-desync-fake-*` flag repeatedly and uses
/// the values cyclically. The reference `zapretd` TOML schema is narrower (it keeps one value for
/// `tls`/`http`/`quic` and has no `unknown` key at all), so the TOML backend projects this struct
/// down and reports what it projected away; the IR itself stays lossless.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FakePayloads {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tls: Vec<FakePayload>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub http: Vec<FakePayload>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quic: Vec<FakePayload>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discord: Vec<FakePayload>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stun: Vec<FakePayload>,
    /// `--dpi-desync-fake-unknown`: unknown-protocol payloads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<FakePayload>,
    /// `--dpi-desync-fake-unknown-udp`: unknown UDP payloads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown_udp: Vec<FakePayload>,
}

/// Header fields a fake packet can spoof.
///
/// The serde spellings are the winws/TOML wire spellings (`badseq`, not `bad_seq`), because the
/// TOML backend must emit them verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fooling {
    #[serde(rename = "ts")]
    Timestamp,
    #[serde(rename = "md5sig")]
    Md5Sig,
    #[serde(rename = "badseq")]
    BadSeq,
    #[serde(rename = "badsum")]
    BadSum,
    #[serde(rename = "datanoack")]
    DataNoAck,
    #[serde(rename = "hopbyhop")]
    HopByHop,
    /// A second `IPv6` hop-by-hop extension header. `nfqws`' `parse_fooling` accepts it beside
    /// `hopbyhop` (`FOOL_HOPBYHOP2`, `nfq/nfqws.c` at the pinned tag), and the vendored
    /// `ZapretGUI` corpus uses it (`alt6_181.txt`/`alt6_182.txt`), so it is a capability the engine
    /// has and the IR was missing rather than a corpus defect.
    #[serde(rename = "hopbyhop2")]
    HopByHop2,
}

impl Fooling {
    /// The wire spelling, which is both what the IR serialises and what the engines parse.
    ///
    /// The backends need the token as a `&str` to write it into an argv or a TOML document, and
    /// going through `serde_json` for that would make an infallible conversion look fallible. The
    /// `as_str_matches_the_serde_spelling` test is what keeps this table honest.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Timestamp => "ts",
            Self::Md5Sig => "md5sig",
            Self::BadSeq => "badseq",
            Self::BadSum => "badsum",
            Self::DataNoAck => "datanoack",
            Self::HopByHop => "hopbyhop",
            Self::HopByHop2 => "hopbyhop2",
        }
    }
}

/// IP identification field mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IpIdMode {
    Zero,
    Seq,
}

// ---------------------------------------------------------------------------------------------
// Profiles and strategies
// ---------------------------------------------------------------------------------------------

/// One `--new`-separated block of a winws command line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZapretProfile {
    /// Diff-friendly generated name (`"p1-udp-443"`).
    pub name: String,
    pub filter: FilterSet,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<Technique>,
    /// `--dpi-desync-cutoff` (`"n3"`, `"n4"`); an opaque token, never parsed into a number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cutoff: Option<String>,
}

/// Where a stored strategy came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StrategyProvenance {
    /// Converted from a winws `.bat` file.
    BatConvert {
        source_file: String,
        /// Pinned upstream tag, so a future pin bump cannot silently change what the fixture means.
        upstream_tag: String,
    },
    /// Converted from an `nfqws` profile file — one `--flag=value` per line.
    ///
    /// A separate variant rather than a reuse of [`Self::BatConvert`], because the input is not a
    /// `.bat`: Flowseal ships a Windows batch script and `ZapretGUI` ships profiles, and recording one
    /// as the other would put a false statement about the source format into the catalog. The two
    /// are otherwise the same tier — both are z1 strategies the product converts on import.
    ProfileConvert {
        source_file: String,
        /// The installer version when there is no tag to pin (see `upstream/zapretgui.toml`).
        upstream_tag: String,
    },
    /// Hand-authored in the product.
    Manual,
    /// Brought in as a `zapret://` link or a folder import.
    Imported,
    /// Arrived in a pack built by `xtask zapret-pack` (handbook §6.1, §10.5).
    ///
    /// `slug` is the pack-unique identity an install reconciles against, so re-installing a newer
    /// pack replaces the row rather than duplicating it. `superseded` marks a row the pack still
    /// ships but no longer curates; the install path keeps it so a user's existing selection does
    /// not vanish.
    Pack {
        pack_id: String,
        slug: String,
        /// `"zapretgui@<commit>"`.
        source: String,
        /// `"MIT"` for the pinned corpus.
        license: String,
        #[serde(default)]
        superseded: bool,
    },
}

/// The neutral strategy IR (handbook §6.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZapretStrategySpec {
    pub id: ZapretStrategyId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Global capture window from `--wf-tcp`/`--wf-udp`.
    pub window: WindowSpec,
    /// Ordered profiles; the order is the order of the source `--new` chain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<ZapretProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hostlists: Vec<AssetRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub payloads: Vec<AssetRef>,
    pub provenance: StrategyProvenance,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub engine_compat: Vec<EngineCompat>,
    /// Which engine family executes this strategy (handbook §6.1, decision X2).
    ///
    /// Absent in every spec persisted before zapret2 existed; it then defaults to
    /// [`EngineFamily::Nfqws1`], which is what those specs were.
    #[serde(default)]
    pub engine: EngineFamily,
    /// The `nfqws2` program, present exactly when `engine` is [`EngineFamily::Nfqws2`] (V1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nfqws2: Option<Nfqws2Program>,
    pub ir_schema_version: u32,
}

impl ZapretStrategySpec {
    /// Capability tier implied by the technique set (handbook §6.4).
    ///
    /// An `nfqws2` strategy is always [`CapabilityTier::RawRequired`] (V8): it is a Lua program over
    /// the raw queue, and the degraded proxy transport cannot run one.
    #[must_use]
    pub fn capability_tier(&self) -> CapabilityTier {
        if self.engine == EngineFamily::Nfqws2 || self.needs_raw_tier() {
            CapabilityTier::RawRequired
        } else {
            CapabilityTier::RawSupported
        }
    }

    /// Platform mask implied by the technique set (handbook §6.4 plus the `zapretd` parity table in
    /// `zapret-for-mac/docs/limits.md`).
    ///
    /// `WINDOWS`, `LINUX` and `MACOS_DIVERT` are set for every strategy: between them, `winws`,
    /// `nfqws` and `zapretd`'s `divert` transport cover the whole technique surface this IR can
    /// express. `MACOS_PROXY` is added only when no profile needs injection, sequence
    /// manipulation, an unknown technique or whole-protocol matching.
    #[must_use]
    pub fn derived_platforms(&self) -> PlatformMask {
        // An `nfqws2` strategy runs only in the Linux container exit (V8): zapret2 supports no
        // macOS host engine and `winws2` is an explicit non-goal, so the mask is Linux alone.
        if self.engine == EngineFamily::Nfqws2 {
            return PlatformMask::LINUX;
        }
        let base = PlatformMask::WINDOWS
            .union(PlatformMask::LINUX)
            .union(PlatformMask::MACOS_DIVERT);
        if self.proxy_transport_capable() {
            base.union(PlatformMask::MACOS_PROXY)
        } else {
            base
        }
    }

    /// Check every structural invariant the handbook fixes (§6.1, rules V1–V6).
    ///
    /// V7 (a non-empty window) is deliberately **not** checked here: an empty window is a legitimate
    /// degraded strategy for the runtime, and only the pack builder refuses it (handbook §10.3 G4).
    /// V8 is carried by [`Self::capability_tier`]/[`Self::derived_platforms`] rather than as a
    /// rejection, because it is a derived answer rather than a malformed input.
    ///
    /// Called on the store write path and by the pack builder, so a malformed spec is refused before
    /// it can be persisted or shipped.
    ///
    /// # Errors
    ///
    /// Returns the first violated rule, named by [`SpecInvalid::rule`].
    pub fn validate(&self) -> Result<(), SpecInvalid> {
        let nfqws2 = self.nfqws2.as_ref();
        // V1: engine and shape agree, in both directions.
        match (self.engine, nfqws2) {
            (EngineFamily::Nfqws2, Some(_)) if self.profiles.is_empty() => {}
            (EngineFamily::Nfqws2, _) => {
                return Err(SpecInvalid {
                    rule: StrategyRule::EngineShape,
                    reason:
                        "engine is nfqws2, so `nfqws2` must be set and `profiles` must be empty"
                            .to_owned(),
                });
            }
            (EngineFamily::Nfqws1, None) => {}
            (EngineFamily::Nfqws1, Some(_)) => {
                return Err(SpecInvalid {
                    rule: StrategyRule::EngineShape,
                    reason: "engine is nfqws1, so `nfqws2` must be absent".to_owned(),
                });
            }
        }
        if let Some(program) = nfqws2 {
            Self::validate_nfqws2(program)?;
        }
        Ok(())
    }

    fn validate_nfqws2(program: &Nfqws2Program) -> Result<(), SpecInvalid> {
        let mut blob_names: Vec<&str> = Vec::with_capacity(program.blobs.len());
        for blob in &program.blobs {
            if !is_identifier(&blob.name) {
                return Err(SpecInvalid {
                    rule: StrategyRule::Identifier,
                    reason: format!("blob name {:?} is not [A-Za-z0-9_]+", blob.name),
                });
            }
            match &blob.source {
                Nfqws2BlobSource::Hex { hex } if !is_hex_bytes(hex) => {
                    return Err(SpecInvalid {
                        rule: StrategyRule::BlobReference,
                        reason: format!(
                            "blob {:?} hex value {hex:?} is not a 0x… literal",
                            blob.name
                        ),
                    });
                }
                // V5: the engine provides three blobs and no others. A spec that claims a fourth is
                // claiming bytes that will not be there, and the failure would surface at run time as
                // an unknown blob name inside the exit rather than here.
                Nfqws2BlobSource::Engine if !is_engine_provided_blob(&blob.name) => {
                    return Err(SpecInvalid {
                        rule: StrategyRule::BlobReference,
                        reason: format!(
                            "blob {:?} is declared as engine-provided, but the engine provides only {}",
                            blob.name,
                            ENGINE_PROVIDED_BLOBS.join(", ")
                        ),
                    });
                }
                _ => {}
            }
            blob_names.push(&blob.name);
        }
        // V4: unique blob names.
        let mut seen = std::collections::BTreeSet::new();
        for name in &blob_names {
            if !seen.insert(*name) {
                return Err(SpecInvalid {
                    rule: StrategyRule::BlobUnique,
                    reason: format!("blob name {name:?} is declared twice"),
                });
            }
        }
        // V9: a strategy-owned Lua module. Every part of it is checked here rather than in the
        // compiler because a malformed one is a malformed *strategy*: the compiler's job is to turn a
        // well-formed program into an argv, and a module whose asset is called something other than
        // `<name>.lua` would compile into a `--lua-init` naming a file that is never materialised —
        // the silent-degradation shape this IR exists to make impossible.
        let mut custom_functions: std::collections::BTreeSet<&str> =
            std::collections::BTreeSet::new();
        for module in &program.lua {
            if !is_identifier(&module.name) {
                return Err(SpecInvalid {
                    rule: StrategyRule::LuaModule,
                    reason: format!("lua module name {:?} is not [A-Za-z0-9_]+", module.name),
                });
            }
            if module.asset.name != module.file_name() {
                return Err(SpecInvalid {
                    rule: StrategyRule::LuaModule,
                    reason: format!(
                        "lua module {:?} carries asset {:?}; the asset must be {:?}",
                        module.name,
                        module.asset.name,
                        module.file_name()
                    ),
                });
            }
            for function in &module.functions {
                if !is_identifier(function) {
                    return Err(SpecInvalid {
                        rule: StrategyRule::LuaModule,
                        reason: format!(
                            "lua module {:?} exports {function:?}, which is not [A-Za-z0-9_]+",
                            module.name
                        ),
                    });
                }
                if !custom_functions.insert(function) {
                    return Err(SpecInvalid {
                        rule: StrategyRule::LuaModule,
                        reason: format!(
                            "lua function {function:?} is exported twice; two modules defining one \
                             name is one definition the engine picks by load order"
                        ),
                    });
                }
            }
        }
        for profile in &program.profiles {
            if profile.name.is_empty() {
                return Err(SpecInvalid {
                    rule: StrategyRule::Identifier,
                    reason: "a profile name is empty".to_owned(),
                });
            }
            for step in &profile.steps {
                match step {
                    Nfqws2Step::Payload { types } => {
                        if types.is_empty() {
                            return Err(SpecInvalid {
                                rule: StrategyRule::Identifier,
                                reason: "a payload step lists no types".to_owned(),
                            });
                        }
                    }
                    Nfqws2Step::OutRange { range } | Nfqws2Step::InRange { range } => {
                        // V6: the manual's grammar, or the literals `a`/`x`.
                        if !is_range_token(range) {
                            return Err(SpecInvalid {
                                rule: StrategyRule::RangeGrammar,
                                reason: format!("range token {range:?} is not valid"),
                            });
                        }
                    }
                    Nfqws2Step::Desync { call } => {
                        if !is_identifier(&call.func) {
                            return Err(SpecInvalid {
                                rule: StrategyRule::Identifier,
                                reason: format!(
                                    "lua function {:?} is not [A-Za-z0-9_]+",
                                    call.func
                                ),
                            });
                        }
                        for arg in &call.args {
                            if !is_identifier(&arg.key) {
                                return Err(SpecInvalid {
                                    rule: StrategyRule::Identifier,
                                    reason: format!(
                                        "argument key {:?} is not [A-Za-z0-9_]+",
                                        arg.key
                                    ),
                                });
                            }
                            if let Some(value) = &arg.value {
                                // V3: what `argv.txt` and the Lua `:` separator can carry.
                                if value.is_empty()
                                    || value.chars().any(char::is_whitespace)
                                    || value.contains(':')
                                    || value.contains('"')
                                {
                                    return Err(SpecInvalid {
                                        rule: StrategyRule::ArgumentValue,
                                        reason: format!(
                                            "argument value {value:?} may not be empty or contain whitespace, a colon or a double quote"
                                        ),
                                    });
                                }
                            }
                            // V5: blob-referencing keys resolve to a declared blob or `0x…`.
                            if BLOB_ARG_KEYS.contains(&arg.key.as_str()) {
                                let value = arg.value.as_deref().unwrap_or("");
                                let resolves = is_hex_bytes(value) || blob_names.contains(&value);
                                if !resolves {
                                    return Err(SpecInvalid {
                                        rule: StrategyRule::BlobReference,
                                        reason: format!(
                                            "argument {:?} references unknown blob {value:?}",
                                            arg.key
                                        ),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `true` when at least one profile needs a raw-tier engine.
    #[must_use]
    pub fn needs_raw_tier(&self) -> bool {
        self.profiles
            .iter()
            .any(|profile| profile.ops.iter().any(Technique::needs_raw_tier))
    }

    /// `true` when every profile is executable by the degraded macOS `proxy` transport.
    #[must_use]
    pub fn proxy_transport_capable(&self) -> bool {
        self.profiles.iter().all(|profile| {
            profile.filter.proto != Proto::Any
                && profile
                    .ops
                    .iter()
                    .all(|op| !op.needs_raw_tier() && !op.divert_only() && !op.any_protocol())
        })
    }
}

/// Compact row used by list rendering; never carries the IR (handbook §6.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZapretStrategySummary {
    pub id: ZapretStrategyId,
    pub group_id: GroupId,
    pub name: String,
    pub tier: CapabilityTier,
    pub platforms: PlatformMask,
    /// Whether this strategy is the one currently active on this machine.
    pub active: bool,
    /// Which engine family executes this strategy; drives the `1`/`2` badge and the engine filter.
    #[serde(default)]
    pub engine: EngineFamily,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_test: Option<TestOutcome>,
    /// When [`Self::last_test`] was observed, in Unix milliseconds.
    ///
    /// Present exactly when `last_test` is: the column is NULL until a probe actually ran, which is
    /// what distinguishes "never tested" from "tested and found unreachable" — both of which carry
    /// `TestOutcome::Unknown`-adjacent values on the wire otherwise.
    ///
    /// It exists because §9.4's `min_interval_per_strategy` has to survive a process boundary. The
    /// rate-limit is enforced in `neko-runtime::zapret::tester`, but a TUI, a CLI invocation and the
    /// background daemon are three different processes, and an in-memory cache alone would let each
    /// of them re-probe the same strategy inside the same minute. The row is the only durable place
    /// the observation time exists, so the summary carries it back out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_test_at_ms: Option<i64>,
    /// How much of the last probe's endpoint set came back, when one ran.
    ///
    /// `last_test` alone is lossy in a way the user notices: `overall_outcome` maps both "8 of 9
    /// endpoints answered" and "nothing answered and something was cut" to
    /// [`TestOutcome::Unreachable`], so the verdict cannot distinguish a strategy that nearly works
    /// from one that does not work at all. The degree is what makes the row say `8/9` instead of
    /// just `unreachable`.
    ///
    /// Present exactly when `last_test` is, and for the same reason: the columns behind both are
    /// written together by the one call that records an observation, so a row cannot carry one
    /// without the other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_test_degree: Option<ZapretTestDegree>,
    /// Incremented by test observations, not by structural edits.
    pub update_rev: u64,
}

/// The degree of one probe: how many endpoints answered, out of how many, and which services came
/// back whole.
///
/// Split from [`TestOutcome`] rather than folded into it because the two answer different questions
/// and have different lifetimes. The verdict is a four-value judgement (`reachable` / `unreachable`
/// / `error` / `unknown`); the degree is the measurement the judgement was made from. A UI that
/// wants to be honest about a partial result needs the measurement, and a schema that wants to
/// stay stable wants the judgement.
///
/// `clear_groups` names the groups whose **every** endpoint answered, in the probe's target order.
/// "Every endpoint" rather than "at least one" is the same rule
/// `neko_runtime::zapret::tester::overall_outcome` applies to the strategy as a whole, and it is the
/// only reading under which the label means what a user takes it to mean: a `YouTube` entry in this
/// list claims videos play, not that the front page loads.
///
/// `partial_groups` names the groups that answered **at least one** endpoint but not all of them, in
/// the same order. The two lists are disjoint by construction: a group is in exactly one of them, or
/// in neither when nothing of it came back.
///
/// # Why "some" is a separate list rather than a weaker "clear"
///
/// A degree with only `clear_groups` cannot distinguish "one service missed entirely" from "one
/// endpoint of each of four services missed", and the badge built from it therefore has two states
/// where the measurement has three. Measured on 2026-10-07, that mattered: `YouTube` came back
/// partially far more often than it came back not at all, because one of its four endpoints resolves
/// to a single rotating address that is sometimes dead (see `MVP_TARGETS`). Under a two-state badge
/// that group's contribution disappeared exactly when it had the most to say, and the row read the
/// same whether `YouTube` was half-working or entirely cut.
///
/// Keeping the distinction in the *data* rather than in the renderer is what lets the badge show it
/// as `y` beside `D`/`G`/`C`: the TUI, the CLI report and any future consumer all read the same two
/// lists, and none of them has to re-derive "some" from counts that do not carry it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZapretTestDegree {
    /// Endpoints that returned a complete HTTP response.
    pub answered: u32,
    /// Endpoints probed. `0` only for a report that performed no probe at all.
    pub total: u32,
    /// The groups every one of whose endpoints answered, in target order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clear_groups: Vec<String>,
    /// The groups at least one of whose endpoints answered, but not all of them, in target order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partial_groups: Vec<String>,
}

impl ZapretTestDegree {
    /// `answered/total`, the form the TUI's row and the CLI's report both print.
    #[must_use]
    pub fn ratio(&self) -> String {
        format!("{}/{}", self.answered, self.total)
    }

    /// Whether nothing at all came back.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.total == 0
    }
}

/// Result of the last connectivity probe of a strategy.
///
/// The probe outcomes are about the **network**: something answered, nothing did, or the run never
/// got far enough to say. [`Self::Unusable`] is about the **strategy**, and it is separate for the
/// reason [`Self::Error`] is separate from [`Self::Unreachable`]: a reader has to be able to tell
/// "this strategy does not unblock `YouTube` here" from "this strategy cannot be run here at all",
/// because only the first is a statement about the strategy's merit.
///
/// [`Self::Harmful`] is the third kind of claim and it is about the **combination**: the strategy ran,
/// the run reached the network, and nothing worked — not even the endpoints that work without a
/// strategy. It is separated from [`Self::Unreachable`] because a reader's next move is different,
/// not because the number is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestOutcome {
    /// Never measured, or measured so long ago that the observation was dropped.
    Unknown,
    /// A run is in flight. A UI-only state: it is never persisted as an observation.
    Testing,
    /// Every endpoint answered.
    Reachable,
    /// The probes ran, **something** answered, and not all of it did — the ordinary "this strategy
    /// unblocks some of what was asked and not the rest" verdict, and the only one a degree is
    /// attached to besides [`Self::Reachable`].
    Unreachable,
    /// The probes ran and **nothing** answered, while the control endpoints — the two that answer with
    /// no strategy in the path — answered on the machine's own route in the same run.
    ///
    /// The two halves of that sentence are two measurements taken moments apart, and both are needed.
    /// "Nothing answered" is read off the run's own probes, and by itself it cannot separate this from
    /// [`Self::Unreachable`]: a strategy that unblocks nothing and a strategy that breaks everything
    /// both produce nine failed probes. What separates them is that `www.google.com` and
    /// `www.cloudflare.com` need no bypass, so a run in which they *would* have answered and did not
    /// is a run in which the strategy is the reason nothing worked.
    ///
    /// Measured on `2:general ALT11 [flowseal]`, whose last TCP profile is filtered only by
    /// `--ipset-exclude` and therefore claims Google and Cloudflare as well, and whose recipe
    /// (`tcp_ts=-600000`) is one this project had already measured as fatal to unblocked traffic. Its
    /// nine endpoints all timed out at the full budget while the same machine, at the same instant,
    /// answered `www.google.com` in 0.25 s and `www.cloudflare.com` in 1.33 s on the direct path.
    ///
    /// The distinction is the difference between a reader's two next moves. `unreachable` means "try
    /// another strategy"; this one means "this strategy is the reason nothing works". Folding it into
    /// [`Self::Unreachable`] — which is what the vocabulary did before ADR-0095 — showed `0/9` for
    /// both, and `0/9` reads as "unblocks nothing" rather than "breaks everything".
    Harmful,
    /// The probes ran and **none** of them reached an endpoint, without any being cut — a run that
    /// measured nothing about the strategy (ADR-0092). Distinct from [`Self::Unreachable`], which
    /// requires at least one probe to have been cut.
    Error,
    /// The strategy could not be put in the path at all, so no probe was issued: the compiler or the
    /// exit bundle refused it. This is a property of the strategy and of this machine rather than of
    /// the network, it does not change between runs, and re-testing it will produce the same answer
    /// until one of the two changes.
    ///
    /// It exists because a sweep used to end on the first such strategy, leaving its row reading
    /// `unknown` forever and every strategy after it unmeasured — which is how a user came to see a
    /// catalogue that stops halfway with no explanation (ADR-0094).
    Unusable,
}

/// Lifecycle of the single raw-tier engine slot.
///
/// [`Self::Armed`] exists because the container placement broke an assumption the other four were
/// built on: that "the tier is on" and "an engine process is running" are the same fact. They are not,
/// under ADR-0041/ADR-0044. There is no host-side engine process at all on the main path — each
/// strategy runs in its own container exit — so a user who enables the tier before choosing a strategy
/// is in a real, reachable state that none of the older variants names. Calling it [`Self::Running`]
/// would be exactly the claim ADR-0037 forbids (the UI must not claim a state it is not in): nothing
/// is steering, and a reader who saw `Running` would conclude that something was.
///
/// `Armed` is not a synonym for `Idle`. `Idle` means the tier is off and its strategies are
/// unreachable; `Armed` means the container-router subsystem has been **verified available** and the
/// strategies are reachable through it, with no exit started yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZapretEngineStatus {
    Idle,
    /// The tier is enabled and its placement was verified, but no strategy is steering yet.
    Armed,
    Starting,
    Running,
    Stopping,
    Failed,
}

impl ZapretEngineStatus {
    /// Whether the tier is holding, or on its way to holding, the packet path.
    ///
    /// `Idle` and `Failed` are not: nothing is steering in either. `Stopping` is, for the same reason
    /// `Starting` is — the packet filter is loaded for part of the window — and a caller that wants the
    /// tier down has to be allowed to ask while it is already on its way down, because the question
    /// "is it still in the path?" has no other answer.
    #[must_use]
    pub const fn is_engaged(self) -> bool {
        matches!(
            self,
            Self::Armed | Self::Starting | Self::Running | Self::Stopping
        )
    }
}

/// Snapshot of the raw-tier engine slot, carried by [`crate::Event::ZapretEngineChanged`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZapretEngineSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_strategy_id: Option<ZapretStrategyId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<RawEngineKind>,
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub status: ZapretEngineStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub updated_at_ms: i64,
    /// The strategy the user last chose, kept across a stop.
    ///
    /// Deliberately *not* [`Self::active_strategy_id`], which answers "what is steering right now"
    /// and is cleared by a `disable`/`teardown` because after one nothing is. The two coincide while
    /// a strategy runs and diverge the moment it is stopped — and it is the stopped case the control
    /// needs, because a `z` with no selection of its own has to re-activate *the user's* strategy
    /// rather than fall back to the first row in the catalog.
    ///
    /// `None` means "no strategy was ever chosen", which the fallback chain treats as "use the
    /// first"; a strategy that was chosen and later deleted also reads as `None`, because the
    /// column's `ON DELETE SET NULL` says a remembered id must not outlive the row it names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_strategy_id: Option<ZapretStrategyId>,
}

impl Default for ZapretEngineSnapshot {
    fn default() -> Self {
        Self {
            active_strategy_id: None,
            engine: None,
            generation: 0,
            pid: None,
            status: ZapretEngineStatus::Idle,
            last_error: None,
            updated_at_ms: 0,
            last_strategy_id: None,
        }
    }
}

/// A single row of the active catalog (handbook §6.2).
///
/// A `Manual`/`Subscription` group produces only [`CatalogItemKind::Server`] rows and a
/// [`crate::GroupKind::Zapret`] group only [`CatalogItemKind::Zapret`] rows; mixing them is a
/// programming error, not a user scenario.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CatalogItemKind {
    Server(ServerSummary),
    Zapret(ZapretStrategySummary),
}

// ---------------------------------------------------------------------------------------------
// sha256 hex serialization
// ---------------------------------------------------------------------------------------------

mod sha256_hex {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::{hex_decode, hex_encode};

    pub(super) fn serialize<S: Serializer>(
        value: &[u8; 32],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex_encode(value))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[u8; 32], D::Error> {
        let raw = String::deserialize(deserializer)?;
        hex_decode(&raw).map_err(serde::de::Error::custom)
    }
}

fn hex_encode(bytes: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in bytes {
        out.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        out.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
    }
    out
}

fn hex_decode(raw: &str) -> Result<[u8; 32], String> {
    let bytes = raw.as_bytes();
    if bytes.len() != 64 {
        return Err(format!(
            "expected 64 hex characters for a sha256 digest, got {}",
            bytes.len()
        ));
    }
    let mut out = [0u8; 32];
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(format!(
            "expected an even number of hex characters, got {}",
            bytes.len()
        ));
    }
    for (slot, pair) in out.iter_mut().zip(pairs) {
        let high = hex_nibble(pair[0])?;
        let low = hex_nibble(pair[1])?;
        *slot = (high << 4) | low;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        other => Err(format!("invalid hex character {}", char::from(other))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str, seed: u8) -> AssetRef {
        AssetRef {
            sha256: [seed; 32],
            name: name.to_owned(),
            size: 1024,
        }
    }

    fn port(value: &str) -> PortSpec {
        PortSpec::new(value).expect("valid port spec")
    }

    fn udp_profile() -> ZapretProfile {
        ZapretProfile {
            name: "p1-udp-443".into(),
            filter: FilterSet {
                proto: Proto::Udp,
                ports: vec![port("443")],
                l3: None,
                l7: Vec::new(),
                hostlist: vec![asset("list-general.txt", 1)],
                hostlist_exclude: vec![asset("list-exclude.txt", 2)],
                hostlist_domains: Vec::new(),
                hostlist_exclude_domains: Vec::new(),
                ipset: Vec::new(),
                ipset_exclude: vec![asset("ipset-exclude.txt", 3)],
            },
            ops: vec![Technique::Fake {
                repeats: Some(11),
                fooling: Vec::new(),
                any_protocol: false,
                tls_mod: None,
                badseq_increment: None,
                fake: FakePayloads {
                    quic: vec![FakePayload::Asset {
                        asset: asset("quic_initial_www_google_com.bin", 4),
                    }],
                    ..FakePayloads::default()
                },
            }],
            cutoff: None,
        }
    }

    fn tcp_profile() -> ZapretProfile {
        ZapretProfile {
            name: "p2-tcp-443".into(),
            filter: FilterSet {
                proto: Proto::Tcp,
                ports: vec![port("443")],
                l3: Some("ipv4".into()),
                l7: vec!["discord".into(), "stun".into()],
                hostlist: Vec::new(),
                hostlist_exclude: Vec::new(),
                hostlist_domains: vec!["discord.media".into()],
                hostlist_exclude_domains: vec!["fonts.googleapis.com".into()],
                ipset: vec![asset("ipset-all.txt", 5)],
                ipset_exclude: Vec::new(),
            },
            ops: vec![
                Technique::Fake {
                    repeats: Some(8),
                    fooling: vec![Fooling::Timestamp, Fooling::BadSeq],
                    any_protocol: true,
                    tls_mod: Some("rnd,dupsid,sni=www.google.com".into()),
                    badseq_increment: Some(1000),
                    fake: FakePayloads {
                        tls: vec![
                            FakePayload::Asset {
                                asset: asset("stun2.bin", 6),
                            },
                            FakePayload::Asset {
                                asset: asset("tls_clienthello_max_ru.bin", 7),
                            },
                        ],
                        http: vec![FakePayload::Asset {
                            asset: asset("tls_clienthello_max_ru.bin", 7),
                        }],
                        unknown: vec![FakePayload::Asset {
                            asset: asset("stun2.bin", 6),
                        }],
                        ..FakePayloads::default()
                    },
                },
                Technique::Multisplit {
                    split_pos: vec!["1".into(), "midsld".into()],
                    seqovl: Some(681),
                    seqovl_pattern: Some(asset("tls_clienthello_www_google_com.bin", 8)),
                    any_protocol: true,
                },
                Technique::FakedSplit {
                    repeats: Some(2),
                    fooling: vec![Fooling::BadSum],
                    any_protocol: false,
                    badseq_increment: Some(64),
                    pattern: Some(FakePayload::Literal {
                        bytes: "0x00".into(),
                    }),
                    split_pos: vec!["sniext+1".into()],
                },
                Technique::HostFakeSplit {
                    repeats: None,
                    fooling: vec![Fooling::Timestamp],
                    any_protocol: false,
                    host_mod: Some("altorder=1,host=www.google.com".into()),
                },
                Technique::IpId {
                    mode: IpIdMode::Zero,
                },
                Technique::SynData { any_protocol: true },
                Technique::Unknown {
                    key: "--dpi-desync-something-new".into(),
                    value: "42".into(),
                },
            ],
            cutoff: Some("n4".into()),
        }
    }

    fn full_spec() -> ZapretStrategySpec {
        ZapretStrategySpec {
            id: ZapretStrategyId::new(),
            name: "general-alt11".into(),
            description: Some("converted from general (ALT11).bat".into()),
            window: WindowSpec {
                tcp: vec![port("80"), port("443"), port("8443")],
                udp: vec![port("443"), port("50000-50100")],
                inbound: false,
            },
            profiles: vec![udp_profile(), tcp_profile()],
            hostlists: vec![asset("list-general.txt", 1)],
            payloads: vec![asset("stun2.bin", 6)],
            provenance: StrategyProvenance::BatConvert {
                source_file: "general (ALT11).bat".into(),
                upstream_tag: "1.10.3".into(),
            },
            engine: EngineFamily::Nfqws1,
            nfqws2: None,
            engine_compat: vec![
                EngineCompat {
                    engine: RawEngineKind::Winws,
                    version_req: ">=72".into(),
                },
                EngineCompat {
                    engine: RawEngineKind::Zapretd,
                    version_req: ">=0.2.0".into(),
                },
            ],
            ir_schema_version: IR_SCHEMA_VERSION,
        }
    }

    #[test]
    fn spec_json_round_trip_is_lossless() {
        let spec = full_spec();
        let encoded = serde_json::to_string(&spec).expect("serialize spec");
        let decoded: ZapretStrategySpec = serde_json::from_str(&encoded).expect("deserialize spec");
        assert_eq!(spec, decoded);
    }

    #[test]
    fn repeated_fake_tls_values_survive_the_round_trip() {
        // ALT11 passes --dpi-desync-fake-tls twice in one profile; the reference TOML schema keeps
        // only one value, so the IR must not be the place where the second one disappears.
        let spec = full_spec();
        let encoded = serde_json::to_string(&spec).expect("serialize spec");
        let decoded: ZapretStrategySpec = serde_json::from_str(&encoded).expect("deserialize spec");
        let Technique::Fake { fake, .. } = &decoded.profiles[1].ops[0] else {
            panic!("expected a fake technique");
        };
        assert_eq!(fake.tls.len(), 2);
        assert_eq!(
            fake.tls[1],
            FakePayload::Asset {
                asset: asset("tls_clienthello_max_ru.bin", 7)
            }
        );
    }

    #[test]
    fn optional_knobs_are_omitted_so_absent_and_default_stay_distinguishable() {
        // An absent winws knob is not the same as an explicit value, so `None` must survive as an
        // omitted key rather than being flattened into a sentinel like `0` or `""`.
        let technique = Technique::Fake {
            repeats: None,
            fooling: Vec::new(),
            any_protocol: false,
            tls_mod: None,
            badseq_increment: None,
            fake: FakePayloads::default(),
        };
        let encoded = serde_json::to_string(&technique).expect("serialize technique");
        assert!(!encoded.contains("\"repeats\""), "{encoded}");
        assert!(!encoded.contains("\"tls_mod\""), "{encoded}");
        let decoded: Technique = serde_json::from_str(&encoded).expect("deserialize technique");
        assert_eq!(technique, decoded);
    }

    #[test]
    fn fake_payloads_cover_every_spelling_the_corpus_uses() {
        // Grounded in the pinned corpus: `!` appears in `general (FAKE TLS AUTO).bat`, `0x…` in
        // `general (ALT).bat` and `general (FAKE TLS AUTO).bat`, and `@file` in all 22 files. All
        // three must survive a serde round trip, in order, without collapsing into one another.
        let payloads = FakePayloads {
            tls: vec![
                FakePayload::BuiltIn,
                FakePayload::Literal {
                    bytes: "0x00000000".into(),
                },
                FakePayload::Asset {
                    asset: asset("stun2.bin", 9),
                },
            ],
            ..FakePayloads::default()
        };
        let encoded = serde_json::to_string(&payloads).expect("serialize payloads");
        assert!(encoded.contains("\"source\":\"built_in\""), "{encoded}");
        assert!(encoded.contains("\"source\":\"literal\""), "{encoded}");
        assert!(encoded.contains("\"source\":\"asset\""), "{encoded}");
        let decoded: FakePayloads = serde_json::from_str(&encoded).expect("deserialize payloads");
        assert_eq!(decoded, payloads);
        assert_eq!(decoded.tls.len(), 3, "order and count are significant");
    }

    #[test]
    fn port_spec_accepts_single_and_range_and_rejects_garbage() {
        assert_eq!(port("443").as_str(), "443");
        assert_eq!(port("50000-50100").as_str(), "50000-50100");
        for bad in ["", "0", "65536", "1-", "-1", "a", "5-3", "443 ", "1-2-3"] {
            assert!(
                PortSpec::new(bad).is_err(),
                "{bad:?} should have been rejected"
            );
        }
    }

    #[test]
    fn port_spec_deserialization_is_validated() {
        let parsed: Result<PortSpec, _> = serde_json::from_str("\"8443\"");
        assert_eq!(parsed.expect("valid").as_str(), "8443");
        let rejected: Result<PortSpec, _> = serde_json::from_str("\"0-1\"");
        assert!(rejected.is_err());
    }

    #[test]
    fn asset_ref_serializes_sha256_as_hex() {
        let reference = asset("x.bin", 0xab);
        let encoded = serde_json::to_string(&reference).expect("serialize asset");
        assert!(encoded.contains(&"ab".repeat(32)));
        let decoded: AssetRef = serde_json::from_str(&encoded).expect("deserialize asset");
        assert_eq!(reference, decoded);
    }

    #[test]
    fn asset_ref_rejects_short_or_non_hex_digests() {
        for bad in [
            "\"abc\"",
            "\"zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz\"",
        ] {
            let raw = format!("{{\"sha256\":{bad},\"name\":\"x\",\"size\":1}}");
            let decoded: Result<AssetRef, _> = serde_json::from_str(&raw);
            assert!(decoded.is_err(), "{bad} should have been rejected");
        }
    }

    #[test]
    fn store_file_name_is_the_hex_digest_and_never_the_asset_name() {
        let reference = asset("../../etc/passwd", 0x00);
        // The store name is a pure function of the digest, so an untrusted `name` cannot influence
        // where the bytes live even when it is itself unsafe.
        assert_eq!(reference.store_file_name(), "00".repeat(32));
        assert!(!reference.store_file_name().contains("passwd"));
    }

    #[test]
    fn only_plain_file_names_are_accepted_as_asset_names() {
        let accepted = [
            "list-general.txt",
            "quic_initial_4pda.to.bin",
            "a",
            "with space.txt",
        ];
        for name in accepted {
            assert!(is_safe_asset_name(name), "{name:?} must be accepted");
            assert!(asset(name, 1).has_safe_name(), "{name:?} must be accepted");
        }
        let rejected = [
            "",
            ".",
            "..",
            "../x",
            "../../etc/passwd",
            "a/b",
            "a\\b",
            "C:\\x",
            ":",
            "/abs",
            "\\abs",
            ".hidden",
            "trailing/",
            "nul\0byte",
        ];
        for name in rejected {
            assert!(!is_safe_asset_name(name), "{name:?} must be rejected");
            assert!(!asset(name, 1).has_safe_name(), "{name:?} must be rejected");
        }
        // The length bound is on the name, not on the digest.
        assert!(!is_safe_asset_name(&"a".repeat(256)));
        assert!(is_safe_asset_name(&"a".repeat(255)));
    }

    #[test]
    fn platform_mask_ops_behave_like_bitflags() {
        let mask = PlatformMask::WINDOWS | PlatformMask::LINUX;
        assert!(mask.contains(PlatformMask::WINDOWS));
        assert!(!mask.contains(PlatformMask::MACOS_DIVERT));
        assert!(mask.intersects(PlatformMask::LINUX | PlatformMask::MACOS_DIVERT));
        assert!(!mask.is_empty());
        assert!(PlatformMask::NONE.is_empty());
        assert_eq!(PlatformMask::from_bits_truncate(0xff), PlatformMask::ALL);
        let mut assigned = PlatformMask::NONE;
        assigned |= PlatformMask::MACOS_PROXY;
        assert_eq!(assigned.bits(), PlatformMask::MACOS_PROXY.bits());
    }

    #[test]
    fn seqovl_and_fake_make_a_strategy_raw_required() {
        let spec = full_spec();
        assert_eq!(spec.capability_tier(), CapabilityTier::RawRequired);
        assert!(spec.needs_raw_tier());
        // A fake payload is injected, so the degraded proxy transport cannot carry it.
        assert!(!spec.derived_platforms().contains(PlatformMask::MACOS_PROXY));
        assert!(
            spec.derived_platforms()
                .contains(PlatformMask::MACOS_DIVERT)
        );
    }

    #[test]
    fn a_pure_multisplit_strategy_stays_raw_supported_and_proxy_capable() {
        let mut spec = full_spec();
        spec.profiles.truncate(1);
        spec.profiles[0].filter.proto = Proto::Tcp;
        spec.profiles[0].ops = vec![Technique::Multisplit {
            split_pos: vec!["1".into()],
            seqovl: None,
            seqovl_pattern: None,
            any_protocol: false,
        }];
        assert_eq!(spec.capability_tier(), CapabilityTier::RawSupported);
        assert!(!spec.needs_raw_tier());
        assert!(spec.proxy_transport_capable());
        assert!(spec.derived_platforms().contains(PlatformMask::MACOS_PROXY));
    }

    #[test]
    fn seqovl_flips_a_multisplit_to_raw_required() {
        let mut spec = full_spec();
        spec.profiles.truncate(1);
        spec.profiles[0].filter.proto = Proto::Tcp;
        spec.profiles[0].ops = vec![Technique::Multisplit {
            split_pos: vec!["1".into()],
            seqovl: Some(664),
            seqovl_pattern: None,
            any_protocol: false,
        }];
        assert!(spec.needs_raw_tier());
        assert!(!spec.proxy_transport_capable());
    }

    #[test]
    fn whole_protocol_matching_is_never_proxy_capable() {
        let mut spec = full_spec();
        spec.profiles.truncate(1);
        spec.profiles[0].filter.proto = Proto::Any;
        spec.profiles[0].ops = vec![Technique::Tamper];
        assert_eq!(spec.capability_tier(), CapabilityTier::RawSupported);
        assert!(!spec.proxy_transport_capable());
    }

    #[test]
    fn unknown_technique_is_conservatively_raw_required() {
        let mut spec = full_spec();
        spec.profiles.truncate(1);
        spec.profiles[0].filter.proto = Proto::Tcp;
        spec.profiles[0].ops = vec![Technique::Unknown {
            key: "--dpi-desync-brand-new".into(),
            value: "1".into(),
        }];
        assert_eq!(spec.capability_tier(), CapabilityTier::RawRequired);
        assert!(!spec.proxy_transport_capable());
    }

    #[test]
    fn divert_only_techniques_stay_off_the_proxy_transport() {
        let mut spec = full_spec();
        spec.profiles.truncate(1);
        spec.profiles[0].filter.proto = Proto::Udp;
        spec.profiles[0].ops = vec![Technique::Udplen];
        assert_eq!(spec.capability_tier(), CapabilityTier::RawSupported);
        assert!(!spec.proxy_transport_capable());
        assert!(
            spec.derived_platforms()
                .contains(PlatformMask::MACOS_DIVERT)
        );
    }

    #[test]
    fn fooling_uses_the_wire_spellings() {
        let encoded = serde_json::to_string(&Fooling::BadSeq).expect("serialize fooling");
        assert_eq!(encoded, "\"badseq\"");
        let encoded = serde_json::to_string(&Fooling::DataNoAck).expect("serialize fooling");
        assert_eq!(encoded, "\"datanoack\"");
        let decoded: Fooling = serde_json::from_str("\"md5sig\"").expect("deserialize fooling");
        assert_eq!(decoded, Fooling::Md5Sig);
    }

    #[test]
    fn fooling_as_str_matches_the_serde_spelling() {
        // The backends write `Fooling::as_str()` into argv and TOML, so a rename attribute that this
        // table did not follow would put a token the engines do not know on the wire.
        for fooling in [
            Fooling::Timestamp,
            Fooling::Md5Sig,
            Fooling::BadSeq,
            Fooling::BadSum,
            Fooling::DataNoAck,
            Fooling::HopByHop,
            Fooling::HopByHop2,
        ] {
            let encoded = serde_json::to_string(&fooling).expect("serialize fooling");
            assert_eq!(
                encoded,
                format!("{:?}", fooling.as_str()),
                "for {fooling:?}"
            );
        }
    }

    #[test]
    fn catalog_item_kind_is_tagged_by_row_kind() {
        let summary = ZapretStrategySummary {
            id: ZapretStrategyId::new(),
            group_id: GroupId::new(),
            name: "general".into(),
            tier: CapabilityTier::RawRequired,
            platforms: PlatformMask::ALL,
            active: false,
            engine: EngineFamily::Nfqws1,
            last_test: None,
            last_test_at_ms: None,
            last_test_degree: None,
            update_rev: 1,
        };
        let encoded = serde_json::to_string(&CatalogItemKind::Zapret(summary))
            .expect("serialize catalog item");
        assert!(encoded.contains("\"kind\":\"zapret\""));
        let decoded: CatalogItemKind =
            serde_json::from_str(&encoded).expect("deserialize catalog item");
        assert!(matches!(decoded, CatalogItemKind::Zapret(_)));
    }

    #[test]
    fn engine_snapshot_defaults_to_idle() {
        let snapshot = ZapretEngineSnapshot::default();
        assert_eq!(snapshot.status, ZapretEngineStatus::Idle);
        let encoded = serde_json::to_string(&snapshot).expect("serialize snapshot");
        let decoded: ZapretEngineSnapshot =
            serde_json::from_str(&encoded).expect("deserialize snapshot");
        assert_eq!(snapshot, decoded);
    }

    #[test]
    fn provenance_round_trips_every_shape() {
        for provenance in [
            StrategyProvenance::Manual,
            StrategyProvenance::Imported,
            StrategyProvenance::BatConvert {
                source_file: "general.bat".into(),
                upstream_tag: "1.10.3".into(),
            },
        ] {
            let encoded = serde_json::to_string(&provenance).expect("serialize provenance");
            let decoded: StrategyProvenance =
                serde_json::from_str(&encoded).expect("deserialize provenance");
            assert_eq!(provenance, decoded);
        }
    }

    fn z2_call(func: &str, args: &[(&str, Option<&str>)]) -> Nfqws2Call {
        Nfqws2Call {
            func: func.to_owned(),
            args: args
                .iter()
                .map(|(key, value)| Nfqws2Arg {
                    key: (*key).to_owned(),
                    value: value.map(str::to_owned),
                })
                .collect(),
        }
    }

    fn z2_spec(program: Nfqws2Program) -> ZapretStrategySpec {
        ZapretStrategySpec {
            id: ZapretStrategyId::new(),
            name: "flowseal-z2".into(),
            description: None,
            window: WindowSpec::default(),
            profiles: Vec::new(),
            hostlists: Vec::new(),
            payloads: Vec::new(),
            provenance: StrategyProvenance::Pack {
                pack_id: "2026.10.1".into(),
                slug: "flowseal-z2-alt".into(),
                source: "zapretgui@abc123".into(),
                license: "MIT".into(),
                superseded: false,
            },
            engine_compat: Vec::new(),
            engine: EngineFamily::Nfqws2,
            nfqws2: Some(program),
            ir_schema_version: IR_SCHEMA_VERSION,
        }
    }

    /// A spec persisted before zapret2 has no `engine`/`nfqws2` keys, and must deserialise as the
    /// z1 strategy it was (handbook §6.1, `IR_SCHEMA_VERSION` unchanged).
    #[test]
    fn an_old_spec_round_trips_as_nfqws1() {
        let mut value = serde_json::to_value(full_spec()).expect("serialize");
        let object = value.as_object_mut().expect("an object");
        object.remove("engine");
        object.remove("nfqws2");
        let decoded: ZapretStrategySpec =
            serde_json::from_value(value).expect("deserialize without the new fields");
        assert_eq!(decoded.engine, EngineFamily::Nfqws1);
        assert!(decoded.nfqws2.is_none());
    }

    /// `display_name` and `from_display_name` are one spelling, and a container label is matched
    /// through them (`ADR-0086`): a value that went out under one engine and came back as the other
    /// would make a `z1` probe run through a `z2` exit.
    #[test]
    fn the_engine_display_name_reads_back_to_the_family_it_came_from() {
        for engine in [EngineFamily::Nfqws1, EngineFamily::Nfqws2] {
            assert_eq!(
                EngineFamily::from_display_name(engine.display_name()),
                Some(engine)
            );
        }
        // Anything else is unknown rather than a default: the two engines are not interchangeable.
        assert_eq!(EngineFamily::from_display_name("nfqws3"), None);
        assert_eq!(EngineFamily::from_display_name("NFQWS"), None);
        assert_eq!(EngineFamily::from_display_name(""), None);
    }

    #[test]
    fn engine_badges_and_platforms_follow_the_family() {
        assert_eq!(EngineFamily::Nfqws1.badge(), '1');
        assert_eq!(EngineFamily::Nfqws2.badge(), '2');
        assert_eq!(EngineFamily::Nfqws2.column_value(), "nfqws2");
        let spec = z2_spec(Nfqws2Program {
            lua: Vec::new(),
            globals: Vec::new(),
            blobs: Vec::new(),
            profiles: vec![Nfqws2Profile {
                name: "p".into(),
                filter: FilterSet {
                    proto: Proto::Tcp,
                    ports: vec![port("443")],
                    l3: None,
                    l7: Vec::new(),
                    hostlist: Vec::new(),
                    hostlist_exclude: Vec::new(),
                    hostlist_domains: Vec::new(),
                    hostlist_exclude_domains: Vec::new(),
                    ipset: Vec::new(),
                    ipset_exclude: Vec::new(),
                },
                steps: vec![Nfqws2Step::Desync {
                    call: z2_call("multisplit", &[]),
                }],
            }],
        });
        assert!(spec.validate().is_ok());
        assert_eq!(spec.capability_tier(), CapabilityTier::RawRequired);
        assert_eq!(spec.derived_platforms(), PlatformMask::LINUX);
    }

    #[test]
    fn validate_refuses_each_shape_the_compiler_must_not_see() {
        let program = || Nfqws2Program {
            lua: Vec::new(),
            globals: Vec::new(),
            blobs: Vec::new(),
            profiles: vec![Nfqws2Profile {
                name: "p".into(),
                filter: FilterSet {
                    proto: Proto::Tcp,
                    ports: vec![port("443")],
                    l3: None,
                    l7: Vec::new(),
                    hostlist: Vec::new(),
                    hostlist_exclude: Vec::new(),
                    hostlist_domains: Vec::new(),
                    hostlist_exclude_domains: Vec::new(),
                    ipset: Vec::new(),
                    ipset_exclude: Vec::new(),
                },
                steps: vec![Nfqws2Step::Desync {
                    call: z2_call("multisplit", &[]),
                }],
            }],
        };

        // V1: engine is nfqws2 but no program.
        let mut spec = z2_spec(program());
        spec.nfqws2 = None;
        assert_eq!(spec.validate().unwrap_err().rule, StrategyRule::EngineShape);

        // V1: engine is nfqws1 but a program is present.
        let mut spec = z2_spec(program());
        spec.engine = EngineFamily::Nfqws1;
        assert_eq!(spec.validate().unwrap_err().rule, StrategyRule::EngineShape);

        // V3: an argument value with a colon.
        let mut program_v3 = program();
        program_v3.profiles[0].steps = vec![Nfqws2Step::Desync {
            call: z2_call("multisplit", &[("pos", Some("1:2"))]),
        }];
        assert_eq!(
            z2_spec(program_v3).validate().unwrap_err().rule,
            StrategyRule::ArgumentValue
        );

        // V4: duplicate blob names.
        let mut program_v4 = program();
        program_v4.blobs = vec![
            Nfqws2Blob {
                name: "b".into(),
                source: Nfqws2BlobSource::Hex { hex: "0x00".into() },
            },
            Nfqws2Blob {
                name: "b".into(),
                source: Nfqws2BlobSource::Hex { hex: "0x01".into() },
            },
        ];
        assert_eq!(
            z2_spec(program_v4).validate().unwrap_err().rule,
            StrategyRule::BlobUnique
        );

        // V5: `blob` names an undeclared blob.
        let mut program_v5 = program();
        program_v5.profiles[0].steps = vec![Nfqws2Step::Desync {
            call: z2_call("fake", &[("blob", Some("missing"))]),
        }];
        assert_eq!(
            z2_spec(program_v5).validate().unwrap_err().rule,
            StrategyRule::BlobReference
        );

        // V6: `--out-range` outside the manual's grammar.
        let mut program_v6 = program();
        program_v6.profiles[0].steps = vec![Nfqws2Step::OutRange {
            range: "nonsense".into(),
        }];
        assert_eq!(
            z2_spec(program_v6).validate().unwrap_err().rule,
            StrategyRule::RangeGrammar
        );
        // …and the valid spellings are accepted. Every token here was run through the pinned
        // `nfqws2` and accepted; every token in the refusal list was run through it and rejected.
        for range in [
            "a", "x", "d1-d1", "-d10", "d1-", "d5<d25", "n1-n3", "b1-d2", "n5-s2",
        ] {
            assert!(is_range_token(range), "{range} should be accepted");
        }
        // A single `dN` is **not** a range. The engine returns `invalid packet range value` for it,
        // so accepting it here would produce a bundle that starts and then dies — measured, not
        // inferred from the manual.
        for range in ["", "q1", "1-2", "d1-d2-d3", "d1", "d", "d-d", "d1-d", "n-d"] {
            assert!(!is_range_token(range), "{range} should be refused");
        }
    }

    #[test]
    fn hex_bytes_are_bounded_and_typed() {
        assert!(is_hex_bytes("0x00"));
        assert!(is_hex_bytes("0Xff"));
        assert!(!is_hex_bytes("0x"));
        assert!(!is_hex_bytes("00"));
        assert!(!is_hex_bytes(&format!("0x{}", "a".repeat(130))));
    }

    /// The tier is engaged in four of the six states, and the two it is not are the two in which
    /// nothing is steering. `Stopping` counts, because the packet filter is loaded for part of that
    /// window and a caller asking "is it still in the path?" has to be allowed to say yes.
    #[test]
    fn the_tier_is_engaged_in_every_state_but_idle_and_failed() {
        assert!(!ZapretEngineStatus::Idle.is_engaged());
        assert!(!ZapretEngineStatus::Failed.is_engaged());
        for status in [
            ZapretEngineStatus::Armed,
            ZapretEngineStatus::Starting,
            ZapretEngineStatus::Running,
            ZapretEngineStatus::Stopping,
        ] {
            assert!(status.is_engaged(), "{status:?} holds the path");
        }
    }
}
