//! The DNS subsystem's control half: the transaction that turns it on, and the guard that turns it
//! back off (`dns-subsystem-decision-v1.md` §D7, §D8).
//!
//! # The one thing this module is careful about
//!
//! Pointing a machine's resolver at a container this program started is the only operation in this
//! product that can leave a user with **no DNS at all**, and it is not a reversible-by-retry failure:
//! a machine whose resolver is a container that is not running cannot resolve the name of the proxy
//! server it would need to reach to fix anything. Three rules follow from that, and they are the
//! reason the code is shaped the way it is rather than the other way around.
//!
//! 1. **The snapshot is written before the machine is touched.** A crash between the two leaves a
//!    journal row that says we own a setting we may or may not have changed, and the safe answer to
//!    that ambiguity is to put the snapshot back: restoring a value that was already there costs
//!    nothing, and not restoring a value that was changed costs every name on the machine.
//! 2. **Every failure at or after the apply restores, exactly once.** The restore is a single call on
//!    a single path — [`rollback`] — and [`the_transaction_restores_exactly_once_however_it_fails`]
//!    is the test that keeps a second one from appearing.
//! 3. **A disable restores the system resolver before it stops the engine** (§D7). A container that is
//!    still running is a resource; a machine pointed at a container that has been stopped is an
//!    outage.
//!
//! # The address is discovered, not assumed
//!
//! Every rule above is about the machine's resolver, and this module deliberately never spells out
//! what the machine is pointed **at**. `127.0.0.1` is the right answer only where the container
//! runtime binds the published port on this machine; on macOS the runtime is a virtual machine, and
//! the address the host reaches it at is that machine's own (ADR-0071). So the address is a question
//! for the container runtime — [`DnsEffects::resolver_endpoint`] — asked **once** per transaction and
//! threaded through every step that has to agree about it: the port mapping, the OS write, and both
//! canaries. A transaction that read a constant would point the machine at a port nothing is
//! published on, and the failure that produced would be exactly the one this module exists to
//! prevent.
//!
//! # Why the transaction is written against a trait
//!
//! [`DnsEffects`] is every effect the transaction has on the world, and the transaction itself is a
//! free function over it. The reason is not testability in the abstract — it is that the properties
//! above are about the **order** of effects, and an order can only be pinned by an implementation that
//! records the order it was called in. A container runtime, a `sudo` lease and a live provider are
//! three things a test in this workspace cannot have; a recording fake is a thing it can have, and it
//! is what lets rule 2 above be a test rather than a comment.
//!
//! The production implementation is [`DnsService`], which is also the type the rest of the product
//! uses. It is built per call rather than stored, for the same reason `AppService::zapret_service` is:
//! the handles it holds are `Arc` clones, and a stored one would make every process pay for a
//! container probe it may never run.
//!
//! # What the guard's single pass decides, and why it is one rule and not two
//!
//! §D8 describes two behaviours — roll back when the engine dies, and re-arm after a reboot when
//! `intent` says the user wants it. They are written here as **one pass of one rule**, because they
//! are two readings of the same question ("is the machine's state what the user asked for?") and two
//! code paths would be two places for the answer to differ:
//!
//! * we hold the setting and the resolver is not serving → put the setting back (the user's names
//!   work again, at the provider);
//! * the user wants it and the resolver *is* serving and we do not hold the setting → run the
//!   transaction.
//!
//! The two conditions cannot both be true, so the pass cannot oscillate: rolling back needs the
//! resolver to be down and re-arming needs it to be up. A boot pass therefore rolls back immediately
//! (a container runtime that has just started is not serving yet) and a later pass re-arms — which is
//! §D8's "the blackout window is excluded by construction", as a consequence rather than as a second
//! mechanism.
//!
//! Two things §D8 names are deliberately **not** here. The two-consecutive-failures threshold is a
//! property of the loop that calls this pass, not of the pass (a pass has no memory, and giving it one
//! would make `guard --once` behave differently from the first iteration of the loop). And the
//! best-effort system notification is the caller's, because this module has no idea whether anyone is
//! looking at the screen.

use crate::zapret::runtime_port_holder;
use neko_domain::{
    DnsBackendKind, DnsCoverage, DnsIncident, DnsIncidentReason, DnsSnapshot, DnsState,
    DnsUpstream, ErrorCode, PublicError, RuntimeStatus,
};
use neko_platform::{
    AppPaths, DnsOsSnapshot, MacDnsSnapshot, NativeSystemDns, ResolvedDnsSnapshot,
    SystemDnsBackend,
    dns_probe::{self, CanaryVerdict, RecordType},
    elevation::Prompt,
};
use neko_runtime::{
    RuntimeHandle,
    dns::{self as runtime_dns, ContainerDnsEngine, DnsEngine, DnsHealth, DnsRun},
};
use neko_store::{DbHandle, DnsPersistedState};
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    path::Path,
    time::Duration,
};

/// The names the canary asks about, and why each one is there.
///
/// Two positive names rather than one, because a single site's verdict is one site's accident — and
/// the second one is not a second `youtube.com`: a resolver that answers for one blocked site and not
/// another is a different failure from one that answers for neither.
///
/// Both are asked about **both** record families, and the two questions are not the same question:
///
/// * `A` must come back with addresses. Every name here has them, so an empty answer is a fault.
/// * `AAAA` is the **forgery probe** — one Moscow provider forged only `AAAA`, and a canary that asked
///   only `A` would have seen success. It is allowed to come back honestly empty, because a name need
///   not have `AAAA` records at all: `discord.com` has `A` and no `AAAA`, measured against our
///   resolver, `1.1.1.1` and `8.8.8.8`. See [`Acceptance`] and ADR-0073.
const CANARY_POSITIVE: [&str; 2] = ["www.youtube.com", "discord.com"];

/// A name that resolves on any working resolver, so a failure here is about **us** and not the network.
///
/// Judged with [`Acceptance::Records`], which makes this the one probe that proves the resolver returns
/// *addresses* rather than merely answering. It carries that burden so the positive names do not have
/// to, and step 8 of the transaction re-proves it end to end through the operating system.
const CANARY_CONTROL: &str = "example.com";

/// A name that cannot exist. A resolver that answers it with **addresses** is inventing them.
///
/// Not "a name that must come back `NXDOMAIN`": IANA's `example.com` is served by Cloudflare and
/// answers an empty `NOERROR` with a SOA for a name that does not exist — from our resolver, from
/// `1.1.1.1` and from `8.8.8.8` alike. Both shapes of honest negative answer are accepted
/// ([`neko_platform::dns_probe::judge_negative`]); what is refused is an address, and `NXDOMAIN` with
/// nothing in `AUTHORITY` behind it.
const CANARY_NEGATIVE: &str = "nekotui-canary-check.example.com";

/// How long one canary probe is given.
const CANARY_TIMEOUT: Duration = Duration::from_millis(1500);

/// What one canary question is allowed to answer with.
///
/// The three questions §D7 asks are not the same question, and collapsing them into one "the verdict
/// must be `Ok`" is what failed a working resolver (ADR-0073). A name that must have records of a type,
/// a name that must merely exist, and a name that must not exist are three different demands, and each
/// one is stated here rather than inferred from a `bool` at the call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Acceptance {
    /// The answer must carry addresses: `Ok` and nothing else. The control's rule.
    Records,
    /// The name must exist, but need not have this type: `Ok`, or the honest empty answer
    /// [`CanaryVerdict::NoData`]. The forgery probes' rule.
    Exists,
    /// The name must not exist: `Ok`, which for a negative question means an honest negative answer.
    Absent,
}

impl Acceptance {
    /// Whether `verdict` satisfies this demand.
    fn accepts(self, verdict: &CanaryVerdict) -> bool {
        match self {
            Self::Records | Self::Absent => verdict.is_ok(),
            Self::Exists => verdict.is_honest(),
        }
    }
}

/// The version of the mirror document. Written into it so that a boot guard from an older build
/// refuses a newer file rather than misreading it.
const MIRROR_VERSION: u32 = 1;

// ── the effect port ──────────────────────────────────────────────────────────────────────────────

/// Every effect the DNS transaction has on the world.
///
/// Seventeen methods, and the count is the point rather than an accident: the transaction's contract
/// is an *order*, and an order over an opaque "do the thing" would not be checkable. Each method here
/// is one thing a test can fail, one at a time, which is what makes
/// [`the_transaction_restores_exactly_once_however_it_fails`] exhaustive rather than illustrative.
///
/// The `allow` is the same one `DnsEngine` carries and for the same reason: this trait is implemented
/// and called inside this workspace, and an `impl Future` spelling would only buy a `Send` bound
/// nothing here needs.
#[allow(async_fn_in_trait)]
pub trait DnsEffects: Send + Sync {
    /// Which OS mechanism this build drives, **without touching the machine**.
    fn backend_kind(&self) -> DnsBackendKind;

    /// The address this machine reaches the resolver at, and the one the system resolver is pointed
    /// at.
    ///
    /// A question rather than a constant, and it is the runtime that answers it (ADR-0071): loopback
    /// where the container runtime binds the published port on this machine, and the runtime's own
    /// address where the runtime is a virtual machine. The transaction asks **once** and threads the
    /// answer, so that the port mapping, the OS write and the two canaries cannot disagree about
    /// where the resolver is — which is the one disagreement that leaves a machine with no names.
    ///
    /// A fake's answer is loopback: a double that had to reach a container runtime to say where it
    /// was would stop being usable for the properties this trait exists to test.
    async fn resolver_endpoint(&self) -> SocketAddr;

    /// Whether the container runtime can serve at all: CLI present, daemon answering, image present.
    async fn runtime_ready(&self) -> Result<(), PublicError>;

    /// The candidate upstreams that answer, in preset order (§D2).
    async fn sweep(&self) -> Result<Vec<DnsUpstream>, PublicError>;

    /// The resolver's own health, observed rather than remembered (ADR-0037/0052).
    async fn engine_health(&self) -> DnsHealth;

    /// Start the resolver with `upstreams`.
    async fn engine_start(&self, upstreams: &[DnsUpstream]) -> Result<(), PublicError>;

    /// Stop and remove the resolver.
    async fn engine_stop(&self) -> Result<(), PublicError>;

    /// One `docker start` on a container that exists and is not running (§D8's cheap repair).
    async fn engine_start_existing(&self) -> Result<(), PublicError>;

    /// The §D7 step-4 canary: a query straight at the resolver.
    async fn canary_direct(&self) -> Result<(), DnsIncident>;

    /// The §D7 step-8 canary: a query through the operating system's resolver.
    async fn canary_system(&self) -> Result<(), DnsIncident>;

    /// The OS resolver configuration as it is right now.
    fn observe_system(&self) -> Result<DnsOsSnapshot, PublicError>;

    /// Point the OS resolver at `servers`, returning the state observed **after** the change.
    fn apply_system(
        &self,
        servers: &[IpAddr],
        prompt: Prompt,
    ) -> Result<DnsOsSnapshot, PublicError>;

    /// Put a snapshot back.
    fn restore_system(&self, snapshot: &DnsOsSnapshot, prompt: Prompt) -> Result<(), PublicError>;

    /// The durable journal.
    async fn load_journal(&self) -> Result<DnsPersistedState, PublicError>;

    /// Write the durable journal.
    async fn save_journal(&self, state: DnsPersistedState) -> Result<(), PublicError>;

    /// Write the boot guard's mirror of the journal.
    fn write_mirror(&self, state: &DnsPersistedState) -> Result<(), PublicError>;

    /// Remove the boot guard's mirror.
    fn clear_mirror(&self) -> Result<(), PublicError>;
}

// ── the transaction (§D7) ────────────────────────────────────────────────────────────────────────

