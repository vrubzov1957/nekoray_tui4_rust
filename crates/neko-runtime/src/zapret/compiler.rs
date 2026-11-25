//! The strategy compiler: a [`ZapretStrategySpec`] in, an engine-shaped configuration out.
//!
//! This is the output half of the zapret track (handbook §11.2). It is a **pure function**: it
//! never touches the filesystem, never starts a process and never consults the environment. Writing
//! the TOML document, materialising the assets and spawning the engine are the supervisor's job
//! (handbook §11.4), and keeping that boundary sharp is what makes every rule below testable
//! without a root shell or a real DPI middlebox.
//!
//! # Three targets, two shapes
//!
//! | [`CompileTarget`] | Platform | Shape | Engine |
//! |---|---|---|---|
//! | [`CompileTarget::WinwsArgv`] | Windows | argv | `winws` (Windivert) |
//! | [`CompileTarget::NfqwsArgv`] | Linux | argv | `nfqws` (nfqueue) |
//! | [`CompileTarget::ZapretdToml`] | macOS | TOML | `zapretd` |
//!
//! `winws` and `nfqws` are the same upstream source built against different capture layers
//! (`bol-van/zapret`, `nfq/nfqws.c`), so they share one argv backend that differs in exactly one
//! place: the capture window. On Windows it is `--wf-tcp`/`--wf-udp`; on Linux those flags do not
//! exist at all (`#ifdef __CYGWIN__`) and the window is an nftables rule the supervisor installs,
//! with `--qnum` selecting the queue. The window is therefore emitted for
//! [`CompileTarget::WinwsArgv`] only — and it is **not** silently dropped for
//! [`CompileTarget::NfqwsArgv`], which is why [`CompiledArgv`] documents the handover explicitly.
//!
//! # Every incompatibility at once, never just the first
//!
//! [`compile`] returns *all* the fields a target cannot express, because the caller — not the
//! compiler — decides whether that is fatal (handbook §11.2). A caller cannot make that decision
//! from a truncated list, so the compiler never stops at the first problem. [`CompileError`] is the
//! fatal channel and carries no configuration; the non-fatal channel is `dropped`, which lives on
//! the payload and exists because some targets are *routinely* narrower than the IR (see below).
//!
//! # Why `dropped` exists at all
//!
//! Handbook §11.2 models `Result<CompiledZapretConfig, CompileError>` with no room for "compiled,
//! but not exactly what you asked for". The `zapretd` TOML schema needs that room: it is narrower
//! than the IR in two places, and the narrowing is *routine* rather than exotic — 10 of the 21
//! strategies in the golden corpus hit it. Treating those as fatal would refuse most of the shipped
//! catalog, so they are reported on the success path instead. That is also what handbook §9.3
//! ("`Enable` never degrades silently") requires: a strategy that will run *almost* as written is
//! still something the user has to be told about. See `docs/architecture/zapret-bootstrap-z3.md`.
//!
//! # The TOML schema is a hard contract, not a convention
//!
//! `zapretd` (`naladwepo/zapret-for-mac`) loads strategies with `github.com/BurntSushi/toml`, and
//! `internal/strategy/load.go` inspects `MetaData.Undecoded()`: **any key its Go structs do not
//! declare makes the file fail to load**. The mirrors at the bottom of this file therefore write
//! exactly the declared schema and nothing else, and a unit test asserts the emitted key set
//! against a second, independent transcription of the consumer's schema.
//!
//! # Refusing beats emitting something that means something else
//!
//! Where a target genuinely cannot express a technique the compiler reports an
//! [`IncompatibleField`] rather than emitting a configuration that quietly does less. The set of
//! such techniques is **target-specific**, which is the point of [`CompileTarget`]:
//!
//! | IR | `zapretd` TOML | `winws`/`nfqws` argv |
//! |---|---|---|
//! | [`Technique::Tamper`] | refused — `checkOpNeeds` rejects a `tamper` op with no mod key | `--dpi-desync=tamper`, a real mode |
//! | [`Technique::Unknown`] | refused — `zapretd` resolves `op` through a registry | passed through, and a `dpi-desync` escape hatch becomes a real mode |
//! | [`Technique::Block`] | `block`, a registered op | refused — blocking is an nftables rule, not a desync mode |
//! | [`Technique::TlsRec`] | `tlsrec`, a registered op | refused — `tlsrec` is a `tpws` feature, absent from `desync.c` |
//! | [`Technique::Dup`] | refused — no `dup` op in `zapretd`'s registry | `--dup`, `--dup-cutoff`, `--dup-fooling`, none of which is a mode |
//! | multi-valued fake payloads | collapsed to one per kind, reported in `dropped` | all of them, as repeated flags |
//!
//! One escape-hatch key is the exception to "passed through", and it is not a technique: see
//! [`RESERVED_PASSTHROUGH_FLAGS`]. It is *reported* rather than emitted, which is the same
//! discipline as the table above — an option whose value means something to a different component
//! must not be allowed to mean something else here.
//!
//! # Asset names are file names on purpose
//!
//! [`AssetRef::name`] goes into the configuration verbatim, because that is the only spelling the
//! engines accept: `zapretd` resolves a fake value against its `FakesDir` and hard-errors when the
//! file is missing, and `nfqws` resolves a relative path against its executable directory. Nothing
//! here touches the filesystem — materialising the assets under their names, and running the engine
//! where those names resolve, is the supervisor's job. The path-traversal rule of handbook §23 still
//! holds: `neko-import` only ever puts a validated plain file name into [`AssetRef::name`], and this
//! module never joins it with a directory.

use neko_domain::{
    AssetRef, ErrorCode, FakePayload, FakePayloads, FilterSet, Fooling, IpIdMode, PortSpec, Proto,
    PublicError, RawEngineKind, StrategyProvenance, Technique, WindowSpec as DomainWindow,
    ZapretProfile, ZapretStrategySpec,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt;
use std::path::Path;

// =============================================================================================
// The compiler's contract (handbook §11.2)
// =============================================================================================

/// Which engine a spec is being compiled for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompileTarget {
    /// Windows: `winws`, argv-shaped. The Windivert capture window travels in `--wf-tcp`/`--wf-udp`.
    WinwsArgv,
    /// Linux: `nfqws`, argv-shaped. The capture window is an nftables rule the supervisor installs,
    /// so it is deliberately absent from the argv — see [`CompiledArgv`].
    NfqwsArgv,
    /// Linux container: `nfqws2`, argv-shaped (handbook §9). A Lua program rather than a `Technique`
    /// list, and like [`Self::NfqwsArgv`] its capture window travels in the nftables rule, not the
    /// argv.
    Nfqws2Argv,
    /// macOS: a `zapretd` strategy TOML document.
    ZapretdToml,
}

impl CompileTarget {
    /// The target this build compiles for (ADR-0027 decision 2: one engine per build).
    ///
    /// This is the **only** place the platform picks a target, and it exists because the choice is
    /// otherwise invisible: [`compile`] takes the target as a parameter, so a caller that guessed
    /// would fail with "engine unavailable" — which reads as a missing file rather than as a wrong
    /// target. Pairing the answer with [`crate::zapret::host::HostEngine`] makes the two halves of
    /// that decision one decision; `host`'s own tests assert they agree.
    ///
    /// It deliberately does **not** consult whether an engine is actually installed. On Windows this
    /// answers [`Self::WinwsArgv`] while `HostEngine` still refuses with bootstrap step Z5, and that
    /// pairing is correct: the target is known and the *engine* is what is missing, so the error
    /// names the step that will add it instead of blaming the target.
    ///
    /// The arms mirror `HostEngine`'s exactly, including the "not Linux, not macOS" one that stands
    /// in for the Z5 platform. A platform outside that set cannot reach this answer: `HostEngine`
    /// refuses to be constructed there before any target is used.
    #[must_use]
    pub const fn host() -> Self {
        #[cfg(target_os = "linux")]
        {
            Self::NfqwsArgv
        }
        #[cfg(target_os = "macos")]
        {
            Self::ZapretdToml
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            Self::WinwsArgv
        }
    }

    /// The engine this target feeds.
    ///
    /// The correspondence is 1:1 by decision, not by coincidence (ADR-0027): a target that did not
    /// name a distinct engine would make "which backend runs this?" a second, drifting mapping.
    #[must_use]
    pub const fn engine(self) -> RawEngineKind {
        match self {
            Self::WinwsArgv => RawEngineKind::Winws,
            // `nfqws` and `nfqws2` are both the Linux raw tier; `RawEngineKind` names the tier, not
            // the handler binary, so both map here. The engine a container exit starts is chosen
            // from the strategy's `EngineFamily` (handbook decision X2), not from this method.
            Self::NfqwsArgv | Self::Nfqws2Argv => RawEngineKind::Nfqws,
            Self::ZapretdToml => RawEngineKind::Zapretd,
        }
    }

    /// `true` when the target is fed a command line rather than a document.
    #[must_use]
    pub const fn is_argv(self) -> bool {
        matches!(self, Self::WinwsArgv | Self::NfqwsArgv | Self::Nfqws2Argv)
    }

    /// `true` when the target runs the nfqueue engine (either family).
    #[must_use]
    pub const fn is_nfqueue(self) -> bool {
        matches!(self, Self::NfqwsArgv | Self::Nfqws2Argv)
    }
}

/// A field a [`CompileTarget`] cannot express.
///
/// `profile` locates the field as `<strategy> / profile <n> (<name>)`, because a report is also
/// shown outside the strategy it came from (a catalog-wide "which strategies can run here?" view),
/// where a bare profile name would be ambiguous. `op` is `<index> (<label>)` and is **empty** for a
/// profile-level field such as a port filter. `reason` says what the target cannot do and, where one
/// exists, what it accepts instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncompatibleField {
    /// `<strategy> / profile <n> (<name>)`.
    pub profile: String,
    /// `<index> (<label>)`, or empty for a profile-level field.
    pub op: String,
    /// What the target cannot express, in the terms of the knob at fault.
    pub reason: String,
}

impl fmt::Display for IncompatibleField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.op.is_empty() {
            write!(f, "{}: {}", self.profile, self.reason)
        } else {
            write!(f, "{}, op {}: {}", self.profile, self.op, self.reason)
        }
    }
}

/// Why a spec could not be compiled at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    /// **Every** field this target cannot express, not just the first one found.
    pub incompatible: Vec<IncompatibleField>,
    /// Set when the failure is a defect in this module rather than anything about the input — the
    /// only case being a TOML document that will not serialise, which would mean a mirror below has
    /// become unserialisable. Kept separate so the caller can answer `500` rather than `422`.
    pub internal: Option<String>,
    /// The wire error code the caller should report.
    ///
    /// Always [`ErrorCode::ZapretIncompatibleField`] except for a `nfqws2` strategy naming a Lua
    /// function the pinned index does not hold, which is [`ErrorCode::ZapretLuaUnknownFunction`]
    /// (handbook §6.3 X3) — a distinct hint (`run nekotui doctor`, rebuild the image) rather than
    /// the generic "this engine cannot express that".
    pub code: ErrorCode,
}

