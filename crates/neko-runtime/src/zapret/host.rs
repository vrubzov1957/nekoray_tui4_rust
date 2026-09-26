//! The raw-tier engine *this* build runs (ADR-0027 decision 2).
//!
//! A build selects exactly one engine at compile time, so the engine is a concrete type and never a
//! trait object. This module is the single place that choice is written down: [`HostEngine`] is the
//! supervised `nfqws` process on Linux, and an uninhabited, refusing type on the platforms whose
//! engine arrives in a later bootstrap step (macOS `zapretd` = Z4, Windows `winws` = Z5).
//!
//! # Why one type with a refusing constructor rather than `cfg` at every call site
//!
//! The alternative is to gate the coordinator's slot on `target_os = "linux"`, which would put the
//! same `#[cfg]` into the file that owns the most intricate logic in the crate *and* make the whole
//! fifth plane uncompilable — therefore untestable — on every other host. One type with one contract
//! leaves the coordinator a single code path and confines the platform difference to a constructor.
//! `neko_platform::elevation::zapret_engine_run_command` is shaped the same way, for the same reason.
//!
//! # The placeholder is not a stub that pretends to work
//!
//! On those platforms [`HostEngine`] is an *empty enum*: no value of the type can exist, so
//! `Option<HostEngine>` is provably `None` and nothing downstream has to consult a flag to find out
//! whether an engine is really there. The refusal lives in the constructor and names the bootstrap
//! step that will add the engine, so the error a user sees says "not implemented yet, here is when",
//! not "unavailable", which would suggest a missing file.

#[cfg(target_os = "linux")]
pub use linux::HostEngine;
#[cfg(not(target_os = "linux"))]
pub use pending::HostEngine;

#[cfg(target_os = "linux")]
mod linux {
    use crate::zapret::engines::nfqws::{DEFAULT_QUEUE, NfqwsEngine};
    use crate::zapret::{
        CompiledZapretConfig, ZapretEngineHealth, ZapretEngineInfo, ZapretEngineSupervisor,
    };
    use neko_domain::{ErrorCode, PublicError, RawEngineKind};
    use std::path::{Path, PathBuf};

    /// The supervised `nfqws` process (handbook §12.2).
    ///
    /// A thin newtype over [`NfqwsEngine`], not a re-export, because the coordinator must be able to
    /// name one type on every platform and because construction — which is where "is this engine
    /// usable at all?" is decided — belongs here rather than in the coordinator.
    #[derive(Debug)]
    pub struct HostEngine {
        inner: NfqwsEngine,
    }

    impl HostEngine {
        /// Build the engine around the binary `info` resolved.
        ///
        /// The run directory is *not* created here, and deliberately not: it is created by the
        /// staging step inside `start`, which fills it at the same time. A directory created at
        /// construction would be one the engine could be launched into while it still held the
        /// *previous* strategy's files — or none at all — and `nfqws` would then fail to open every
        /// hostlist it was handed. Staging and the directory therefore have one owner and one
        /// moment.
        ///
        /// # Errors
        ///
        /// Returns [`ErrorCode::ZapretEngineUnavailable`] when `info` did not resolve to a usable
        /// engine — the error the resolver already built, so the reason names the concrete path or
        /// the concrete platform mismatch. Returns [`ErrorCode::InvalidArgument`] when `info`
        /// resolved to a *different* engine than this build runs, which is a wiring bug rather than
        /// a missing file.
        pub fn new(
            info: &ZapretEngineInfo,
            runtime_dir: &Path,
            run_dir: PathBuf,
            assets_dir: PathBuf,
        ) -> Result<Self, PublicError> {
            if let Some(error) = info.unavailable_error() {
                return Err(error);
            }
            if info.kind != RawEngineKind::Nfqws {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "this build runs the nfqws raw-tier engine, but the resolver returned {}",
                        display(info.kind)
                    ),
                ));
            }
            Ok(Self {
                inner: NfqwsEngine::new(
                    &info.path,
                    runtime_dir,
                    run_dir,
                    assets_dir,
                    DEFAULT_QUEUE,
                ),
            })
        }
    }

    impl ZapretEngineSupervisor for HostEngine {
        async fn start(&mut self, config: CompiledZapretConfig) -> Result<(), PublicError> {
            ZapretEngineSupervisor::start(&mut self.inner, config).await
        }

        async fn stop(&mut self) -> Result<(), PublicError> {
            ZapretEngineSupervisor::stop(&mut self.inner).await
        }

        async fn health(&mut self) -> ZapretEngineHealth {
            ZapretEngineSupervisor::health(&mut self.inner).await
        }

        fn pid(&self) -> Option<u32> {
            ZapretEngineSupervisor::pid(&self.inner)
        }

        fn privileged(&self) -> bool {
            ZapretEngineSupervisor::privileged(&self.inner)
        }
    }

    const fn display(kind: RawEngineKind) -> &'static str {
        match kind {
            RawEngineKind::Winws => "winws",
            RawEngineKind::Nfqws => "nfqws",
            RawEngineKind::Zapretd => "zapretd",
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod pending {
    use crate::zapret::{
        CompiledZapretConfig, ZapretEngineHealth, ZapretEngineInfo, ZapretEngineSupervisor,
    };
    use neko_domain::{ErrorCode, PublicError};
    use std::path::{Path, PathBuf};

    /// The engine of a platform whose raw-tier backend is a later bootstrap step.
    ///
    /// Uninhabited on purpose: there is no engine to hold, so no value of this type can be built and
    /// the coordinator's `Option<HostEngine>` is always `None` here. That is the truth — the refusal
    /// is produced once, by [`HostEngine::new`], instead of being re-checked at every use.
    #[derive(Debug)]
    pub enum HostEngine {}

    impl HostEngine {
        /// Always refuses.
        ///
        /// # Errors
        ///
        /// Always [`ErrorCode::ZapretEngineUnavailable`], naming the bootstrap step that will add the
        /// engine for this platform.
        pub fn new(
            info: &ZapretEngineInfo,
            _runtime_dir: &Path,
            _run_dir: PathBuf,
            _assets_dir: PathBuf,
        ) -> Result<Self, PublicError> {
            let step = if cfg!(target_os = "macos") {
                "the macOS raw-tier engine (`zapretd`) arrives in bootstrap step Z4"
            } else if cfg!(windows) {
                "the Windows raw-tier engine (`winws.exe`) arrives in bootstrap step Z5"
            } else {
                "no raw-tier engine is planned for this platform"
            };
            Err(
                PublicError::new(ErrorCode::ZapretEngineUnavailable, step).detail(
                    info.unavailable_reason
                        .clone()
                        .unwrap_or_else(|| "this build has no engine for this host".to_owned()),
                ),
            )
        }
    }

    // Every body below is `match *self {}`, which awaits nothing, so clippy's `unused_async_trait_impl`
    // is a true observation and not a bug: the trait's methods are declared `async fn`, and an impl
    // must match. The lint is silenced here rather than at each method so the *reason* stays in one
    // place next to the type that makes it true.
    #[allow(clippy::unused_async_trait_impl)]
    impl ZapretEngineSupervisor for HostEngine {
        async fn start(&mut self, _config: CompiledZapretConfig) -> Result<(), PublicError> {
            match *self {}
        }

        async fn stop(&mut self) -> Result<(), PublicError> {
            match *self {}
        }

        async fn health(&mut self) -> ZapretEngineHealth {
            match *self {}
        }

        fn pid(&self) -> Option<u32> {
            match *self {}
        }

        fn privileged(&self) -> bool {
            match *self {}
        }
    }
}