/// Turn the subsystem on: preflight, engine, canary, snapshot, apply, prove, commit.
///
/// `prompt` is passed through to the OS write and is the caller's statement about its own standing:
/// [`Prompt::Allowed`] for the key the user pressed, [`Prompt::Never`] for the guard re-arming in the
/// background (ADR-0058). This function does not decide that, because it cannot know it.
///
/// # What is left behind when a step fails
///
/// | Failed at | Engine | System resolver | `intent` | Incident recorded | Returned |
/// |---|---|---|---|---|---|
/// | preflight | untouched | untouched | unchanged | no | the preflight's refusal |
/// | sweep | untouched | untouched | unchanged | no | "no reachable upstream" |
/// | engine start | partial | untouched | unchanged | **yes** | the runtime's refusal |
/// | step-4 canary | **running** | untouched | unchanged | **yes** | the canary's incident |
/// | unsupported backend | **running** | untouched | unchanged | yes | `Ready` |
/// | apply / step-8 canary / commit | running | **restored** | **true** | yes | the failure, with the rollback's own |
///
/// The step-4 row is deliberate: §D7 keeps the container so the user can look at it, and the incident
/// is recorded so `nekotui dns doctor` can explain what it saw.
///
/// The `intent` column is the interesting one. It is written at step 5, together with the snapshot,
/// and **not** before: a failure at the canary means the resolver is up but answering wrongly, and a
/// background retry would ask it the same question and get the same wrong answer. A failure *after*
/// step 5 is a different animal — the resolver has already proved it answers correctly, so what failed
/// is a race or a slow flush, and a retry is exactly right. That is why the two rows differ.
///
/// The "incident recorded" column is the other boundary, and it is "from the point the machine may
/// have gained something": a preflight that never reached the runtime and a sweep that kept nothing
/// both leave the world exactly as they found it, so the refusal the caller gets *is* the explanation.
/// From `engine_start` onward a container may exist, and a container nobody can explain is one
/// `doctor` has to be able to talk about.
pub async fn enable<E: DnsEffects>(
    effects: &E,
    prompt: Prompt,
) -> Result<DnsSnapshot, PublicError> {
    let backend = effects.backend_kind();
    let mut journal = effects.load_journal().await?;

    // 1. Preflight. Nothing has been touched yet, so there is nothing to undo.
    effects.runtime_ready().await?;

    // 1b. Where the resolver will be. Asked once, here, and threaded through everything that has to
    //     agree about it. It comes *after* the preflight rather than before because discovery is a
    //     question put to the container runtime, and asking a runtime that has just failed its own
    //     preflight is asking a process that may not be there to answer (ADR-0071).
    let endpoint = effects.resolver_endpoint().await;

    // 2. The upstream set, before the engine: `start` takes the upstreams and writes them into the
    //    seed config, so a sweep after the start would be a second restart for one decision. §D7
    //    numbers the start before the sweep because its engine can be started without a config and
    //    reconfigured through the control API; ours cannot, and the difference is recorded in the
    //    working notes.
    let upstreams = effects.sweep().await?;
    if upstreams.is_empty() {
        return Err(no_reachable_upstream());
    }

    // 3. The engine. From here on a container may exist, so a failure is recorded: a container nobody
    //    can explain is one `nekotui dns doctor` has to be able to talk about.
    if let Err(error) = effects.engine_start(&upstreams).await {
        // A busy port is a runtime condition with its own repair, not "the engine is down"; the
        // incident is what a later `dns status`/`doctor` reads, so the code must survive into it.
        let reason = if error.code == ErrorCode::PortBusy {
            DnsIncidentReason::PortLost
        } else {
            DnsIncidentReason::EngineDown
        };
        let incident = incident_of(&error, reason);
        return Err(record_and_refuse(effects, journal, incident, error).await);
    }

    // 4. The canary **before** the machine is pointed at us. A resolver that cannot answer is not one
    //    to make the whole machine depend on, and the container is deliberately left running.
    if let Err(incident) = effects.canary_direct().await {
        let error = error_of(&incident);
        return Err(record_and_refuse(effects, journal, incident, error).await);
    }

    // 5. §D3's other end: a platform with no supported backend gets `Ready` and an instruction, never
    //    a half-applied change. The engine stays up because it is answering — it is simply not
    //    reachable by anything but a caller that knows the port.
    if !backend.is_supported() {
        journal.generation = journal.generation.saturating_add(1);
        journal.status = "ready".into();
        journal.upstreams_json = json_of(&upstreams);
        let incident = DnsIncident {
            reason: DnsIncidentReason::NotSupported,
            detail: format!(
                "this platform has no resolver backend this build can drive ({}) — the resolver is \
                 running on {endpoint} and nothing was changed",
                backend.as_str()
            ),
            at_ms: now_ms(),
        };
        journal.last_incident_json = json_of(&incident);
        effects.save_journal(journal.clone()).await?;
        return Ok(snapshot_from(&journal, DnsState::Ready, None));
    }

    // 6. The snapshot, written **before** the machine is touched, together with the ownership bit.
    //
    //    Ownership is claimed here rather than after the apply, and the reason is a crash: a machine
    //    left pointing at a resolver whose journal row says "not ours" is a machine whose guard will
    //    not put anything back. `applied_state_json` stays null to say "the apply may or may not have
    //    happened", which is exactly the ambiguity the guard resolves by restoring.
    let before = effects.observe_system()?;
    journal.generation = journal.generation.saturating_add(1);
    journal.intent = true;
    journal.enabled_by_us = true;
    journal.backend = Some(backend.as_str().to_owned());
    journal.snapshot_json = json_of(&before);
    journal.applied_state_json = None;
    journal.upstreams_json = json_of(&upstreams);
    journal.status = "enabling".into();
    effects.save_journal(journal.clone()).await?;
    effects.write_mirror(&journal)?;

    // 7. Apply, and from here on every failure restores. The address is the one the runtime gave at
    //    step 1b, not a constant: it is the same value the port is published on, so a machine pointed
    //    anywhere else would be a machine asking a port nothing answers on (ADR-0071).
    let applied = match effects.apply_system(&[endpoint.ip()], prompt) {
        Ok(applied) => applied,
        Err(error) => {
            let incident = incident_of(&error, DnsIncidentReason::ApplyFailed);
            return Err(rollback(effects, journal, &before, prompt, incident, error).await);
        }
    };

    // 8. The canary through the operating system, which is the only proof that the machine is really
    //    talking to us rather than to the provider: step 4 proved the resolver answers, and this
    //    proves the *machine* reaches it.
    if let Err(incident) = effects.canary_system().await {
        let error = error_of(&incident);
        return Err(rollback(effects, journal, &before, prompt, incident, error).await);
    }

    // 9. Commit. The last step, and still inside the rollback rule: a change nothing can explain is a
    //    change the next launch cannot act on — `applied_state_json` is what tells our state from an
    //    external one — so a transaction that cannot be recorded is undone rather than left half-known.
    journal.applied_state_json = json_of(&applied);
    journal.status = "enabled".into();
    journal.last_incident_json = None;
    if let Err(error) = effects.save_journal(journal.clone()).await {
        let incident = incident_of(&error, DnsIncidentReason::JournalFailed);
        return Err(rollback(effects, journal, &before, prompt, incident, error).await);
    }
    effects.write_mirror(&journal)?;
    // The observation the apply returned, paired with the address it was made against: the two are
    // what let the snapshot say "the machine points at us" rather than "the machine was written to".
    let observed = Observation {
        snapshot: applied,
        endpoint,
    };
    Ok(snapshot_from(&journal, DnsState::On, Some(&observed)))
}

/// Turn the subsystem off: record the intent, put the system resolver back, **then** stop the engine.
///
/// # Why the intent is written first
///
/// `intent` is what the guard re-arms from, so a crash between "the user pressed the key" and "the
/// machine is back at the provider" must not leave it set: the guard would put the machine back onto
/// a resolver the user had just asked to stop using. Recording the intent first makes the durable
/// state agree with the user at every instant of the operation.
///
/// # Why the engine is stopped last
///
/// §D7: continuity of names matters more than the resources a running container costs. So the order is
/// restore → stop, and never the other way round. If the restore fails the engine is deliberately left
/// running and the error is returned — the machine still points at it, so stopping it would be the
/// outage this ordering exists to prevent.
pub async fn disable<E: DnsEffects>(
    effects: &E,
    prompt: Prompt,
) -> Result<DnsSnapshot, PublicError> {
    let mut journal = effects.load_journal().await?;
    journal.intent = false;
    journal.status = "disabling".into();
    effects.save_journal(journal.clone()).await?;

    if journal.enabled_by_us {
        let before = journal
            .snapshot_json
            .as_deref()
            .and_then(|value| serde_json::from_str::<DnsOsSnapshot>(value).ok());
        let Some(before) = before else {
            // No snapshot is not "nothing to do": it is a journal that cannot be acted on. Ownership
            // is dropped — the guard must not restore from a snapshot it does not have — and the OS is
            // left exactly as it is, which is the honest end of a journal this module never wrote.
            journal.enabled_by_us = false;
            journal.applied_state_json = None;
            journal.status = "disabling_without_snapshot".into();
            effects.save_journal(journal.clone()).await?;
            effects.clear_mirror()?;
            let stopped = effects.engine_stop().await.err();
            return Ok(
                snapshot_from(&journal, DnsState::Off, None).with_message(stop_note(stopped))
            );
        };
        // The restore is the half that must succeed. A failure here returns with ownership intact, so
        // the guard keeps trying — which is the whole reason `enabled_by_us` is cleared after it and
        // not before.
        effects.restore_system(&before, prompt)?;
        journal.enabled_by_us = false;
        journal.applied_state_json = None;
    }

    journal.status = "idle".into();
    effects.save_journal(journal.clone()).await?;
    effects.clear_mirror()?;
    // A failure to stop the container is **not** a failure of the operation: the machine is already
    // back at the provider, which is what the user asked for. It is reported, not raised — the next
    // enable replaces the container anyway.
    let stopped = effects.engine_stop().await.err();
    Ok(snapshot_from(&journal, DnsState::Off, None).with_message(stop_note(stopped)))
}

/// One pass of the guard (§D8): roll back if we hold a setting the resolver cannot serve, re-arm if
/// the user wants one we do not hold.
///
/// `prompt` is [`Prompt::Never`] for every caller this product has — a boot unit and a periodic tick —
/// and it is an argument rather than a constant only because the pass is also the thing `AppService`
/// runs at startup, where a caller might reasonably have a live authorization.
pub async fn guard<E: DnsEffects>(
    effects: &E,
    prompt: Prompt,
) -> Result<DnsGuardOutcome, PublicError> {
    let journal = effects.load_journal().await?;
    if !journal.intent && !journal.enabled_by_us {
        return Ok(DnsGuardOutcome {
            action: DnsGuardAction::Idle,
            snapshot: snapshot_from(&journal, DnsState::Off, None),
        });
    }

    let health = effects.engine_health().await;

    if journal.enabled_by_us && !health.is_serving() {
        // §D8's one cheap repair before giving up: a container that exists and is not running is
        // started where it is. `Absent` is not repaired here — `docker start` cannot create a
        // container, and recreating one is the user's transaction, not a timer's.
        if matches!(health, DnsHealth::Stopped) {
            let _ = effects.engine_start_existing().await;
            if effects.engine_health().await.is_serving() {
                return Ok(DnsGuardOutcome {
                    action: DnsGuardAction::Restarted,
                    snapshot: snapshot_from(&journal, DnsState::On, None),
                });
            }
        }
        let Some(before) = journal
            .snapshot_json
            .as_deref()
            .and_then(|value| serde_json::from_str::<DnsOsSnapshot>(value).ok())
        else {
            return Ok(DnsGuardOutcome {
                action: DnsGuardAction::RollbackFailed,
                snapshot: snapshot_from(&journal, DnsState::Degraded, None),
            });
        };
        let incident = DnsIncident {
            reason: reason_for_health(&health),
            detail: format!(
                "the resolver stopped answering ({}) and the system resolver was put back; \
                 names work again through the provider, but a blocked site may not open until the \
                 container runtime is available again",
                describe_health(&health)
            ),
            at_ms: now_ms(),
        };
        match effects.restore_system(&before, prompt) {
            Ok(()) => {
                let mut rolled_back = journal;
                rolled_back.enabled_by_us = false;
                rolled_back.applied_state_json = None;
                // `intent` is deliberately **not** cleared: the user asked for this and we will arm it
                // again the moment the resolver is serving. Clearing it here is how the subsystem
                // would silently turn itself off after every reboot.
                rolled_back.status = "rolled_back".into();
                rolled_back.last_incident_json = json_of(&incident);
                effects.save_journal(rolled_back.clone()).await?;
                effects.clear_mirror()?;
                return Ok(DnsGuardOutcome {
                    action: DnsGuardAction::RolledBack,
                    snapshot: snapshot_from(&rolled_back, DnsState::Off, None),
                });
            }
            Err(error) => {
                // Ownership stays: the machine is still pointed at us, so the next pass has to try
                // again. Dropping it here would leave a machine with a resolver nothing will fix.
                let mut failed = journal;
                failed.status = "rollback_failed".into();
                failed.last_incident_json = json_of(&incident);
                effects.save_journal(failed.clone()).await?;
                return Err(error);
            }
        }
    }

    if journal.intent && !journal.enabled_by_us && health.is_serving() {
        // The re-arm. It is the whole transaction rather than a shortcut, because "the resolver is
        // serving" is not the same fact as "the machine is pointed at it" — and it is `enable` that
        // proves the second one with the system-path canary.
        match enable(effects, prompt).await {
            Ok(snapshot) => {
                return Ok(DnsGuardOutcome {
                    action: DnsGuardAction::ReArmed,
                    snapshot,
                });
            }
            Err(error) => {
                // Not an error of the pass: a re-arm that cannot complete leaves the machine exactly
                // as it was — at the provider, with names working — which is a state the guard may
                // return to, not a failure it should report as one.
                tracing::info!(
                    code = ?error.code,
                    message = %error.message,
                    "the DNS guard could not re-arm the resolver"
                );
                return Ok(DnsGuardOutcome {
                    action: DnsGuardAction::Idle,
                    snapshot: snapshot_from(&journal, DnsState::Off, None),
                });
            }
        }
    }

    // Nothing to do — and the state still has to be the *right* one. This branch is reached only with
    // `enabled_by_us` set: every other combination returned above. So the machine was pointed at us by
    // this product and the resolver is answering, which is `On`. Reporting `Ready` here said "the
    // system resolver is untouched" about a setting we had just written — the same class of defect as
    // ADR-0070's readiness message naming a healthy resolver. The `Restarted` branch above already
    // answers `On` from exactly this pair of facts, so the two are now consistent with each other.
    //
    // No observation is taken, deliberately: this pass runs on `nekotuid`'s five-second tick, and a
    // read of the OS resolver configuration on every tick is a cost this branch does not need in order
    // to decide anything. What it must not do is *claim* an observation it did not take — see
    // `DnsSnapshot::checked_at_ms`, which stays `None`, and which is what a reader uses to tell
    // "we looked and the machine is not pointed at us" from "this command did not look".
    Ok(DnsGuardOutcome {
        action: DnsGuardAction::Idle,
        snapshot: snapshot_from(
            &journal,
            match (health.is_serving(), journal.enabled_by_us) {
                (true, true) => DnsState::On,
                (true, false) => DnsState::Ready,
                (false, _) => DnsState::Off,
            },
            None,
        ),
    })
}

/// What one pass of the guard did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsGuardAction {
    /// Nothing was wrong and nothing was wanted.
    Idle,
    /// The container existed and was not running, and starting it was enough.
    Restarted,
    /// The setting was put back because the resolver could not serve it.
    RolledBack,
    /// The setting should have been put back and could not be; ownership was kept.
    RollbackFailed,
    /// The user wants the resolver and the machine was pointed back at it.
    ReArmed,
}

/// What one pass of the guard concluded, for a caller that has to say so.
#[derive(Debug, Clone)]
pub struct DnsGuardOutcome {
    pub action: DnsGuardAction,
    pub snapshot: DnsSnapshot,
}

// ── the two failure paths, in one place each ─────────────────────────────────────────────────────

/// Record an incident and return the refusal built from it.
///
/// Reached from the steps **before** the snapshot is written, where there is nothing to restore: the
/// engine may be running (step 4's canary failure leaves it deliberately up) but the machine was never
/// touched, so the journal only gains an explanation.
async fn record_and_refuse<E: DnsEffects>(
    effects: &E,
    mut journal: DnsPersistedState,
    incident: DnsIncident,
    error: PublicError,
) -> PublicError {
    journal.status = "failed".into();
    journal.last_incident_json = json_of(&incident);
    if let Err(save_error) = effects.save_journal(journal).await {
        tracing::warn!(
            code = ?save_error.code,
            message = %save_error.message,
            "the DNS transaction could not record why it failed"
        );
    }
    error
}

/// Put the machine back after a failure at or after the apply, and return the failure.
///
/// **This is the only place `restore_system` is called on the failure path**, and it is a function
/// rather than a block inside [`enable`] so that the property can be tested by counting rather than by
/// reading. Everything it does is ordered for the case where the restore itself fails: the journal
/// keeps `enabled_by_us`, so the guard still has a claim to act on, and the mirror is left in place so
/// the boot guard can act on it too.
async fn rollback<E: DnsEffects>(
    effects: &E,
    mut journal: DnsPersistedState,
    before: &DnsOsSnapshot,
    prompt: Prompt,
    incident: DnsIncident,
    mut error: PublicError,
) -> PublicError {
    journal.status = "rolled_back".into();
    journal.last_incident_json = json_of(&incident);
    match effects.restore_system(before, prompt) {
        Ok(()) => {
            journal.enabled_by_us = false;
            journal.applied_state_json = None;
            if let Err(save_error) = effects.save_journal(journal).await {
                append_detail(
                    &mut error,
                    &format!("the journal could not be cleared: {save_error}"),
                );
            }
            if let Err(mirror_error) = effects.clear_mirror() {
                append_detail(
                    &mut error,
                    &format!("the boot mirror could not be removed: {mirror_error}"),
                );
            }
        }
        Err(restore_error) => {
            // Ownership stays on purpose: the machine is still pointed at us, and the guard is the
            // thing that will try again.
            if let Err(save_error) = effects.save_journal(journal).await {
                append_detail(
                    &mut error,
                    &format!("the journal could not be written: {save_error}"),
                );
            }
            append_detail(
                &mut error,
                &format!(
                    "the system resolver could not be put back ({}); the guard will retry",
                    describe(&restore_error)
                ),
            );
        }
    }
    error
}