impl CompileError {
    /// A refusal caused by the input.
    #[must_use]
    fn refused(incompatible: Vec<IncompatibleField>) -> Self {
        Self {
            incompatible,
            internal: None,
            code: ErrorCode::ZapretIncompatibleField,
        }
    }

    /// A refusal caused by the input with a specific wire code.
    #[must_use]
    fn refused_as(code: ErrorCode, incompatible: Vec<IncompatibleField>) -> Self {
        Self {
            incompatible,
            internal: None,
            code,
        }
    }

    /// A defect in this module.
    fn internal(detail: impl Into<String>) -> Self {
        Self {
            incompatible: Vec::new(),
            internal: Some(detail.into()),
            code: ErrorCode::Internal,
        }
    }

    /// The fields the target could not express. Empty for a defect.
    #[must_use]
    pub fn fields(&self) -> &[IncompatibleField] {
        &self.incompatible
    }
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(internal) = &self.internal {
            return write!(f, "the strategy compiler is defective: {internal}");
        }
        write!(
            f,
            "{} field(s) this engine cannot express",
            self.incompatible.len()
        )?;
        for field in &self.incompatible {
            write!(f, "; {field}")?;
        }
        Ok(())
    }
}

impl std::error::Error for CompileError {}

impl From<CompileError> for PublicError {
    fn from(error: CompileError) -> Self {
        if let Some(internal) = error.internal {
            return Self::new(
                ErrorCode::Internal,
                "the strategy compiler could not render this strategy",
            )
            .detail(internal);
        }
        let detail = error
            .incompatible
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        Self::new(
            error.code,
            format!(
                "this strategy cannot be expressed for the selected engine: {} field(s)",
                error.incompatible.len()
            ),
        )
        .detail(detail)
    }
}

/// What a target produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompiledZapretConfig {
    /// A command line, **without** the engine's own path: the supervisor prepends that, together
    /// with the process-level flags a strategy has no opinion about (`--qnum`, `--daemon`,
    /// `--pidfile`, `--user`).
    Argv(CompiledArgv),
    /// A ready `zapretd` strategy document. The compiler does not write it to disk — that is the
    /// supervisor's job (handbook §11.4).
    Toml(CompiledToml),
}

impl CompiledZapretConfig {
    /// The target this configuration was produced for.
    #[must_use]
    pub const fn target(&self) -> CompileTarget {
        match self {
            Self::Argv(compiled) => compiled.target,
            Self::Toml(_) => CompileTarget::ZapretdToml,
        }
    }

    /// The strategy's capture window, for the targets that cannot spell it into their output.
    ///
    /// `Some` for every argv target — including `WinwsArgv`, where the same data is also in the
    /// `--wf-tcp`/`--wf-udp` flags — because a caller must not have to branch on the target to find
    /// out whether the window is reachable. `None` for [`CompileTarget::ZapretdToml`], where the
    /// window is already a `[window]` table in the document and there is nothing to hand over.
    #[must_use]
    pub const fn window(&self) -> Option<&DomainWindow> {
        match self {
            Self::Argv(compiled) => Some(&compiled.window),
            Self::Toml(_) => None,
        }
    }

    /// The files the engine has to find before this can run.
    ///
    /// `Some` for every target, but the two targets need *different things done* with the list, and
    /// the difference is worth stating because it is the reason the field exists at all:
    ///
    /// * An **argv** engine (`nfqws`, `winws`) has no directory of its own: it opens `AssetRef::name`
    ///   relative to its working directory. The caller must therefore materialise these files **under
    ///   those names** in the directory the engine is launched in.
    /// * The **daemon** (`zapretd`) reads a document, and resolves a bare list or fake name against
    ///   its own data directory — which is root-owned, so an unprivileged process cannot put anything
    ///   there. The caller must therefore materialise these files anywhere it *can* write, and then
    ///   rebase the document's references onto that directory with [`rebase_assets`]. See ADR-0029 §2.
    ///
    /// The list is [`referenced_assets`](crate::zapret::referenced_assets) of the spec the
    /// configuration was compiled from. It is deliberately *not* filtered by [`Self::dropped`]: a
    /// dropped knob's asset is still staged, which costs an unused file in the run directory and can,
    /// in the narrow case of a dropped op whose asset is missing from the catalog, refuse an
    /// activation that would have worked. Filtering would mean the compiler tracked which flag each
    /// asset was emitted for — state it does not have and would have to grow in every branch of the
    /// emitter — to avoid a case that the pinned corpus does not contain.
    #[must_use]
    pub fn assets(&self) -> Option<&[neko_domain::AssetRef]> {
        match self {
            Self::Argv(compiled) => Some(&compiled.assets),
            Self::Toml(compiled) => Some(&compiled.assets),
        }
    }

    /// `true` when the engine will run exactly what the IR says.
    #[must_use]
    pub fn is_lossless(&self) -> bool {
        match self {
            Self::Argv(compiled) => compiled.is_lossless(),
            Self::Toml(compiled) => compiled.is_lossless(),
        }
    }

    /// The fields this target could not express even though it produced a usable configuration.
    #[must_use]
    pub fn dropped(&self) -> &[IncompatibleField] {
        match self {
            Self::Argv(compiled) => &compiled.dropped,
            Self::Toml(compiled) => &compiled.dropped,
        }
    }
}

/// A compiled command line, plus the record of what the target could not carry.
///
/// # The window is carried, not dropped
///
/// `--wf-tcp`/`--wf-udp`/`--wf-l3`/`--wf-raw` are Windows-only in `nfq/nfqws.c` (`#ifdef
/// __CYGWIN__`). On Linux the capture window is a firewall rule of the form
/// `... queue num $QNUM bypass`, and `--qnum` — not a `--wf-*` flag — selects the queue, so the rule
/// cannot be expressed as argv at all. [`Self::window`] is therefore how the window reaches the
/// caller: it is neither emitted (impossible) nor a `dropped` entry (nothing was lost) — it changed
/// hands, and that field *is* the handover. Without it the promise would be unkeepable, because no
/// caller of this function sees the [`ZapretStrategySpec`] the window came from.
///
/// The field is present for every argv target, including [`CompileTarget::WinwsArgv`] where the same
/// data is *also* spelled into `--wf-tcp`/`--wf-udp`. Carrying it uniformly means a caller does not
/// have to branch on the target to find out whether the window is reachable, and
/// `the_window_field_agrees_with_the_windows_argv` is what stops the two spellings from drifting.
///
/// # Asset names resolve against the engine's working directory
///
/// Fake payloads, hostlists and ipsets travel as plain file names (see the module docs). The caller
/// must run the engine from — or point its executable directory at — the directory where those names
/// were materialised, or the engine will fail to find them. [`Self::assets`] is the list of names
/// that directory has to contain, so the caller does not have to re-derive it from `argv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledArgv {
    /// Which argv target produced this, so the caller knows which engine to run.
    pub target: CompileTarget,
    /// The strategy's own flags, in a stable order. No program name, no process-level flags.
    pub argv: Vec<OsString>,
    /// The strategy's global capture window (handbook §6.3), which no argv flag can carry on Linux.
    ///
    /// A caller running this argv against `nfqws` must build the `queue num` rule from it, because the
    /// engine binds a queue but never creates one. An empty window means the strategy declared none.
    pub window: DomainWindow,
    /// The files this argv refers to by name, for the caller to stage. See
    /// [`CompiledZapretConfig::assets`].
    pub assets: Vec<neko_domain::AssetRef>,
    /// One entry per knob the target could not express. Empty when the projection was lossless.
    pub dropped: Vec<IncompatibleField>,
}

impl CompiledArgv {
    /// `true` when the projection dropped nothing.
    #[must_use]
    pub fn is_lossless(&self) -> bool {
        self.dropped.is_empty()
    }
}

/// A compiled `zapretd` strategy document, plus the record of what the schema could not carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledToml {
    /// The TOML document, ready to be written next to the other strategy files.
    pub toml: String,
    /// The files the document refers to by name, for the caller to stage. See
    /// [`CompiledZapretConfig::assets`].
    pub assets: Vec<neko_domain::AssetRef>,
    /// One entry per knob the schema could not express. Empty when the projection was lossless.
    pub dropped: Vec<IncompatibleField>,
}

impl CompiledToml {
    /// `true` when the projection dropped nothing, so the engine will run exactly what the IR says.
    #[must_use]
    pub fn is_lossless(&self) -> bool {
        self.dropped.is_empty()
    }
}

/// Compile `spec` for `target`.
///
/// # Errors
///
/// Returns [`CompileError`] when the target cannot express something in `spec`. The error carries
/// **all** such fields, not the first one, so a caller can decide refuse-versus-warn on the complete
/// picture. A successful result may still carry [`CompiledZapretConfig::dropped`] when the target
/// can run the strategy but not exactly as written.
pub fn compile(
    spec: &ZapretStrategySpec,
    target: CompileTarget,
) -> Result<CompiledZapretConfig, CompileError> {
    // The engine is a property of the strategy, and the two families are not interchangeable: a z1
    // strategy cannot be handed a Lua program it does not have, and a z2 strategy cannot be handed a
    // `Technique` list it does not have. Refusing here, once, keeps the two backends from having to
    // defend against each other's specs (handbook §9.1).
    match (spec.engine, target) {
        (neko_domain::EngineFamily::Nfqws2, CompileTarget::Nfqws2Argv) => {}
        (neko_domain::EngineFamily::Nfqws1, CompileTarget::Nfqws2Argv) => {
            return Err(CompileError::refused(vec![IncompatibleField {
                profile: spec.name.clone(),
                op: String::new(),
                reason: "a zapret (nfqws1) strategy cannot be compiled as an nfqws2 program"
                    .to_owned(),
            }]));
        }
        (neko_domain::EngineFamily::Nfqws2, other) => {
            return Err(CompileError::refused(vec![IncompatibleField {
                profile: spec.name.clone(),
                op: String::new(),
                reason: format!(
                    "a zapret2 (nfqws2) strategy does not compile for {other:?}; it runs only in \
                     the container exit"
                ),
            }]));
        }
        (neko_domain::EngineFamily::Nfqws1, _) => {}
    }
    let mut report = Report::default();
    let payload = match target {
        CompileTarget::Nfqws2Argv => {
            let argv = crate::zapret::compile_nfqws2::compile(
                spec,
                crate::zapret::lua_index::LuaIndex::embedded(),
                &mut report,
            );
            if !report.fatal.is_empty() {
                return Err(CompileError::refused_as(
                    report.code.unwrap_or(ErrorCode::ZapretIncompatibleField),
                    report.fatal,
                ));
            }
            CompiledZapretConfig::Argv(CompiledArgv {
                target,
                argv,
                window: spec.window.clone(),
                assets: crate::zapret::referenced_assets(spec)
                    .into_iter()
                    .cloned()
                    .collect(),
                dropped: report.dropped,
            })
        }
        CompileTarget::ZapretdToml => {
            let file = compile_toml(spec, &mut report);
            if !report.fatal.is_empty() {
                return Err(CompileError::refused(report.fatal));
            }
            let toml = toml::to_string(&file)
                .map_err(|error| CompileError::internal(error.to_string()))?;
            CompiledZapretConfig::Toml(CompiledToml {
                toml,
                // The same scan the argv branch performs, and for the same reason: the caller has to
                // stage these files before the daemon can load the document. See `assets()`.
                assets: crate::zapret::referenced_assets(spec)
                    .into_iter()
                    .cloned()
                    .collect(),
                dropped: report.dropped,
            })
        }
        CompileTarget::WinwsArgv | CompileTarget::NfqwsArgv => {
            let argv = compile_argv(spec, target, &mut report);
            if !report.fatal.is_empty() {
                return Err(CompileError::refused(report.fatal));
            }
            CompiledZapretConfig::Argv(CompiledArgv {
                target,
                argv,
                window: spec.window.clone(),
                // The same scan the importer uses to decide what a strategy needs, taken here so that
                // the handover travels with the configuration instead of being re-derived by every
                // caller. See `CompiledZapretConfig::assets` for why it is not filtered by `dropped`.
                assets: crate::zapret::referenced_assets(spec)
                    .into_iter()
                    .cloned()
                    .collect(),
                dropped: report.dropped,
            })
        }
    };
    Ok(payload)
}

