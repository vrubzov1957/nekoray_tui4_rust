//! Raw-tier engine backends.
//!
//! **Deprecated (ADR-0044).** The engine runs inside a container exit now, so nothing in this module
//! is on the path a strategy takes; [`crate::zapret::exit`] and [`crate::zapret::carrier`] are. Kept
//! because ADR-0041 decision 2 preserves the per-platform engines, and because the state machines
//! below are what the legacy path still runs.
//!
//! One engine per platform (ADR-0027 decision 2), so each module here supervises exactly the engine
//! of one platform. The shared contract lives in [`crate::zapret::supervisor`], not here.
//!
//! # Why both engines are compiled everywhere, though each runs on one platform
//!
//! The decision ADR-0027 makes is that a build selects **one engine at compile time** and never
//! chooses between engines at run time — there is no trait object, no registry, no `match` on the
//! host OS. Compiling the other platform's engine supervisor does not weaken that: nothing can reach
//! it there, because the only production constructor, [`crate::zapret::HostEngine::new`], refuses on
//! every platform whose engine is a later bootstrap step.
//!
//! What it buys is the opposite of a loosening. `NfqwsEngine`'s start/stop state machine is the most
//! intricate logic in the raw-tier track — stage, steer, spawn, and undo in the right order on each
//! of four failure paths — and `ZapretdEngine`'s is the one with the least margin for guessing, since
//! its only handle on the engine is a socket. Gating either module to its own `target_os` would make
//! that logic uncompilable, therefore untestable, on the host a developer sits at. The gating would
//! also be a lie about where the platform difference lives: it lives in
//! [`crate::zapret::capture::CaptureRule::install`],
//! [`neko_platform::elevation::zapret_engine_run_command`] and
//! [`neko_platform::elevation::zapret_daemon_commands`], each of which refuses on the other
//! platforms. A refusal per platform boundary is enough; a further `#[cfg]` here would only hide the
//! tests.

pub mod nfqws;
// DEPRECATED (ADR-0044): the macOS `zapretd` supervisor. The engine runs inside a container exit,
// so the Darwin PFLOG/BPF daemon has no path left; the file sits beside this as
// `zapretd.rs.deprecated` until the tree is green without it, then goes.
// pub mod zapretd;

/// The queue number the Linux engine binds when the caller does not choose one, re-exported so that
/// the container exit's default and the host engine's default are one constant rather than two
/// numbers that happen to match.
pub use nfqws::DEFAULT_QUEUE;
