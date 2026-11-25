//! The one supervisor contract the three raw-tier engines share (handbook §11.4).
//!
//! **Deprecated as the raw tier's contract (ADR-0044).** A container exit has no supervisor in this
//! process: its lifecycle is the container runtime's own, driven through
//! [`crate::zapret::carrier`], and it deliberately is not a coordinator slot (handbook §7.2). Kept
//! because the per-platform engines are preserved (ADR-0041 decision 2) and this is their contract.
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

use crate::{
    recovery::RuntimeJournalRecord,
    zapret::{CompileTarget, CompiledZapretConfig},
};
use neko_domain::{
    ErrorCode, InstanceId, PublicError, RawEngineKind, RuntimeSlot, ZapretEngineSnapshot,
    ZapretEngineStatus, ZapretStrategyId,
};
use neko_platform::ProcessIdentity;
use sha2::{Digest, Sha256};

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

impl ZapretEngineHealth {
    /// `true` only when the engine is alive *and* doing its job.
    ///
    /// `Degraded` is deliberately `false`: §25's rule against silent degradation applies to
    /// observation too, and a raw-tier engine that is alive but not capturing must never be reported
    /// as healthy. This is what the runtime snapshot's `ready` flag is derived from.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        matches!(self, Self::Running)
    }

    /// `true` when the engine process exists, whether or not it is doing its job.
    ///
    /// Used by the §1 п.11 exclusion, which asks whether the raw-tier plane is *occupying* the
    /// packet path — a degraded engine still holds its NFQUEUE, so the conflict is real even when the
    /// engine is not filtering.
    #[must_use]
    pub const fn is_alive(&self) -> bool {
        matches!(self, Self::Running | Self::Degraded { .. })
    }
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

    /// The running engine's PID, or `None` when nothing is running.
    ///
    /// Not one of handbook §11.4's three methods. It is here because the durable runtime journal
    /// records a PID, and that journal is the only mechanism that can reap an engine orphaned by a
    /// crash — a root-owned `nfqws` holding an NFQUEUE keeps capturing packets after the user asked
    /// it to stop. The runtime snapshot's `pid` field needs the same value, so this is not
    /// journal-only bookkeeping. Recorded as a handbook gap in `project.json`.
    fn pid(&self) -> Option<u32>;

    /// Whether the running process must be signalled through the privilege boundary.
    ///
    /// Also an addition to §11.4, and for the same reason: recovery kills a journalled PID with
    /// `pkexec`/`sudo` when this is true and with a plain `kill` when it is false. Guessing wrong
    /// either fails to stop the engine or asks the user for authorization that is not needed.
    fn privileged(&self) -> bool;
}

// =============================================================================================
// The slot (handbook §10.1, §11.1)
// =============================================================================================

/// The machine's single raw-tier engine slot (handbook §10.1, §11.1).
///
/// §10.1 makes this module the owner-actor of the slot and §11.4 fixes the start/stop/observe
/// contract; this type is the concrete owner. Exactly one instance exists per backend, it holds the
/// host engine across `ZapretApply`/`ZapretStop`, and it is where the two derivations the coordinator
/// would otherwise repeat live: health -> [`ZapretEngineStatus`], and slot -> [`ZapretEngineSnapshot`].
///
/// # Why it is generic over the engine
///
/// `ZapretEngineSupervisor` declares `async fn`, which is not dyn-compatible, so the engine is a
/// concrete type — [`crate::zapret::host::HostEngine`] in a real build. Making the slot generic
/// rather than pinned to that type is what lets the state machine below be tested on any host with a
/// scripted engine, instead of only on the platform whose engine happens to be implemented.
#[derive(Debug)]
pub struct ZapretEngineSlot<E> {
    engine: E,
    /// Which engine this build runs. Recorded rather than asked of the engine: it is a property of
    /// the resolver's answer, and every engine would otherwise repeat the same constant.
    kind: RawEngineKind,
    strategy_id: Option<ZapretStrategyId>,
    generation: u64,
    plan_hash: Option<String>,
    /// The configuration that is running, kept so a replacement which fails to start can be rolled
    /// back to it. `None` means nothing is running.
    config: Option<CompiledZapretConfig>,
}

impl<E: ZapretEngineSupervisor> ZapretEngineSlot<E> {
    #[must_use]
    pub fn new(engine: E, kind: RawEngineKind) -> Self {
        Self {
            engine,
            kind,
            strategy_id: None,
            generation: 0,
            plan_hash: None,
            config: None,
        }
    }

