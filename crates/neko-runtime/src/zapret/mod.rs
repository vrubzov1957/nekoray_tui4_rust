//! zapret raw-tier engine backends.
//!
//! This module is the output half of the zapret track (handbook §14): it takes a
//! [`neko_domain::ZapretStrategySpec`] and produces whatever the platform's engine has to be handed
//! to run it. It knows nothing about importing, storage or the TUI.
//!
//! ```text
//! ZapretStrategySpec
//!   -> compiler::to_toml  -> a zapretd strategy file  (macOS, this iteration)
//!   -> (planned) argv     -> winws / nfqws command line (Windows, Linux)
//! ```
//!
//! | Module | Target | Status |
//! |---|---|---|
//! | [`compiler`] | `zapretd` strategy TOML | implemented |
//!
//! The argv backend for `winws`/`nfqws` is deliberately absent: it is the next slice of the
//! handbook's roadmap, and a stub here would be a lie about what the product can do.

pub mod compiler;

pub use compiler::{CompiledToml, to_toml};