// ── pure helpers ─────────────────────────────────────────────────────────────────────────────────

/// The machine's resolver configuration, paired with the address it is judged against.
///
/// One value rather than two arguments, because the two are useless apart: "is the machine pointed at
/// us" is a question about a **specific endpoint**, and an observation on its own cannot answer it.
/// Bundling them is also what keeps the answer out of a constant — the address is discovered from the
/// container runtime (ADR-0071), so a helper that reached for one would be right on the platform the
/// runtime binds the port on and silently wrong on the platform where it does not.
///
/// It is deliberately not `pub`: it exists so that [`snapshot_from`] cannot be called with an
/// observation whose address is missing, and a caller outside this module has no such call to make.
#[derive(Debug, Clone, PartialEq)]
struct Observation {
    /// What the operating system's resolver configuration is.
    snapshot: DnsOsSnapshot,
    /// The endpoint the resolver is expected to be at, and the one its port is published on.
    endpoint: SocketAddr,
}

impl Observation {
    /// How many of the interfaces this build may touch are pointed at the resolver.
    fn coverage(&self) -> DnsCoverage {
        coverage_of(&self.snapshot, self.endpoint)
    }

    /// Whether this observation shows the machine pointed at the resolver.
    ///
    /// A method rather than a free call at each site, so that the one question a caller actually has
    /// is answered without repeating which half of the pair is which — the two are the same type on
    /// neither side, so a transposed argument would compile and mean something else.
    fn pointed_at_us(&self) -> bool {
        observed_pointed_at_us(&self.snapshot, self.endpoint)
    }
}

/// The observed OS resolver configuration, counted as coverage.
///
/// `applied` is the number of interfaces that are pointed at `expected` **now** and `total` the number
/// this build may touch, which is the metric §D3 asks the status line to show: a network service that
/// appeared after the apply is not covered, and saying so is the difference between "this is not
/// working" and "this was never going to cover that".
///
/// `expected` is an argument because where the resolver is reachable is the container runtime's answer
/// and not a constant (ADR-0071): a count that compared against loopback would report `0/N` on a
/// machine that was in fact pointed straight at us, which is the worst possible reading of a coverage
/// line — it would say "nothing is covered" about a machine where everything is.
///
/// A snapshot this build cannot read is `0/0` rather than an error: the caller is drawing a status
/// line, and a resolver whose configuration cannot be parsed is one whose coverage is not known —
/// which is not the same claim as "nothing is covered", and `total == 0` says so.
#[must_use]
pub fn coverage_of(snapshot: &DnsOsSnapshot, expected: SocketAddr) -> DnsCoverage {
    let counted = match snapshot.backend.as_str() {
        "macos-networksetup" => {
            serde_json::from_value::<MacDnsSnapshot>(snapshot.raw.clone()).map(|parsed| {
                let ours = parsed
                    .services
                    .values()
                    .filter(|service| points_at_us(&service.servers, expected))
                    .count();
                (ours, parsed.services.len())
            })
        }
        "systemd-resolved" => serde_json::from_value::<ResolvedDnsSnapshot>(snapshot.raw.clone())
            .map(|parsed| {
                let ours = parsed
                    .links
                    .values()
                    .filter(|link| points_at_us(&link.dns, expected))
                    .count();
                (ours, parsed.links.len())
            }),
        _ => Ok((0, 0)),
    };
    let (applied, total) = counted.unwrap_or((0, 0));
    DnsCoverage {
        applied: u32::try_from(applied).unwrap_or(u32::MAX),
        total: u32::try_from(total).unwrap_or(u32::MAX),
    }
}

/// Whether the observed OS state has the machine pointed at `expected`.
///
/// Every eligible interface and at least one of them: an empty set is "there was nothing to change",
/// which is not the same statement as "everything was changed", and `On` is only ever the second.
#[must_use]
pub fn observed_pointed_at_us(snapshot: &DnsOsSnapshot, expected: SocketAddr) -> bool {
    let coverage = coverage_of(snapshot, expected);
    coverage.total > 0 && coverage.is_complete()
}

/// Whether one recorded server list is the single address we set.
///
/// Exactly one entry, and it is `expected`: a list of `[192.168.64.2, 8.8.8.8]` is a machine that
/// would fall back to the provider — §D3 rejects that as a *secondary*, and it is no better as a
/// leftover.
///
/// The comparison parses rather than comparing strings, because the platform tools echo whatever
/// spelling they were given and `IPv6` has more than one: `::1` and `0:0:0:0:0:0:0:1` are one address,
/// a string test would report a machine pointed straight at us as a machine pointed at somebody else.
/// Parsing also makes a name that is not an address fail the comparison rather than merely differ from
/// it, which is the honest answer — a link configured with a host name is not pointed at us.
fn points_at_us(servers: &[String], expected: SocketAddr) -> bool {
    servers.len() == 1
        && servers
            .first()
            .is_some_and(|server| server.parse::<IpAddr>() == Ok(expected.ip()))
}

/// Build the interface's snapshot from the journal and one observation.
///
/// `endpoint` is derived from the **observation** rather than from the journal, per ADR-0037/0052: a
/// remembered "we pointed it at ourselves" is not a state, and the header that showed it would be
/// claiming something no one had checked. It is normalised to [`neko_domain::DNS_PORT`] on the way out,
/// so that a snapshot can only ever name an endpoint a resolver is actually reached at.
fn snapshot_from(
    journal: &DnsPersistedState,
    state: DnsState,
    observed: Option<&Observation>,
) -> DnsSnapshot {
    let (coverage, endpoint) = observed.map_or((None, None), |observation| {
        let coverage = observation.coverage();
        (
            Some(coverage),
            observation
                .pointed_at_us()
                .then(|| neko_domain::endpoint_at(observation.endpoint.ip())),
        )
    });
    DnsSnapshot {
        state,
        backend: neko_platform::system_dns::platform_kind(),
        endpoint,
        upstreams: journal
            .upstreams_json
            .as_deref()
            .and_then(|value| serde_json::from_str::<Vec<DnsUpstream>>(value).ok())
            .map(|upstreams| upstreams.iter().map(ToString::to_string).collect())
            .unwrap_or_default(),
        coverage,
        canary_ok: state == DnsState::On,
        checked_at_ms: observed.map(|_| now_ms()),
        message: None,
        last_incident: journal
            .last_incident_json
            .as_deref()
            .and_then(|value| serde_json::from_str::<DnsIncident>(value).ok()),
    }
}

/// The refusal for a sweep that kept nothing.
fn no_reachable_upstream() -> PublicError {
    PublicError::new(ErrorCode::Timeout, "no upstream resolver answered").detail(
        "every candidate in the preset was tried over its own transport (DoT on 853, DoH on 443) and \
         none answered. Either this network blocks both, or it is not up. The machine was not changed; \
         run 'nekotui dns doctor' to see what each candidate did.",
    )
}

/// The sentence a disable leaves behind when the container could not be stopped.
fn stop_note(error: Option<PublicError>) -> Option<String> {
    error.map(|error| {
        format!(
            "the system resolver was put back, but the resolver container could not be stopped: {}",
            describe(&error)
        )
    })
}

/// `message`/`detail` of an error as one line, for a message that has to carry both.
fn describe(error: &PublicError) -> String {
    match error.detail.as_deref() {
        Some(detail) if !detail.is_empty() => format!("{}: {detail}", error.message),
        _ => error.message.clone(),
    }
}

/// Append to an error's detail without losing what was already there.
fn append_detail(error: &mut PublicError, line: &str) {
    match error.detail.take() {
        Some(existing) if !existing.is_empty() => {
            error.detail = Some(format!("{existing}; {line}"));
        }
        _ => error.detail = Some(line.to_owned()),
    }
}

/// A `PublicError` as an incident, for a failure that is about applying rather than about answers.
///
/// Borrows the error rather than taking it, because the caller has to keep it: the incident is what
/// the journal records and the error is what the user is told, and they are the same event.
fn incident_of(error: &PublicError, reason: DnsIncidentReason) -> DnsIncident {
    DnsIncident {
        reason,
        detail: describe(error),
        at_ms: now_ms(),
    }
}

/// An incident as the error a caller sees.
fn error_of(incident: &DnsIncident) -> PublicError {
    PublicError::new(code_for(incident.reason), incident.detail.clone())
}

/// Which error code an incident is reported under.
///
/// A forged `NXDOMAIN` is the one diagnosis §D7 asks to be signed in words, so it gets a code of its
/// own rather than being flattened into "the resolver failed"; the rest are grouped by **who can fix
/// them**, because the code is what a caller switches on.
fn code_for(reason: DnsIncidentReason) -> ErrorCode {
    match reason {
        // An external resolver answered wrongly, or did not answer: the fix is on the network's side.
        DnsIncidentReason::UpstreamBlocked
        | DnsIncidentReason::EngineDown
        | DnsIncidentReason::CanaryFailed
        | DnsIncidentReason::SystemDrift => ErrorCode::ExternalProcessFailed,
        // Nothing this build can drive: the fix is to install or start something.
        DnsIncidentReason::DockerDown | DnsIncidentReason::NotSupported => {
            ErrorCode::UnsupportedEnvironment
        }
        DnsIncidentReason::PortLost => ErrorCode::PortBusy,
        DnsIncidentReason::ApplyFailed => ErrorCode::PermissionDenied,
        DnsIncidentReason::JournalFailed => ErrorCode::DatabaseError,
    }
}

/// The incident reason a failed health observation is recorded as.
fn reason_for_health(health: &DnsHealth) -> DnsIncidentReason {
    match health {
        DnsHealth::Absent | DnsHealth::Stopped => DnsIncidentReason::EngineDown,
        DnsHealth::Unanswered { .. } => DnsIncidentReason::CanaryFailed,
        DnsHealth::Serving => DnsIncidentReason::SystemDrift,
    }
}

/// A failed health observation as a sentence.
fn describe_health(health: &DnsHealth) -> String {
    match health {
        DnsHealth::Absent => "there is no resolver container".to_owned(),
        DnsHealth::Stopped => "the resolver container exists but is not running".to_owned(),
        DnsHealth::Unanswered { detail } => format!("the resolver did not answer: {detail}"),
        DnsHealth::Serving => "the resolver is serving".to_owned(),
    }
}

/// `value` as JSON, or `None` when it cannot be written.
///
/// A journal field that cannot be serialized is a field that is absent rather than a transaction that
/// fails: every one of them is a *record* of something that already happened, and refusing to proceed
/// because a record could not be written would be the record deciding the outcome.
fn json_of<T: Serialize>(value: &T) -> Option<String> {
    serde_json::to_string(value).ok()
}

fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|delta| i64::try_from(delta.as_millis()).ok())
        .unwrap_or_default()
}

// ── the canary (§D7 step 4, §D7 step 8, §7.6 of the decision document) ───────────────────────────

/// One probe's outcome, as `nekotui dns doctor` prints it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsProbeReport {
    /// What was asked, and of whom: `127.0.0.1:53 www.youtube.com/AAAA` or `system example.com`.
    pub target: String,
    pub ok: bool,
    /// The verdict in words, so that "provider forging" and "our engine is down" are distinguishable
    /// by a person reading a report rather than by a person reading this code.
    pub verdict: String,
}

/// Every probe of one direct pass, in the order they ran.
///
/// Blocking, and deliberately so: it is a plain `std` DNS client with no runtime inside it (the whole
/// point of [`neko_platform::dns_probe`]), and every caller runs it on a blocking thread.
#[must_use]
pub fn canary_pass(server: SocketAddr) -> Vec<DnsProbeReport> {
    let mut reports = Vec::with_capacity(CANARY_POSITIVE.len() * 2 + 2);
    for name in CANARY_POSITIVE {
        // The two families are judged differently, and that asymmetry is the fix for a resolver that
        // was rolled back while working: `A` must have addresses, `AAAA` may honestly have none.
        reports.push(judged(
            server,
            name,
            RecordType::A,
            true,
            Acceptance::Records,
        ));
        reports.push(judged(
            server,
            name,
            RecordType::Aaaa,
            true,
            Acceptance::Exists,
        ));
    }
    reports.push(judged(
        server,
        CANARY_CONTROL,
        RecordType::A,
        true,
        Acceptance::Records,
    ));
    reports.push(judged(
        server,
        CANARY_NEGATIVE,
        RecordType::A,
        false,
        Acceptance::Absent,
    ));
    reports
}

/// One probe, judged positively or as the negative control, and accepted on `accept`'s terms.
///
/// The `positive` flag picks which judge to ask (it is the caller's statement about what the name
/// *should* do); `accept` is the separate question of what counts as passing. They are two arguments
/// rather than one because they genuinely differ for the `AAAA` forgery probe, which is a positive
/// question that an honest negative answer is allowed to satisfy.
fn judged(
    server: SocketAddr,
    name: &str,
    record: RecordType,
    positive: bool,
    accept: Acceptance,
) -> DnsProbeReport {
    let outcome = dns_probe::probe(server, name, record, CANARY_TIMEOUT, positive);
    DnsProbeReport {
        target: format!("{server} {name}/{}", record.as_str()),
        ok: accept.accepts(&outcome.verdict),
        verdict: describe_verdict(&outcome.verdict),
    }
}

/// The first probe that did not pass, as an incident.
///
/// The first rather than the worst: one incident is what a modal shows, and the first failure is the
/// one that explains the ones after it — a resolver that is not answering at all fails every probe, and
/// reporting the last of them would send the reader to a name that was never the problem.
#[must_use]
pub fn incident_from(reports: &[DnsProbeReport]) -> Option<DnsIncident> {
    reports.iter().find(|report| !report.ok).map(|report| {
        let reason = if report.verdict.contains("authoritative") {
            DnsIncidentReason::UpstreamBlocked
        } else {
            DnsIncidentReason::CanaryFailed
        };
        DnsIncident {
            reason,
            detail: format!("{} -> {}", report.target, report.verdict),
            at_ms: now_ms(),
        }
    })
}