// =============================================================================================
// The daemon's asset handover
// =============================================================================================

/// Rewrite every list and fake reference in a compiled `zapretd` document to an absolute path under
/// `asset_root` (ADR-0029 §2).
///
/// # Why this exists
///
/// [`compile`] writes bare names, because that is what the published corpus contains and the Z2
/// golden-parity test is a contract. But a bare name is resolved by the daemon against *its* data
/// directory, which the handbook puts at `/Library/Application Support/NekoTUI-Zapret` — created
/// root-owned by the installer, and therefore not writable by the process that has to activate a
/// strategy. The way out is that the daemon's loader accepts an **absolute** path for a list or a
/// fake and uses it as given (`internal/strategy/load.go`'s `resolveList`,
/// `internal/strategy/parse.go`'s `LoadFake`). So the caller stages the assets somewhere it can
/// write, and this function points the document at them.
///
/// # What is rewritten, and what is not
///
/// Rewritten: the four list fields on every profile's filter, and the file-shaped fake references —
/// an op's `pattern`/`seqovl_pattern`/`udplen_pattern` and the seven fields of its `fake` table.
///
/// Not rewritten, because they are not file names:
///
/// * `!`, the loader's own built-in `ClientHello`.
/// * `0x…`, an inline literal.
/// * anything already absolute, so calling this twice is a no-op rather than a double prefix.
///
/// The `+N@name`/`@name` spellings upstream's loader also accepts cannot appear here: the IR has no
/// source for a fake offset (the importer refuses `--dpi-desync-fake-*-mod` and friends), so no
/// compiled document contains one. If that ever changes, this function has to learn the spelling —
/// which is why the refusal to guess is written down here rather than assumed.
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidArgument`] when `asset_root` is not absolute, and
/// [`ErrorCode::Internal`] when the document cannot be re-read — which means it did not come from
/// [`compile`], because this function's own round trip is exercised by a test.
pub fn rebase_assets(document: &str, asset_root: &Path) -> Result<String, PublicError> {
    if !asset_root.is_absolute() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the asset root must be an absolute path",
        ));
    }
    let mut file: File = toml::from_str(document).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "a compiled zapretd document could not be re-read for rebasing",
        )
        .detail(error.to_string())
    })?;

    for profile in &mut file.profile {
        let filter = &mut profile.filter;
        for list in [
            &mut filter.hostlist,
            &mut filter.hostlist_exclude,
            &mut filter.ipset,
            &mut filter.ipset_exclude,
        ] {
            for name in list.iter_mut() {
                *name = absolute(asset_root, name);
            }
        }
        if let Some(auto) = filter.hostlist_auto.as_mut() {
            *auto = absolute(asset_root, auto);
        }
        for op in &mut profile.ops {
            for field in [
                &mut op.pattern,
                &mut op.seqovl_pattern,
                &mut op.udplen_pattern,
            ] {
                if let Some(value) = field.as_mut() {
                    *value = rebase_fake(asset_root, value);
                }
            }
            let fake = &mut op.fake;
            for field in [
                &mut fake.tls,
                &mut fake.http,
                &mut fake.quic,
                &mut fake.syndata,
            ] {
                if let Some(value) = field.as_mut() {
                    *value = rebase_fake(asset_root, value);
                }
            }
            for list in [&mut fake.discord, &mut fake.stun, &mut fake.unknown_udp] {
                for value in list.iter_mut() {
                    *value = rebase_fake(asset_root, value);
                }
            }
        }
    }

    toml::to_string(&file).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "a rebased zapretd document could not be serialised",
        )
        .detail(error.to_string())
    })
}

/// One list file name, made absolute.
fn absolute(root: &Path, name: &str) -> String {
    if Path::new(name).is_absolute() {
        return name.to_owned();
    }
    root.join(name).display().to_string()
}

/// One fake reference, made absolute unless it is a built-in or a literal.
fn rebase_fake(root: &Path, value: &str) -> String {
    let trimmed = value.trim();
    if trimmed == "!" || trimmed.starts_with("0x") || trimmed.starts_with("0X") {
        return value.to_owned();
    }
    absolute(root, value)
}

// =============================================================================================
// Shared reporting
// =============================================================================================

/// What the compiler found on its way through a spec.
///
/// `fatal` makes [`compile`] fail; `dropped` rides along with a usable configuration. Keeping them
/// apart is what lets a target be "narrower than the IR" without being "unable to run it".
#[derive(Debug, Default)]
pub(super) struct Report {
    pub(super) fatal: Vec<IncompatibleField>,
    pub(super) dropped: Vec<IncompatibleField>,
    /// The wire code to report when `fatal` is non-empty; `None` means `ZapretIncompatibleField`.
    pub(super) code: Option<ErrorCode>,
}

impl Report {
    pub(super) fn fatal(&mut self, field: IncompatibleField) {
        self.fatal.push(field);
    }

    pub(super) fn drop_field(&mut self, field: IncompatibleField) {
        self.dropped.push(field);
    }
}

/// Returned by a knob reader *after* it has already recorded the refusal in the [`Report`].
///
/// It carries no payload on purpose: the reason is in the report, and a second copy here would be a
/// second thing to keep in sync. Its only job is to let callers propagate with `?`, which keeps a
/// reader that can refuse from having to hand back `Option<Option<T>>` — three states (absent, set,
/// refused) squeezed into a type that names only two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Refused;

/// Where a field sits, so a report can point at it instead of at the whole strategy.
#[derive(Debug, Clone, Copy)]
pub(super) struct ProfileAt<'a> {
    strategy: &'a str,
    index: usize,
    name: &'a str,
}

impl<'a> ProfileAt<'a> {
    /// Locate a field in `strategy`'s profile `index`.
    pub(super) fn new(strategy: &'a str, index: usize, name: &'a str) -> Self {
        Self {
            strategy,
            index,
            name,
        }
    }

    /// A field-level report. `op` is empty for a profile-level field.
    pub(super) fn field(&self, op: &str, reason: impl Into<String>) -> IncompatibleField {
        IncompatibleField {
            profile: format!("{} / profile {} ({})", self.strategy, self.index, self.name),
            op: op.to_owned(),
            reason: reason.into(),
        }
    }

    pub(super) fn fatal(&self, report: &mut Report, op: &str, reason: impl Into<String>) {
        report.fatal(self.field(op, reason));
    }

    pub(super) fn drop_field(&self, report: &mut Report, op: &str, reason: impl Into<String>) {
        report.drop_field(self.field(op, reason));
    }
}

/// How an op is named in a report.
fn op_label(technique: &Technique) -> &'static str {
    match technique {
        Technique::Tamper => "tamper",
        Technique::Unknown { .. } => "unknown",
        other => op_name(other).unwrap_or("unknown"),
    }
}

/// `<index> (<label>)` for a report, or an empty string at profile level.
fn op_at(index: usize, technique: &Technique) -> String {
    format!("{index} ({})", op_label(technique))
}

// =============================================================================================
// The `zapretd` TOML backend
// =============================================================================================

fn compile_toml(spec: &ZapretStrategySpec, report: &mut Report) -> File {
    let mut profiles = Vec::with_capacity(spec.profiles.len());
    for (index, profile) in spec.profiles.iter().enumerate() {
        let at = ProfileAt {
            strategy: &spec.name,
            index,
            name: &profile.name,
        };
        profiles.push(compile_profile(profile, at, report));
    }

    File {
        name: spec.name.clone(),
        description: spec.description.clone().unwrap_or_default(),
        source: source_of(spec),
        window: WindowSpec {
            tcp: port_tokens(&spec.window.tcp),
            udp: port_tokens(&spec.window.udp),
        },
        profile: profiles,
    }
}

fn compile_profile(profile: &ZapretProfile, at: ProfileAt<'_>, report: &mut Report) -> ProfileSpec {
    // `winws` gates `--dpi-desync-any-protocol` on the whole profile while the schema carries it per
    // op. `neko-import` refuses a profile whose flag no op can carry, and copies the flag onto every
    // op that has the field — so "some op carries it" is exactly the profile's value, and spreading
    // it back over every op reproduces both `winws` and the reference converter. It matters: an
    // `ip_id` op sitting next to an any-protocol `fake` must be any-protocol too.
    let any_protocol = profile.ops.iter().any(Technique::any_protocol);

    let mut ops = Vec::with_capacity(profile.ops.len());
    for (index, technique) in profile.ops.iter().enumerate() {
        if let Ok(op) = compile_op(technique, any_protocol, at, index, report) {
            ops.push(op);
        }
    }

    ProfileSpec {
        name: profile.name.clone(),
        cutoff: profile.cutoff.clone(),
        start: None,
        on_unsupported: None,
        filter: compile_filter(&profile.filter),
        ops,
    }
}

fn compile_filter(filter: &FilterSet) -> FilterSpec {
    FilterSpec {
        proto: match filter.proto {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
            Proto::Any => "any",
        }
        .to_owned(),
        ports: port_tokens(&filter.ports),
        l3: filter.l3.clone(),
        l7: filter.l7.clone(),
        hostlist: asset_names(&filter.hostlist),
        hostlist_domains: filter.hostlist_domains.clone(),
        hostlist_exclude: asset_names(&filter.hostlist_exclude),
        hostlist_exclude_domains: filter.hostlist_exclude_domains.clone(),
        hostlist_auto: None,
        ipset: asset_names(&filter.ipset),
        ipset_exclude: asset_names(&filter.ipset_exclude),
    }
}

fn compile_op(
    technique: &Technique,
    any_protocol: bool,
    at: ProfileAt<'_>,
    index: usize,
    report: &mut Report,
) -> Result<OpSpec, Refused> {
    let op = op_at(index, technique);
    let Some(name) = op_name(technique) else {
        at.fatal(
            report,
            &op,
            match technique {
                Technique::Unknown { key, value } => format!(
                    "{key}={value} has no op in zapretd's registry, and its loader rejects an op \
                     name it does not know; this strategy needs an engine the IR cannot target yet"
                ),
                // `dup` is a `nfqws` flag on the original-send path, not a registered `zapretd`
                // op, so there is nothing to name here either. Emitting it under some other op
                // would mean something different, which is worse than refusing.
                Technique::Dup { .. } => "duplicating the original packet is an nfqws flag \
                                           (`--dup`) with no op in zapretd's registry, so this \
                                           strategy needs the argv backend"
                    .to_owned(),
                _ => "a bare tamper op would forward the request unchanged, and IR v1 has no home \
                      for the mod keys that would make it do something"
                    .to_owned(),
            },
        );
        return Err(Refused);
    };

    let mut spec = OpSpec::new(name, any_protocol);
    apply_knobs(&mut spec, technique, at, &op, report)?;
    Ok(spec)
}

/// The `zapretd` op spelling for a technique, or `None` when the registry has no such op.
fn op_name(technique: &Technique) -> Option<&'static str> {
    Some(match technique {
        Technique::Fake { .. } => "fake",
        Technique::FakeKnown { .. } => "fakeknown",
        Technique::Rst { ack: false } => "rst",
        // `rst_ack` is not a spelling zapretd knows; its `--dpi-desync=rst_ack` equivalent is
        // registered as `rstack`.
        Technique::Rst { ack: true } => "rstack",
        Technique::SynData { .. } => "syndata",
        Technique::Block => "block",
        Technique::FakedSplit { .. } => "fakedsplit",
        Technique::FakedDisorder { .. } => "fakeddisorder",
        Technique::HostFakeSplit { .. } => "hostfakesplit",
        Technique::Multisplit { .. } => "multisplit",
        Technique::Multidisorder { .. } => "multidisorder",
        Technique::TlsRec => "tlsrec",
        Technique::Udplen => "udplen",
        Technique::IpFrag1 => "ipfrag1",
        Technique::IpFrag2 => "ipfrag2",
        Technique::HopByHop => "hopbyhop",
        Technique::DestOpt => "destopt",
        Technique::WsSize { .. } => "wssize",
        Technique::IpId { .. } => "ip_id",
        Technique::Tamper | Technique::Unknown { .. } | Technique::Dup { .. } => return None,
    })
}

/// Fill the schema op from the IR technique. `Err` means a fatal field was recorded.
fn apply_knobs(
    op: &mut OpSpec,
    technique: &Technique,
    at: ProfileAt<'_>,
    label: &str,
    report: &mut Report,
) -> Result<(), Refused> {
    match technique {
        // The `fake` family: the blob table, plus the knobs that only mean something beside it.
        Technique::Fake {
            repeats,
            fooling,
            tls_mod,
            badseq_increment,
            fake,
            ..
        } => {
            op.repeats = *repeats;
            op.fooling = fooling_tokens(fooling);
            op.tls_mod.clone_from(tls_mod);
            op.badseq_increment = badseq_token(*badseq_increment, at, label, report)?;
            op.fake = fake_spec(fake, at, label, report)?;
        }
        // Neither of these carries a knob: the op name is the whole meaning, so only the repeat count
        // survives.
        Technique::FakeKnown { repeats } | Technique::FakedDisorder { repeats } => {
            op.repeats = *repeats;
        }
        // The split family. `split_pos` becomes `pos`, which the loader treats as an opaque list of
        // nfqws position tokens, so the IR does not have to interpret `midsld` or `sniext+1`.
        Technique::FakedSplit {
            repeats,
            fooling,
            badseq_increment,
            pattern,
            split_pos,
            ..
        } => {
            op.repeats = *repeats;
            op.fooling = fooling_tokens(fooling);
            op.badseq_increment = badseq_token(*badseq_increment, at, label, report)?;
            // `pattern` is a blob, so it renders through the same spelling the fakes do — which is
            // also what `rebase_assets` expects of this field.
            op.pattern = match pattern {
                Some(payload) => Some(fake_value(payload, at, label, report)?),
                None => None,
            };
            op.pos.clone_from(split_pos);
        }
        Technique::HostFakeSplit {
            repeats,
            fooling,
            host_mod,
            ..
        } => {
            op.repeats = *repeats;
            op.fooling = fooling_tokens(fooling);
            op.r#mod = host_mod_table(host_mod.as_deref(), at, label, report)?;
        }
        Technique::Multisplit {
            split_pos,
            seqovl,
            seqovl_pattern,
            ..
        }
        | Technique::Multidisorder {
            split_pos,
            seqovl,
            seqovl_pattern,
            ..
        } => {
            op.pos.clone_from(split_pos);
            op.seqovl = *seqovl;
            op.seqovl_pattern = seqovl_pattern.as_ref().map(|asset| asset.name.clone());
        }
        // The op name carries the whole meaning: there is no knob to attach.
        Technique::Rst { .. }
        | Technique::SynData { .. }
        | Technique::Block
        | Technique::TlsRec
        | Technique::Udplen
        | Technique::IpFrag1
        | Technique::IpFrag2
        | Technique::HopByHop
        | Technique::DestOpt => {}
        Technique::WsSize { size, shift } => {
            op.wssize = Some(wssize_token(
                *size,
                *shift,
                WsSizeBound::Zapretd,
                at,
                label,
                report,
            )?);
        }
        Technique::IpId { mode } => op.mode = Some(ip_id_token(*mode).to_owned()),
        // Refused before this point, because the op name itself is unusable.
        Technique::Tamper | Technique::Unknown { .. } | Technique::Dup { .. } => {
            return Err(Refused);
        }
    }
    Ok(())
}

/// `zero` or `seq`; the IR has no variant for the engine's other two modes.
fn ip_id_token(mode: IpIdMode) -> &'static str {
    match mode {
        IpIdMode::Zero => "zero",
        IpIdMode::Seq => "seq",
    }
}

/// How tightly a `wssize` value is bounded.
///
/// The two consumers disagree, and the disagreement is real rather than an oversight: `zapretd`'s
/// `checkOpNeeds` rejects a zero size because the op would leave the window alone, while `nfqws`'s
/// `parse_ws_scale_factor` accepts `0` (`v < 0` is its only lower bound). Encoding that as a
/// parameter keeps each backend honest instead of picking one bound for both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WsSizeBound {
    /// `zapretd`: size in `1..=65535`, scale in `0..=255`.
    Zapretd,
    /// `nfqws`: size in `0..=65535`, scale in `0..=255`.
    Nfqws,
}

/// `"<size>[:<scale>]"`, bounded the way the named consumer bounds it.
fn wssize_token(
    size: u32,
    shift: Option<u32>,
    bound: WsSizeBound,
    at: ProfileAt<'_>,
    label: &str,
    report: &mut Report,
) -> Result<String, Refused> {
    // Both consumers read the size as two bytes, so the conversion *is* the upper-bound check; only
    // the lower bound differs, and `zapretd` is the one that rejects a zero size.
    let size_ok = match bound {
        WsSizeBound::Zapretd => size != 0 && u16::try_from(size).is_ok(),
        WsSizeBound::Nfqws => u16::try_from(size).is_ok(),
    };
    if !size_ok {
        let range = match bound {
            WsSizeBound::Zapretd => "1..=65535",
            WsSizeBound::Nfqws => "0..=65535",
        };
        at.fatal(
            report,
            label,
            format!("wssize size {size} is outside {range}, which is what the engine parses"),
        );
        return Err(Refused);
    }
    let Some(scale) = shift else {
        return Ok(size.to_string());
    };
    // Same trick for the scale: the conversion *is* the range check.
    let Ok(scale) = u8::try_from(scale) else {
        at.fatal(
            report,
            label,
            format!("wssize scale {scale} is outside 0..=255, which is what the engine parses"),
        );
        return Err(Refused);
    };
    Ok(format!("{size}:{scale}"))
}

/// The schema's `badseq_increment` is an `int32`; the IR's counter is unsigned.
///
/// `nfqws` reads the same knob through `parse_net32_signed`, so one bound serves both backends.
fn badseq_token(
    value: Option<u32>,
    at: ProfileAt<'_>,
    label: &str,
    report: &mut Report,
) -> Result<Option<i32>, Refused> {
    let Some(value) = value else {
        return Ok(None);
    };
    let Ok(value) = i32::try_from(value) else {
        at.fatal(
            report,
            label,
            format!(
                "badseq_increment {value} does not fit the engine's signed 32-bit field, so it would \
                 read a different number"
            ),
        );
        return Err(Refused);
    };
    Ok(Some(value))
}

/// Split `--dpi-desync-hostfakesplit-mod`'s raw value into the schema's `mod` table.
///
/// The flag's value is `key=value,key=value`; the reference converter writes the same pairs as a
/// table. `hostfakesplit` is the only op the IR can attach mod keys to, and it reads exactly `host`,
/// `altorder` and `midhost` — a key it does not read is a load error, so it is refused here.
/// `altorder` is additionally checked against the range the loader enforces for this op (0 or 1);
/// the two remaining values are opaque strings.
///
/// The argv backend does **not** need this: it re-emits the flag verbatim. The validation exists
/// because the TOML schema is a table with a closed key set, not because the value is suspicious.
fn host_mod_table(
    raw: Option<&str>,
    at: ProfileAt<'_>,
    label: &str,
    report: &mut Report,
) -> Result<Option<BTreeMap<String, String>>, Refused> {
    let Some(raw) = raw else {
        return Ok(None);
    };

    let mut table = BTreeMap::new();
    for entry in raw.split(',').filter(|entry| !entry.is_empty()) {
        let Some((key, value)) = entry.split_once('=') else {
            at.fatal(
                report,
                label,
                format!("hostfakesplit mod entry {entry:?} is not <key>=<value>"),
            );
            return Err(Refused);
        };
        match key {
            "host" | "midhost" => {}
            "altorder" => check_alt_order(value, at, label, report)?,
            other => {
                at.fatal(
                    report,
                    label,
                    format!(
                        "hostfakesplit does not read the mod key {other:?}; it reads host, altorder \
                         and midhost"
                    ),
                );
                return Err(Refused);
            }
        }
        table.insert(key.to_owned(), value.to_owned());
    }

    Ok(if table.is_empty() { None } else { Some(table) })
}

fn check_alt_order(
    value: &str,
    at: ProfileAt<'_>,
    label: &str,
    report: &mut Report,
) -> Result<(), Refused> {
    // `checkAltOrder`: hostfakesplit only has orderings 0 and 1.
    let Ok(order) = value.parse::<i64>() else {
        at.fatal(
            report,
            label,
            format!("hostfakesplit altorder {value:?} is not a number; use 0 or 1"),
        );
        return Err(Refused);
    };
    if (0..=1).contains(&order) {
        Ok(())
    } else {
        at.fatal(
            report,
            label,
            format!("hostfakesplit altorder {order} is outside 0..=1"),
        );
        Err(Refused)
    }
}

// =============================================================================================
// Fake payloads
// =============================================================================================

/// Project [`FakePayloads`] onto the schema's narrower `FakeSpec`, recording what it dropped.
///
/// `tls`, `http` and `quic` are a single `String` in the schema while the engine cycles every value
/// the source passed. The reference converter keeps the last one and writes a generated comment
/// about the rest; this does the same, into `dropped`. `unknown` has no key at all. The argv backend
/// has no such limit and emits every value.
fn fake_spec(
    payloads: &FakePayloads,
    at: ProfileAt<'_>,
    label: &str,
    report: &mut Report,
) -> Result<FakeSpec, Refused> {
    if !payloads.unknown.is_empty() {
        at.drop_field(
            report,
            label,
            format!(
                "--dpi-desync-fake-unknown was given {} value(s) ({}); the zapretd schema has no key \
                 for unknown-protocol payloads, so they were dropped",
                payloads.unknown.len(),
                describe_payloads(&payloads.unknown)
            ),
        );
    }

    Ok(FakeSpec {
        tls: single_payload("tls", &payloads.tls, at, label, report)?,
        http: single_payload("http", &payloads.http, at, label, report)?,
        quic: single_payload("quic", &payloads.quic, at, label, report)?,
        discord: all_payloads(&payloads.discord, at, label, report)?,
        stun: all_payloads(&payloads.stun, at, label, report)?,
        unknown_udp: all_payloads(&payloads.unknown_udp, at, label, report)?,
        // `syndata` is a `FakeSpec` key the reference sets from `--dpi-desync-fake-syndata`, which
        // IR v1 has no home for and `neko-import` therefore refuses. Nothing to project.
        syndata: None,
    })
}

/// A schema `String` field: the last value wins, and the rest is recorded as a drop.
fn single_payload(
    kind: &str,
    values: &[FakePayload],
    at: ProfileAt<'_>,
    label: &str,
    report: &mut Report,
) -> Result<Option<String>, Refused> {
    let Some((last, rest)) = values.split_last() else {
        return Ok(None);
    };
    if !rest.is_empty() {
        at.drop_field(
            report,
            label,
            format!(
                "--dpi-desync-fake-{kind} was given {} values ({}); the zapretd schema keeps one per \
                 op, so {} was written and {} dropped",
                values.len(),
                describe_payloads(values),
                describe_payload(last),
                describe_payloads(rest)
            ),
        );
    }
    Ok(Some(fake_value(last, at, label, report)?))
}

/// A schema `[]string` field: every value survives, in order.
fn all_payloads(
    values: &[FakePayload],
    at: ProfileAt<'_>,
    label: &str,
    report: &mut Report,
) -> Result<Vec<String>, Refused> {
    values
        .iter()
        .map(|payload| fake_value(payload, at, label, report))
        .collect()
}

fn describe_payloads(values: &[FakePayload]) -> String {
    values
        .iter()
        .map(describe_payload)
        .collect::<Vec<_>>()
        .join(", ")
}

/// One fake payload in the spelling the loaders understand.
///
/// Both consumers share this vocabulary: `!` is the built-in `ClientHello`, `0x…` is literal bytes
/// and anything else is a file name resolved against the fakes directory.
fn fake_value(
    payload: &FakePayload,
    at: ProfileAt<'_>,
    label: &str,
    report: &mut Report,
) -> Result<String, Refused> {
    Ok(match payload {
        // `!` is the loader's spelling for its own built-in ClientHello; `^!` is how a shell escapes
        // it, and `neko-import` already unescaped it.
        FakePayload::BuiltIn => "!".to_owned(),
        FakePayload::Literal { bytes } if bytes.starts_with("0x") => bytes.clone(),
        // Anything that is not `0x…` would be read as a file name to look up in the fakes
        // directory, which is not what a literal means.
        FakePayload::Literal { bytes } => {
            at.fatal(
                report,
                label,
                format!(
                    "fake payload literal {bytes:?} is not spelled 0x…; the engine would read it as \
                     a file name and look for a blob that does not exist"
                ),
            );
            return Err(Refused);
        }
        FakePayload::Asset { asset } => asset.name.clone(),
    })
}

fn describe_payload(payload: &FakePayload) -> String {
    match payload {
        FakePayload::BuiltIn => "\"!\"".to_owned(),
        FakePayload::Literal { bytes } => bytes.clone(),
        FakePayload::Asset { asset } => asset.name.clone(),
    }
}

/// [`Fooling::as_str`] is the same vocabulary the IR serialises, so the tokens go out verbatim.
fn fooling_tokens(fooling: &[Fooling]) -> Vec<String> {
    fooling
        .iter()
        .map(|value| value.as_str().to_owned())
        .collect()
}

// =============================================================================================
// The argv backend (`winws` on Windows, `nfqws` on Linux)
// =============================================================================================

/// The only way the two argv targets differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureWindow {
    /// Windows: `--wf-tcp`/`--wf-udp` carry the window, inside `#ifdef __CYGWIN__`.
    Windivert,
    /// Linux: the window is an nftables rule and there is no flag for it.
    Nfqueue,
}

