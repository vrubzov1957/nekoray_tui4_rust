#![forbid(unsafe_code)]

// Chain mode's configuration builders (handbook §4.4). Pure JSON: no process, no file, no clock, so
// the field names and merge rules are tested without a binary. Not yet called by the runtime — the
// call sites arrive with the chain session in PR A.
// The direct route to an API host that the local resolver or a middlebox would otherwise stop:
// DoH/DoT resolution plus an ephemeral Xray TLS connection with no SNI. Proton uses it on the direct
// path and Cloudflare's registration shares it with manipulation off, so the switch for a blocked
// Cloudflare host is a value rather than a second implementation (`ADR-0261`).
pub mod api_transport;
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
// ProtonVPN's guest API and key material. Unconditional like `warp`: a Proton node is an ordinary
// `Wg` row, and the acquisition panel is part of the product rather than a cargo feature.
pub mod proton;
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
// Unconditional since `ADR-0254`: WARP is a product feature, and a build without it was never
// exercised. The reserved port slot and the `AppPaths` helpers still live outside this module, so the
// plumbing the rest of the crate is written against does not depend on the subsystem's internals.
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