/// A verdict as a sentence.
///
/// The `NXDOMAIN` with `aa` case is spelled out, because it is the one §D7 asks to be signed in words:
/// it is the signature of an answer that was forged rather than resolved, and "the canary failed" would
/// send a reader looking for a fault in our own code.
fn describe_verdict(verdict: &CanaryVerdict) -> String {
    match verdict {
        CanaryVerdict::Ok => "ok".to_owned(),
        CanaryVerdict::NxdomainAuthoritative => {
            "NXDOMAIN with the authoritative flag — this looks like the answer was forged by the \
             provider rather than resolved"
                .to_owned()
        }
        CanaryVerdict::Nxdomain => "NXDOMAIN".to_owned(),
        CanaryVerdict::NoData => {
            "NOERROR with no records of this type — the name exists and has none, which is an answer \
             rather than a fault"
                .to_owned()
        }
        CanaryVerdict::Unusable => {
            "NOERROR with nothing usable (only bogon addresses, or an empty answer with no zone \
             behind it)"
                .to_owned()
        }
        CanaryVerdict::Rcode(code) => format!("response code {code}"),
        CanaryVerdict::Timeout => "no answer before the timeout".to_owned(),
        CanaryVerdict::Transport(detail) => format!("transport: {detail}"),
    }
}

/// The §D7 step-8 pass: resolve the canary names **through the operating system**.
///
/// This is [`ToSocketAddrs`], which is `getaddrinfo`, and using it is the point: a query we sent
/// ourselves would prove nothing about the machine's own path. It has no timeout of ours because
/// `getaddrinfo` has no such parameter — the OS's own resolver timeouts bound it, which is why the
/// guard's periodic pass does not run this and only the transaction and `doctor` do.
#[must_use]
pub fn system_canary_pass() -> Vec<DnsProbeReport> {
    let mut reports = Vec::with_capacity(CANARY_POSITIVE.len());
    for name in CANARY_POSITIVE {
        reports.push(system_probe(name));
    }
    reports
}

/// One name resolved through the system resolver.
fn system_probe(name: &str) -> DnsProbeReport {
    let target = format!("system {name}");
    match (name, 443).to_socket_addrs() {
        Ok(mut addresses) => {
            let resolved: Vec<SocketAddr> = addresses.by_ref().take(4).collect();
            let usable = resolved
                .iter()
                .any(|address| !dns_probe::is_bogon(address.ip()));
            DnsProbeReport {
                target,
                ok: usable,
                verdict: if usable {
                    format!("ok ({} address(es))", resolved.len())
                } else {
                    "resolved to nothing usable".to_owned()
                },
            }
        }
        Err(error) => DnsProbeReport {
            target,
            ok: false,
            verdict: format!("the system resolver refused: {error}"),
        },
    }
}

/// One raw query, for a caller that wants the bytes rather than a verdict.
///
/// Not used by the transaction, which asks the questions [`canary_pass`] asks and no others. It is here
/// because `nekotui dns doctor` is a *diagnostic* rather than a step: a user who has been told that
/// `www.youtube.com` came back forged wants to ask about their own domain next, and the alternative is
/// to point them at `dig` and a second vocabulary for the same answer.
#[must_use]
pub fn raw_query(server: SocketAddr, name: &str, record: RecordType) -> DnsProbeReport {
    let target = format!("{server} {name}/{}", record.as_str());
    match dns_probe::query(server, name, record.code(), CANARY_TIMEOUT) {
        Ok(answer) => {
            let verdict = if answer.is_noerror() {
                dns_probe::judge_positive(&answer)
            } else {
                dns_probe::judge_negative(&answer)
            };
            DnsProbeReport {
                target,
                // Honest rather than usable: a diagnostic asked about a type the name need not have,
                // and "there are none" is a correct answer to report as one (ADR-0073).
                ok: verdict.is_honest(),
                verdict: describe_verdict(&verdict),
            }
        }
        Err(error) => DnsProbeReport {
            target,
            ok: false,
            verdict: describe(&error),
        },
    }
}

// ── the mirror the boot guard reads (§D8) ────────────────────────────────────────────────────────

/// What `nekotui dns guard --once` reads before the store is open.
///
/// A document of its own rather than the store's row serialized, and the version field is why: the
/// guard is a program that runs at boot from launchd/systemd/Task Scheduler and does not link the
/// store, so this file is an interface between two programs rather than a cache of one. An interface
/// gets a version; a cache does not need one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsMirror {
    pub version: u32,
    pub generation: u64,
    /// Whether the user wants the resolver on. Read but never acted on by the boot pass — the boot
    /// pass rolls back and leaves the re-arm to the daemon, which is the only thing that can run the
    /// transaction. It is carried so that a human reading the file sees the whole state.
    pub intent: bool,
    pub enabled_by_us: bool,
    pub backend: Option<String>,
    /// The OS state to put back, as it was observed before the change.
    pub snapshot_json: Option<String>,
    pub updated_at_ms: i64,
}

impl DnsMirror {
    /// The mirror of `journal`.
    #[must_use]
    pub fn of(journal: &DnsPersistedState) -> Self {
        Self {
            version: MIRROR_VERSION,
            generation: journal.generation,
            intent: journal.intent,
            enabled_by_us: journal.enabled_by_us,
            backend: journal.backend.clone(),
            snapshot_json: journal.snapshot_json.clone(),
            updated_at_ms: now_ms(),
        }
    }

    /// The snapshot to put back, if there is one.
    #[must_use]
    pub fn snapshot(&self) -> Option<DnsOsSnapshot> {
        self.snapshot_json
            .as_deref()
            .and_then(|value| serde_json::from_str(value).ok())
    }
}

/// Write `journal` to `path` as the boot guard's mirror, mode `0600`.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the file cannot be written. A mirror that could not be written is not a
/// failure of the transaction — the store's row is the authority and the mirror is the belt to its
/// braces — so callers report it rather than refusing.
pub fn write_mirror(path: &Path, journal: &DnsPersistedState) -> Result<(), PublicError> {
    let bytes = serde_json::to_vec_pretty(&DnsMirror::of(journal)).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "the DNS mirror could not be serialized",
        )
        .detail(error.to_string())
    })?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io_error)?;
    }
    write_private(path, &bytes)
}

/// Read the boot guard's mirror, or `None` when there is none.
///
/// A file that is present and unreadable is an **error**, not `None`: the two are the same only if
/// nothing was ever written, and a guard that treated a corrupt mirror as "nothing to do" would leave
/// a machine pointed at a resolver it cannot reach.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the file exists and cannot be read, [`ErrorCode::ParseFailed`] when it
/// exists and is not a mirror this build understands.
pub fn read_mirror(path: &Path) -> Result<Option<DnsMirror>, PublicError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error).detail_at(path)),
    };
    let mirror: DnsMirror = serde_json::from_slice(&bytes).map_err(|error| {
        PublicError::new(
            ErrorCode::ParseFailed,
            "the DNS boot mirror is not a document this build understands",
        )
        .detail(format!("{}: {error}", path.display()))
    })?;
    if mirror.version != MIRROR_VERSION {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "the DNS boot mirror was written by a different version of this product",
        )
        .detail(format!(
            "{}: found version {}, this build writes {MIRROR_VERSION}",
            path.display(),
            mirror.version
        )));
    }
    Ok(Some(mirror))
}

/// Remove the boot guard's mirror. A file that is already gone is not an error.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the file exists and cannot be removed.
pub fn clear_mirror(path: &Path) -> Result<(), PublicError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error).detail_at(path)),
    }
}

/// Write `bytes` to `path` with the mode a secret-bearing file needs, at creation rather than after.
///
/// The same shape as `neko_platform::transfer`'s, and for the same reason: opening a wider file and
/// tightening it afterwards leaves a window in which the content is world-readable, and the content
/// here is the resolver configuration the machine had.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), PublicError> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    Ok(())
}

/// The [`std::io::Error`] to [`PublicError`] mapping, shaped as a `map_err` target.
///
/// By value on purpose, the same shape `neko-platform::dns_probe`'s own `io_error` has and for the same
/// reason: `map_err` hands the error over, and a `&Error` signature would force a closure at every call
/// site for no gain.
#[allow(clippy::needless_pass_by_value)]
fn io_error(error: std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "the DNS mirror could not be written")
        .detail(error.to_string())
}

/// Attach a path to an error's detail, for a message that has to name the file.
trait DetailAt {
    fn detail_at(self, path: &Path) -> Self;
}

impl DetailAt for PublicError {
    fn detail_at(mut self, path: &Path) -> Self {
        let line = match self.detail.take() {
            Some(existing) if !existing.is_empty() => format!("{}: {existing}", path.display()),
            _ => path.display().to_string(),
        };
        self.detail = Some(line);
        self
    }
}

/// `DnsSnapshot::message`, as a builder.
///
/// A free function rather than a method on the domain type: the message is this module's business —
/// it is the sentence a *transaction* leaves behind — and `neko_domain` has no reason to grow a
/// setter for it.
trait WithMessage {
    fn with_message(self, message: Option<String>) -> Self;
}

impl WithMessage for DnsSnapshot {
    fn with_message(mut self, message: Option<String>) -> Self {
        self.message = message;
        self
    }
}

// ── the production implementation ────────────────────────────────────────────────────────────────

/// The DNS subsystem as the rest of the product uses it.
///
/// Built per call from the same handles everything else uses — see the module docs for why it is not
/// stored. `runtime` is optional because a caller may be a CLI that has no coordinator, and it is used
/// for exactly one thing: naming the runtime plane in `doctor`, which is where §D6's "the resolver
/// works whatever the VPN is doing" is a fact a user can check rather than a claim.
#[derive(Clone)]
pub struct DnsService {
    paths: AppPaths,
    db: DbHandle,
    runtime: Option<RuntimeHandle>,
}

/// A manual implementation rather than a derive, the same shape `AppService`'s has: the handles are
/// `Arc`s and the only field worth printing is the path set, which is what a diagnostic actually needs.
impl std::fmt::Debug for DnsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DnsService")
            .field("data_dir", &self.paths.data_dir)
            .field("has_runtime", &self.runtime.is_some())
            .finish_non_exhaustive()
    }
}

impl DnsService {
    /// The service over `paths`, `db` and, when there is one, the runtime handle.
    #[must_use]
    pub fn new(paths: AppPaths, db: DbHandle, runtime: Option<RuntimeHandle>) -> Self {
        Self { paths, db, runtime }
    }

    /// The container description, over this installation's paths.
    ///
    /// Asynchronous because `dns_host` is: the address this machine reaches the resolver at is a
    /// question for the container runtime (ADR-0071), and asking it is the one thing about this
    /// description that is not a property of the installation. Everything that builds an engine or
    /// reports an endpoint goes through here, which is what makes "the mapping and the endpoint
    /// cannot disagree" a fact about one function rather than a rule three callers have to remember.
    ///
    /// It is cheap to call repeatedly: the discovery is remembered for the life of the process.
    pub async fn run(&self) -> DnsRun {
        DnsRun::publishing_on(runtime_dns::publish_address().await, &self.paths)
    }

    /// Prepare the ecosystem and **start nothing** — what `nekotui dns setup` is behind the recipes.
    ///
    /// # What "prepare" means, and why it is a separate act from [`Self::enable`]
    ///
    /// The recipe that builds the zapret ecosystem and the one that builds this one have the same
    /// contract: they make the machine *able* to run the subsystem and leave it not running. So this
    /// does four things and none of them starts a container:
    ///
    /// 1. Detects the container runtime, refusing with the runtime's own install guidance when there
    ///    is none — the same refusal `enable` would give, one step earlier and with nothing to undo.
    /// 2. Creates the two directories the container mounts. Not tidiness: a directory the carrier
    ///    cannot share is a **silently empty** bind mount, and a resolver whose config was never
    ///    written is that failure with a worse symptom.
    /// 3. Writes the seed config, carrying the password's bcrypt hash. The upstream list is the
    ///    **whole candidate table** rather than a sweep's survivors, and that is deliberate: the sweep
    ///    is a reachability test whose answer is only good for the moment it ran, and `enable` sweeps
    ///    again and rewrites this file — so a sweep here would be work whose result is discarded. A
    ///    resolver seeded with every candidate answers correctly if *any* of them is up, which is what
    ///    "this machine is prepared" means.
    /// 4. Pulls the image **by digest**, which is where §D1's pin stops being a constant in this
    ///    repository and becomes bytes on the user's disk. Skipped when the image is already local, so
    ///    running setup twice is cheap.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::UnsupportedEnvironment`] when there is no usable container runtime,
    /// [`ErrorCode::IoError`] when a directory or the config cannot be written, and whatever the
    /// runtime reports when the pull fails.
    pub async fn setup(&self) -> Result<DnsSetup, PublicError> {
        let carrier = runtime_carrier().await?;
        if !carrier.daemon_answers().await {
            return Err(PublicError::new(
                ErrorCode::UnsupportedEnvironment,
                "the container runtime is installed but its daemon is not answering",
            )
            .detail(format!(
                "'{} info' did not answer. Start the runtime (on macOS, `colima start`), then run \
                 this again.",
                carrier.cli()
            )));
        }
        let already_present = carrier.image_present().await;
        let password = self.password()?;
        let upstreams = runtime_dns::candidate_upstreams()?;
        // `write_config` is what creates the mounted directories and writes the file, and it is the
        // engine's own method rather than a copy of it here: the config's bytes are pinned by a golden
        // test in the runtime crate, and a second writer would be a second format.
        //
        // The description is built once and used for both the config and the reported path, so that
        // the file this command writes and the file it tells the user about are the same file.
        let run = self.run().await;
        let config = ContainerDnsEngine::new(carrier.clone(), run.clone(), password)
            .write_config(&upstreams)?;
        if !already_present {
            carrier.pull().await?;
        }
        Ok(DnsSetup {
            image: runtime_dns::image_reference(),
            pulled: !already_present,
            config_path: run.conf_file(),
            config_bytes: config.len(),
            upstreams: upstreams
                .iter()
                .map(|value| value.as_str().to_owned())
                .collect(),
        })
    }

    /// The password the control interface is protected with, generated once and kept (§D9).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::IoError`] when the file cannot be created or read.
    pub fn password(&self) -> Result<String, PublicError> {
        let path = self.paths.dns_ui_password_file();
        match std::fs::read_to_string(&path) {
            Ok(existing) if !existing.trim().is_empty() => Ok(existing.trim().to_owned()),
            Ok(_) => Self::generate_password(&path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Self::generate_password(&path)
            }
            Err(error) => Err(io_error(error).detail_at(&path)),
        }
    }

