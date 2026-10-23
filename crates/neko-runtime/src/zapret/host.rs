//! The raw-tier engine *this* build runs (ADR-0027 decision 2).
//!
//! **Deprecated (ADR-0044).** This is the per-platform engine, and the engine now runs as `nfqws`
//! inside a container exit instead (ADR-0041). `enable` reaches this module only when no container
//! runtime can serve, so it is kept — ADR-0041 decision 2 preserves the native paths, and a machine
//! without a container runtime must not lose the raw tier — but it is no longer where a strategy
//! goes, and nothing new should be built on it. See [`crate::zapret::exit`].
//!
//! A build selects exactly one engine at compile time, so the engine is a concrete type and never a
//! trait object. This module is the single place that choice is written down: [`HostEngine`] is the
//! supervised `nfqws` process on Linux, the `zapretd` control-socket client on macOS, and an
//! uninhabited, refusing type on the platform whose engine is still a later bootstrap step
//! (Windows `winws` = Z5).
//!
//! # Why one type with a refusing constructor rather than `cfg` at every call site
//!
//! The alternative is to gate the coordinator's slot on `target_os`, which would put the same
//! `#[cfg]` into the file that owns the most intricate logic in the crate *and* make the whole fifth
//! plane uncompilable — therefore untestable — on every other host. One type with one contract
//! leaves the coordinator a single code path and confines the platform difference to a constructor.
//! `neko_platform::elevation::zapret_engine_run_command` is shaped the same way, for the same reason.
//!
//! # The placeholder is not a stub that pretends to work
//!
//! On the remaining platform [`HostEngine`] is an *empty enum*: no value of the type can exist, so
//! `Option<HostEngine>` is provably `None` and nothing downstream has to consult a flag to find out
//! whether an engine is really there. The refusal lives in the constructor and names the bootstrap
//! step that will add the engine, so the error a user sees says "not implemented yet, here is when",
//! not "unavailable", which would suggest a missing file.
//!
//! # The two engines have different shapes, and the constructor hides that too
//!
//! `nfqws` is a child process this process owns; `zapretd` is a system `LaunchDaemon` reachable only
//! over a Unix socket (ADR-0029). The difference is entirely inside the two arms below — the
//! coordinator hands both the same four things (the resolved binary, the elevation runtime
//! directory, the run directory and the content-addressed asset store) and receives the same five
//! methods back.

#[cfg(target_os = "linux")]
use neko_domain::RawEngineKind;

#[cfg(target_os = "linux")]
pub use linux::HostEngine;
// DEPRECATED (ADR-0044): the macOS `zapretd` arm is off the tree — the module below is compiled out
// and this platform falls through to `pending`, which refuses with the reason.
// #[cfg(target_os = "macos")]
// pub use macos::HostEngine;
#[cfg(not(target_os = "linux"))]
pub use pending::HostEngine;

/// Whether this platform's [`HostEngine`] is a real engine rather than the refusing placeholder.
///
/// `true` exactly where `HostEngine::new` can return `Ok`: Linux's supervised `nfqws`. On macOS the
/// `zapretd` arm is retired (ADR-0044) and on Windows the `winws` backend still arrives in
/// bootstrap step Z5, so the constructor there **always** refuses — and a fallback that attempted it
/// would only retitle a failure with advice nobody can act on: the reported `winws is not installed …
/// fetch it with 'just zapret-dev-setup'` on a machine whose raw tier runs entirely in container
/// exits. `neko_control::ZapretService::enable_at` asks this before trying the deprecated host
/// placement (ADR-0160).
///
/// Whether the engine is *installed* is deliberately not part of the answer: a Linux host without
/// `nfqws` on disk still takes the fallback and gets the resolver's own reason back, which names the
/// concrete path. This predicate is about the backend existing in the build, not about bytes on the
/// machine.
#[must_use]
pub const fn host_engine_backend_exists() -> bool {
    cfg!(target_os = "linux")
}

