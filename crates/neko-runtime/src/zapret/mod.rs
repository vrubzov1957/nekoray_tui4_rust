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
//!
//! The compiler is a pure function: it renders a configuration and reports what a target cannot
//! express. [`capabilities`] answers the other half of the preflight — which engines this
//! installation actually has. Supervising the resulting process, materialising the assets it names
//! and installing the Linux capture rule are separate, later slices of the handbook's roadmap.

pub mod capabilities;
pub mod compiler;

pub use capabilities::{ZapretEngineInfo, ZapretEngineResolver};
pub use compiler::{
    CompileError, CompileTarget, CompiledArgv, CompiledToml, CompiledZapretConfig,
    IncompatibleField, compile,
};
