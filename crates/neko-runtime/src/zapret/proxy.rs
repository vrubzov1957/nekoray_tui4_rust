//! Proxy-tier engine placeholder (handbook §11.6, §1 п.6).
//!
//! The module exists and compiles from day one so that `CompileTarget`/`RawEngineKind` already
//! account for a fourth variant without an enum migration later. The *shape* is ready; the
//! implementation is not.
//!
//! `Enable` never selects this backend while `CapabilityTier::ProxyOnly` strategies do not exist in
//! the shipped catalog (§2.2, §9.3), so nothing calls [`ProxyEngineSupervisor::start`] in practice.

use crate::zapret::{CompiledZapretConfig, ZapretEngineHealth, ZapretEngineSupervisor};
use neko_domain::{ErrorCode, PublicError};

/// A supervisor for the not-yet-existing proxy transport.
#[derive(Debug, Default, Clone, Copy)]
pub struct ProxyEngineSupervisor;

// Every method below is `async` because `ZapretEngineSupervisor` (§11.4) declares it so, not
// because this placeholder awaits anything. That is precisely the situation
// `unused_async_trait_impl` is designed to flag, and here the flag is wrong: the trait fixes the
// signature, and clippy's suggested fix — drop `async` and return `impl Future` — cannot satisfy an
// `async fn` trait method. An implementation that does no I/O has no other way to conform.
#[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
impl ZapretEngineSupervisor for ProxyEngineSupervisor {
    async fn start(&mut self, _config: CompiledZapretConfig) -> Result<(), PublicError> {
        Err(PublicError::new(
            ErrorCode::ZapretEngineUnavailable,
            "proxy-tier engine is not implemented yet",
        ))
    }

    /// Succeeding is deliberate. There is never anything to release, and reporting a failure here
    /// would make `Disable` fail on an engine that was never started — turning a non-event into an
    /// error the user cannot act on.
    async fn stop(&mut self) -> Result<(), PublicError> {
        Ok(())
    }

    /// `Stopped` is literally true: nothing runs. Reporting `Failed` would imply a transient
    /// problem worth retrying, which is the opposite of the truth — this backend does not exist.
    async fn health(&mut self) -> ZapretEngineHealth {
        ZapretEngineHealth::Stopped
    }

    /// No process exists, so there is no PID to journal.
    fn pid(&self) -> Option<u32> {
        None
    }

    /// Nothing was ever started through a privilege boundary.
    fn privileged(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zapret::{CompileTarget, CompiledArgv};

    fn empty_argv() -> CompiledZapretConfig {
        CompiledZapretConfig::Argv(CompiledArgv {
            target: CompileTarget::NfqwsArgv,
            argv: Vec::new(),
            window: neko_domain::WindowSpec::default(),
            assets: Vec::new(),
            dropped: Vec::new(),
        })
    }

    #[tokio::test]
    async fn starting_the_proxy_tier_reports_it_is_unavailable() {
        let mut engine = ProxyEngineSupervisor;
        let error = engine
            .start(empty_argv())
            .await
            .expect_err("the proxy tier does not exist yet");
        assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
        assert!(error.message.contains("not implemented"), "{error:?}");
    }

    #[tokio::test]
    async fn stopping_and_observing_a_proxy_tier_engine_are_not_errors() {
        let mut engine = ProxyEngineSupervisor;
        engine.stop().await.expect("nothing to release");
        assert_eq!(engine.health().await, ZapretEngineHealth::Stopped);
    }
}