/// The engine's name as the resolver and the argv spell it.
///
/// Shared by the two arms that can build an engine rather than repeated in each: a divergence here
/// would show up only in a diagnostic on one platform, which is exactly the kind of drift that
/// survives review.
#[cfg(target_os = "linux")]
const fn display(kind: RawEngineKind) -> &'static str {
    match kind {
        RawEngineKind::Winws => "winws",
        RawEngineKind::Nfqws => "nfqws",
        RawEngineKind::Zapretd => "zapretd",
    }
}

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
            // Linux has no daemon: `nfqws` is always a child of the runtime owner, so embed and
            // service are the same thing here and the placement is accepted and ignored.
            _placement: crate::zapret::ZapretPlacement,
        ) -> Result<Self, PublicError> {
            if let Some(error) = info.unavailable_error() {
                return Err(error);
            }
            if info.kind != RawEngineKind::Nfqws {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "this build runs the nfqws raw-tier engine, but the resolver returned {}",
                        super::display(info.kind)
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

        /// A platform with no system daemon has no job definitions to install.
        ///
        /// Present so the coordinator's "Install service" path is byte-for-byte the macOS one, and
        /// so the answer is stated in code rather than in a `cfg` at the call site.
        ///
        /// # Errors
        ///
        /// Always `Ok(())`.
        pub fn install_zapret_jobs(&self) -> Result<(), PublicError> {
            Ok(())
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
}

#[cfg(any())] // DEPRECATED (ADR-0044): compiled out — the macOS `zapretd` engine is gone.
mod macos {
    use crate::zapret::engines::zapretd::ZapretdEngine;
    use crate::zapret::{
        CompiledZapretConfig, ZapretEngineHealth, ZapretEngineInfo, ZapretEngineSupervisor,
    };
    use neko_domain::{ErrorCode, PublicError, RawEngineKind};
    use neko_platform::zapret_daemon::ZapretSystemPaths;
    use std::path::{Path, PathBuf};

    /// The system `zapretd` daemon, driven over its control socket (handbook §12.3, ADR-0029).
    ///
    /// A newtype over [`ZapretdEngine`] for the same two reasons the Linux arm is a newtype over
    /// `NfqwsEngine`: the coordinator names one type on every platform, and construction is where
    /// "is this engine usable at all?" is decided.
    #[derive(Debug)]
    pub struct HostEngine {
        inner: ZapretdEngine,
    }

    impl HostEngine {
        /// Build the engine around the binary `info` resolved and the daemon's fixed system
        /// locations.
        ///
        /// The system paths are resolved **here** rather than passed in, so the coordinator stays
        /// platform-neutral: its call site is byte-for-byte the Linux one. They are compile-time
        /// constants (§12.3), so resolving them neither reads the disk nor asks for privilege — the
        /// daemon is *installed* later, by the first `start`, which is the step that spends the one
        /// authorization (ADR-0029).
        ///
        /// # Errors
        ///
        /// Returns [`ErrorCode::ZapretEngineUnavailable`] when `info` did not resolve to a usable
        /// engine, [`ErrorCode::InvalidArgument`] when `info` resolved to a *different* engine than
        /// this build runs (a wiring bug, not a missing file), and whatever
        /// [`ZapretdEngine::new`] reports for a binary path that is not absolute.
        pub fn new(
            info: &ZapretEngineInfo,
            runtime_dir: &Path,
            run_dir: PathBuf,
            assets_dir: PathBuf,
            placement: crate::zapret::ZapretPlacement,
        ) -> Result<Self, PublicError> {
            if let Some(error) = info.unavailable_error() {
                return Err(error);
            }
            if info.kind != RawEngineKind::Zapretd {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "this build runs the zapretd raw-tier engine, but the resolver returned {}",
                        super::display(info.kind)
                    ),
                ));
            }
            // Embed mode never touches the fixed system locations (D1): the daemon is this process's
            // child, so its `--data`/`--socket` are app-owned, under the runtime directory this
            // process already owns.
            let paths = match placement {
                crate::zapret::ZapretPlacement::Embed => {
                    ZapretSystemPaths::embedded_in(runtime_dir)
                }
                crate::zapret::ZapretPlacement::Service => ZapretSystemPaths::resolve()?,
            };
            Ok(Self {
                inner: ZapretdEngine::new(
                    &info.path,
                    runtime_dir,
                    run_dir,
                    assets_dir,
                    paths,
                    placement,
                )?,
            })
        }

        /// The control socket this engine drives.
        ///
        /// Exposed because the socket *is* this platform's capture window: unlike `nfqws`, whose
        /// packets are steered by a rule we build, `zapretd` owns its own pf anchor and the socket is
        /// the only handle on it. A diagnostic that names the socket is naming the whole datapath.
        #[must_use]
        pub fn socket_path(&self) -> &Path {
            self.inner.socket_path()
        }

        /// Write the service's launchd job definitions without loading them.
        ///
        /// The platform-neutral name for ADR-0033 decision 5's second half: "Install service"
        /// installs `nekotuid` *and* `zapretd`, and only this platform has anything to install.
        ///
        /// # Errors
        ///
        /// Whatever rendering the plists or the privileged copy reports.
        pub fn install_zapret_jobs(&self) -> Result<(), PublicError> {
            self.inner.install_jobs()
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
}

#[cfg(not(target_os = "linux"))] // macOS falls through here now that its `zapretd` arm is gone.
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
            _placement: crate::zapret::ZapretPlacement,
        ) -> Result<Self, PublicError> {
            let step = if cfg!(windows) {
                "the Windows raw-tier engine (`winws.exe`) arrives in bootstrap step Z5"
            } else if cfg!(target_os = "macos") {
                "the macOS `zapretd` engine is retired (ADR-0044); the raw tier runs in a container \
                 exit"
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

        /// Nothing to install: this platform has no engine, so it has no service either.
        ///
        /// # Errors
        ///
        /// Never reached — there is no value of this type to call it on.
        pub fn install_zapret_jobs(&self) -> Result<(), PublicError> {
            match *self {}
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

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::zapret::ZapretEngineInfo;
        use neko_domain::RawEngineKind;

        /// The host engine of a platform whose raw-tier backend is a later bootstrap step refuses to
        /// be built, and says which step will add it.
        ///
        /// The assertion names the step rather than the code alone because that is the whole point of
        /// the placeholder: "not implemented yet, here is when" is actionable, "unavailable" reads as
        /// a missing file the user is expected to go and find.
        #[test]
        fn the_host_engine_refuses_where_the_backend_is_a_later_step() {
            let info = ZapretEngineInfo {
                kind: RawEngineKind::Winws,
                path: PathBuf::from("/nonexistent/winws.exe"),
                version: String::new(),
                available: false,
                unavailable_reason: Some("not installed".to_owned()),
                foreign_install_detected: false,
            };
            let error = HostEngine::new(
                &info,
                &PathBuf::from("/tmp"),
                PathBuf::from("/tmp/run"),
                PathBuf::from("/tmp/assets"),
                crate::zapret::ZapretPlacement::Service,
            )
            .expect_err("this platform has no engine yet");
            assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
            let expected_step = if cfg!(windows) {
                "Z5"
            } else if cfg!(target_os = "macos") {
                "retired (ADR-0044)"
            } else {
                "no raw-tier engine is planned"
            };
            assert!(
                error.message.contains(expected_step),
                "the refusal must name the step that resolves the engine: {error:?}"
            );
            assert_eq!(error.detail.as_deref(), Some("not installed"));
        }
    }
}

/// The predicate agrees with the constructor, on every platform — which is the whole contract.
///
/// A drifted pair is the failure this exists to catch: `enable_at` reading `true` where
/// `HostEngine::new` refuses would resurrect the stale placeholder message ADR-0160 removes, and
/// reading `false` where an engine could be built would silently drop ADR-0041 decision 2's
/// fallback on a machine without a container runtime. So the test builds the engine the predicate
/// claims is possible and asserts the two answers are the same one.
#[cfg(test)]
mod backend_predicate_tests {
    use super::{HostEngine, host_engine_backend_exists};
    use crate::zapret::{ZapretEngineInfo, ZapretPlacement};
    use neko_domain::RawEngineKind;
    use std::path::{Path, PathBuf};

    /// The engine is constructible exactly where [`host_engine_backend_exists`] says it is.
    #[test]
    fn the_predicate_agrees_with_the_constructor() {
        let info = ZapretEngineInfo {
            kind: RawEngineKind::Nfqws,
            path: PathBuf::from("/nonexistent/nfqws"),
            version: String::new(),
            // Available, so the Linux arm's `unavailable_error` check passes and the constructor's
            // answer is decided by the backend alone — the thing the predicate claims to answer.
            available: true,
            unavailable_reason: None,
            foreign_install_detected: false,
        };
        let built = HostEngine::new(
            &info,
            Path::new("/tmp"),
            PathBuf::from("/tmp/run"),
            PathBuf::from("/tmp/assets"),
            ZapretPlacement::Embed,
        )
        .is_ok();
        assert_eq!(
            built,
            host_engine_backend_exists(),
            "the predicate and the constructor disagree about this platform's host engine"
        );
    }
}

// The two arms that build an engine are the only ones whose behaviour is worth asserting here; the
// remaining platform is covered by `pending`'s own test above, and `display` does not exist there.
// Linux-only since ADR-0044: the macOS arm is compiled out, so the platform's engine *is* `nfqws`
// and `display` has one home.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::zapret::{CompileTarget, ZapretEngineInfo};
    use neko_domain::{ErrorCode, PublicError};
    use std::path::PathBuf;

    /// An `info` for `kind` that the resolver marked usable.
    ///
    /// `available: true` is what makes the constructor's second check reachable at all: the resolver
    /// never returns this shape for a kind that does not belong to the host, which is precisely why
    /// the check exists — it catches a caller that resolved one engine and compiled for another.
    fn usable(kind: RawEngineKind) -> ZapretEngineInfo {
        ZapretEngineInfo {
            kind,
            path: PathBuf::from("/usr/local/libexec").join(match kind {
                RawEngineKind::Winws => "winws.exe",
                RawEngineKind::Nfqws => "nfqws",
                RawEngineKind::Zapretd => "nekotui-zapretd",
            }),
            version: "1.0".to_owned(),
            available: true,
            unavailable_reason: None,
            foreign_install_detected: false,
        }
    }

    /// The engine this test host actually runs.
    fn host() -> RawEngineKind {
        if cfg!(target_os = "linux") {
            RawEngineKind::Nfqws
        } else {
            RawEngineKind::Zapretd
        }
    }

    /// A kind that is not this host's engine.
    fn foreign() -> RawEngineKind {
        if host() == RawEngineKind::Nfqws {
            RawEngineKind::Zapretd
        } else {
            RawEngineKind::Nfqws
        }
    }

    fn build(info: &ZapretEngineInfo) -> Result<HostEngine, PublicError> {
        HostEngine::new(
            info,
            std::path::Path::new("/tmp"),
            PathBuf::from("/tmp/run"),
            PathBuf::from("/tmp/assets"),
            crate::zapret::ZapretPlacement::Service,
        )
    }

    #[test]
    fn an_unavailable_engine_is_refused_with_the_resolvers_own_error() {
        // The refusal is the resolver's, not a second one built here: the reason names the concrete
        // path or the concrete platform mismatch, and rebuilding it would lose that.
        let mut info = usable(host());
        info.available = false;
        info.unavailable_reason = Some("not installed".to_owned());
        let error = build(&info).expect_err("an unusable engine");
        assert_eq!(error.code, ErrorCode::ZapretEngineUnavailable);
        assert_eq!(error.detail.as_deref(), Some("not installed"));
    }

    #[test]
    fn an_engine_of_another_kind_is_a_wiring_bug_not_a_missing_file() {
        // `available: true` for a foreign kind is a state the resolver cannot produce, so reaching
        // this branch means the caller resolved one engine and compiled for another. That is
        // `InvalidArgument`, not `ZapretEngineUnavailable` — the difference decides whether the user
        // goes looking for a file that was never the problem.
        let error = build(&usable(foreign())).expect_err("a wiring bug");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert!(
            error.message.contains(super::display(host())),
            "the refusal names the engine this build runs: {error:?}"
        );
        assert!(
            error.message.contains(super::display(foreign())),
            "and the one it was handed: {error:?}"
        );
    }

    #[test]
    fn the_host_engine_is_built_for_the_engine_this_platform_runs() {
        // The one test that proves the arm exists at all: before Z4's continuation this constructor
        // refused on macOS. It builds nothing on disk — `nfqws` is constructed around a path, and
        // `zapretd` additionally resolves §12.3's compile-time constants, which touch no file.
        let expected = if cfg!(target_os = "linux") {
            "NfqwsEngine"
        } else {
            "ZapretdEngine"
        };
        let engine = build(&usable(host())).expect("this platform's own engine");
        assert!(
            format!("{engine:?}").contains(expected),
            "the host engine wraps {expected}: {engine:?}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_engine_drives_the_socket_the_handbook_fixes() {
        // §12.3's socket is the whole datapath handle on this platform, so the constant the
        // coordinator will actually talk to is pinned here rather than assumed.
        let engine = build(&usable(RawEngineKind::Zapretd)).expect("zapretd");
        assert_eq!(
            engine.socket_path(),
            std::path::Path::new("/var/run/nekotui-zapretd.sock")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_embed_engine_drives_an_app_owned_socket_not_the_system_one() {
        // D1: embed mode is a child with app-owned paths, so its socket must be under the runtime
        // directory this process owns and must NOT be the service's `/var/run` socket. Sharing the
        // socket would make an embedded daemon and an installed service talk to each other.
        let engine = HostEngine::new(
            &usable(RawEngineKind::Zapretd),
            std::path::Path::new("/home/u/.nekotui"),
            PathBuf::from("/home/u/.nekotui/run"),
            PathBuf::from("/home/u/.nekotui/assets"),
            crate::zapret::ZapretPlacement::Embed,
        )
        .expect("an embed engine");
        assert_eq!(
            engine.socket_path(),
            std::path::Path::new("/home/u/.nekotui/zapret/zapretd.sock")
        );
    }

    /// The hinge Z4 handed to Z5: the target a caller compiles for and the engine the coordinator
    /// accepts must be the same choice.
    ///
    /// The two answers live in different files — [`CompileTarget::host`] in `compiler.rs`, the arm
    /// selected here — so nothing but this assertion stops them drifting. A mismatch would not fail
    /// loudly: [`compile`] would succeed and `HostEngine::new` would then refuse with
    /// `InvalidArgument` ("this build runs X, but the resolver returned Y"), which is easy to
    /// misread as a broken installation rather than as the wrong target.
    ///
    /// [`compile`]: crate::zapret::compile
    #[test]
    fn the_host_compile_target_feeds_the_engine_this_build_runs() {
        assert_eq!(
            CompileTarget::host().engine(),
            host(),
            "the target this build compiles for must name the engine this build runs"
        );
    }
}
