#![forbid(unsafe_code)]

// Chain mode's configuration builders (handbook §4.4). Pure JSON: no process, no file, no clock, so
// the field names and merge rules are tested without a binary. Not yet called by the runtime — the
// call sites arrive with the chain session in PR A.
pub mod chain;
pub mod coordinator;
// The DNS subsystem's runtime half. Its own module rather than a corner of `zapret`, because it is a
// separate subsystem with a separate container and no dependency on the raw tier in either
// direction: it borrows `zapret::carrier`'s generic container primitives and nothing else.
pub mod dns;
// The environment every engine child is started in (iteration 52). Its own module because all three
// spawn sites — the sing-box slot, the Xray sidecar and the WARP sidecar — need the same rule and
// none of them owns it.
pub mod engine_env;
pub mod plan;
pub mod ports;
pub mod recovery;
pub mod runtime_log;
pub mod sidecar;
pub mod singbox;
pub mod supervisor;
pub mod tester;
pub mod traffic;
// Is the upstream of the applied plan still carrying traffic? The question every node kind has in
// common, and the one the WARP-only watchdog could not ask (`ADR-0151`).
pub mod upstream;
// The unprivileged half of the Windows TUN helper session. Windows-only because it is the only
// platform whose TUN needs a per-session elevated sidecar driven over a named pipe; on macOS the
// helper is setuid and the slot is an ordinary process, and on Linux a capability-granted copy is.
#[cfg(windows)]
pub mod tun_helper;
// The WARP subsystem's runtime half. Its own module because it is a separate subsystem with a
// different job than every other one here: it holds secrets, and nothing else in this crate does.
//
// Behind the `warp` feature (`ADR-0084`). The subsystem is finished and tested; it is not surfaced,
// because the live measurement in `docs/architecture/warp-w0-findings.md` §11 showed the tunnel
// cannot bypass a DPI block whose egress is itself blocked. Everything the unconditional code needs
// from it — the reserved port slot and the `AppPaths` helpers — lives outside this module on purpose
// (see `ports::warp_port` and `neko_platform::paths`), so the feature gates the *subsystem* and not
// the plumbing the rest of the crate is written against.
#[cfg(feature = "warp")]
pub mod warp;
mod xray;
pub mod zapret;

pub use coordinator::{RuntimeHandle, RuntimeManager};
pub use runtime_log::{RuntimeLogLine, RuntimeLogStream};
pub use sidecar::SidecarResolver;
pub use singbox::{SingBoxInfo, SingBoxResolver};
pub use tester::{ServerTestMode, ServerTestResult};
pub use xray::{XrayInfo, XrayResolver, synthetic_socks_spec};
// The raw-tier track's public surface. `CompiledZapretConfig`/`CompileTarget` are re-exported
// because they are the parameter types of `RuntimeHandle::zapret_apply`, and a public method whose
// arguments can only be named through a module path is awkward to call from `neko-control`.
pub use zapret::{
    CompileTarget, CompiledZapretConfig, ZapretEngineInfo, ZapretEngineResolver, ZapretPlacement,
};