    /// The last generation applied to this slot.
    ///
    /// Never decreases, not even across [`Self::stop`], so a consumer comparing generations cannot
    /// mistake a stop for a stale update.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// `true` while an engine process is alive.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.engine.pid().is_some()
    }

    /// Make `config` the running strategy.
    ///
    /// Three cases, in order: the same configuration is already alive and only the strategy identity
    /// changed; a *different* configuration replaces a running one, with rollback; or nothing is
    /// running and the engine simply starts.
    ///
    /// # Errors
    ///
    /// Whatever the engine reports, plus [`ErrorCode::ExternalProcessFailed`] when a replacement
    /// failed *and* the previous configuration could not be restored. The slot's own bookkeeping is
    /// updated only after the engine confirms it started, which is the "apply, then persist on
    /// success" order of §9.3 step 7: a failed start must never leave `active_strategy_id` pointing
    /// at a strategy that is not running.
    pub async fn start(
        &mut self,
        strategy_id: ZapretStrategyId,
        generation: u64,
        config: CompiledZapretConfig,
    ) -> Result<(), PublicError> {
        let plan_hash = config_hash(&config);
        if self.plan_hash.as_deref() == Some(plan_hash.as_str()) && self.is_running() {
            // Restarting an engine that is already running the same configuration would drop the
            // capture window for no reason, and `nfqws` refuses the second bind anyway.
            self.strategy_id = Some(strategy_id);
            self.generation = generation;
            return Ok(());
        }
        let previous = self.config.clone();
        if previous.is_some() {
            self.engine.stop().await?;
        }
        match self.engine.start(config.clone()).await {
            Ok(()) => {
                self.strategy_id = Some(strategy_id);
                self.generation = generation;
                self.plan_hash = Some(plan_hash);
                self.config = Some(config);
                Ok(())
            }
            Err(error) => self.restore(previous, error).await,
        }
    }

    /// Roll back to `previous` after a failed replacement.
    ///
    /// Mirrors `coordinator::apply_slot`: a replacement that fails must not leave the machine with no
    /// engine at all when the previous one was working, because "the new strategy was wrong" and "DPI
    /// filtering is now off" are very different outcomes for the user.
    async fn restore(
        &mut self,
        previous: Option<CompiledZapretConfig>,
        error: PublicError,
    ) -> Result<(), PublicError> {
        let Some(previous) = previous else {
            // Nothing was running before, so there is nothing to restore and the original error is
            // the whole truth.
            self.strategy_id = None;
            self.plan_hash = None;
            self.config = None;
            return Err(error);
        };
        match self.engine.start(previous).await {
            Ok(()) => Err(error.detail(
                "the new strategy failed to start; the previously running strategy was restored",
            )),
            Err(rollback) => {
                // The slot no longer holds a configuration, because none is running. Leaving the old
                // `strategy_id` in place would make the snapshot claim a strategy that is down.
                self.strategy_id = None;
                self.plan_hash = None;
                self.config = None;
                Err(PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "the new strategy failed to start and the previous one could not be restored",
                )
                .detail(format!(
                    "start: {}; rollback: {}",
                    error.message, rollback.message
                )))
            }
        }
    }

    /// Stop the engine. Succeeds when nothing is running, so a `Disable` after a crash is not an
    /// error.
    ///
    /// # Errors
    ///
    /// Only when a running process cannot be reaped.
    pub async fn stop(&mut self) -> Result<(), PublicError> {
        self.engine.stop().await?;
        self.strategy_id = None;
        self.plan_hash = None;
        self.config = None;
        Ok(())
    }

    /// Observe the engine without changing it.
    pub async fn health(&mut self) -> ZapretEngineHealth {
        self.engine.health().await
    }

    /// The snapshot `health` implies, which is what `Event::ZapretEngineChanged` carries (§10.4).
    #[must_use]
    pub fn snapshot(
        &self,
        health: &ZapretEngineHealth,
        updated_at_ms: i64,
    ) -> ZapretEngineSnapshot {
        let (status, last_error) = status_and_error(health);
        ZapretEngineSnapshot {
            active_strategy_id: self.strategy_id,
            engine: Some(self.kind),
            generation: self.generation,
            pid: self.engine.pid(),
            status,
            last_error,
            updated_at_ms,
            // The engine's own view, which knows what it is running and nothing about what the user
            // last *chose* — that is a preference the store owns (`zapret_engine_state.
            // last_strategy_id`), and a supervisor that guessed at it would be a second, worse
            // source of truth for it.
            last_strategy_id: None,
        }
    }

    /// The durable journal record for a live engine, or `None` when there is no process to record.
    ///
    /// The journal is what lets a crashed backend be cleaned up on the next start, and the recovery
    /// path refuses to kill anything whose recorded process-start identity does not match — so this
    /// deliberately reports the identity rather than only the PID.
    ///
    /// # What the record means on each platform
    ///
    /// On Linux the recorded pid *is* the thing to reap: an orphaned root-owned `nfqws` holds an
    /// NFQUEUE and keeps capturing packets after the user asked it to stop. On macOS the pid is the
    /// system daemon's, which is supposed to outlive us and is restarted by launchd if killed — so
    /// recovery uses the record only as the statement "a datapath was live" and takes it down over
    /// the control socket instead (`recovery::stop_raw_tier`). The identity is still recorded there
    /// because the record's shape is the journal's, not this platform's.
    #[must_use]
    pub fn journal_record(&self, instance_id: InstanceId) -> Option<RuntimeJournalRecord> {
        let pid = self.engine.pid()?;
        let plan_hash = self.plan_hash.clone()?;
        let process_start_id = ProcessIdentity::inspect(pid)
            .ok()
            .flatten()
            .map(|process| process.start_id);
        Some(RuntimeJournalRecord {
            slot: RuntimeSlot::Zapret,
            generation: self.generation,
            plan_hash,
            owner_instance_id: instance_id.to_string(),
            pid: Some(pid),
            process_start_id,
            // An argv engine has no configuration *file* — the configuration is the command line —
            // so there is nothing for recovery to remove. Pointing this at the run directory would be
            // worse than leaving it empty: `recover_runtime_journal` calls `remove_file` on this path,
            // and a directory makes that fail, turning a clean recovery into a hard error.
            config_path: None,
            privileged: self.engine.privileged(),
            status: "running".into(),
        })
    }
}