/// `--filter-tcp=*` / `--filter-udp=*`: `pf_parse("*")` sets `from=1, to=0xFFFF`, i.e. every port.
///
/// An **empty** value is not a wildcard: `pf_parse("")` fails, so `--filter-tcp=` makes `nfqws`
/// print `Invalid port filter` and exit. The wildcard is the only correct spelling for "this
/// transport, any port", which is what a `PortSpec`-less filter means.
const ALL_PORTS: &str = "*";

/// The `--dpi-desync` mode names the argv engines accept, canonical spellings only.
///
/// Transcribed from `desync_mode_from_string` (`nfq/desync.c`, `bol-van/zapret` `v72.13`). The
/// parser also accepts four legacy aliases — `disorder` for `fakeddisorder`, `split` for
/// `fakedsplit`, `split2` for `multisplit` and `disorder2` for `multidisorder` — which are absent
/// here on purpose: this list is what the compiler is allowed to *emit*, and emitting the canonical
/// name is what keeps an argv diffable against the IR.
const DESYNC_MODES: &[&str] = &[
    "fake",
    "fakeknown",
    "rst",
    "rstack",
    "synack",
    "syndata",
    "fakedsplit",
    "fakeddisorder",
    "multisplit",
    "multidisorder",
    "hostfakesplit",
    "ipfrag1",
    "ipfrag2",
    "hopbyhop",
    "destopt",
    "udplen",
    "tamper",
];