    /// Write a freshly generated password, mode `0600`.
    ///
    /// An associated function rather than a method: the only input is the path, and taking `&self` to
    /// reach it would be a claim that the write depends on this service when it depends on a file.
    fn generate_password(path: &Path) -> Result<String, PublicError> {
        let password = runtime_dns::generate_password();
        write_private(path, password.as_bytes()).map_err(|mut error| {
            // `clone_into` and not an assignment: the error already owns a message, so this overwrites
            // its buffer in place instead of dropping one string and allocating another. It reads
            // backwards, and it is what the write actually is — a replacement of the text, not a new
            // string that happens to land in the same field.
            "the resolver's control password could not be stored".clone_into(&mut error.message);
            error.detail_at(path)
        })?;
        Ok(password)
    }

    /// The resolver's state, as the interface reports it.
    ///
    /// Never fails: it is drawn on every refresh, and a status line that can fail is a status line that
    /// has to be handled by every caller. A journal that cannot be read is reported as `Off` with the
    /// reason in the message — which is honest, because with no journal there is no claim that anything
    /// is applied.
    pub async fn status(&self) -> DnsSnapshot {
        let journal = match self.db.load_dns_journal().await {
            Ok(journal) => journal,
            Err(error) => {
                return DnsSnapshot {
                    message: Some(format!(
                        "the DNS journal could not be read: {}",
                        describe(&error)
                    )),
                    ..DnsSnapshot::default()
                };
            }
        };
        // The common case, and it costs nothing: a subsystem nobody has enabled has no state to
        // observe, and asking the runtime and the OS about it on every refresh would be a probe per
        // frame for an answer that is in the row we just read.
        if !journal.intent && !journal.enabled_by_us && journal.status != "ready" {
            return snapshot_from(&journal, DnsState::Off, None);
        }
        // Where the resolver is expected to be, which is what makes the observation below answerable.
        // Asked after the early return on purpose: a subsystem nobody has enabled has no state to
        // observe, and discovery is a process spawn — a status line that ran one on every refresh for
        // a subsystem that is off would be paying half a second for an answer it already has.
        let endpoint = self.resolver_endpoint().await;
        let observed = self
            .observe_system()
            .ok()
            .map(|snapshot| Observation { snapshot, endpoint });
        let health = self.engine_health().await;
        let state = if journal.enabled_by_us {
            if health.is_serving() && observed.as_ref().is_some_and(Observation::pointed_at_us) {
                DnsState::On
            } else {
                DnsState::Degraded
            }
        } else if health.is_serving() {
            DnsState::Ready
        } else {
            DnsState::Off
        };
        let mut snapshot = snapshot_from(&journal, state, observed.as_ref());
        if state == DnsState::Degraded && snapshot.last_incident.is_none() {
            // A drift the journal does not know about yet. The incident is built here rather than
            // written, because the next guard pass is what will act on it.
            snapshot.last_incident = Some(DnsIncident {
                reason: if health.is_serving() {
                    DnsIncidentReason::SystemDrift
                } else {
                    reason_for_health(&health)
                },
                detail: if health.is_serving() {
                    format!(
                        "the system resolver no longer points at the resolver this product started \
                         ({endpoint})"
                    )
                } else {
                    describe_health(&health)
                },
                at_ms: now_ms(),
            });
        }
        snapshot
    }

    /// Turn the subsystem on, as a user action.
    ///
    /// # Errors
    ///
    /// Whatever the transaction's failing step reported — see [`enable`] for what is left behind at
    /// each one.
    pub async fn enable(&self) -> Result<DnsSnapshot, PublicError> {
        // The one place the remembered address is dropped: a transaction is about to publish a port,
        // and a runtime that was restarted since the last one may answer with a different address.
        // Performed here rather than inside [`enable`] because that function is written against
        // [`DnsEffects`], and a fake has no runtime whose memory could be stale.
        runtime_dns::forget_publish_address();
        enable(self, Prompt::Allowed).await
    }

    /// Turn the subsystem back on from a **background** start (iteration 63, `ADR-0166`).
    ///
    /// The same transaction as [`Self::enable`] and the same `forget_publish_address` — the only
    /// difference is [`Prompt::Never`], because a daemon that has just come up has nobody to ask for
    /// elevation. It exists because the guard's re-arm cannot create a container: [`guard`] restarts
    /// one that exists and is stopped (`§D8`), and re-points the machine when one is already serving,
    /// but a container that is **absent** — the state a reboot leaves — is only created here.
    ///
    /// # Errors
    ///
    /// Whatever the transaction's failing step reported. A caller that retries must treat every
    /// failure as "not yet": at boot the container runtime and the network come up in their own time.
    pub async fn enable_quiet(&self) -> Result<DnsSnapshot, PublicError> {
        runtime_dns::forget_publish_address();
        enable(self, Prompt::Never).await
    }

    /// Turn the subsystem off, as a user action.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::PermissionDenied`]/[`ErrorCode::TunAuthorizationRequired`] when the system resolver
    /// cannot be put back — in which case the engine is deliberately **not** stopped, because the
    /// machine still points at it.
    pub async fn disable(&self) -> Result<DnsSnapshot, PublicError> {
        // No `forget_publish_address` here, and that is a statement rather than an omission: a disable
        // publishes nothing and interprets no observation, so it never asks where the resolver is.
        disable(self, Prompt::Allowed).await
    }

    /// One pass of the guard, for a boot unit or a periodic tick.
    ///
    /// # Errors
    ///
    /// Whatever the journal reports, and the restore's own failure when a rollback cannot complete.
    pub async fn guard_once(&self) -> Result<DnsGuardOutcome, PublicError> {
        // A boot pass is the one that must not use a remembered address: it runs after the machine
        // came up, which is exactly when the container runtime may have come back with a different
        // one. Dropping it here covers the re-arm too, because the re-arm *is* [`enable`].
        runtime_dns::forget_publish_address();
        guard(self, Prompt::Never).await
    }

    /// What a user runs when the subsystem is not doing what they expect.
    ///
    /// Deliberately not a step of any transaction: it asks the questions §7.6 of the decision document
    /// lists — is the runtime there, is the container serving, does the resolver answer for a name that
    /// must resolve and for one that must not, does the *machine* reach the resolver — and reports each
    /// one rather than a verdict, because the whole value of the command is telling "the provider is
    /// forging answers" apart from "our engine is down".
    pub async fn doctor(&self) -> DnsDoctor {
        let snapshot = self.status().await;
        let runtime = match self.runtime_ready().await {
            Ok(()) => format!(
                "{} answers and {} is present",
                runtime_dns::image_label(),
                "the image"
            ),
            Err(error) => describe(&error),
        };
        // The same address the transaction would use, so that the probe below asks the resolver the
        // question the machine would ask it — a doctor that queried loopback on a machine pointed at
        // the runtime's own address would report a healthy subsystem as dead (ADR-0071).
        let endpoint = self.resolver_endpoint().await;
        let mut probes = if self.engine_health().await.is_serving() {
            tokio::task::spawn_blocking(move || canary_pass(endpoint))
                .await
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let observed = self.observe_system().unwrap_or_else(|_| DnsOsSnapshot {
            backend: String::new(),
            raw: serde_json::Value::Null,
        });
        if observed_pointed_at_us(&observed, endpoint) {
            probes.extend(
                tokio::task::spawn_blocking(system_canary_pass)
                    .await
                    .unwrap_or_default(),
            );
        }
        DnsDoctor {
            snapshot,
            probes,
            runtime,
            runtime_plane: self.describe_runtime_plane(),
        }
    }

    /// The runtime plane's state, in one sentence.
    ///
    /// The point of the sentence is §D6: the resolver's egress is outside the tunnel by contract, so a
    /// user looking at a doctor report has to be able to see that "TUN is running" and "the resolver
    /// works" are not in tension.
    fn describe_runtime_plane(&self) -> String {
        let Some(runtime) = self.runtime.as_ref() else {
            return "this process has no runtime handle, so the tunnel's state is not observable here"
                .to_owned();
        };
        let snapshot = runtime.snapshot();
        let tun = snapshot.applied.slots.tun == RuntimeStatus::Running;
        let holder = runtime_port_holder(self.runtime.as_ref(), neko_domain::DNS_PORT);
        let port = match holder {
            Some(server) => format!(
                "port {} is held by runtime connection {server}, which is not this resolver's",
                neko_domain::DNS_PORT
            ),
            None => format!("no runtime connection holds port {}", neko_domain::DNS_PORT),
        };
        format!(
            "the tunnel is {}; the resolver does not depend on it (§D6) — {port}",
            if tun { "running" } else { "not running" }
        )
    }
}

/// What `nekotui dns setup` reports.
///
/// Every field is something a caller prints and nothing else, so this is a **record** of the
/// preparation rather than a state to read back — and that is the point: `setup` starts nothing, so
/// the only thing a user can be told is what is now on the machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsSetup {
    /// The pinned `name@sha256:…` reference that was fetched.
    pub image: String,
    /// Whether it was fetched, as opposed to already being local. `false` is the second run.
    pub pulled: bool,
    /// The seed config that was written, which `enable` will rewrite with the sweep's survivors.
    pub config_path: std::path::PathBuf,
    /// Its size, which is the cheap way to see it is not empty.
    pub config_bytes: usize,
    /// The upstreams it was seeded with — the whole candidate table, not a sweep's survivors.
    pub upstreams: Vec<String>,
}

/// What `nekotui dns doctor` reports.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsDoctor {
    pub snapshot: DnsSnapshot,
    /// Every probe that ran, in the order it ran: the resolver's first, then the machine's.
    pub probes: Vec<DnsProbeReport>,
    /// What the container runtime says, in one sentence.
    pub runtime: String,
    /// The runtime plane's state, which the resolver deliberately does not depend on.
    pub runtime_plane: String,
}

impl DnsEffects for DnsService {
    fn backend_kind(&self) -> DnsBackendKind {
        neko_platform::system_dns::platform_kind()
    }

    async fn resolver_endpoint(&self) -> SocketAddr {
        // Read from the same description [`Self::engine_with`] builds the container from, so that the
        // published mapping and the address the machine is pointed at are one value read twice rather
        // than two values that have to be kept in step (ADR-0071).
        self.run().await.endpoint()
    }

    async fn runtime_ready(&self) -> Result<(), PublicError> {
        let carrier = runtime_carrier().await?;
        if !carrier.daemon_answers().await {
            return Err(PublicError::new(
                ErrorCode::UnsupportedEnvironment,
                "the container runtime is installed but its daemon is not answering",
            )
            .detail(format!(
                "'{} info' did not answer. Start the runtime (on macOS, `colima start`), then try \
                 again.",
                carrier.cli()
            )));
        }
        if !carrier.image_present().await {
            return Err(PublicError::new(
                ErrorCode::UnsupportedEnvironment,
                "the resolver image is not present",
            )
            .detail(format!(
                "run 'nekotui dns setup', which pulls {} by digest and writes the seed config",
                runtime_dns::image_label()
            )));
        }
        Ok(())
    }

    async fn sweep(&self) -> Result<Vec<DnsUpstream>, PublicError> {
        let candidates = runtime_dns::candidate_upstreams()?;
        Ok(runtime_dns::sweep(&candidates).await)
    }

    async fn engine_health(&self) -> DnsHealth {
        match self.engine_with("").await {
            Ok(engine) => engine.health().await,
            // A runtime that cannot be detected is a resolver that cannot be observed, which is the
            // same answer to the guard's question as "there is no container".
            Err(_) => DnsHealth::Absent,
        }
    }

    async fn engine_start(&self, upstreams: &[DnsUpstream]) -> Result<(), PublicError> {
        self.engine_with(&self.password()?)
            .await?
            .start(upstreams)
            .await
    }

    async fn engine_stop(&self) -> Result<(), PublicError> {
        self.engine_with("").await?.stop().await
    }

    async fn engine_start_existing(&self) -> Result<(), PublicError> {
        let carrier = runtime_carrier().await?;
        carrier.start(runtime_dns::CONTAINER_NAME).await
    }

    async fn canary_direct(&self) -> Result<(), DnsIncident> {
        let server = self.resolver_endpoint().await;
        let reports = tokio::task::spawn_blocking(move || canary_pass(server))
            .await
            .map_err(|error| DnsIncident {
                reason: DnsIncidentReason::CanaryFailed,
                detail: format!("the canary task did not finish: {error}"),
                at_ms: now_ms(),
            })?;
        match incident_from(&reports) {
            None => Ok(()),
            Some(incident) => Err(incident),
        }
    }

    async fn canary_system(&self) -> Result<(), DnsIncident> {
        let reports = tokio::task::spawn_blocking(system_canary_pass)
            .await
            .map_err(|error| DnsIncident {
                reason: DnsIncidentReason::SystemDrift,
                detail: format!("the system canary task did not finish: {error}"),
                at_ms: now_ms(),
            })?;
        match incident_from(&reports) {
            None => Ok(()),
            Some(incident) => Err(incident),
        }
    }

    fn observe_system(&self) -> Result<DnsOsSnapshot, PublicError> {
        NativeSystemDns::new(self.paths.runtime_dir.clone()).snapshot()
    }

    fn apply_system(
        &self,
        servers: &[IpAddr],
        prompt: Prompt,
    ) -> Result<DnsOsSnapshot, PublicError> {
        NativeSystemDns::new(self.paths.runtime_dir.clone()).apply(servers, prompt)
    }

    fn restore_system(&self, snapshot: &DnsOsSnapshot, prompt: Prompt) -> Result<(), PublicError> {
        NativeSystemDns::new(self.paths.runtime_dir.clone()).restore(snapshot, prompt)
    }

    async fn load_journal(&self) -> Result<DnsPersistedState, PublicError> {
        self.db.load_dns_journal().await
    }

    async fn save_journal(&self, state: DnsPersistedState) -> Result<(), PublicError> {
        self.db.save_dns_journal(state).await
    }

    fn write_mirror(&self, state: &DnsPersistedState) -> Result<(), PublicError> {
        write_mirror(&self.paths.dns_snapshot_file(), state)
    }

    fn clear_mirror(&self) -> Result<(), PublicError> {
        clear_mirror(&self.paths.dns_snapshot_file())
    }
}

impl DnsService {
    /// The engine, with `password` for the control interface.
    ///
    /// The password is a parameter rather than read here because the two uses are different: the
    /// lifecycle (`health`, `stop`, `start`'s container half) never talks to the control interface, and
    /// reading and bcrypt-hashing a password for a `docker inspect` would be work for nothing.
    async fn engine_with(&self, password: &str) -> Result<ContainerDnsEngine, PublicError> {
        let carrier = runtime_carrier().await?;
        Ok(ContainerDnsEngine::new(carrier, self.run().await, password))
    }
}

