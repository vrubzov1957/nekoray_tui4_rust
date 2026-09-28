//! zapret raw-tier engine backends.
//!
//! This module is the output half of the zapret track (handbook §11): it takes a
//! [`neko_domain::ZapretStrategySpec`] and produces whatever the platform's engine has to be handed
//! to run it. It knows nothing about importing, storage or the TUI.
//!
//! ```text
//! ZapretStrategySpec
//!   -> compiler::compile(.., CompileTarget::ZapretdToml) -> a zapretd strategy document (macOS)
//!   -> compiler::compile(.., CompileTarget::NfqwsArgv)  -> an nfqws command line      (Linux)
//!   -> compiler::compile(.., CompileTarget::WinwsArgv)  -> a winws command line       (Windows)
//! ```
//!
//! | Module | Target | Status |
//! |---|---|---|
//! | [`compiler`] | `zapretd` TOML, `nfqws` argv, `winws` argv | implemented |
//! | [`capabilities`] | engine discovery for all three kinds | implemented |
//! | [`host`] | which of those engines *this* build runs | Linux implemented, macOS/Windows refuse |
//! | [`supervisor`] | the one start/stop/observe contract, and the slot that owns it | implemented |
//! | [`engines::nfqws`] | Linux process supervision | implemented |
//! | [`assets`] | staging a strategy's files where the engine can open them | implemented |
//! | [`capture`] | the Linux rule that feeds the queue the engine binds | implemented (Linux) |
//! | [`tester`] | connectivity probes, §9.4's rate-limit and jitter | implemented |
//! | [`proxy`] | proxy-tier placeholder | compiles, never selected |
//!
//! The compiler is a pure function: it renders a configuration and reports what a target cannot
//! express. [`capabilities`] answers the other half of the preflight — which engines this
//! installation actually has — and [`supervisor`] owns the process.
//!
//! # The two things an argv engine cannot be told
//!
//! A compiled `nfqws` command line is complete *as a description of what to do to a packet*, and
//! incomplete as a description of *which packets*. The two halves of that gap are exactly the two
//! modules above, and both are handed over by the compiler rather than rediscovered:
//!
//! ```text
//! ZapretStrategySpec
//!   -> compiler -> CompiledArgv { argv, window, assets, dropped }
//!                                    |       |
//!                                    |       +-> assets::materialise  -> files in the run directory
//!                                    +----------> capture::ruleset    -> the nft rule that feeds the queue
//! ```
//!
//! [`engines::nfqws`] performs both steps as part of starting the process, so a strategy that
//! activates successfully is one whose files are in place and whose packets are being steered.

/// Where the raw-tier engine lives, on the one platform where that is a question.
///
/// Linux and Windows run `nfqws`/`winws` as children of whatever owns the runtime, so this changes
/// nothing there and is accepted and ignored. Only macOS has a daemon, and only macOS distinguishes
/// the two placements: see `docs/architecture/zapret-embed-tui-work-notes.md` §2.5 and D1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZapretPlacement {
    /// The daemon is a **child of this process**: `zapretd --foreground`, app-owned paths, reaped on
    /// stop and therefore gone when the TUI (or `nekotuid`) exits. The default.
    Embed,
    /// The daemon is the **installed system service**, driven over its control socket; installed only
    /// by the explicit "Install service" action.
    Service,
}

pub mod assets;
pub mod capabilities;
pub mod capture;
pub mod compiler;
#[cfg(unix)]
pub mod ctl;
pub mod engines;
pub mod host;
pub mod proxy;
pub mod supervisor;
pub mod tester;

pub use assets::{MaterialisedAsset, MaterialisedAssets, materialise, referenced_assets};
pub use capabilities::{ZapretEngineInfo, ZapretEngineResolver};
pub use capture::{
    TABLE as CAPTURE_TABLE, ruleset as capture_ruleset, teardown as capture_teardown,
};
pub use compiler::{
    CompileError, CompileTarget, CompiledArgv, CompiledToml, CompiledZapretConfig,
    IncompatibleField, compile,
};
#[cfg(unix)]
pub use ctl::{ZapretCtlClient, ZapretdCaps, ZapretdStatus, ZapretdUse, ZapretdVersion};
pub use host::HostEngine;
pub use proxy::ProxyEngineSupervisor;
pub use supervisor::{ZapretEngineHealth, ZapretEngineSlot, ZapretEngineSupervisor};
pub use tester::{
    HttpsProbe, MVP_TARGETS, ProbeOutcome, ProbeResponse, TargetProbe, TestTarget, ZapretProbe,
    ZapretTestConfig, ZapretTestReport, ZapretTester,
};