/// The single-valued flags this backend can emit, in the order they go out.
///
/// The order is explicit so an argv is stable and diffable regardless of the order the ops happened
/// to arrive in. It is also load-bearing: a flag a knob sets but that is missing here would be
/// silently omitted, so a unit test drives every knob through the emitter and asserts each one
/// reaches the argv.
const ONCE_FLAG_ORDER: &[&str] = &[
    "--dpi-desync-repeats",
    "--dpi-desync-fooling",
    "--dpi-desync-split-pos",
    "--dpi-desync-split-seqovl",
    "--dpi-desync-split-seqovl-pattern",
    "--dpi-desync-fakedsplit-pattern",
    "--dpi-desync-hostfakesplit-mod",
    "--dpi-desync-badseq-increment",
    "--wssize",
    "--ip-id",
    // `--dup` and its two knobs. They are last because they are not a desync mode: nothing else in
    // this list is affected by them, and keeping them together is what makes an argv diffable.
    //
    // They are here because `collect_dup` sets them, and a flag a knob sets but that is missing from
    // this list is **silently omitted** — which is exactly what happened for one iteration: `Dup`
    // was added to the IR and `collect_dup` set the flags, but the list was not extended, so every
    // compiled argv for a `--dup` strategy lost the duplication and no test noticed. The guard test
    // below now carries a `Dup` op, so this cannot happen again.
    "--dup",
    "--dup-cutoff",
    "--dup-fooling",
];

/// The single-valued flags that go out **after** the repeatable fakes, and the one flag that lives
/// here goes here because the engine's parser is positional.
///
/// `--dpi-desync-fake-tls-mod` is not a profile setting. `nfq/nfqws.c:3028` gives every
/// `--dpi-desync-fake-tls` its own `fake_tls_mod`, copied from `dp->tls_mod_last`, and `:3043`
/// rewrites that struct on `tls_fake_last` — **the blob loaded most recently before the mod flag**.
/// So the option modifies the fake that precedes it on the command line, and the mod value is
/// inherited by every fake that follows.
///
/// Emitting it in `ONCE_FLAG_ORDER` (which goes out first) therefore gave the mod to **every** blob
/// of the profile, including the raw four-byte literals some presets keep beside a real ClientHello
/// (`--dpi-desync-fake-tls=0x0F0F0E0F`). `onetime_tls_mod` (`nfq/nfqws.c:1529`) then refused the
/// strategy at startup with `could not mod tls` — measured, see `ADR-0191` and the iteration 70
/// report. The source presets put the mod **last** (616 of 622 profiles in the vendored corpus;
/// the other six have a single fake, where the order cannot matter), and so do we.
///
/// A profile with no explicit fake is unaffected: `dp_fake_defaults` (`nfq/params.c:245`) creates
/// the default ClientHello after argv parsing and copies `tls_mod_last` into it, which is what makes
/// the `FAKE TLS AUTO` family work.
const AFTER_FAKES_FLAG_ORDER: &[&str] = &["--dpi-desync-fake-tls-mod"];

fn compile_argv(
    spec: &ZapretStrategySpec,
    target: CompileTarget,
    report: &mut Report,
) -> Vec<OsString> {
    let window = match target {
        CompileTarget::WinwsArgv => CaptureWindow::Windivert,
        // `Nfqws2Argv` never reaches this function (its arm dispatches to `compile_nfqws2`), but the
        // match over `CompileTarget` is exhaustive and an nfqueue answer is the correct reading of it.
        CompileTarget::NfqwsArgv | CompileTarget::Nfqws2Argv | CompileTarget::ZapretdToml => {
            CaptureWindow::Nfqueue
        }
    };

    let mut argv = Vec::new();
    if window == CaptureWindow::Windivert {
        emit_window(&mut argv, &spec.window);
    }

    for (index, profile) in spec.profiles.iter().enumerate() {
        let at = ProfileAt {
            strategy: &spec.name,
            index,
            name: &profile.name,
        };
        emit_profile(&mut argv, index, profile, at, report);
    }
    argv
}

/// `--wf-tcp`/`--wf-udp`, once, before the first profile. Windows only.
fn emit_window(argv: &mut Vec<OsString>, window: &DomainWindow) {
    if !window.tcp.is_empty() {
        push_value(argv, "--wf-tcp", &port_csv(&window.tcp));
    }
    if !window.udp.is_empty() {
        push_value(argv, "--wf-udp", &port_csv(&window.udp));
    }
}

