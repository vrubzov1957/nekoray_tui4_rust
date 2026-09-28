#![forbid(unsafe_code)]

pub mod coordinator;
pub mod plan;
pub mod ports;
pub mod recovery;
pub mod runtime_log;
pub mod singbox;
pub mod supervisor;
pub mod tester;
pub mod traffic;
mod xray;
pub mod zapret;

pub use coordinator::{RuntimeHandle, RuntimeManager};
pub use runtime_log::{RuntimeLogLine, RuntimeLogStream};
pub use singbox::{SingBoxInfo, SingBoxResolver};
pub use tester::{ServerTestMode, ServerTestResult};
pub use xray::{XrayInfo, XrayResolver};
// The raw-tier track's public surface. `CompiledZapretConfig`/`CompileTarget` are re-exported
// because they are the parameter types of `RuntimeHandle::zapret_apply`, and a public method whose
// arguments can only be named through a module path is awkward to call from `neko-control`.
pub use zapret::{
    CompileTarget, CompiledZapretConfig, ZapretEngineInfo, ZapretEngineResolver, ZapretPlacement,
};
