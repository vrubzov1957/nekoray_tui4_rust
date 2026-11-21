//! zapret raw-tier engine backends.
//!
//! This module is the output half of the zapret track (handbook §11): it takes a
//! [`neko_domain::ZapretStrategySpec`] and produces whatever the engine has to be handed to run it.
//! It knows nothing about importing, storage or the TUI.
//!
//! # The main path is the container; the per-platform engines are deprecated
//!
//! Since ADR-0041 the engine runs as `nfqws` **inside a container exit**, whose network namespace is
//! the scope, and the host needs no engine of its own. Since ADR-0044 that is the path
//! [`crate::coordinator`]'s caller takes by default. The per-platform engines below are therefore
//! **deprecated**: they are kept, they still work, and ADR-0028's pins still resolve — but nothing
//! new should be built on them, and a reader should assume [`exit`] and [`carrier`] are where a
//! strategy goes unless they are deliberately working on the legacy path.
//!
//! ```text
//! ZapretStrategySpec
//!   -> compiler::compile(.., exit::target())             -> an nfqws command line for the container
//!   -> compiler::compile(.., CompileTarget::ZapretdToml) -> a zapretd strategy document (macOS)
//!   -> compiler::compile(.., CompileTarget::NfqwsArgv)   -> an nfqws command line      (Linux)
//!   -> compiler::compile(.., CompileTarget::WinwsArgv)   -> a winws command line       (Windows)
//! ```
//!
//! | Module | Target | Status |
//! |---|---|---|
//! | [`exit`] | a compiled strategy as the bundle a container exit mounts | implemented — **main path** |
//! | [`carrier`] | the container exit's lifecycle, through the runtime's own CLI | implemented — **main path** |
//! | [`compiler`] | `zapretd` TOML, `nfqws` argv, `winws` argv | implemented (the three per-platform targets are deprecated) |
//! | [`capabilities`] | engine discovery for all three kinds | implemented — deprecated with the engines |
//! | [`host`] | which of those engines *this* build runs | deprecated (Linux implemented, macOS/Windows refuse) |
//! | [`supervisor`] | the one start/stop/observe contract, and the slot that owns it | implemented — deprecated with the engines |
//! | [`engines::nfqws`] | Linux process supervision | deprecated |
//! | [`assets`] | staging a strategy's files where the engine can open them | implemented (used by both paths) |
//! | [`capture`] | the Linux rule that feeds the queue the engine binds | deprecated as a host rule; the same renderer feeds the container's batch |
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
pub mod carrier;
pub mod compile_nfqws2;
pub mod compiler;
// DEPRECATED (ADR-0044): the `zapretd` control-socket client. The macOS daemon path is off the
// tree's active path; the file sits beside this as `ctl.rs.deprecated` until green, then goes.
// #[cfg(unix)]
// pub mod ctl;
pub mod engines;
pub mod exit;
pub mod host;
pub mod lan_relay;
pub mod lua_index;
pub mod proxy;
pub mod supervisor;
pub mod tester;

pub use assets::{MaterialisedAsset, MaterialisedAssets, materialise, referenced_assets};
pub use capabilities::{ZapretEngineInfo, ZapretEngineResolver};
pub use capture::{
    TABLE as CAPTURE_TABLE, ruleset as capture_ruleset, teardown as capture_teardown,
};
pub use carrier::{
    Carrier, ContainerRun, ContainerState, ExitLog, ExitRun, ExitStarted,
    GUIDANCE as CARRIER_GUIDANCE, LIST_FILTER as CARRIER_FILTER, Mount, NO_RUNTIME, PortProtocol,
    PortPublish, RestartPolicy, bundle_dir as exit_bundle_dir, runtime_from_env,
};
pub use compiler::{
    CompileError, CompileTarget, CompiledArgv, CompiledToml, CompiledZapretConfig,
    IncompatibleField, compile,
};
// #[cfg(unix)]
// pub use ctl::{ZapretCtlClient, ZapretdCaps, ZapretdStatus, ZapretdUse, ZapretdVersion};
pub use exit::{
    ARGV_FILE as EXIT_ARGV_FILE, ASSETS_DIR as EXIT_ASSETS_DIR,
    CONTAINER_SOCKS_PORT as EXIT_CONTAINER_PORT, ENGINE_CWD as EXIT_ENGINE_CWD, ExitBundle,
    ExitNetwork, ExitPlan, ExitRecord, HOST_PORT_SPAN as EXIT_HOST_PORT_SPAN,
    LABEL_PORT as EXIT_LABEL_PORT, LABEL_QUEUE as EXIT_LABEL_QUEUE,
    LABEL_STRATEGY as EXIT_LABEL_STRATEGY, MOUNT_DIR as EXIT_MOUNT_DIR, QUEUE as EXIT_QUEUE,
    RULE_FILE as EXIT_RULE_FILE, SINGBOX_FILE as EXIT_SINGBOX_FILE, argv_with_queue,
    container_name as exit_container_name, parse_records as exit_parse_records, plan as exit_plan,
    reset as exit_reset, write as exit_write,
};
pub use host::{HostEngine, host_engine_backend_exists};
pub use lan_relay::{
    LanPublisher, LanRelay, Published as LanPublished, relay_target as lan_relay_target,
};
pub use proxy::ProxyEngineSupervisor;
pub use supervisor::{ZapretEngineHealth, ZapretEngineSlot, ZapretEngineSupervisor};
pub use tester::{
    HttpsProbe, MVP_TARGETS, ProbeOutcome, ProbeResponse, ProbeRoute, TargetProbe, TestTarget,
    ZapretProbe, ZapretTestConfig, ZapretTestReport, ZapretTester, degree_from_probes,
};