fn emit_profile(
    argv: &mut Vec<OsString>,
    index: usize,
    profile: &ZapretProfile,
    at: ProfileAt<'_>,
    report: &mut Report,
) {
    // `--new` separates profiles; `neko-import` treats it as a boundary (`parse_flags` pushes the
    // current profile and starts a fresh one), so the first profile must not be preceded by one —
    // that would open an empty leading profile on both sides.
    if index > 0 {
        push_bare(argv, "--new");
    }

    let mut flags = ProfileArgv::default();
    emit_filter(argv, &profile.filter, at, report, &mut flags);
    if let Some(cutoff) = &profile.cutoff {
        push_value(argv, "--dpi-desync-cutoff", cutoff);
        flags.note("--dpi-desync-cutoff");
    }
    for (op_index, technique) in profile.ops.iter().enumerate() {
        collect_op(&mut flags, technique, at, op_index, report);
    }
    emit_flags(argv, &flags, at, report);
}

/// The capture filter of one profile.
///
/// `--filter-tcp` and `--filter-udp` are mutually exclusive in the engine: setting one calls
/// `port_filters_deny_if_empty` on the other, which installs a deny-all filter for that transport.
/// The IR models exactly that with its single [`Proto`], so the two map onto each other without a
/// translation table — and `Proto::Any` emits neither flag, which leaves both filter lists empty and
/// makes `port_filters_in_range` return `true` for every port.
/// Emit a profile's [`FilterSet`] as engine flags and return the flag names emitted.
///
/// Shared by both argv backends (`nfqws` and `nfqws2`, handbook §9.2 rule 3): the filter surface is
/// identical between them, and a second copy would be free to drift. The returned names let the z1
/// backend keep its collision check without this function knowing about [`ProfileArgv`].
pub(super) fn filter_flags(
    argv: &mut Vec<OsString>,
    filter: &FilterSet,
    at: ProfileAt<'_>,
    report: &mut Report,
) -> Vec<&'static str> {
    let mut flags = Vec::new();
    match (filter.proto, filter.ports.is_empty()) {
        (Proto::Tcp, empty) => {
            let value = if empty {
                ALL_PORTS.to_owned()
            } else {
                port_csv(&filter.ports)
            };
            push_value(argv, "--filter-tcp", &value);
            flags.push("--filter-tcp");
        }
        (Proto::Udp, empty) => {
            let value = if empty {
                ALL_PORTS.to_owned()
            } else {
                port_csv(&filter.ports)
            };
            push_value(argv, "--filter-udp", &value);
            flags.push("--filter-udp");
        }
        // Both filter lists stay empty: every port of both transports matches.
        (Proto::Any, true) => {}
        // The engine has one flag per transport and each one denies the other, so "these ports, both
        // transports" has no spelling at all. Emitting one of them would silently halve the match.
        (Proto::Any, false) => at.fatal(
            report,
            "",
            format!(
                "proto is any but the profile lists ports ({}); --filter-tcp and --filter-udp each \
                 deny the other transport, so no single profile can match a port list across both",
                port_csv(&filter.ports)
            ),
        ),
    }

    if let Some(l3) = &filter.l3 {
        push_value(argv, "--filter-l3", l3);
        flags.push("--filter-l3");
    }
    if !filter.l7.is_empty() {
        push_value(argv, "--filter-l7", &filter.l7.join(","));
        flags.push("--filter-l7");
    }
    push_assets(argv, "--hostlist", &filter.hostlist, &mut flags);
    if !filter.hostlist_domains.is_empty() {
        push_value(
            argv,
            "--hostlist-domains",
            &filter.hostlist_domains.join(","),
        );
        flags.push("--hostlist-domains");
    }
    push_assets(
        argv,
        "--hostlist-exclude",
        &filter.hostlist_exclude,
        &mut flags,
    );
    if !filter.hostlist_exclude_domains.is_empty() {
        push_value(
            argv,
            "--hostlist-exclude-domains",
            &filter.hostlist_exclude_domains.join(","),
        );
        flags.push("--hostlist-exclude-domains");
    }
    push_assets(argv, "--ipset", &filter.ipset, &mut flags);
    push_assets(argv, "--ipset-exclude", &filter.ipset_exclude, &mut flags);
    flags
}

/// Emit a z1 profile's [`FilterSet`] into `flags`, recording the flag names for its collision check.
fn emit_filter(
    argv: &mut Vec<OsString>,
    filter: &FilterSet,
    at: ProfileAt<'_>,
    report: &mut Report,
    flags: &mut ProfileArgv,
) {
    for flag in filter_flags(argv, filter, at, report) {
        flags.note(flag);
    }
}

/// A repeatable file-list flag: the engine takes one `--hostlist=`/`--ipset=` per file.
fn push_assets(
    argv: &mut Vec<OsString>,
    flag: &'static str,
    assets: &[AssetRef],
    flags: &mut Vec<&'static str>,
) {
    for asset in assets {
        push_value(argv, flag, &asset.name);
        flags.push(flag);
    }
}

/// Everything one profile contributes, before it is flattened into flags.
#[derive(Debug, Default)]
struct ProfileArgv {
    /// The `--dpi-desync` mode tokens, in op order. Order is semantic: the first token may be a
    /// zero-stage mode (`synack`, `syndata`, `rst`, …) and the last a second-stage one.
    desync_modes: Vec<String>,
    /// Single-valued flags, keyed by flag name.
    ///
    /// Keying by name buys both properties the engine needs: a second op wanting a *different* value
    /// is a conflict it cannot express, and a pass-through `Unknown` key that collides with an
    /// emitted flag is the same conflict rather than a silent second occurrence the engine would
    /// resolve last-wins.
    once: BTreeMap<&'static str, String>,
    /// Every flag name this profile emits, including the repeatable ones, so the collision check for
    /// a pass-through `Unknown` sees the complete set.
    emitted: BTreeSet<String>,
    /// `--dpi-desync-any-protocol` is a profile-level flag, so one `true` anywhere wins.
    any_protocol: bool,
    /// Repeatable fake-payload flags, one value per occurrence, in kind order.
    fakes: FakeArgv,
    /// Unrecognised IR options, passed through in the order they appeared.
    passthrough: Vec<(String, Option<String>)>,
}

impl ProfileArgv {
    fn note(&mut self, flag: &str) {
        self.emitted.insert(flag.to_owned());
    }

    /// Set a single-valued flag, or report the conflict if an earlier op wanted something else.
    fn set(
        &mut self,
        flag: &'static str,
        value: String,
        at: ProfileAt<'_>,
        op: &str,
        report: &mut Report,
    ) {
        self.note(flag);
        match self.once.get(flag) {
            None => {
                self.once.insert(flag, value);
            }
            Some(existing) if *existing == value => {}
            Some(existing) => at.fatal(
                report,
                op,
                format!(
                    "{flag} is {existing:?} here and {value:?} in another op of the same profile; \
                     the engine reads it once per profile, so it cannot be both"
                ),
            ),
        }
    }

    /// Set a single-valued flag whose IR value is a list, joined the way the flag spells lists.
    fn set_csv(
        &mut self,
        flag: &'static str,
        values: &[String],
        at: ProfileAt<'_>,
        op: &str,
        report: &mut Report,
    ) {
        if !values.is_empty() {
            self.set(flag, values.join(","), at, op, report);
        }
    }
}

/// Repeatable `--dpi-desync-fake-*` values, one flag occurrence per value.
#[derive(Debug, Default)]
struct FakeArgv {
    tls: Vec<String>,
    http: Vec<String>,
    quic: Vec<String>,
    discord: Vec<String>,
    stun: Vec<String>,
    unknown: Vec<String>,
    unknown_udp: Vec<String>,
}

impl FakeArgv {
    /// Every value survives, in order — the engine cycles them. Unlike the TOML schema there is
    /// nothing to project away here.
    fn fill(
        &mut self,
        payloads: &FakePayloads,
        at: ProfileAt<'_>,
        op: &str,
        report: &mut Report,
    ) -> Result<(), Refused> {
        push_kind(&mut self.tls, &payloads.tls, at, op, report)?;
        push_kind(&mut self.http, &payloads.http, at, op, report)?;
        push_kind(&mut self.quic, &payloads.quic, at, op, report)?;
        push_kind(&mut self.discord, &payloads.discord, at, op, report)?;
        push_kind(&mut self.stun, &payloads.stun, at, op, report)?;
        push_kind(&mut self.unknown, &payloads.unknown, at, op, report)?;
        push_kind(&mut self.unknown_udp, &payloads.unknown_udp, at, op, report)?;
        Ok(())
    }

