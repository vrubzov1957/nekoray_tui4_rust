//! The one supervisor contract the three raw-tier engines share (handbook §11.4).
//!
//! An engine is a supervised process (or, on macOS, a system daemon driven over a socket). The
//! contract is deliberately narrow — start, stop, observe — because everything platform-specific
//! about *how* an engine is started already lives behind
//! [`neko_platform::elevation::zapret_engine_run_command`] and the compiler.
//!
//! # Why `async fn` in the trait rather than a boxed future
//!
//! The handbook leaves this to the implementer. A build runs exactly one engine for its platform
//! (ADR-0027 decision 2), so the concrete type is chosen at compile time and the trait is never
//! used as `dyn`. `async fn` therefore costs nothing here and avoids adding an `async-trait`
//! dependency that the workspace does not otherwise need. The usual caveat — that `async fn` in a
//! trait cannot promise `Send` — does not apply, because every implementor is a plain `Send` state
//! machine and the trait itself already requires `Send`.

use crate::zapret::CompiledZapretConfig;
use neko_domain::PublicError;

/// What observing an engine found (handbook §11.4).
///
/// `Degraded` is distinct from `Failed` on purpose: a raw-tier engine can be alive and yet not
/// actually capturing, which must never be reported as healthy. §25's "`Enable` never degrades
/// silently" applies to observation too.
#[derive(Debug, Clone, PartialEq)]
pub enum ZapretEngineHealth {
    /// The process is alive and doing its job.
    Running,
    /// The process is alive, but something keeps it from doing its job. Never treated as healthy.
    Degraded { reason: String },
    /// Nothing is running.
    Stopped,
    /// The process ended, or could not be observed at all.
    Failed { error: PublicError },
}

/// Starts, stops and observes one raw-tier engine.
#[allow(async_fn_in_trait)]
pub trait ZapretEngineSupervisor: Send {
    /// Start the engine with `config`.
    ///
    /// # Errors
    ///
    /// Returns [`neko_domain::ErrorCode::RuntimeConflict`] when an engine is already running,
    /// [`neko_domain::ErrorCode::InvalidArgument`] when `config` targets a different engine or the
    /// run directory is unusable, and whatever
    /// [`neko_platform::elevation::zapret_engine_run_command`] reports when privilege cannot be
    /// obtained. A process that exits during startup is an error carrying its own output.
    async fn start(&mut self, config: CompiledZapretConfig) -> Result<(), PublicError>;

    /// Stop the engine and release everything it holds. Stopping an engine that is not running is
    /// a success, so a `Disable` after a crash is not an error.
    ///
    /// # Errors
    ///
    /// Returns an error only when a running process cannot be reaped.
    async fn stop(&mut self) -> Result<(), PublicError>;

    /// Observe the engine. Never starts or stops it, but may reap a process that has already died
    /// — otherwise a crashed engine could never be restarted.
    async fn health(&mut self) -> ZapretEngineHealth;
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::ErrorCode;

    #[test]
    fn failed_and_running_are_distinguishable() {
        // The distinction is the whole point of the type: an observer that collapsed these two
        // would report a dead engine as healthy.
        let failed = ZapretEngineHealth::Failed {
            error: PublicError::new(ErrorCode::ExternalProcessFailed, "gone"),
        };
        assert_ne!(failed, ZapretEngineHealth::Running);
        assert_ne!(failed, ZapretEngineHealth::Stopped);
        assert_ne!(
            ZapretEngineHealth::Degraded {
                reason: "no capture rule".to_owned()
            },
            ZapretEngineHealth::Running
        );
    }

    #[test]
    fn health_carries_the_reason_it_degraded_for() {
        let health = ZapretEngineHealth::Degraded {
            reason: "the capture rule is absent".to_owned(),
        };
        match health {
            ZapretEngineHealth::Degraded { reason } => {
                assert!(reason.contains("capture rule"), "{reason}");
            }
            other => panic!("expected Degraded, got {other:?}"),
        }
    }
}
