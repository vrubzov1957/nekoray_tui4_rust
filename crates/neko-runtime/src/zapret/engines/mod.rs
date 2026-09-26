//! Raw-tier engine backends.
//!
//! One engine per platform (ADR-0027 decision 2), so each module here supervises exactly the engine
//! of one platform. The shared contract lives in [`crate::zapret::supervisor`], not here.
//!
//! # Why `nfqws` is compiled everywhere even though it only runs on Linux
//!
//! The decision ADR-0027 makes is that a build selects **one engine at compile time** and never
//! chooses between engines at run time — there is no trait object, no registry, no `match` on the
//! host OS. Compiling the Linux engine's supervisor on macOS does not weaken that: nothing can reach
//! it there, because the only production constructor, [`crate::zapret::HostEngine::new`], refuses on
//! every platform whose engine is a later bootstrap step.
//!
//! What it buys is the opposite of a loosening. `NfqwsEngine`'s start/stop state machine is the most
//! intricate logic in the raw-tier track — stage, steer, spawn, and undo in the right order on each
//! of four failure paths — and gating the module to `target_os = "linux"` would make that state
//! machine uncompilable, therefore untestable, on the host a macOS developer sits at. The gating
//! would also be a lie about where the platform difference lives: it lives in
//! [`crate::zapret::capture::CaptureRule::install`] and in
//! [`neko_platform::elevation::zapret_engine_run_command`], both of which refuse on the other
//! platforms. Two refusals are enough; a third `#[cfg]` here would only hide the tests.

pub mod nfqws;