    /// The flag of every kind, paired with its values. The one place the flag names live.
    fn kinds(&self) -> [(&'static str, &[String]); 7] {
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

    /// The flags of the kinds that actually carry a value, so the profile can record them.
    fn flag_names(&self) -> Vec<&'static str> {
        self.kinds()
            .into_iter()
            .filter(|(_, values)| !values.is_empty())
            .map(|(flag, _)| flag)
            .collect()
    }

    fn emit(&self, argv: &mut Vec<OsString>) {
        for (flag, values) in self.kinds() {
            for value in values {
                push_value(argv, flag, value);
            }
        }
    }
}

fn push_kind(
    target: &mut Vec<String>,
    source: &[FakePayload],
    at: ProfileAt<'_>,
    op: &str,
    report: &mut Report,
) -> Result<(), Refused> {
    for payload in source {
        target.push(fake_value(payload, at, op, report)?);
    }
    Ok(())
}

/// Turn one IR technique into this profile's argv contributions.
///
/// A refusal does not abort the walk: it is recorded and the next op is processed, so a spec with
/// three incompatible ops reports three fields rather than one.
fn collect_op(
    flags: &mut ProfileArgv,
    technique: &Technique,
    at: ProfileAt<'_>,
    index: usize,
    report: &mut Report,
) {
    let op = op_at(index, technique);
    // The mode goes out here, once, derived from the IR's own name for the technique — and only when
    // the engine has a mode by that name. It used to be pushed inside the individual collectors, and
    // three of them (`fake`, `fakedsplit`, `hostfakesplit`) never did: the argv then carried every
    // knob *except* the mode (`--dpi-desync-repeats=6` with no `--dpi-desync=fake`), so `nfqws`
    // started, reported its profiles, bound its queue and desynchronised **nothing at all**.
    //
    // That is the worst possible failure for this subsystem: it is silent, it looks exactly like
    // "the strategy does not work on this network", and it is the user's original complaint ("we
    // enabled a strategy and YouTube still does not work"). Deriving the mode in one place removes
    // the class rather than the three instances — a new technique either has a name in
    // [`DESYNC_MODES`] and is emitted, or has none and is deliberately not a mode.
    if let Some(mode) = desync_mode(technique) {
        flags.desync_modes.push(mode.to_owned());
    }
    match technique {
        Technique::Fake { .. } => collect_fake(flags, technique, at, &op, report),
        Technique::FakeKnown { repeats } => {
            set_repeats(flags, *repeats, at, &op, report);
        }
        Technique::Rst { .. } => {}
        Technique::SynData { any_protocol } => {
            flags.any_protocol |= *any_protocol;
        }
        // `nfqws` has no block mode: blocking a connection is an nftables `drop`, not a desync
        // technique, so there is no flag to emit and emitting nothing would silently *not* block.
        Technique::Block => at.fatal(
            report,
            &op,
            "the argv engines have no block mode; blocking is a firewall rule, not a desync \
             technique, so this strategy needs the zapretd backend",
        ),
        // `tlsrec` lives in `tpws`, not in `nfq/desync.h`: there is no `--dpi-desync=tlsrec`.
        Technique::TlsRec => at.fatal(
            report,
            &op,
            "the argv engines have no tlsrec mode (it is a tpws feature, absent from desync.c), so \
             this strategy needs the zapretd backend",
        ),
        Technique::FakedSplit { .. } => collect_faked_split(flags, technique, at, &op, report),
        Technique::FakedDisorder { repeats } => {
            set_repeats(flags, *repeats, at, &op, report);
        }
        Technique::HostFakeSplit { .. } => {
            collect_host_fake_split(flags, technique, at, &op, report);
        }
        Technique::Multisplit { .. } => {
            collect_seqovl(flags, technique, at, &op, report);
        }
        Technique::Multidisorder { .. } => {
            collect_seqovl(flags, technique, at, &op, report);
        }
        // The mode name is the whole meaning, so there is nothing else to collect.
        Technique::Tamper
        | Technique::Udplen
        | Technique::IpFrag1
        | Technique::IpFrag2
        | Technique::HopByHop
        | Technique::DestOpt => {}
        // Not desync modes: `nfqws` reads these as their own flags, which is why `neko-import`
        // appends them after the modes.
        Technique::WsSize { size, shift } => {
            if let Ok(value) = wssize_token(*size, *shift, WsSizeBound::Nfqws, at, &op, report) {
                flags.set("--wssize", value, at, &op, report);
            }
        }
        Technique::IpId { mode } => {
            flags.set("--ip-id", ip_id_token(*mode).to_owned(), at, &op, report);
        }
        // Not a desync mode, so `desync_mode` has already declined to emit a `--dpi-desync=` entry
        // for it: everything that makes `dup` mean anything is emitted here.
        Technique::Dup {
            repeats,
            cutoff,
            fooling,
        } => collect_dup(flags, *repeats, cutoff.as_deref(), fooling, at, &op, report),
        Technique::Unknown { key, value } => collect_unknown(flags, key, value, at, &op, report),
    }
}

/// The `--dpi-desync` mode name for a technique, when the engine has a mode by that name.
///
/// The IR's op name and the engine's mode name are **not** the same vocabulary, and the difference is
/// exactly the set this returns `None` for: `wssize`, `ip_id` and `block` are their own flags or no
/// flag at all, and `tlsrec` is a `tpws` feature with no `nfq/desync.h` counterpart. Filtering
/// through [`DESYNC_MODES`] rather than trusting `op_name` is what keeps that distinction in one
/// place: a technique whose name the engine would not accept is not silently emitted.
///
/// `tamper` is spelled out because `op_name` deliberately has no arm for it — the TOML backend names
/// that op by its own key, and only the argv backend needs the mode string. The reverse case exists
/// too: `synack` is in [`DESYNC_MODES`] with no technique that names it, so it is reachable only
/// through the `unknown` escape hatch. That is the point of filtering rather than matching exhaustively
/// — the two vocabularies overlap without being equal, and only this direction is a silent bug.
fn desync_mode(technique: &Technique) -> Option<&'static str> {
    let name = match technique {
        Technique::Tamper => "tamper",
        Technique::Unknown { .. } => return None,
        other => op_name(other)?,
    };
    DESYNC_MODES.contains(&name).then_some(name)
}

/// `fake`: the mode plus every knob that only means something beside it.
fn collect_fake(
    flags: &mut ProfileArgv,
    technique: &Technique,
    at: ProfileAt<'_>,
    op: &str,
    report: &mut Report,
) {
    let Technique::Fake {
        repeats,
        fooling,
        any_protocol,
        tls_mod,
        badseq_increment,
        fake,
    } = technique
    else {
        return;
    };
    flags.any_protocol |= *any_protocol;
    set_repeats(flags, *repeats, at, op, report);
    set_fooling(flags, fooling, at, op, report);
    if let Some(value) = tls_mod {
        flags.set("--dpi-desync-fake-tls-mod", value.clone(), at, op, report);
    }
    set_badseq(flags, *badseq_increment, at, op, report);
    if flags.fakes.fill(fake, at, op, report).is_err() {
        return;
    }
    for flag in flags.fakes.flag_names() {
        flags.note(flag);
    }
}

/// `fakedsplit`: the mode plus the pattern and position knobs.
fn collect_faked_split(
    flags: &mut ProfileArgv,
    technique: &Technique,
    at: ProfileAt<'_>,
    op: &str,
    report: &mut Report,
) {
    let Technique::FakedSplit {
        repeats,
        fooling,
        any_protocol,
        badseq_increment,
        pattern,
        split_pos,
    } = technique
    else {
        return;
    };
    flags.any_protocol |= *any_protocol;
    set_repeats(flags, *repeats, at, op, report);
    set_fooling(flags, fooling, at, op, report);
    set_badseq(flags, *badseq_increment, at, op, report);
    if let Some(pattern) = pattern {
        // A blob, like the fakes: `0x…` goes out as bytes and a file as the staged name. That is the
        // whole point of the field being a `FakePayload` — a raw string let the corpus's `bin/`
        // prefix reach the engine, which then failed to open it.
        if let Ok(value) = fake_value(pattern, at, op, report) {
            flags.set("--dpi-desync-fakedsplit-pattern", value, at, op, report);
        }
    }
    flags.set_csv("--dpi-desync-split-pos", split_pos, at, op, report);
}

/// `hostfakesplit`: the mode plus the mod table, re-emitted verbatim.
fn collect_host_fake_split(
    flags: &mut ProfileArgv,
    technique: &Technique,
    at: ProfileAt<'_>,
    op: &str,
    report: &mut Report,
) {
    let Technique::HostFakeSplit {
        repeats,
        fooling,
        any_protocol,
        host_mod,
    } = technique
    else {
        return;
    };
    flags.any_protocol |= *any_protocol;
    set_repeats(flags, *repeats, at, op, report);
    set_fooling(flags, fooling, at, op, report);
    // Re-emitted verbatim: the flag's own value *is* the `key=value,key=value` spelling the engine
    // parses, so unlike the TOML backend there is no table to split it into and no closed key set to
    // validate against.
    if let Some(raw) = host_mod {
        flags.set(
            "--dpi-desync-hostfakesplit-mod",
            raw.clone(),
            at,
            op,
            report,
        );
    }
}

/// The shared knobs of `multisplit` and `multidisorder`.
fn collect_seqovl(
    flags: &mut ProfileArgv,
    technique: &Technique,
    at: ProfileAt<'_>,
    op: &str,
    report: &mut Report,
) {
    let (Technique::Multisplit {
        split_pos,
        seqovl,
        seqovl_pattern,
        any_protocol,
    }
    | Technique::Multidisorder {
        split_pos,
        seqovl,
        seqovl_pattern,
        any_protocol,
    }) = technique
    else {
        return;
    };
    flags.any_protocol |= *any_protocol;
    flags.set_csv("--dpi-desync-split-pos", split_pos, at, op, report);
    if let Some(seqovl) = seqovl {
        flags.set(
            "--dpi-desync-split-seqovl",
            seqovl.to_string(),
            at,
            op,
            report,
        );
    }
    if let Some(pattern) = seqovl_pattern {
        flags.set(
            "--dpi-desync-split-seqovl-pattern",
            pattern.name.clone(),
            at,
            op,
            report,
        );
    }
}

/// `--dpi-desync-fooling`, which is a single comma list per profile.
/// The largest `--dup=` the engine accepts, from `nfq/nfqws.c` (`dup_repeats must be within 0..1024`).
///
/// Not `u8`-bounded, unlike `--dpi-desync-repeats`: the engine allows up to 1024 here, so the IR's
/// `u16` is what has to be range-checked and a `u8` would have been a silent narrowing.
const DUP_MAX_REPEATS: u16 = 1024;

/// `dup`: the repeat count, the cutoff that bounds it, and the fooling applied to the copies.
///
/// Three separate flags rather than one, because that is what they are — `nfqws` reads `--dup` on
/// the original-send path, not as a `--dpi-desync` mode. The count goes out unconditionally because
/// it is the flag that enables the technique at all; zero is legal to the engine but inert, and the
/// importer refuses that case rather than this backend silently emitting a no-op.
///
/// `cutoff` is modelled as `Option` in the IR, but its absence is not a nicety: the engine's own
/// `check_dp` warns that `--dup` without `--dup-cutoff` duplicates **every** packet the profile
/// processes ("TRASH FLOOD"), which is why `neko-import` requires the pair and this function only
/// has to emit what it is given.
fn collect_dup(
    flags: &mut ProfileArgv,
    repeats: u16,
    cutoff: Option<&str>,
    fooling: &[Fooling],
    at: ProfileAt<'_>,
    op: &str,
    report: &mut Report,
) {
    if repeats > DUP_MAX_REPEATS {
        at.fatal(
            report,
            op,
            format!(
                "--dup={repeats} is above the {DUP_MAX_REPEATS} the engine accepts; nfqws exits \
                 rather than clamping, so emitting it would start nothing at all"
            ),
        );
        return;
    }
    flags.set("--dup", repeats.to_string(), at, op, report);
    if let Some(cutoff) = cutoff {
        flags.set("--dup-cutoff", cutoff.to_owned(), at, op, report);
    }
    flags.set_csv("--dup-fooling", &fooling_tokens(fooling), at, op, report);
}

fn set_fooling(
    flags: &mut ProfileArgv,
    fooling: &[Fooling],
    at: ProfileAt<'_>,
    op: &str,
    report: &mut Report,
) {
    flags.set_csv(
        "--dpi-desync-fooling",
        &fooling_tokens(fooling),
        at,
        op,
        report,
    );
}

fn set_repeats(
    flags: &mut ProfileArgv,
    repeats: Option<u8>,
    at: ProfileAt<'_>,
    op: &str,
    report: &mut Report,
) {
    let Some(repeats) = repeats else {
        return;
    };
    // `nfqws` bounds the count at `1..=1024` and rejects zero; the IR's `u8` already fits the upper
    // bound, so only the lower one needs checking.
    if repeats == 0 {
        at.fatal(
            report,
            op,
            "--dpi-desync-repeats must be at least 1; the engine rejects 0",
        );
        return;
    }
    flags.set("--dpi-desync-repeats", repeats.to_string(), at, op, report);
}

fn set_badseq(
    flags: &mut ProfileArgv,
    value: Option<u32>,
    at: ProfileAt<'_>,
    op: &str,
    report: &mut Report,
) {
    // Absent, or already refused — either way there is nothing to emit.
    if let Ok(Some(value)) = badseq_token(value, at, op, report) {
        flags.set(
            "--dpi-desync-badseq-increment",
            value.to_string(),
            at,
            op,
            report,
        );
    }
}