/// The carrier, or the refusal that names what to install.
async fn runtime_carrier() -> Result<neko_runtime::zapret::Carrier, PublicError> {
    neko_runtime::zapret::Carrier::detect(runtime_dns::image_reference()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // ── the recording fake ───────────────────────────────────────────────────────────────────────

    /// What the fake does, and where it stops.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Step {
        RuntimeReady,
        Sweep,
        EngineStart,
        CanaryDirect,
        ObserveSystem,
        SaveJournalBeforeApply,
        Apply,
        CanarySystem,
        SaveJournalCommit,
    }

    /// Every effect, recorded, with one of them fail-able.
    ///
    /// The recording is the point: the properties under test are about which effects ran and in what
    /// order, and a fake that only returned values could not state them.
    struct FakeDns {
        log: Mutex<Vec<String>>,
        /// The step that fails, when one does. **One shot**: the first occurrence fails and the fault
        /// is then spent, because the property under test is what the transaction does *after* a step
        /// fails — and a fake that kept failing would make the rollback's own journal write fail too,
        /// which is a different scenario from the one each row of the table names.
        fails_at: Mutex<Option<Step>>,
        /// What `engine_health` answers.
        health: Mutex<DnsHealth>,
        /// The journal the fake is holding, which stands in for the store's row.
        journal: Mutex<DnsPersistedState>,
        /// The OS state, as `observe_system` reports it and `apply_system` returns it.
        os: Mutex<DnsOsSnapshot>,
        /// How many times `restore_system` was called.
        restores: Mutex<u32>,
        /// Whether `engine_start_existing` should make the engine healthy.
        repair_works: bool,
        backend: DnsBackendKind,
        upstreams: Vec<DnsUpstream>,
        /// What `resolver_endpoint` answers, and therefore what `apply_system` must be given and what
        /// `apply_system`'s returned observation must be written against.
        ///
        /// A field rather than a constant because the whole point of the endpoint being a question is
        /// that the answer varies (ADR-0071): a double hard-wired to loopback could not tell a
        /// transaction that threaded the answer from one that reached for a constant.
        endpoint: SocketAddr,
    }

    impl FakeDns {
        fn new(backend: DnsBackendKind) -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                fails_at: Mutex::new(None),
                health: Mutex::new(DnsHealth::Serving),
                journal: Mutex::new(DnsPersistedState::default()),
                os: Mutex::new(DnsOsSnapshot {
                    backend: "macos-networksetup".to_owned(),
                    raw: serde_json::json!({ "services": {} }),
                }),
                restores: Mutex::new(0),
                repair_works: false,
                backend,
                upstreams: vec![DnsUpstream::parse("tls://1.1.1.1").expect("a valid upstream")],
                // Loopback, which is what a local container runtime answers and what a double that
                // never asked one should stand for. The tests that care about the other answer build
                // the fake with `..FakeDns::new(…)` and an endpoint of their own.
                endpoint: neko_domain::loopback_endpoint(),
            }
        }

        fn failing_at(step: Step) -> Self {
            let fake = Self::new(DnsBackendKind::MacOsNetworksetup);
            *fake.fails_at.lock().expect("not poisoned") = Some(step);
            fake
        }

        fn record(&self, step: &str) {
            self.log
                .lock()
                .expect("the log is not poisoned")
                .push(step.to_owned());
        }

        fn steps(&self) -> Vec<String> {
            self.log.lock().expect("the log is not poisoned").clone()
        }

        fn restore_count(&self) -> u32 {
            *self.restores.lock().expect("the count is not poisoned")
        }

        fn journal(&self) -> DnsPersistedState {
            self.journal
                .lock()
                .expect("the journal is not poisoned")
                .clone()
        }

        /// Whether this call is the injected failure, spending it when it is.
        fn fails(&self, step: Step) -> bool {
            let mut slot = self.fails_at.lock().expect("not poisoned");
            if *slot == Some(step) {
                *slot = None;
                return true;
            }
            false
        }

        /// The error every injected failure is reported as.
        ///
        /// An associated function, not a method: a refusal carries no instance state, and giving it a
        /// `&self` would suggest the fake's fields decide what the refusal says when they do not.
        fn refusal() -> PublicError {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "the fake refused this step",
            )
        }
    }

    /// The OS state a snapshot of one service with no servers is.
    fn one_service_clean() -> DnsOsSnapshot {
        DnsOsSnapshot {
            backend: "macos-networksetup".to_owned(),
            raw: serde_json::json!({
                "services": { "Wi-Fi": { "servers": [] } }
            }),
        }
    }

    /// The OS state after we pointed the one service at `endpoint`.
    ///
    /// Parameterised because "ours" is not an address: the machine is pointed at whatever the
    /// container runtime said the resolver was reachable at (ADR-0071), and a fixture that hard-wired
    /// loopback would make every coverage assertion below pass on a machine where nothing is covered.
    fn one_service_ours(endpoint: SocketAddr) -> DnsOsSnapshot {
        DnsOsSnapshot {
            backend: "macos-networksetup".to_owned(),
            raw: serde_json::json!({
                "services": { "Wi-Fi": { "servers": [endpoint.ip().to_string()] } }
            }),
        }
    }

    // The trait declares its steps `async` because the production implementation talks to a container
    // runtime, and this double answers from memory. `unused_async_trait_impl` therefore fires on every
    // method here that awaits nothing, which is most of them. The signatures are the trait's, not the
    // double's — and a double whose steps were synchronous would stop being a stand-in for the type the
    // saga is written against, which is the one thing a fake may not be. Allowed once for the block
    // rather than ten times for the methods, because it is one fact about the block.
    #[allow(clippy::unused_async_trait_impl)]
    impl DnsEffects for FakeDns {
        fn backend_kind(&self) -> DnsBackendKind {
            self.backend
        }

        async fn resolver_endpoint(&self) -> SocketAddr {
            self.record("resolver_endpoint");
            self.endpoint
        }

        async fn runtime_ready(&self) -> Result<(), PublicError> {
            self.record("runtime_ready");
            if self.fails(Step::RuntimeReady) {
                return Err(Self::refusal());
            }
            Ok(())
        }

        async fn sweep(&self) -> Result<Vec<DnsUpstream>, PublicError> {
            self.record("sweep");
            if self.fails(Step::Sweep) {
                return Err(Self::refusal());
            }
            Ok(self.upstreams.clone())
        }

        async fn engine_health(&self) -> DnsHealth {
            self.record("engine_health");
            self.health.lock().expect("not poisoned").clone()
        }

        async fn engine_start(&self, _upstreams: &[DnsUpstream]) -> Result<(), PublicError> {
            self.record("engine_start");
            if self.fails(Step::EngineStart) {
                return Err(Self::refusal());
            }
            Ok(())
        }

        async fn engine_stop(&self) -> Result<(), PublicError> {
            self.record("engine_stop");
            Ok(())
        }

        async fn engine_start_existing(&self) -> Result<(), PublicError> {
            self.record("engine_start_existing");
            if self.repair_works {
                *self.health.lock().expect("not poisoned") = DnsHealth::Serving;
            }
            Ok(())
        }

        async fn canary_direct(&self) -> Result<(), DnsIncident> {
            self.record("canary_direct");
            if self.fails(Step::CanaryDirect) {
                return Err(DnsIncident {
                    reason: DnsIncidentReason::CanaryFailed,
                    detail: "the fake refused the canary".to_owned(),
                    at_ms: 0,
                });
            }
            Ok(())
        }

        async fn canary_system(&self) -> Result<(), DnsIncident> {
            self.record("canary_system");
            if self.fails(Step::CanarySystem) {
                return Err(DnsIncident {
                    reason: DnsIncidentReason::UpstreamBlocked,
                    detail: "the fake refused the system canary".to_owned(),
                    at_ms: 0,
                });
            }
            Ok(())
        }

        fn observe_system(&self) -> Result<DnsOsSnapshot, PublicError> {
            self.record("observe_system");
            if self.fails(Step::ObserveSystem) {
                return Err(Self::refusal());
            }
            Ok(self.os.lock().expect("not poisoned").clone())
        }

        fn apply_system(
            &self,
            servers: &[IpAddr],
            _prompt: Prompt,
        ) -> Result<DnsOsSnapshot, PublicError> {
            self.record("apply_system");
            if self.fails(Step::Apply) {
                return Err(Self::refusal());
            }
            assert_eq!(
                servers,
                [self.endpoint.ip()],
                "the apply is the address the effect reports, never a constant"
            );
            let applied = one_service_ours(self.endpoint);
            *self.os.lock().expect("not poisoned") = applied.clone();
            Ok(applied)
        }

        fn restore_system(
            &self,
            _snapshot: &DnsOsSnapshot,
            _prompt: Prompt,
        ) -> Result<(), PublicError> {
            self.record("restore_system");
            *self.restores.lock().expect("not poisoned") += 1;
            *self.os.lock().expect("not poisoned") = one_service_clean();
            Ok(())
        }

        async fn load_journal(&self) -> Result<DnsPersistedState, PublicError> {
            self.record("load_journal");
            Ok(self.journal())
        }

        async fn save_journal(&self, state: DnsPersistedState) -> Result<(), PublicError> {
            // The two journal writes of the enable saga are told apart by what they carry: the one
            // before the apply has no applied state and no incident, the commit has an applied state.
            let step = if state.status == "enabling" {
                Step::SaveJournalBeforeApply
            } else {
                Step::SaveJournalCommit
            };
            self.record(if step == Step::SaveJournalBeforeApply {
                "save_journal(before_apply)"
            } else {
                "save_journal(commit)"
            });
            if self.fails(step) {
                return Err(Self::refusal());
            }
            *self.journal.lock().expect("not poisoned") = state;
            Ok(())
        }

        fn write_mirror(&self, _state: &DnsPersistedState) -> Result<(), PublicError> {
            self.record("write_mirror");
            Ok(())
        }

        fn clear_mirror(&self) -> Result<(), PublicError> {
            self.record("clear_mirror");
            Ok(())
        }
    }

    // ── the transaction's order ──────────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn the_transaction_writes_the_snapshot_before_it_touches_the_machine() {
        // Rule 1 of the module docs. The order is the whole of the safety: a snapshot written after the
        // apply is a snapshot of the state we just replaced.
        let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
        let snapshot = enable(&fake, Prompt::Allowed)
            .await
            .expect("the fake succeeds");
        assert_eq!(snapshot.state, DnsState::On);
        let steps = fake.steps();
        let position = |needle: &str| {
            steps
                .iter()
                .position(|step| step == needle)
                .unwrap_or_else(|| panic!("{needle} did not run: {steps:?}"))
        };
        assert!(
            position("observe_system") < position("save_journal(before_apply)"),
            "the observation has to happen before it can be recorded: {steps:?}"
        );
        assert!(
            position("runtime_ready") < position("resolver_endpoint"),
            "the endpoint is asked of a runtime the preflight has already found: {steps:?}"
        );
        assert!(
            position("resolver_endpoint") < position("apply_system"),
            "the address has to be known before the machine is pointed at it: {steps:?}"
        );
        assert!(
            position("save_journal(before_apply)") < position("apply_system"),
            "the snapshot must be durable before the machine is changed: {steps:?}"
        );
        assert!(
            position("canary_direct") < position("apply_system"),
            "the resolver has to answer before the machine is pointed at it: {steps:?}"
        );
        assert!(
            position("apply_system") < position("canary_system"),
            "the system-path canary is what proves the apply worked: {steps:?}"
        );
        assert!(
            position("canary_system") < position("save_journal(commit)"),
            "the commit is the last thing, and only after the proof: {steps:?}"
        );
        // And nothing restored on the happy path.
        assert_eq!(fake.restore_count(), 0);
        assert!(!steps.contains(&"restore_system".to_owned()), "{steps:?}");
    }

    #[tokio::test]
    async fn a_committed_transaction_claims_the_machine_and_records_the_upstreams() {
        let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
        let snapshot = enable(&fake, Prompt::Allowed)
            .await
            .expect("the fake succeeds");
        let journal = fake.journal();
        assert!(journal.enabled_by_us);
        assert!(journal.intent, "a committed enable is what intent records");
        assert_eq!(journal.status, "enabled");
        assert!(journal.snapshot_json.is_some());
        assert!(journal.applied_state_json.is_some());
        assert_eq!(
            journal.upstreams_json.as_deref(),
            Some("[\"tls://1.1.1.1\"]")
        );
        // And the reported snapshot says what was observed, not what was asked for.
        assert!(snapshot.is_pointed_at(neko_domain::loopback_endpoint()));
        assert_eq!(
            snapshot.coverage,
            Some(DnsCoverage {
                applied: 1,
                total: 1
            })
        );
    }

    #[tokio::test]
    async fn the_machine_is_pointed_at_the_address_the_effects_report_and_not_a_constant() {
        // ADR-0071's regression test, and the reason `DnsEffects` grew a seventeenth method: on macOS
        // the container runtime is a virtual machine, and the address this machine reaches it at is
        // that machine's own. A transaction that applied a constant loopback would point the machine at
        // a port nothing is published on — a machine with no names at all, which is the one failure
        // this whole module is arranged around.
        //
        // The double reports the runtime's own address, and the assertions are on all three places the
        // address has to appear: the write, the reported endpoint, and the coverage count. A fake
        // hard-wired to loopback could not tell a threaded answer from a constant.
        let runtime_address = "192.168.64.2:53".parse().expect("a literal address");
        let fake = FakeDns {
            endpoint: runtime_address,
            ..FakeDns::new(DnsBackendKind::MacOsNetworksetup)
        };
        let snapshot = enable(&fake, Prompt::Allowed)
            .await
            .expect("the fake succeeds");
        assert_eq!(snapshot.state, DnsState::On);
        assert_eq!(snapshot.endpoint, Some(runtime_address));
        assert!(snapshot.is_pointed_at(runtime_address));
        assert!(
            !snapshot.is_pointed_at(neko_domain::loopback_endpoint()),
            "the loopback answer must not also be true, or the test proves nothing"
        );
        assert_eq!(
            snapshot.coverage,
            Some(DnsCoverage {
                applied: 1,
                total: 1
            })
        );
        // The fake's own assertion is the strongest one — it fails the transaction if `apply_system`
        // was given anything but its endpoint — and this checks it ran.
        assert!(fake.steps().contains(&"apply_system".to_owned()));
    }

    #[tokio::test]
    async fn the_transaction_restores_exactly_once_however_it_fails() {
        // Rule 2 of the module docs, and the reason `DnsEffects` has seventeen methods: each step is
        // failed on its own, so the property is checked exhaustively rather than illustrated.
        //
        // The two halves are different questions. Before the snapshot is written there is nothing to
        // put back, and a restore there would be this code touching a machine it had not changed.
        // At or after the apply there is, and *exactly one* restore is the property: two would mean a
        // second path that restores, which is how a machine ends up with a setting nobody put back.
        for (step, restores) in [
            (Step::RuntimeReady, 0),
            (Step::Sweep, 0),
            (Step::EngineStart, 0),
            (Step::CanaryDirect, 0),
            (Step::ObserveSystem, 0),
            (Step::SaveJournalBeforeApply, 0),
            (Step::Apply, 1),
            (Step::CanarySystem, 1),
            (Step::SaveJournalCommit, 1),
        ] {
            let fake = FakeDns::failing_at(step);
            let outcome = enable(&fake, Prompt::Allowed).await;
            assert!(outcome.is_err(), "{step:?} must fail");
            assert_eq!(
                fake.restore_count(),
                restores,
                "a failure at {step:?} restored {restores} time(s): {:?}",
                fake.steps()
            );
            let journal = fake.journal();
            if restores == 1 {
                assert!(
                    !journal.enabled_by_us,
                    "a completed rollback must not leave a claim on the machine ({step:?})"
                );
                assert!(journal.applied_state_json.is_none(), "{step:?}");
                assert!(
                    journal.intent,
                    "a failure after the snapshot must stay wanted, so the guard re-arms ({step:?})"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_failure_before_the_snapshot_is_written_leaves_no_claim_behind() {
        // `intent` is written with the snapshot and not before, so a failure at the canary does not
        // schedule a background retry that would ask the same question and get the same forged answer.
        for step in [
            Step::RuntimeReady,
            Step::Sweep,
            Step::EngineStart,
            Step::CanaryDirect,
        ] {
            let fake = FakeDns::failing_at(step);
            let _ = enable(&fake, Prompt::Allowed).await;
            let journal = fake.journal();
            assert!(!journal.intent, "{step:?} must not leave an intent");
            assert!(
                !journal.enabled_by_us,
                "{step:?} must not leave an ownership claim"
            );
            assert!(journal.applied_state_json.is_none(), "{step:?}");
            // Whether the refusal is *also* recorded is a different question, and the boundary is the
            // point at which the machine may have gained something. A preflight that never reached the
            // runtime and a sweep that kept nothing leave the world exactly as they found it, so the
            // error the caller is given *is* the explanation. From `engine_start` onward a container may
            // exist, and `nekotui dns doctor` has to be able to talk about it.
            let recorded = journal.last_incident_json.is_some();
            let expected = matches!(step, Step::EngineStart | Step::CanaryDirect);
            assert_eq!(recorded, expected, "{step:?}: recorded = {recorded}");
        }
    }

    #[tokio::test]
    async fn an_unsupported_backend_ends_ready_with_the_engine_left_running() {
        // §D3's other end: a platform this build cannot drive is not a failure, it is a "the resolver
        // is up and your machine was not changed". The engine is started and never stopped, and the
        // machine is never observed or touched.
        let fake = FakeDns::new(DnsBackendKind::Unsupported);
        let snapshot = enable(&fake, Prompt::Allowed)
            .await
            .expect("an unsupported backend is not an error");
        assert_eq!(snapshot.state, DnsState::Ready);
        assert!(!snapshot.is_pointed_at(neko_domain::loopback_endpoint()));
        assert_eq!(
            snapshot.last_incident.map(|incident| incident.reason),
            Some(DnsIncidentReason::NotSupported)
        );
        let steps = fake.steps();
        assert!(steps.contains(&"engine_start".to_owned()), "{steps:?}");
        assert!(!steps.contains(&"apply_system".to_owned()), "{steps:?}");
        assert!(!steps.contains(&"observe_system".to_owned()), "{steps:?}");
        assert_eq!(fake.restore_count(), 0);
        let journal = fake.journal();
        assert_eq!(journal.status, "ready");
        assert!(
            !journal.intent,
            "nothing was changed, so there is nothing for the guard to re-arm"
        );
    }

    #[tokio::test]
    async fn an_empty_sweep_is_refused_by_name_before_anything_is_started() {
        let fake = FakeDns {
            upstreams: Vec::new(),
            ..FakeDns::new(DnsBackendKind::MacOsNetworksetup)
        };
        let error = enable(&fake, Prompt::Allowed)
            .await
            .expect_err("no upstream is not a configuration");
        assert_eq!(error.code, ErrorCode::Timeout);
        let steps = fake.steps();
        assert!(!steps.contains(&"engine_start".to_owned()), "{steps:?}");
        assert!(!steps.contains(&"apply_system".to_owned()), "{steps:?}");
    }

    // ── the disable ordering (§D7) ───────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn a_disable_puts_the_system_back_before_it_stops_the_engine() {
        // §D7's rule, and the one whose violation is an outage: a machine pointed at a container that
        // has been stopped has no names at all.
        let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
        enable(&fake, Prompt::Allowed).await.expect("enable");
        fake.log.lock().expect("not poisoned").clear();
        let snapshot = disable(&fake, Prompt::Allowed).await.expect("disable");
        assert_eq!(snapshot.state, DnsState::Off);
        let steps = fake.steps();
        let restore = steps
            .iter()
            .position(|step| step == "restore_system")
            .unwrap_or_else(|| panic!("the restore must run: {steps:?}"));
        let stop = steps
            .iter()
            .position(|step| step == "engine_stop")
            .unwrap_or_else(|| panic!("the stop must run: {steps:?}"));
        assert!(
            restore < stop,
            "the system resolver goes back before the engine stops: {steps:?}"
        );
        let journal = fake.journal();
        assert!(!journal.intent, "a disable is what clears the intent");
        assert!(!journal.enabled_by_us);
        assert_eq!(journal.status, "idle");
    }

    #[tokio::test]
    async fn a_disable_records_the_intent_before_it_changes_anything() {
        // The other half of the same safety: a crash mid-disable must not leave a durable "the user
        // wants this" that the guard would then re-arm from.
        let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
        enable(&fake, Prompt::Allowed).await.expect("enable");
        fake.log.lock().expect("not poisoned").clear();
        disable(&fake, Prompt::Allowed).await.expect("disable");
        let steps = fake.steps();
        let first_write = steps
            .iter()
            .position(|step| step.starts_with("save_journal"))
            .unwrap_or_else(|| panic!("the intent write must run: {steps:?}"));
        let restore = steps
            .iter()
            .position(|step| step == "restore_system")
            .unwrap_or_else(|| panic!("the restore must run: {steps:?}"));
        assert!(
            first_write < restore,
            "the intent is written before the machine is touched: {steps:?}"
        );
    }

    #[tokio::test]
    async fn a_disable_of_something_we_do_not_own_does_not_touch_the_machine() {
        // The ownership rule: a resolver the user configured themselves is not ours to put back, and a
        // disable must not read a snapshot we never took.
        let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
        let snapshot = disable(&fake, Prompt::Allowed).await.expect("disable");
        assert_eq!(snapshot.state, DnsState::Off);
        assert_eq!(fake.restore_count(), 0);
        assert!(!fake.steps().contains(&"restore_system".to_owned()));
    }

    // ── the guard (§D8) ──────────────────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn the_guard_rolls_back_when_we_own_a_setting_the_resolver_cannot_serve() {
        let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
        enable(&fake, Prompt::Allowed).await.expect("enable");
        *fake.health.lock().expect("not poisoned") = DnsHealth::Absent;
        fake.log.lock().expect("not poisoned").clear();
        let outcome = guard(&fake, Prompt::Never).await.expect("the guard runs");
        assert_eq!(outcome.action, DnsGuardAction::RolledBack);
        assert_eq!(outcome.snapshot.state, DnsState::Off);
        assert_eq!(fake.restore_count(), 1);
        let journal = fake.journal();
        assert!(!journal.enabled_by_us, "the rollback drops the claim");
        assert!(
            journal.intent,
            "and keeps the intent, or the subsystem would turn itself off after every reboot"
        );
        assert_eq!(journal.status, "rolled_back");
    }

    #[tokio::test]
    async fn the_guard_starts_a_stopped_container_before_it_gives_up() {
        // §D8's one cheap repair. The distinction between `Stopped` and `Absent` is the whole reason
        // `ContainerState` has three variants: `docker start` fixes one and cannot fix the other.
        let fake = FakeDns {
            repair_works: true,
            ..FakeDns::new(DnsBackendKind::MacOsNetworksetup)
        };
        enable(&fake, Prompt::Allowed).await.expect("enable");
        *fake.health.lock().expect("not poisoned") = DnsHealth::Stopped;
        fake.log.lock().expect("not poisoned").clear();
        let outcome = guard(&fake, Prompt::Never).await.expect("the guard runs");
        assert_eq!(outcome.action, DnsGuardAction::Restarted);
        assert_eq!(
            fake.restore_count(),
            0,
            "a repairable container is not a rollback"
        );
        let steps = fake.steps();
        assert!(
            steps.contains(&"engine_start_existing".to_owned()),
            "{steps:?}"
        );
    }

    #[tokio::test]
    async fn the_guard_re_arms_when_the_user_wants_it_and_the_resolver_is_serving() {
        // The boot sequence's second half. `intent` survives the rollback, so this is what makes the
        // subsystem come back by itself rather than staying off until the user notices.
        let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
        enable(&fake, Prompt::Allowed).await.expect("enable");
        *fake.health.lock().expect("not poisoned") = DnsHealth::Absent;
        guard(&fake, Prompt::Never).await.expect("roll back");
        assert!(!fake.journal().enabled_by_us);
        // The runtime comes up, the container is there and serving.
        *fake.health.lock().expect("not poisoned") = DnsHealth::Serving;
        *fake.os.lock().expect("not poisoned") = one_service_clean();
        let outcome = guard(&fake, Prompt::Never).await.expect("the guard runs");
        assert_eq!(outcome.action, DnsGuardAction::ReArmed);
        assert_eq!(outcome.snapshot.state, DnsState::On);
        assert!(fake.journal().enabled_by_us);
    }

    #[tokio::test]
    async fn a_guard_pass_with_nothing_to_do_still_names_the_state_the_machine_is_in() {
        // Found on a live machine, with the resolver armed and answering: `nekotui dns guard --once`
        // reported `Ready` and "the system resolver is not pointed at us", while `dns status` — two
        // seconds later — reported `On` at `192.168.64.2:53` with 5/5 coverage. This branch is reached
        // only with `enabled_by_us` set, so "the system resolver is untouched" was a statement about a
        // setting this product had written itself.
        let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
        enable(&fake, Prompt::Allowed).await.expect("enable");
        *fake.health.lock().expect("not poisoned") = DnsHealth::Serving;
        let outcome = guard(&fake, Prompt::Never).await.expect("the guard runs");
        assert_eq!(outcome.action, DnsGuardAction::Idle, "nothing needed doing");
        assert_eq!(
            outcome.snapshot.state,
            DnsState::On,
            "we own the setting and the resolver is answering"
        );
        // And the pass still says it did not read the machine, which is what `checked_at_ms` is for.
        assert!(outcome.snapshot.checked_at_ms.is_none());
        assert!(
            fake.journal().enabled_by_us,
            "a pass with nothing to do must not change ownership"
        );
    }

    #[tokio::test]
    async fn the_guard_does_nothing_when_nothing_is_wanted_and_nothing_is_held() {
        // The common case, and it must not spawn a probe: a subsystem nobody uses costs nothing on
        // every tick of a loop that runs every five seconds.
        let fake = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
        let outcome = guard(&fake, Prompt::Never).await.expect("the guard runs");
        assert_eq!(outcome.action, DnsGuardAction::Idle);
        assert_eq!(outcome.snapshot.state, DnsState::Off);
        let steps = fake.steps();
        assert!(
            !steps.contains(&"engine_health".to_owned()),
            "a guard pass with nothing to decide must not probe: {steps:?}"
        );
    }

    #[tokio::test]
    async fn a_guard_that_cannot_restore_keeps_its_claim_on_the_machine() {
        // The failure direction that matters: dropping the claim after a failed restore would leave a
        // machine pointing at a resolver nothing is going to fix.
        struct RefusingRestore(FakeDns);
        impl DnsEffects for RefusingRestore {
            fn backend_kind(&self) -> DnsBackendKind {
                self.0.backend_kind()
            }
            async fn resolver_endpoint(&self) -> SocketAddr {
                self.0.resolver_endpoint().await
            }
            async fn runtime_ready(&self) -> Result<(), PublicError> {
                self.0.runtime_ready().await
            }
            async fn sweep(&self) -> Result<Vec<DnsUpstream>, PublicError> {
                self.0.sweep().await
            }
            async fn engine_health(&self) -> DnsHealth {
                self.0.engine_health().await
            }
            async fn engine_start(&self, upstreams: &[DnsUpstream]) -> Result<(), PublicError> {
                self.0.engine_start(upstreams).await
            }
            async fn engine_stop(&self) -> Result<(), PublicError> {
                self.0.engine_stop().await
            }
            async fn engine_start_existing(&self) -> Result<(), PublicError> {
                self.0.engine_start_existing().await
            }
            async fn canary_direct(&self) -> Result<(), DnsIncident> {
                self.0.canary_direct().await
            }
            async fn canary_system(&self) -> Result<(), DnsIncident> {
                self.0.canary_system().await
            }
            fn observe_system(&self) -> Result<DnsOsSnapshot, PublicError> {
                self.0.observe_system()
            }
            fn apply_system(
                &self,
                servers: &[IpAddr],
                prompt: Prompt,
            ) -> Result<DnsOsSnapshot, PublicError> {
                self.0.apply_system(servers, prompt)
            }
            fn restore_system(
                &self,
                _snapshot: &DnsOsSnapshot,
                _prompt: Prompt,
            ) -> Result<(), PublicError> {
                Err(PublicError::new(
                    ErrorCode::PermissionDenied,
                    "the fake refuses to restore",
                ))
            }
            async fn load_journal(&self) -> Result<DnsPersistedState, PublicError> {
                self.0.load_journal().await
            }
            async fn save_journal(&self, state: DnsPersistedState) -> Result<(), PublicError> {
                self.0.save_journal(state).await
            }
            fn write_mirror(&self, state: &DnsPersistedState) -> Result<(), PublicError> {
                self.0.write_mirror(state)
            }
            fn clear_mirror(&self) -> Result<(), PublicError> {
                self.0.clear_mirror()
            }
        }

        let inner = FakeDns::new(DnsBackendKind::MacOsNetworksetup);
        enable(&inner, Prompt::Allowed).await.expect("enable");
        *inner.health.lock().expect("not poisoned") = DnsHealth::Absent;
        let fake = RefusingRestore(inner);
        let error = guard(&fake, Prompt::Never)
            .await
            .expect_err("a refused restore is an error");
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        let journal = fake.0.journal();
        assert!(
            journal.enabled_by_us,
            "the claim has to survive, or nothing will try again"
        );
        assert_eq!(journal.status, "rollback_failed");
    }

    // ── coverage and the pure helpers ────────────────────────────────────────────────────────────

    #[test]
    fn coverage_counts_the_interfaces_that_are_pointed_at_us_out_of_the_eligible_ones() {
        // The status line's "N/M", and the two ways it is not complete: an interface left on the
        // provider, and an interface that arrived after the apply.
        let ours_here = neko_domain::loopback_endpoint();
        let clean = coverage_of(&one_service_clean(), ours_here);
        assert_eq!(
            clean,
            DnsCoverage {
                applied: 0,
                total: 1
            }
        );
        assert!(!clean.is_complete());
        let ours = coverage_of(&one_service_ours(ours_here), ours_here);
        assert_eq!(
            ours,
            DnsCoverage {
                applied: 1,
                total: 1
            }
        );
        assert!(ours.is_complete());

        let partial = DnsOsSnapshot {
            backend: "macos-networksetup".to_owned(),
            raw: serde_json::json!({
                "services": {
                    "Wi-Fi": { "servers": ["127.0.0.1"] },
                    "USB LAN": { "servers": ["8.8.8.8"] },
                    "Thunderbolt": { "servers": ["127.0.0.1"] }
                }
            }),
        };
        assert_eq!(
            coverage_of(&partial, ours_here),
            DnsCoverage {
                applied: 2,
                total: 3
            }
        );

        // A list of two servers is not us: §D3 rejects a secondary, and it is no better as a leftover.
        let with_fallback = DnsOsSnapshot {
            backend: "macos-networksetup".to_owned(),
            raw: serde_json::json!({
                "services": { "Wi-Fi": { "servers": ["127.0.0.1", "8.8.8.8"] } }
            }),
        };
        assert_eq!(coverage_of(&with_fallback, ours_here).applied, 0);
        assert!(!observed_pointed_at_us(&with_fallback, ours_here));
    }

    #[test]
    fn coverage_follows_the_address_it_is_judged_against_and_not_a_constant() {
        // ADR-0071's property, stated as a coverage count: the same machine, the same observation, and
        // two different answers depending on where the resolver is expected to be. A helper that
        // compared against loopback would report `0/1` on the second — which is the reading that says
        // "nothing is covered" about a machine where everything is.
        let runtime_address = "192.168.64.2:53".parse().expect("a literal address");
        let observed = one_service_ours(runtime_address);
        assert_eq!(
            coverage_of(&observed, runtime_address),
            DnsCoverage {
                applied: 1,
                total: 1
            }
        );
        assert!(observed_pointed_at_us(&observed, runtime_address));
        assert!(
            !observed_pointed_at_us(&observed, neko_domain::loopback_endpoint()),
            "a machine pointed at the runtime's own address is not pointed at loopback"
        );
        // And the loopback observation is the mirror image, so neither answer is the "always true" one.
        let loopback = one_service_ours(neko_domain::loopback_endpoint());
        assert!(observed_pointed_at_us(
            &loopback,
            neko_domain::loopback_endpoint()
        ));
        assert!(!observed_pointed_at_us(&loopback, runtime_address));
    }

    #[test]
    fn the_same_address_written_differently_is_still_the_same_address() {
        // The comparison parses rather than comparing bytes, and the case where that matters is IPv6:
        // `::1` and `0:0:0:0:0:0:0:1` are one address, and the platform tools echo whatever spelling
        // they were given. A string test would call the second one somebody else's resolver and report
        // a machine that is pointed straight at us as `0/1`.
        let v6 = DnsOsSnapshot {
            backend: "systemd-resolved".to_owned(),
            raw: serde_json::json!({
                "links": { "enp0s3": { "dns": ["0:0:0:0:0:0:0:1"], "domain": ["~."] } }
            }),
        };
        assert!(observed_pointed_at_us(
            &v6,
            "[::1]:53".parse().expect("a literal address")
        ));

        // The IPv4 half of that argument does not exist, and the test says so rather than pretending
        // otherwise: a padded octet is not a spelling of an address at all, because Rust's `Ipv4Addr`
        // parser refuses leading zeros. It never reaches a snapshot either — `parse_networksetup_dns`
        // keeps only the lines that parse — so a fixture containing one would be testing a state the
        // product cannot be in.
        assert!("192.168.064.002".parse::<IpAddr>().is_err());

        // A name is not an address, and it must not be read as one. This one *can* reach a snapshot:
        // `resolvectl` prints whatever the link was configured with, and a link a user pointed at a
        // host name is a link that is not pointed at us.
        let named = DnsOsSnapshot {
            backend: "systemd-resolved".to_owned(),
            raw: serde_json::json!({
                "links": { "enp0s3": { "dns": ["localhost"], "domain": ["~."] } }
            }),
        };
        assert_eq!(
            coverage_of(&named, neko_domain::loopback_endpoint()).applied,
            0,
            "a host name is not the address we set"
        );
    }

    #[test]
    fn coverage_reads_the_linux_shape_too_and_admits_when_it_cannot_read_anything() {
        let linux = DnsOsSnapshot {
            backend: "systemd-resolved".to_owned(),
            raw: serde_json::json!({
                "links": {
                    "enp0s3": { "dns": ["127.0.0.1"], "domain": ["~."] },
                    "wlan0": { "dns": [], "domain": [] }
                }
            }),
        };
        assert_eq!(
            coverage_of(&linux, neko_domain::loopback_endpoint()),
            DnsCoverage {
                applied: 1,
                total: 2
            }
        );
        assert!(!observed_pointed_at_us(
            &linux,
            neko_domain::loopback_endpoint()
        ));

        // A backend this build does not know, and a body that does not parse, are both `0/0` — "not
        // known", which is a different claim from "nothing is covered" and must not be reported as one.
        let unknown = DnsOsSnapshot {
            backend: "windows-dnsclient".to_owned(),
            raw: serde_json::json!({}),
        };
        assert_eq!(
            coverage_of(&unknown, neko_domain::loopback_endpoint()),
            DnsCoverage {
                applied: 0,
                total: 0
            }
        );
        assert!(
            !observed_pointed_at_us(&unknown, neko_domain::loopback_endpoint()),
            "0/0 is not 'pointed at us'"
        );
        let garbage = DnsOsSnapshot {
            backend: "macos-networksetup".to_owned(),
            raw: serde_json::json!("not an object"),
        };
        assert_eq!(
            coverage_of(&garbage, neko_domain::loopback_endpoint()),
            DnsCoverage {
                applied: 0,
                total: 0
            }
        );
    }

    #[test]
    fn a_verdict_that_names_forgery_is_the_one_that_gets_its_own_reason() {
        // §D7: `NXDOMAIN + aa` is the signature of a provider forging the answer, and it is the one
        // diagnosis worth signing in words — the modal says so, and the reason code is what the TUI
        // switches on.
        let forged = vec![
            DnsProbeReport {
                target: "127.0.0.1:53 www.youtube.com/A".to_owned(),
                ok: true,
                verdict: "ok".to_owned(),
            },
            DnsProbeReport {
                target: "127.0.0.1:53 www.youtube.com/AAAA".to_owned(),
                ok: false,
                verdict: describe_verdict(&CanaryVerdict::NxdomainAuthoritative),
            },
        ];
        let incident = incident_from(&forged).expect("the second probe failed");
        assert_eq!(incident.reason, DnsIncidentReason::UpstreamBlocked);
        assert!(incident.detail.contains("www.youtube.com/AAAA"));
        assert!(incident.detail.contains("forged"), "{}", incident.detail);

        let timed_out = vec![DnsProbeReport {
            target: "127.0.0.1:53 example.com/A".to_owned(),
            ok: false,
            verdict: describe_verdict(&CanaryVerdict::Timeout),
        }];
        assert_eq!(
            incident_from(&timed_out).map(|incident| incident.reason),
            Some(DnsIncidentReason::CanaryFailed)
        );
        assert!(incident_from(&[]).is_none());
        assert!(
            incident_from(&[DnsProbeReport {
                target: "x".to_owned(),
                ok: true,
                verdict: "ok".to_owned(),
            }])
            .is_none()
        );
    }

    #[test]
    fn the_direct_canary_asks_both_record_types_for_both_names_and_both_controls() {
        // The two facts §1 of the decision document records: one provider forged only `AAAA`, and a
        // resolver that answers `NOERROR` for a name that cannot exist is inventing. Neither is
        // checkable from the query list alone, so the list is pinned by the report's own targets.
        //
        // The probe itself needs a server, so it runs against a port nothing is listening on — the
        // *shape* of the pass is what is under test, and every probe will report a timeout.
        let server = SocketAddr::new(neko_domain::DNS_LOOPBACK, 1);
        let reports = canary_pass(server);
        assert_eq!(reports.len(), CANARY_POSITIVE.len() * 2 + 2);
        let targets: Vec<&str> = reports
            .iter()
            .map(|report| report.target.as_str())
            .collect();
        for name in CANARY_POSITIVE {
            assert!(
                targets.iter().any(|t| t.ends_with(&format!("{name}/A"))),
                "{targets:?}"
            );
            assert!(
                targets.iter().any(|t| t.ends_with(&format!("{name}/AAAA"))),
                "{targets:?}"
            );
        }
        assert!(targets.iter().any(|t| t.ends_with("example.com/A")));
        assert!(
            targets
                .iter()
                .any(|t| t.ends_with("nekotui-canary-check.example.com/A"))
        );
        assert!(
            reports.iter().all(|report| !report.ok),
            "nothing is listening"
        );
    }

    #[test]
    fn a_raw_query_names_what_it_asked_and_reports_a_dead_server_as_a_failure() {
        // `raw_query` is the diagnostic half of the canary: it answers about *one* name the user chose,
        // and the property that matters is that "nothing answered" is reported as that rather than as a
        // verdict about the name. The probe runs against a port nothing is listening on, so the only
        // stable assertions are about the shape of the report and the fact that it did not pass.
        let report = raw_query(
            SocketAddr::new(neko_domain::DNS_LOOPBACK, 1),
            "example.com",
            RecordType::A,
        );
        assert!(!report.ok);
        assert!(report.target.contains("example.com/A"), "{}", report.target);
        assert_ne!(report.verdict, "ok");
        // The negative control is judged the other way round, and it is judged by the same function.
        let negative = raw_query(
            SocketAddr::new(neko_domain::DNS_LOOPBACK, 1),
            CANARY_NEGATIVE,
            RecordType::Aaaa,
        );
        assert!(!negative.ok);
        assert!(negative.target.contains("AAAA"), "{}", negative.target);
    }

    // ── the mirror ───────────────────────────────────────────────────────────────────────────────

    #[test]
    fn the_mirror_round_trips_and_is_written_private() {
        let dir = std::env::temp_dir().join(format!("nekotui-dns-mirror-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("dns-snapshot.json");
        assert!(
            read_mirror(&path)
                .expect("absent is not an error")
                .is_none()
        );

        let journal = DnsPersistedState {
            generation: 7,
            intent: true,
            backend: Some("macos-networksetup".to_owned()),
            enabled_by_us: true,
            snapshot_json: Some(
                serde_json::to_string(&one_service_clean()).expect("a snapshot serializes"),
            ),
            applied_state_json: None,
            upstreams_json: None,
            last_incident_json: None,
            status: "enabled".into(),
        };
        write_mirror(&path, &journal).expect("the mirror is written");
        let mirror = read_mirror(&path).expect("read").expect("present");
        assert_eq!(mirror.version, MIRROR_VERSION);
        assert_eq!(mirror.generation, 7);
        assert!(mirror.intent && mirror.enabled_by_us);
        assert_eq!(
            mirror
                .snapshot()
                .map(|snapshot| coverage_of(&snapshot, neko_domain::loopback_endpoint())),
            Some(DnsCoverage {
                applied: 0,
                total: 1
            }),
            "the mirror has to carry enough to put the machine back"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path)
                    .expect("metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600,
                "the mirror records the machine's resolver configuration"
            );
        }

        clear_mirror(&path).expect("clear");
        assert!(read_mirror(&path).expect("absent again").is_none());
        clear_mirror(&path).expect("clearing twice is not an error");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_mirror_from_another_version_is_refused_rather_than_misread() {
        // The file is an interface between two programs, one of which may be from an older build: a
        // guard that read a newer document as if it were its own would act on fields it does not know.
        let dir = std::env::temp_dir().join(format!("nekotui-dns-mirror-v-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create");
        let path = dir.join("dns-snapshot.json");

        std::fs::write(&path, b"{ this is not json").expect("write");
        let error = read_mirror(&path).expect_err("garbage is not 'nothing to do'");
        assert_eq!(error.code, ErrorCode::ParseFailed);

        std::fs::write(
            &path,
            br#"{"version":99,"generation":1,"intent":true,"enabled_by_us":true,"backend":null,"snapshot_json":null,"updated_at_ms":0}"#,
        )
        .expect("write");
        let error = read_mirror(&path).expect_err("a newer version is not readable");
        assert_eq!(error.code, ErrorCode::ParseFailed);
        assert!(
            error.detail.unwrap_or_default().contains("version 99"),
            "the refusal has to name what it found"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── the shape of the module's own refusals ───────────────────────────────────────────────────

    #[test]
    fn an_incident_is_reported_under_the_code_that_says_who_can_fix_it() {
        // A forged answer is not a permission problem and a missing daemon is not a timeout: the code
        // is what a caller switches on, and flattening them would make every refusal read the same.
        assert_eq!(
            code_for(DnsIncidentReason::UpstreamBlocked),
            ErrorCode::ExternalProcessFailed
        );
        assert_eq!(
            code_for(DnsIncidentReason::DockerDown),
            ErrorCode::UnsupportedEnvironment
        );
        assert_eq!(code_for(DnsIncidentReason::PortLost), ErrorCode::PortBusy);
        assert_eq!(
            code_for(DnsIncidentReason::ApplyFailed),
            ErrorCode::PermissionDenied
        );
        assert_eq!(
            code_for(DnsIncidentReason::CanaryFailed),
            ErrorCode::ExternalProcessFailed
        );
        // And the health's own vocabulary maps onto it without a second table.
        assert_eq!(
            reason_for_health(&DnsHealth::Absent),
            DnsIncidentReason::EngineDown
        );
        assert_eq!(
            reason_for_health(&DnsHealth::Unanswered {
                detail: "x".to_owned()
            }),
            DnsIncidentReason::CanaryFailed
        );
    }

    #[test]
    fn appending_to_an_error_keeps_what_was_already_there() {
        // The rollback's own failure is folded into the failure that caused it, and a fold that
        // replaced the detail would hide the cause behind its consequence.
        let mut error = PublicError::new(ErrorCode::Internal, "the first thing failed")
            .detail("because of a reason");
        append_detail(&mut error, "and then the rollback failed");
        let detail = error.detail.unwrap_or_default();
        assert!(detail.contains("because of a reason"), "{detail}");
        assert!(detail.contains("and then the rollback failed"), "{detail}");
        let mut bare = PublicError::new(ErrorCode::Internal, "no detail");
        append_detail(&mut bare, "one line");
        assert_eq!(bare.detail.as_deref(), Some("one line"));
    }
}