/// `health` projected onto the persisted status enum, plus the message that belongs with it.
///
/// [`ZapretEngineStatus`] has no `Degraded` variant (it mirrors the `zapret_engine_state.status`
/// CHECK constraint), so a degraded engine is reported as `Running` *with* a `last_error`. That is
/// not silent degradation — §25's rule is that `Enable` never degrades silently, and the reason
/// travels in the snapshot either way — it is the narrowest encoding the persisted enum allows.
fn status_and_error(health: &ZapretEngineHealth) -> (ZapretEngineStatus, Option<String>) {
    match health {
        ZapretEngineHealth::Running => (ZapretEngineStatus::Running, None),
        ZapretEngineHealth::Degraded { reason } => {
            (ZapretEngineStatus::Running, Some(reason.clone()))
        }
        // `Idle`, not a hypothetical `Stopped`: it is the state `zapret_engine_state` is seeded with
        // and the one that means "no strategy is active".
        ZapretEngineHealth::Stopped => (ZapretEngineStatus::Idle, None),
        ZapretEngineHealth::Failed { error } => (
            ZapretEngineStatus::Failed,
            Some(match &error.detail {
                Some(detail) => format!("{} ({detail})", error.message),
                None => error.message.clone(),
            }),
        ),
    }
}

/// A stable digest of a compiled configuration, for the journal's `plan_hash` column.
///
/// Length-prefixed rather than joined with a separator, because a separator makes different
/// configurations collide: `["a", "b c"]` and `["a b", "c"]` are indistinguishable once the
/// boundaries are gone. The target is part of the digest so the same flags compiled for `winws` and
/// for `nfqws` are two different plans.
fn config_hash(config: &CompiledZapretConfig) -> String {
    let mut hasher = Sha256::new();
    match config {
        CompiledZapretConfig::Argv(compiled) => {
            hasher.update(b"argv");
            hasher.update(target_tag(compiled.target));
            for arg in &compiled.argv {
                let bytes = arg.to_string_lossy();
                hasher.update(bytes.as_bytes());
                hasher.update([0u8]);
            }
        }
        CompiledZapretConfig::Toml(compiled) => {
            hasher.update(b"toml");
            hasher.update(compiled.toml.as_bytes());
        }
    }
    hex::encode(hasher.finalize())
}

const fn target_tag(target: CompileTarget) -> [u8; 1] {
    match target {
        CompileTarget::WinwsArgv => *b"w",
        CompileTarget::NfqwsArgv => *b"n",
        // `2` for the second nfqueue engine; distinct from `n` so a cached z1 artifact is never
        // mistaken for a z2 one.
        CompileTarget::Nfqws2Argv => *b"2",
        CompileTarget::ZapretdToml => *b"t",
    }
}

#[cfg(test)]
mod tests;