/// The forward-compatibility escape hatch, on the argv side.
///
/// The IR says an unknown option must be passed through or reported, never dropped silently. argv can
/// honour the first option where TOML cannot: a `dpi-desync` escape hatch becomes a real desync mode
/// (this is how `synack`, which IR v1 has no variant for, survives), and anything else is re-emitted
/// as `--<key>[=<value>]`.
/// Escape-hatch flags whose value is a **contract with another component** rather than a strategy
/// knob, and which the IR is therefore not allowed to set.
///
/// An imported strategy can carry any `--dpi-desync-*` flag through [`Technique::Unknown`], which is
/// what the escape hatch is for. `--dpi-desync-fwmark` is the one that must not: `nfqws` marks every
/// packet it injects with this bit, and the packet-steering rule excludes exactly that bit
/// ([`crate::zapret::capture::DESYNC_MARK`], and the module docs there for why). A strategy that
/// chose a different value would put the engine's own injections back into its own queue — the
/// recursion the exclusion exists to prevent — and a strategy that chose `0` would be rejected by
/// `nfqws` itself. The value is fixed by the capture side, so a strategy has nothing to say about it.
///
/// Such a flag is *reported* through `dropped` rather than passed through (the strategy still runs,
/// exactly as written except for a flag that is not its business) and rather than refused (which
/// would make an otherwise usable strategy unusable over a flag it does not need).
const RESERVED_PASSTHROUGH_FLAGS: &[(&str, &str)] = &[(
    "dpi-desync-fwmark",
    "the packet-steering rule excludes the mark the engine sets on its own injected packets, so the \
     value belongs to the capture side and not to a strategy",
)];

fn collect_unknown(
    flags: &mut ProfileArgv,
    key: &str,
    value: &str,
    at: ProfileAt<'_>,
    op: &str,
    report: &mut Report,
) {
    let key = key.trim_start_matches('-');
    if key == "dpi-desync" {
        if DESYNC_MODES.contains(&value) {
            flags.desync_modes.push(value.to_owned());
        } else {
            at.fatal(
                report,
                op,
                format!(
                    "--dpi-desync={value} is not a mode the argv engines parse; the modes are {}",
                    DESYNC_MODES.join(", ")
                ),
            );
        }
        return;
    }

    // Checked before the pass-through below, because this key's value is not the strategy's to
    // choose. Reported rather than emitted: see `RESERVED_PASSTHROUGH_FLAGS`.
    if let Some((_, reason)) = RESERVED_PASSTHROUGH_FLAGS
        .iter()
        .find(|(flag, _)| *flag == key)
    {
        at.drop_field(report, op, format!("--{key} was dropped: {reason}"));
        return;
    }

    flags.passthrough.push((
        format!("--{key}"),
        Some(value.to_owned()).filter(|value| !value.is_empty()),
    ));
}

/// Flatten one profile's contributions into flags, in the fixed order.
fn emit_flags(
    argv: &mut Vec<OsString>,
    flags: &ProfileArgv,
    at: ProfileAt<'_>,
    report: &mut Report,
) {
    if !flags.desync_modes.is_empty() {
        push_value(argv, "--dpi-desync", &flags.desync_modes.join(","));
    }
    for flag in ONCE_FLAG_ORDER {
        if let Some(value) = flags.once.get(flag) {
            push_value(argv, flag, value);
        }
    }
    if flags.any_protocol {
        push_value(argv, "--dpi-desync-any-protocol", "1");
    }
    flags.fakes.emit(argv);
    for flag in AFTER_FAKES_FLAG_ORDER {
        if let Some(value) = flags.once.get(flag) {
            push_value(argv, flag, value);
        }
    }

    for (key, value) in &flags.passthrough {
        if flags.emitted.contains(key) {
            at.fatal(
                report,
                "",
                format!(
                    "{key} is passed through from an unrecognised option and is also written by this \
                     profile; the engine keeps the last occurrence, so the compiled value would be \
                     silently replaced"
                ),
            );
            continue;
        }
        match value {
            Some(value) => push_value(argv, key, value),
            None => push_bare(argv, key),
        }
    }
}

fn push_value(argv: &mut Vec<OsString>, flag: &str, value: &str) {
    argv.push(OsString::from(format!("{flag}={value}")));
}

fn push_bare(argv: &mut Vec<OsString>, flag: &str) {
    argv.push(OsString::from(flag));
}

// =============================================================================================
// Small conversions
// =============================================================================================

fn port_tokens(ports: &[PortSpec]) -> Vec<String> {
    ports.iter().map(|port| port.as_str().to_owned()).collect()
}

fn port_csv(ports: &[PortSpec]) -> String {
    ports
        .iter()
        .map(PortSpec::as_str)
        .collect::<Vec<_>>()
        .join(",")
}

fn asset_names(assets: &[AssetRef]) -> Vec<String> {
    assets.iter().map(|asset| asset.name.clone()).collect()
}

fn source_of(spec: &ZapretStrategySpec) -> Option<String> {
    match &spec.provenance {
        StrategyProvenance::BatConvert { source_file, .. }
        | StrategyProvenance::ProfileConvert { source_file, .. } => Some(source_file.clone()),
        // A pack row names its origin as `zapretgui@<commit>`, which is the closest thing a
        // pack-installed strategy has to a source file — it is where the preset came from.
        StrategyProvenance::Pack { source, .. } => Some(source.clone()),
        StrategyProvenance::Manual | StrategyProvenance::Imported => None,
    }
}

/// `skip_serializing_if` for a `bool` that must stay out of the file when it is `false`.
///
/// The reference signature is serde's, not ours: `skip_serializing_if` always hands the predicate a
/// borrow of the field, so taking `bool` by value would not compile at the attribute.
#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_false(value: &bool) -> bool {
    !*value
}

// =============================================================================================
// Transcription of the consumer's schema
// =============================================================================================
//
// Every struct below mirrors one Go struct in `zapret-for-mac/internal/strategy/types.go`,
// field for field and key for key. Fields the IR has no source for are declared anyway and left at
// `None`: this struct is the contract, and a partial transcription would make the schema guard in
// the tests meaningless. Scalars and arrays are declared before nested tables because TOML requires
// a table's keys to be emitted before the table itself.

/// Deserialised only so a compiled document can be re-read and its asset references
/// rebased onto absolute paths before the daemon is handed it (ADR-0029 §2). The serde
/// attributes that shape the *written* document are unchanged, which is what keeps the
/// Z2 golden-parity contract intact.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct File {
    name: String,
    description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    window: WindowSpec,
    profile: Vec<ProfileSpec>,
}

/// Deserialised only so a compiled document can be re-read and its asset references
/// rebased onto absolute paths before the daemon is handed it (ADR-0029 §2). The serde
/// attributes that shape the *written* document are unchanged, which is what keeps the
/// Z2 golden-parity contract intact.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct WindowSpec {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tcp: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    udp: Vec<String>,
}

/// Deserialised only so a compiled document can be re-read and its asset references
/// rebased onto absolute paths before the daemon is handed it (ADR-0029 §2). The serde
/// attributes that shape the *written* document are unchanged, which is what keeps the
/// Z2 golden-parity contract intact.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct ProfileSpec {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cutoff: Option<String>,
    /// `--dpi-desync-start`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<String>,
    /// `degrade`/`skip`/`error`; IR v1 has no source for it, and the loader defaults to `degrade`.
    #[serde(skip_serializing_if = "Option::is_none")]
    on_unsupported: Option<String>,
    filter: FilterSpec,
    ops: Vec<OpSpec>,
}

/// Deserialised only so a compiled document can be re-read and its asset references
/// rebased onto absolute paths before the daemon is handed it (ADR-0029 §2). The serde
/// attributes that shape the *written* document are unchanged, which is what keeps the
/// Z2 golden-parity contract intact.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct FilterSpec {
    proto: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ports: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    l3: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    l7: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hostlist: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hostlist_domains: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hostlist_exclude: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hostlist_exclude_domains: Vec<String>,
    /// `--hostlist-auto`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    hostlist_auto: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ipset: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ipset_exclude: Vec<String>,
}

/// Deserialised only so a compiled document can be re-read and its asset references
/// rebased onto absolute paths before the daemon is handed it (ADR-0029 §2). The serde
/// attributes that shape the *written* document are unchanged, which is what keeps the
/// Z2 golden-parity contract intact.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct OpSpec {
    op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    repeats: Option<u8>,
    /// `--dpi-desync-ttl`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    ttl: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    fooling: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    badseq_increment: Option<i32>,
    /// `--dpi-desync-badack-increment`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    badack_increment: Option<i32>,
    /// `--dpi-desync-ts-increment`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    ts_increment: Option<i32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pos: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seqovl: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seqovl_pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tls_mod: Option<String>,
    /// `--dpi-desync-udplen-increment`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    udplen_increment: Option<i32>,
    /// `--dpi-desync-udplen-pattern`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    udplen_pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wssize: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<String>,
    /// `--dpi-desync-ipfrag-pos-*`; IR v1 has no source for it, so the loader's per-protocol
    /// defaults (32 for TCP, 8 for UDP) apply.
    #[serde(skip_serializing_if = "Option::is_none")]
    frag_pos: Option<i32>,
    #[serde(skip_serializing_if = "is_false")]
    any_protocol: bool,
    #[serde(skip_serializing_if = "FakeSpec::is_empty")]
    fake: FakeSpec,
    #[serde(rename = "mod", skip_serializing_if = "Option::is_none")]
    r#mod: Option<BTreeMap<String, String>>,
}

impl OpSpec {
    fn new(op: &str, any_protocol: bool) -> Self {
        Self {
            op: op.to_owned(),
            repeats: None,
            ttl: None,
            fooling: Vec::new(),
            badseq_increment: None,
            badack_increment: None,
            ts_increment: None,
            pos: Vec::new(),
            seqovl: None,
            seqovl_pattern: None,
            pattern: None,
            tls_mod: None,
            udplen_increment: None,
            udplen_pattern: None,
            wssize: None,
            mode: None,
            frag_pos: None,
            any_protocol,
            fake: FakeSpec::default(),
            r#mod: None,
        }
    }
}

/// Deserialised only so a compiled document can be re-read and its asset references
/// rebased onto absolute paths before the daemon is handed it (ADR-0029 §2). The serde
/// attributes that shape the *written* document are unchanged, which is what keeps the
/// Z2 golden-parity contract intact.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct FakeSpec {
    #[serde(skip_serializing_if = "Option::is_none")]
    tls: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    http: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quic: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    discord: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stun: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unknown_udp: Vec<String>,
    /// `--dpi-desync-fake-syndata`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    syndata: Option<String>,
}

impl FakeSpec {
    /// `true` when the table would be empty and must not be written.
    fn is_empty(&self) -> bool {
        self.tls.is_none()
            && self.http.is_none()
            && self.quic.is_none()
            && self.discord.is_empty()
            && self.stun.is_empty()
            && self.unknown_udp.is_empty()
            && self.syndata.is_none()
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests;
