//! The Windows TUN helper's entry point — and the reason this binary exists on every platform.
//!
//! # Why a Windows-only helper is built everywhere, and runs in one place
//!
//! `cargo build --workspace`, `cargo test --workspace` and `cargo check --workspace --all-targets`
//! are what a developer runs on their own machine and what CI runs on each of its runners. A member
//! that fails to compile off Windows breaks all three for everyone, so every binary in `bins/` is
//! written to compile on every platform. That is the same rule that makes the *Unix* helper
//! (`nekotui-helper`) compile on Windows.
//!
//! So this file is the entry point everywhere and [`windows`] is the implementation, which is
//! `#[cfg]`-ed out rather than stubbed. A stub is the alternative and it is the worse one: the
//! helper's twenty-odd functions would all become unreachable off Windows, and the compiler would
//! say so, correctly. Excluding the module says the same thing once.
//!
//! # What the binary is
//!
//! The shape, and the four properties that make it narrow enough to be worth the privilege it
//! holds, are documented on [`windows`]. What matters at this level is only the split: everything
//! that touches a named pipe, a UAC prompt or an elevated child lives behind that module, and
//! nothing of it is compiled where those do not exist.

// The release build must not flash a console window: this process is launched by `ShellExecuteEx`
// from a TUI, and a console that appears and takes focus is both ugly and a way to steal the user's
// keystrokes. Debug builds keep the console so a failure is visible while developing.
//
// This has to be a crate-root attribute, and this file is the crate root on every platform, so the
// `windows` half of the condition keeps it from applying where the attribute has no meaning.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod windows;

/// The file name this binary is installed under, and the name the caller resolves.
///
/// Kept here as well as in `neko_platform::elevation` because the two are the two ends of one
/// contract; a drift between them is a helper the caller cannot find. It lives in the crate root
/// because the refusal below is the one place this binary names itself, and on Windows the name is
/// the caller's business rather than its own.
#[cfg(not(windows))]
const EXE_NAME: &str = "nekotui-win-helper";

/// Run the supervisor.
#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    windows::run()
}

/// Refuse, by name, on the one platform this helper is not for.
///
/// A refusal rather than an empty success, and the difference is the whole point: a Windows package
/// that forgot to ship the real `nekotui-win-helper.exe` would otherwise exit 0 and read as a helper
/// that had done its job. The exit status is the only thing a caller has to go on, so it has to be
/// wrong here rather than quietly right.
#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("{EXE_NAME} is the Windows TUN helper and this is not Windows")
}
