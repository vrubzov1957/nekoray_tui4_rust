use crate::{
    chain::choose_mega_in_ports,
    plan::{RuntimePlan, SlotPlan},
    recovery::RuntimeJournalRecord,
    runtime_log::RuntimeLogLine,
    sidecar::SidecarInfo,
    singbox::{CompileInput, SingBoxInfo, compile_plan},
    supervisor::{RunningSlot, prevalidate_slot},
    tester::{ServerTestMode, ServerTestResult, ServerTester},
    xray::{RunningXray, XrayInfo, synthetic_socks_spec},
    zapret::{
        CompiledZapretConfig, HostEngine, ZapretEngineHealth, ZapretEngineResolver,
        ZapretEngineSlot, ZapretPlacement,
    },
};
use neko_domain::{
    AppliedChain, AppliedConnection, AppliedRuntime, ChainMegaMember, ChainRoute, ChainSnapshot,
    DesiredRuntime, Endpoint, ErrorCode, InstanceId, ObservedRuntime, ObservedSlot, Profile,
    PublicError, RequiredBackend, RuntimeOwner, RuntimeSlot, RuntimeSnapshot, RuntimeStatus,
    ServerId, ServerSpec, SlotStates, SplitRule, ZapretEngineSnapshot, ZapretEngineStatus,
    ZapretStrategyId,
};
use neko_platform::{AppPaths, elevation};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

const RUNTIME_QUEUE: usize = 64;
const RUNTIME_LOG_QUEUE: usize = 512;

#[derive(Debug, Clone)]
pub struct RuntimeHandle {
    tx: mpsc::Sender<Command>,
    rx: watch::Receiver<RuntimeSnapshot>,
    journal_rx: watch::Receiver<Vec<RuntimeJournalRecord>>,
    /// The raw-tier engine's own state (handbook §10.4). It is a separate channel from `rx` because
    /// the engine is a separate plane: §11.1 gives it no socket, no port and no slot in
    /// `AppliedRuntime.connections`, and its only interaction with the other planes is the §1 п.11
    /// exclusion. Folding it into `RuntimeSnapshot` would make `applied.status` — which describes the
    /// proxy path — depend on a packet filter that is not part of that path.
    zapret_rx: watch::Receiver<ZapretEngineSnapshot>,
    log_tx: broadcast::Sender<RuntimeLogLine>,
    tester: ServerTester,
}

#[derive(Debug)]
enum Command {
    Apply {
        desired: DesiredRuntime,
        specs: HashMap<ServerId, ServerSpec>,
        profile: Profile,
        split_rules: Vec<SplitRule>,
        /// The plan's tunnel endpoints, which the TUN must not capture. The caller resolves them
        /// because the spec map has already been bridged to a loopback SOCKS dial (`ADR-0117`).
        tun_route_exclude_endpoints: Vec<Endpoint>,
        /// The AUX nodes whose plan entry is a sidecar bridge (`CD-04`). The caller resolves them for
        /// the same reason as the endpoints above.
        sidecar_nodes: Vec<ServerId>,
        /// Bridge nodes whose sidecar forwards a destination name (`ADR-0251`). Empty reproduces the
        /// pre-`mieru` configuration.
        name_forwarding_sidecars: Vec<ServerId>,
        reply: oneshot::Sender<Result<RuntimeSnapshot, PublicError>>,
    },
    Stop {
        reply: oneshot::Sender<Result<RuntimeSnapshot, PublicError>>,
    },
    /// Choose (or reuse) the internal `mega-in` port of every third-level child, **before** the
    /// caller starts the child's sidecar (`ADR-0248`).
    ///
    /// Why this cannot wait for [`Command::Apply`]: a sidecar-carried child (Xray, `sing-box-lx`,
    /// WARP) keeps the chain by dialling the hop **inside its own config**, so the port has to exist
    /// when the sidecar is rendered. Control renders and starts sidecars before it applies — that is
    /// what makes the plan's loopback dials live at start-up — so the allocation moves one step
    /// earlier here.
    ///
    /// The actor's memory is the one writer, and the later `Apply` calls the same allocator with the
    /// same memory, so it sees exactly these answers. Nothing is bound and nothing is applied: the
    /// command only answers "which port would this child be given".
    ReserveMegaIn {
        desired: DesiredRuntime,
        reply: oneshot::Sender<Result<HashMap<u16, u16>, PublicError>>,
    },
    /// Activate one compiled zapret strategy (handbook §10.2, §9.3 steps 5-6).
    ///
    /// The spec is already loaded and compiled by the time this arrives, because both are
    /// `neko-control`'s (§9.1: the command boundary is `AppService`, and the runtime never reads the
    /// store). `strategy_id` is carried so the resulting snapshot can name the active strategy;
    /// §10.2's sketch omits it, which would leave `ZapretEngineSnapshot::active_strategy_id`
    /// unfillable — recorded as a handbook gap in `project.json`.
    ZapretApply {
        strategy_id: ZapretStrategyId,
        config: CompiledZapretConfig,
        reply: oneshot::Sender<Result<ZapretEngineSnapshot, PublicError>>,
    },
    ZapretStop {
        reply: oneshot::Sender<Result<ZapretEngineSnapshot, PublicError>>,
    },
    /// Take the raw tier down **and remove the daemon's launchd jobs** (handbook §12.3).
    ///
    /// Deliberately distinct from [`Command::ZapretStop`], which only clears the datapath. A
    /// `ZapretStop` leaves the system job in place, and the job's `RunAtLoad`/`KeepAlive` plus its
    /// baked-in `--strategy` bring the very same datapath back at the next boot — which is exactly
    /// what "the daemon is still running" meant. This is the operation that means "I am done with
    /// this installation".
    ZapretTeardown {
        reply: oneshot::Sender<Result<ZapretEngineSnapshot, PublicError>>,
    },
    /// Write the service's launchd job **definitions** (macOS), loading nothing.
    ///
    /// The `zapretd` half of "Install service": the user asked for `nekotuid` and `zapretd` to be
    /// installed together, and only one of them is installed by `neko_platform::service`. The job is
    /// written but deliberately **not** bootstrapped — `zapretd` loads its strategy before it binds
    /// its socket, so a job loaded now with no document would restart in a throttle loop. The first
    /// daemon-mode enable is what loads it (ADR-0033 decision 5).
    ZapretInstallJobs {
        reply: oneshot::Sender<Result<(), PublicError>>,
    },
}

#[derive(Debug)]
pub struct RuntimeManager;

impl RuntimeManager {
    /// Spawn the runtime actor.
    ///
    /// `zapret_engines` is the raw-tier engine resolver, passed in rather than discovered here for
    /// the same reason `sing_box` and `xray` are: the actor owns the *process*, not the search for
    /// the binary, and the search is the one part that must not be repeated per apply.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn spawn(
        paths: AppPaths,
        sing_box: SingBoxInfo,
        xray: Option<XrayInfo>,
        sing_box_lx: Option<SidecarInfo>,
        mieru: Option<SidecarInfo>,
        zapret_engines: ZapretEngineResolver,
        // Where the raw-tier engine lives on the one platform that has a choice (D1): an embedded
        // runtime's daemon is its child, a daemon runtime's is the installed service. Ignored off
        // macOS, where the engine is always a child.
        zapret_placement: ZapretPlacement,
        owner: RuntimeOwner,
        instance_id: InstanceId,
        socks_port: u16,
        controller_port: u16,
        linux_auto_redirect: bool,
    ) -> RuntimeHandle {
        let tester = ServerTester::new(
            sing_box.clone(),
            xray.clone(),
            sing_box_lx,
            paths.runtime_dir.clone(),
        );
        let (tx, mut rx) = mpsc::channel(RUNTIME_QUEUE);
        let initial = RuntimeSnapshot {
            observed: ObservedRuntime {
                owner,
                ..Default::default()
            },
            ..Default::default()
        };
        let (wtx, wrx) = watch::channel(initial.clone());
        let (journal_tx, journal_rx) = watch::channel(Vec::<RuntimeJournalRecord>::new());
        let (zapret_wtx, zapret_rx) = watch::channel(ZapretEngineSnapshot::default());
        let (log_tx, _) = broadcast::channel(RUNTIME_LOG_QUEUE);
        let runtime_log_tx = log_tx.clone();
        tokio::spawn(async move {
            let mut primary: Option<RunningSlot> = None;
            let mut primary_xray: Option<RunningXray> = None;
            let mut tun: Option<RunningSlot> = None;
            let mut aux: Option<RunningSlot> = None;
            // One process per third-level chain (`ADR-0240`). The order follows the plan, and a slot
            // is identified by the public port it listens on.
            let mut mega: Vec<RunningSlot> = Vec::new();
            // The internal `mega-in` port each child was given, keyed by `(parent port, child port)`.
            // Kept across applies because the number is part of the parent AUX's config: choosing a
            // new one would restart the AUX — and every child — for no visible reason.
            let mut mega_ins: HashMap<(u16, u16), u16> = HashMap::new();
            // The private loopback entry each channel was given, keyed by its public port. Kept for
            // the same reason as `mega_ins`: the number is part of the channel's config, so choosing
            // a new one on every apply would restart it for no visible reason.
            let mut shuffle_ins: HashMap<u16, u16> = HashMap::new();
            // Counts `chain-in` (re)starts for the life of the actor (`CD-09`). It survives applies
            // that do not restart the Primary, because `apply_slot` reuses a slot whose semantic
            // hash is unchanged.
            let mut chain_epoch: u64 = 0;
            let mut zapret: Option<ZapretEngineSlot<HostEngine>> = None;
            let mut plane = ZapretPlane::idle();
            let mut current = initial;
            let mut health = tokio::time::interval(std::time::Duration::from_millis(500));
            health.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    command = rx.recv() => {
                        let Some(cmd) = command else { break; };
                        match cmd {
                            Command::Apply {
                                desired,
                                specs,
                                profile,
                                split_rules,
                                tun_route_exclude_endpoints,
                                sidecar_nodes,
                                name_forwarding_sidecars,
                                reply,
                            } => {
                                let result = apply(
                                    &paths,
                                    &sing_box,
                                    xray.as_ref(),
                                    mieru.as_ref(),
                                    &mut primary,
                                    &mut primary_xray,
                                    &mut tun,
                                    &mut aux,
                                    &mut mega,
                                    &mut mega_ins,
                                    &mut shuffle_ins,
                                    &mut chain_epoch,
                                    &current,
                                    desired,
                                    specs,
                                    profile,
                                    split_rules,
                                    tun_route_exclude_endpoints,
                                    sidecar_nodes,
                                    name_forwarding_sidecars,
                                    socks_port,
                                    controller_port,
                                    linux_auto_redirect,
                                    &plane,
                                    &runtime_log_tx,
                                )
                                .await;
                                let reply_result = match result {
                                    Ok(snapshot) => {
                                        current = snapshot.clone();
                                        Ok(snapshot)
                                    }
                                    Err(failure) => {
                                        current = failure.snapshot;
                                        Err(failure.error)
                                    }
                                };
                                let _ = wtx.send(current.clone());
                                let _ = journal_tx.send(runtime_journal(instance_id, &primary, &tun, &aux, &mega, zapret.as_ref()));
                                let _ = reply.send(reply_result);
                            }
                            Command::ReserveMegaIn { desired, reply } => {
                                // The same allocator the apply calls, with the same memory, at the
                                // same base (`ADR-0248`). No slot is touched: an answer that is not
                                // used by an apply is pruned by the next one.
                                let answer = assign_mega_in_ports(
                                    &desired,
                                    &current,
                                    &mega,
                                    &mut mega_ins,
                                    &shuffle_ins,
                                    socks_port,
                                );
                                let _ = reply.send(answer);
                            }
                            Command::Stop { reply } => {
                                let result =
                                    stop_all(
                                        owner,
                                        &mut primary,
                                        &mut primary_xray,
                                        &mut tun,
                                        &mut aux,
                                        &mut mega,
                                        &mut zapret,
                                        &current,
                                        &paths,
                                    )
                                    .await;
                                if let Ok(snapshot) = &result {
                                    current = snapshot.clone();
                                }
                                plane = plane_after(zapret.as_ref(), ZapretEngineHealth::Stopped);
                                let _ = zapret_wtx.send(plane.snapshot.clone());
                                let _ = wtx.send(current.clone());
                                let _ = journal_tx.send(runtime_journal(instance_id, &primary, &tun, &aux, &mega, zapret.as_ref()));
                                let _ = reply.send(result);
                            }
                            Command::ZapretApply { strategy_id, config, reply } => {
                                let result = zapret_apply(
                                    &zapret_engines,
                                    &paths,
                                    &mut zapret,
                                    &tun,
                                    zapret_placement,
                                    strategy_id,
                                    config,
                                )
                                .await;
                                let reply_result = match result {
                                    Ok(health) => {
                                        plane = plane_after(zapret.as_ref(), health);
                                        Ok(plane.snapshot.clone())
                                    }
                                    Err(failure) => {
                                        plane = ZapretPlane {
                                            snapshot: failure.snapshot,
                                            health: failure.health,
                                        };
                                        Err(failure.error)
                                    }
                                };
                                refresh_zapret(&mut current, &primary, &tun, &aux, &mega, &plane);
                                let _ = zapret_wtx.send(plane.snapshot.clone());
                                let _ = wtx.send(current.clone());
                                let _ = journal_tx.send(runtime_journal(instance_id, &primary, &tun, &aux, &mega, zapret.as_ref()));
                                let _ = reply.send(reply_result);
                            }
                            Command::ZapretStop { reply } => {
                                let outcome = match zapret.as_mut() {
                                    Some(slot) => slot.stop().await,
                                    // No slot in *this* process — but the daemon may still be
                                    // steering, because on macOS it is a system service that
                                    // outlives the process that activated a strategy. Send `stop`
                                    // anyway: that is the whole point of a `Disable` after a crash
                                    // or after a restart, and skipping it here was the reason a
                                    // CLI `zapret stop` did nothing (RC-1).
                                    None => stop_orphan_daemon().await,
                                };
                                plane = plane_after(zapret.as_ref(), ZapretEngineHealth::Stopped);
                                if let Err(error) = &outcome {
                                    // A stop that failed may have left the engine running, so saying
                                    // `Stopped` would hide exactly the thing the caller has to act on.
                                    plane = plane_after(
                                        zapret.as_ref(),
                                        ZapretEngineHealth::Failed { error: error.clone() },
                                    );
                                }
                                refresh_zapret(&mut current, &primary, &tun, &aux, &mega, &plane);
                                let _ = zapret_wtx.send(plane.snapshot.clone());
                                let _ = wtx.send(current.clone());
                                let _ = journal_tx.send(runtime_journal(instance_id, &primary, &tun, &aux, &mega, zapret.as_ref()));
                                let _ = reply.send(outcome.map(|()| plane.snapshot.clone()));
                            }
                            Command::ZapretTeardown { reply } => {
                                let outcome = zapret_teardown(zapret.as_mut(), &paths).await;
                                plane = plane_after(zapret.as_ref(), ZapretEngineHealth::Stopped);
                                if let Err(error) = &outcome {
                                    // A teardown that failed may have left the daemon (or its job)
                                    // in place, so saying `Stopped` would hide the one thing the
                                    // caller has to act on.
                                    plane = plane_after(
                                        zapret.as_ref(),
                                        ZapretEngineHealth::Failed { error: error.clone() },
                                    );
                                }
                                refresh_zapret(&mut current, &primary, &tun, &aux, &mega, &plane);
                                let _ = zapret_wtx.send(plane.snapshot.clone());
                                let _ = wtx.send(current.clone());
                                let _ = journal_tx.send(runtime_journal(instance_id, &primary, &tun, &aux, &mega, zapret.as_ref()));
                                let _ = reply.send(outcome.map(|()| plane.snapshot.clone()));
                            }
                            Command::ZapretInstallJobs { reply } => {
                                // No snapshot, no journal: writing a job definition starts no
                                // engine and changes nothing the plane reports. The reply is the
                                // whole result.
                                let _ = reply.send(install_zapret_jobs(&zapret_engines, &paths).await);
                            }
                        }
                    }
                    _ = health.tick() => {
                        // §10.3: the existing 500 ms tick is *extended*, not duplicated. For `nfqws`
                        // (and later `winws`) health is exit-status polling; `zapretd` will answer an
                        // active `status` request over its ctl socket instead. The interval and the
                        // placement in this loop are the same either way, and no second timer exists.
                        let observed = match zapret.as_mut() {
                            Some(slot) => Some(slot.health().await),
                            None => None,
                        };
                        let changed = match &observed {
                            Some(observed) => observed != &plane.health,
                            // No engine slot exists, so nothing runs and no request can be in
                            // flight: whatever failure the plane remembers has been settled by the
                            // absence of a process. Without this, a refused `ZapretApply` would leave
                            // the slot marked failed for the rest of the session.
                            None => plane.health != ZapretEngineHealth::Stopped,
                        };
                        if changed {
                            plane = match observed {
                                Some(observed) => plane_after(zapret.as_ref(), observed),
                                None => ZapretPlane::idle(),
                            };
                            refresh_zapret(&mut current, &primary, &tun, &aux, &mega, &plane);
                            let _ = zapret_wtx.send(plane.snapshot.clone());
                            let _ = wtx.send(current.clone());
                            let _ = journal_tx.send(runtime_journal(instance_id, &primary, &tun, &aux, &mega, zapret.as_ref()));
                        }
                        match detect_runtime_exit(
                            owner,
                            &mut primary,
                            &mut primary_xray,
                            &mut tun,
                            &mut aux,
                            &mut mega,
                            &current,
                            &plane,
                        ).await {
                            Ok(Some(snapshot)) => {
                                current = snapshot;
                                let _ = wtx.send(current.clone());
                                let _ = journal_tx.send(runtime_journal(instance_id, &primary, &tun, &aux, &mega, zapret.as_ref()));
                            }
                            Ok(None) => {}
                            Err(error) => {
                                tracing::warn!(code=?error.code, message=%error.message, "runtime health poll failed");
                            }
                        }
                        // The TUN can leave through this path as well — `detect_runtime_exit` stops it
                        // when the connection it bridges is gone — so the bypass is reconciled after
                        // it, not only where the plan is applied. The call is a no-op until something
                        // it watches has changed; see `sync_container_bypass`.
                        //
                        // `Prompt::Never`: this is the health tick, it runs whether or not anyone is at
                        // the keyboard, and it must not be able to raise a password dialog. A live
                        // authorization (the setuid helper, or a valid `sudo` lease) is still spent;
                        // without one the failure is logged and the next TUN apply asks.
                        if let Err(error) =
                            sync_container_bypass(tun.is_some(), elevation::Prompt::Never, &paths)
                        {
                            tracing::warn!(code=?error.code, message=%error.message, "the container-router bypass is not in force");
                        }
                    }
                }
            }
            let _ = stop_all(
                owner,
                &mut primary,
                &mut primary_xray,
                &mut tun,
                &mut aux,
                &mut mega,
                &mut zapret,
                &current,
                &paths,
            )
            .await;
            let _ = journal_tx.send(Vec::new());
        });
        RuntimeHandle {
            tx,
            rx: wrx,
            journal_rx,
            zapret_rx,
            log_tx,
            tester,
        }
    }
}

impl RuntimeHandle {
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<RuntimeSnapshot> {
        self.rx.clone()
    }
    #[must_use]
    pub fn snapshot(&self) -> RuntimeSnapshot {
        self.rx.borrow().clone()
    }
    #[must_use]
    pub fn subscribe_journal(&self) -> watch::Receiver<Vec<RuntimeJournalRecord>> {
        self.journal_rx.clone()
    }
    #[must_use]
    pub fn journal_snapshot(&self) -> Vec<RuntimeJournalRecord> {
        self.journal_rx.borrow().clone()
    }
    #[must_use]
    pub fn subscribe_logs(&self) -> broadcast::Receiver<RuntimeLogLine> {
        self.log_tx.subscribe()
    }
    /// Watch the raw-tier engine's state (handbook §10.4).
    #[must_use]
    pub fn subscribe_zapret(&self) -> watch::Receiver<ZapretEngineSnapshot> {
        self.zapret_rx.clone()
    }
    /// The raw-tier engine's state as of the last change. Readable even when nothing was ever
    /// applied, in which case it is the `Idle` default.
    #[must_use]
    pub fn zapret_snapshot(&self) -> ZapretEngineSnapshot {
        self.zapret_rx.borrow().clone()
    }
    /// Activate one compiled strategy (handbook §10.2, §9.3 steps 5-6).
    ///
    /// # Errors
    ///
    /// Whatever the engine or the §1 п.11 exclusion reports. The engine's own state is always
    /// readable through [`Self::zapret_snapshot`], including after a failure, because the reply
    /// channel carries only the error.
    pub async fn zapret_apply(
        &self,
        strategy_id: ZapretStrategyId,
        config: CompiledZapretConfig,
    ) -> Result<ZapretEngineSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Command::ZapretApply {
                strategy_id,
                config,
                reply: tx,
            })
            .await
            .map_err(|_| PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator stopped"))?;
        rx.await.map_err(|_| {
            PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator dropped reply")
        })?
    }
    /// Deactivate the raw-tier engine. Succeeds when nothing was running.
    ///
    /// # Errors
    ///
    /// Only when a running engine cannot be reaped.
    pub async fn zapret_stop(&self) -> Result<ZapretEngineSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Command::ZapretStop { reply: tx })
            .await
            .map_err(|_| PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator stopped"))?;
        rx.await.map_err(|_| {
            PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator dropped reply")
        })?
    }

    /// Take the raw tier down and remove the daemon's launchd jobs.
    ///
    /// Unlike [`Self::zapret_stop`], this removes the `RunAtLoad` job as well, so the datapath does
    /// not come back at the next boot. Used by `nekotui zapret stop`, not by the TUI toggle — the
    /// toggle means "pause", this means "uninstall".
    ///
    /// # Errors
    ///
    /// Only when a running engine cannot be reaped, or the privileged job removal fails.
    pub async fn zapret_teardown(&self) -> Result<ZapretEngineSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Command::ZapretTeardown { reply: tx })
            .await
            .map_err(|_| PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator stopped"))?;
        rx.await.map_err(|_| {
            PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator dropped reply")
        })?
    }
    /// Write the service's launchd job definitions without loading them (ADR-0033 decision 5).
    ///
    /// `Ok(())` on every platform that has no system daemon, so a caller may unconditionally pair it
    /// with `neko_platform::service::perform(ServiceAction::Install)`.
    pub async fn zapret_install_jobs(&self) -> Result<(), PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Command::ZapretInstallJobs { reply: tx })
            .await
            .map_err(|_| PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator stopped"))?;
        rx.await.map_err(|_| {
            PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator dropped reply")
        })?
    }
    pub async fn test_server(
        &self,
        spec: &ServerSpec,
        mode: ServerTestMode,
        cancellation: CancellationToken,
        warp_socks_port: Option<u16>,
        chain: Option<&ChainRoute>,
    ) -> ServerTestResult {
        self.tester
            .test(spec, mode, cancellation, warp_socks_port, chain)
            .await
    }
    pub async fn apply(
        &self,
        desired: DesiredRuntime,
        specs: HashMap<ServerId, ServerSpec>,
        profile: Profile,
        split_rules: Vec<SplitRule>,
        tun_route_exclude_endpoints: Vec<Endpoint>,
        sidecar_nodes: Vec<ServerId>,
        name_forwarding_sidecars: Vec<ServerId>,
    ) -> Result<RuntimeSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Command::Apply {
                desired,
                specs,
                profile,
                split_rules,
                tun_route_exclude_endpoints,
                sidecar_nodes,
                name_forwarding_sidecars,
                reply: tx,
            })
            .await
            .map_err(|_| PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator stopped"))?;
        rx.await.map_err(|_| {
            PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator dropped reply")
        })?
    }
    /// The `mega-in` port each third-level child would be given, chosen and remembered now
    /// (`ADR-0248`).
    ///
    /// Called **before** the caller starts a child's sidecar, because a sidecar-carried child keeps
    /// the chain by dialling the hop from inside its own config and therefore has to know the port.
    /// The later [`Self::apply`] calls the same allocator with the same memory, so the plan and the
    /// sidecars cannot disagree about the number.
    ///
    /// An empty map is the ordinary answer while there is no third level. Nothing is bound: this is
    /// a decision about a number, not a listener.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::PortBusy`] when the `chain-in` window has no admissible port left.
    pub async fn reserve_mega_in(
        &self,
        desired: &DesiredRuntime,
    ) -> Result<HashMap<u16, u16>, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Command::ReserveMegaIn {
                desired: desired.clone(),
                reply: tx,
            })
            .await
            .map_err(|_| PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator stopped"))?;
        rx.await.map_err(|_| {
            PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator dropped reply")
        })?
    }

    pub async fn stop(&self) -> Result<RuntimeSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Command::Stop { reply: tx })
            .await
            .map_err(|_| PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator stopped"))?;
        rx.await.map_err(|_| {
            PublicError::new(ErrorCode::RuntimeBusy, "runtime coordinator dropped reply")
        })?
    }
}

#[derive(Debug)]
struct ApplyFailure {
    error: PublicError,
    snapshot: RuntimeSnapshot,
}

// =============================================================================================
// The fifth plane (handbook §11.1, §10.1, §1 п.11)
// =============================================================================================

/// The raw-tier plane as the coordinator currently sees it.
///
/// A snapshot and the health that produced it, kept together because they are only ever meaningful
/// as a pair: the snapshot is derived from the health, and the health is what the §1 п.11 exclusion
/// reads. Bundling them also keeps `observed`, `apply` and `detect_runtime_exit` from growing by two
/// parameters each.
#[derive(Debug, Clone)]
struct ZapretPlane {
    snapshot: ZapretEngineSnapshot,
    health: ZapretEngineHealth,
}

impl ZapretPlane {
    /// The state of an installation that never used the zapret track.
    fn idle() -> Self {
        Self {
            snapshot: ZapretEngineSnapshot::default(),
            health: ZapretEngineHealth::Stopped,
        }
    }
}

/// Rebuild the plane from the slot's current bookkeeping and the health just observed.
///
/// A slot that does not exist cannot report a strategy identity or a generation, so the plane falls
/// back to a snapshot derived from the health alone. That is the only case in which the failure
/// reason has to be copied by hand: [`ZapretEngineSlot::snapshot`] already does it when there is a
/// slot to ask.
fn plane_after(
    slot: Option<&ZapretEngineSlot<HostEngine>>,
    health: ZapretEngineHealth,
) -> ZapretPlane {
    let snapshot = slot.map_or_else(
        || ZapretEngineSnapshot {
            status: engine_status_for_health(&health),
            last_error: match &health {
                ZapretEngineHealth::Degraded { reason } => Some(reason.clone()),
                ZapretEngineHealth::Failed { error } => Some(error.message.clone()),
                _ => None,
            },
            updated_at_ms: now_ms(),
            ..ZapretEngineSnapshot::default()
        },
        |slot| slot.snapshot(&health, now_ms()),
    );
    ZapretPlane { snapshot, health }
}

/// Fold a raw-tier snapshot back into the runtime snapshot.
///
/// The two planes keep separate channels because they are separate (§11.1), but the runtime snapshot
/// still has to report the slot: that is what the readiness helper every consumer already uses reads.
/// `applied.status` is deliberately left alone — it describes the proxy path, and a packet filter
/// that failed to start did not break that path.
fn refresh_zapret(
    current: &mut RuntimeSnapshot,
    primary: &Option<RunningSlot>,
    tun: &Option<RunningSlot>,
    aux: &Option<RunningSlot>,
    mega: &[RunningSlot],
    plane: &ZapretPlane,
) {
    // Derived from the *health*, not from the snapshot's status. The snapshot's status answers "what
    // should the user be told", which for a refused request is `Failed`; `slots` answers "what is the
    // plane doing", and a refused request does not change that. The two differ only in that case.
    current.applied.slots.zapret = runtime_status_for(engine_status_for_health(&plane.health));
    current.observed = observed(
        current.observed.owner,
        primary,
        tun,
        aux,
        mega,
        plane,
        &current.applied.connections,
    );
}

/// The engine status a health implies when there is no slot to ask.
///
/// A slot answers the same question with more detail — the strategy identity, the generation, the
/// PID — which is why [`ZapretEngineSlot::snapshot`] exists rather than this being the only path.
const fn engine_status_for_health(health: &ZapretEngineHealth) -> ZapretEngineStatus {
    match health {
        ZapretEngineHealth::Running | ZapretEngineHealth::Degraded { .. } => {
            ZapretEngineStatus::Running
        }
        ZapretEngineHealth::Stopped => ZapretEngineStatus::Idle,
        ZapretEngineHealth::Failed { .. } => ZapretEngineStatus::Failed,
    }
}

/// The runtime status an engine status implies.
///
/// `Starting` and `Stopping` are never produced by the coordinator's own round-trips — an apply and a
/// stop are single request/response pairs, so the plane is only ever observed before or after them —
/// but the mapping is total so that a future engine that does report a transition cannot silently
/// fall through to `Stopped`.
///
/// `Armed` maps to `Stopped` and that is not a collapse: the slot answers "is this plane steering
/// packets", and an armed tier steers nothing until a strategy's exit is up. Reading it as `Running`
/// would light the plane in every reader that asks the slot — the header, the reset prompt, the TUN
/// exclusion — for a machine where no packet is being touched. The tier's *enabled* fact lives in the
/// engine snapshot's status, which is where a reader that wants it should look.
const fn runtime_status_for(engine: ZapretEngineStatus) -> RuntimeStatus {
    match engine {
        ZapretEngineStatus::Idle | ZapretEngineStatus::Armed | ZapretEngineStatus::Stopping => {
            RuntimeStatus::Stopped
        }
        ZapretEngineStatus::Starting => RuntimeStatus::Starting,
        ZapretEngineStatus::Running => RuntimeStatus::Running,
        ZapretEngineStatus::Failed => RuntimeStatus::Failed,
    }
}

/// Whether this host refuses to run the raw-tier engine and the TUN plane at the same time
/// (handbook §1 п.11 as amended by ADR-0030).
///
/// **Every platform refuses it, macOS included.** §1 п.11 carved macOS out on the strength of a
/// `--exclude-if` flag that would tell `zapretd` which interfaces to skip. Measured against the
/// pinned upstream (`naladwepo/zapret-for-mac` v0.2.0): no such flag exists anywhere in the
/// repository, and the daemon's real gate is different — `internal/transport/divert` refuses to
/// start when a tunnel interface holds the IPv4 default route, unless `--allow-vpn` accepts the
/// breakage. Our own TUN profile compiles `auto_route: true`, so it *is* that case.
///
/// The carve-out therefore permitted exactly the combination upstream refuses, and the outcome would
/// not have been an error but the silent fallback to the degraded `proxy` transport, which cannot
/// honour a strategy's `fake`/`rst`/`seqovl` ops — the "looks working, is not" state §9.3 forbids.
///
/// Kept as a function rather than inlined because the *policy* is still a platform question: a later
/// slice may make macOS permissive again by passing `--allow-vpn`/`--iface` for a split-tunnel TUN,
/// and that decision belongs here. See ADR-0030 for the measurement and the deferred refinement.
///
/// # What it is a policy *about* since ADR-0048
///
/// Only the **deprecated host engine**. The measurement above is about `zapret-for-mac`'s daemon
/// sharing the host's packet path with a TUN interface, and that is exactly what it still governs:
/// `enable_host_engine` is the only path that starts an engine this coordinator can see, so it is the
/// only path this refusal can fire for. A container exit runs `nfqws` inside its own network
/// namespace — the host's TUN route is not on its path at all — so the combination is *not* refused
/// there and the two planes coexist by construction. That is why the TUI's `t` and `z` no longer ask
/// about each other: the premise the prompt was built on does not hold for the placement in use.
const fn tun_and_raw_tier_are_mutually_exclusive() -> bool {
    true
}

/// The §1 п.11 exclusion, as one predicate over the two planes' liveness.
///
/// `exclusive` is the platform policy, passed in rather than read inside so the permissive branch
/// stays testable from a host that no longer takes it. `tun_live`/`raw_live` are the two planes as
/// they are right now; a caller refuses *its own* activation by passing `true` for the plane it is
/// about to start.
fn mutual_exclusion_error(exclusive: bool, tun_live: bool, raw_live: bool) -> Option<PublicError> {
    // There is a conflict in exactly one case: the platform refuses the combination *and* both planes
    // are up. Written as one negation so the single conflicting case reads as a single expression.
    if !(exclusive && tun_live && raw_live) {
        return None;
    }
    // §1 п.11 names `RuntimeConflict` while §9.6 defines `ZapretMutualExclusionTun` for this exact
    // situation. The specific code wins: §9.6 is the error *contract*, its description matches this
    // case verbatim, and leaving a dedicated variant unused would make it dead weight. The
    // discrepancy is recorded in `docs/architecture/zapret-bootstrap-z3.md`.
    Some(
        PublicError::new(
            ErrorCode::ZapretMutualExclusionTun,
            "the zapret raw-tier engine and the TUN plane cannot be active at the same time",
        )
        .detail(
            "handbook §1 п.11 (ADR-0030): both planes capture packets, and the combination is refused \
             on every platform; stop the TUN profile first, or run the strategy without TUN",
        ),
    )
}

/// Whether the raw-tier plane is occupying the packet path *right now*.
///
/// The in-memory [`ZapretPlane`] is per-process, but the macOS daemon is not: it is a system service
/// that outlives the process which activated a strategy. A fresh process therefore has to ask the
/// daemon rather than trust its own empty slot, or TUN starts on top of a datapath that is still
/// steering — the state the user described as "включаем tun, а zapretd всё перехватывает" (RC-3).
///
/// On platforms whose engine is a child of this process the slot is the whole truth and no I/O
/// happens: an engine we did not start cannot be running.
async fn raw_tier_is_live(plane: &ZapretPlane) -> bool {
    if plane.health.is_alive() {
        return true;
    }
    daemon_datapath_running().await
}

/// Ask the macOS daemon whether its datapath is steering.
///
/// A `status` that cannot be read counts as *not* steering: an unreachable socket means there is
/// nothing of ours on the packet path, and treating "I could not tell" as "it is live" would make
/// an unanswered probe refuse every TUN start.
#[cfg(any())] // DEPRECATED (ADR-0044): the macOS daemon path is off the tree.
#[allow(clippy::unused_async)]
async fn daemon_datapath_running() -> bool {
    let Ok(paths) = neko_platform::zapret_daemon::ZapretSystemPaths::resolve() else {
        return false;
    };
    let client = crate::zapret::ZapretCtlClient::new(paths.socket_path);
    client.status().await.is_ok_and(|status| status.running)
}

/// A platform whose engine is a child of this process has no daemon to ask.
#[allow(clippy::unused_async)]
async fn daemon_datapath_running() -> bool {
    false
}

/// Send `stop` to a daemon this process has no in-memory slot for.
///
/// The daemon outlives the process, so every new CLI/TUI starts with `zapret == None` while the
/// datapath may still be steering. Reading the slot was therefore exactly the wrong test for "is
/// anything still running?": a fresh `nekotui zapret stop` saw `None`, returned success, and touched
/// nothing (RC-1).
///
/// On platforms whose engine is a child process there is no orphan to talk to, so this is a no-op.
#[cfg(any())] // DEPRECATED (ADR-0044): the macOS daemon path is off the tree.
async fn stop_orphan_daemon() -> Result<(), PublicError> {
    let paths = neko_platform::zapret_daemon::ZapretSystemPaths::resolve()?;
    let client = crate::zapret::ZapretCtlClient::new(paths.socket_path);
    match client.stop().await {
        Ok(()) => Ok(()),
        // Nothing is listening: there is no datapath to take down. The same success a `Disable`
        // after a crash is.
        Err(error) if error.code == ErrorCode::ZapretEngineUnavailable => Ok(()),
        Err(error) => Err(error),
    }
}

/// A platform whose engine is a child of this process has no orphan daemon to stop.
#[allow(clippy::unused_async)]
async fn stop_orphan_daemon() -> Result<(), PublicError> {
    Ok(())
}

/// Take the raw tier down *and* remove the daemon's launchd jobs, if any.
async fn zapret_teardown(
    slot: Option<&mut ZapretEngineSlot<HostEngine>>,
    paths: &AppPaths,
) -> Result<(), PublicError> {
    if let Some(slot) = slot {
        slot.stop().await?;
    }
    // Even with no slot, a daemon from a previous session may still be steering.
    stop_orphan_daemon().await?;
    remove_daemon_jobs(paths)
}

/// Remove our launchd jobs and their plists.
///
/// [`neko_platform::zapret_daemon::uninstall_steps`] was written for exactly this and, until now, was
/// called by nothing outside its own tests — so `stop` left a `RunAtLoad` job and its 5-second guard
/// behind, and the datapath came back at the next boot. Booting the job out sends `SIGTERM`, which
/// makes the daemon run its own rollback and flush the anchor; removing the plist is what makes the
/// state survive a reboot.
#[cfg(any())] // DEPRECATED (ADR-0044): the macOS daemon path is off the tree.
fn remove_daemon_jobs(paths: &AppPaths) -> Result<(), PublicError> {
    let system = neko_platform::zapret_daemon::ZapretSystemPaths::resolve()?;
    let steps = neko_platform::zapret_daemon::uninstall_steps(&system);
    let commands = neko_platform::elevation::zapret_daemon_commands(
        &steps,
        &paths.runtime_dir,
        "remove the zapret daemon",
    )?;
    for command in &commands {
        run_privileged(command)?;
    }
    Ok(())
}

/// A platform with no system daemon has no job to remove.
fn remove_daemon_jobs(_paths: &AppPaths) -> Result<(), PublicError> {
    Ok(())
}

/// Write the service's launchd job definitions without loading them (ADR-0033 decision 5).
///
/// The engine is built here rather than reused from the plane's slot for a reason that matters: the
/// slot belongs to *this* runtime and is usually `Embed` in a TUI, and writing a system plist out of
/// an embedded engine would produce the autostart embed mode exists to prevent. So a fresh engine is
/// built in `Service` placement, used for its render+copy, and dropped — nothing is started, nothing
/// is loaded, and the next daemon-mode enable bootstraps the job when a strategy document exists.
///
/// # Errors
///
/// A missing engine, an unbuildable engine, or whatever the privileged copy reports.
#[cfg(any())] // DEPRECATED (ADR-0044): the macOS daemon path is off the tree.
async fn install_zapret_jobs(
    engines: &ZapretEngineResolver,
    paths: &AppPaths,
) -> Result<(), PublicError> {
    let info = engines.resolve(CompileTarget::host().engine()).await?;
    let engine = HostEngine::new(
        &info,
        &paths.runtime_dir,
        paths.zapret_run_dir(),
        paths.zapret_assets_dir(),
        ZapretPlacement::Service,
    )?;
    engine.install_zapret_jobs()
}

/// A platform with no system daemon has no job definitions to write.
///
/// Not `cfg`-gated at the call site: the command exists everywhere and answers `Ok(())` here, so
/// "Install service" is the same operation on every platform.
///
/// Since ADR-0044 this is the *only* arm: the macOS `zapretd` jobs it used to install are off the
/// tree, so the answer is `Ok(())` on every platform.
async fn install_zapret_jobs(
    _engines: &ZapretEngineResolver,
    _paths: &AppPaths,
) -> Result<(), PublicError> {
    Ok(())
}

/// Run one privileged step to completion, reporting its own stderr on failure.
///
/// DEPRECATED (ADR-0044): only the disabled macOS daemon teardown used it.
#[cfg(any())]
fn run_privileged(command: &neko_platform::elevation::ElevatedCommand) -> Result<(), PublicError> {
    let output = std::process::Command::new(&command.program)
        .args(&command.args)
        .envs(&command.env)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "cannot run the privileged step that removes the zapret daemon",
            )
            .detail(format!("{}: {error}", command.program.display()))
        })?;
    if output.status.success() {
        return Ok(());
    }
    Err(PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "the privileged step that removes the zapret daemon failed",
    )
    .detail(format!(
        "{} {}: {}",
        command.program.display(),
        command.args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

/// Activate one compiled strategy on the raw-tier slot (handbook §9.3 steps 5-6).
///
/// Steps 1-4 belong to the caller: it loaded the spec, resolved the platform tier and decided whether
/// a missing bit is fatal. Step 7 — the database write — is `neko-control`'s, and it must happen only
/// if this returns `Ok`, which is why success is reported through the plane rather than through a
/// return value.
///
/// # Errors
///
/// The §1 п.11 exclusion, an engine that cannot be resolved or built, or whatever the engine reports
/// when it refuses to start. The engine's own state is left readable either way: a replacement that
/// failed but was rolled back leaves a *running* engine, and the caller must not be told otherwise.
async fn zapret_apply(
    engines: &ZapretEngineResolver,
    paths: &AppPaths,
    slot: &mut Option<ZapretEngineSlot<HostEngine>>,
    tun: &Option<RunningSlot>,
    placement: ZapretPlacement,
    strategy_id: ZapretStrategyId,
    config: CompiledZapretConfig,
) -> Result<ZapretEngineHealth, ZapretFailure> {
    // §1 п.11: this activation is the "raw tier" side of the exclusion, so the raw tier is live by
    // definition and only the TUN side is a question.
    if let Some(error) = mutual_exclusion_error(
        tun_and_raw_tier_are_mutually_exclusive(),
        tun.is_some(),
        true,
    ) {
        return Err(ZapretFailure::from(error));
    }

    // The slot is built once and then kept, because the engine's `Child` handle *is* the only way to
    // stop the process again: rebuilding it per apply would orphan a running engine. The binary is
    // therefore resolved once per backend lifetime, which is exactly how `SingBoxInfo`/`XrayInfo`
    // already work — they are resolved at startup and passed to `spawn`.
    //
    // The two directories are not created here. The engine stages the strategy's files into the run
    // directory as part of every start, and that staging step is what creates it; a directory made
    // at this point would be one the engine could be launched into while it still held the previous
    // strategy's files. The assets directory is read-only input and may legitimately not exist yet —
    // the first activation reports that as a missing asset, which is the honest answer.
    if slot.is_none() {
        let kind = config.target().engine();
        let info = match engines.resolve(kind).await {
            Ok(info) => info,
            Err(error) => return Err(ZapretFailure::from(error)),
        };
        let run_dir = paths.zapret_run_dir();
        let assets_dir = paths.zapret_assets_dir();
        match HostEngine::new(&info, &paths.runtime_dir, run_dir, assets_dir, placement) {
            Ok(engine) => *slot = Some(ZapretEngineSlot::new(engine, info.kind)),
            Err(error) => return Err(ZapretFailure::from(error)),
        }
    }

    // `slot` was filled above unless the function already returned, so this cannot be `None`; the
    // `else` arm exists because the alternative — `expect` — would turn an unreachable state into a
    // panic in the actor that owns every runtime plane.
    let Some(engine) = slot.as_mut() else {
        return Err(ZapretFailure::from(PublicError::new(
            ErrorCode::Internal,
            "the zapret engine slot is missing immediately after it was built",
        )));
    };
    // A failed apply does not advance the generation, matching `AppliedRuntime::generation`: the
    // counter identifies applies that took effect, not attempts.
    let generation = engine.generation().saturating_add(1);
    match engine.start(strategy_id, generation, config).await {
        Ok(()) => Ok(engine.health().await),
        Err(error) => {
            // Report what the engine is actually doing rather than the failure. The error already
            // travels in the reply, and the watch channel's job is to say what the engine is up to;
            // composing the `failed` snapshot a user sees is §9.3 step 8, which belongs to
            // `neko-control` — the same layer that owns the step 7 database write.
            let health = engine.health().await;
            Err(ZapretFailure {
                snapshot: engine.snapshot(&health, now_ms()),
                health,
                error,
            })
        }
    }
}

/// A `ZapretApply` that failed, plus the engine state the coordinator should report anyway.
#[derive(Debug)]
struct ZapretFailure {
    error: PublicError,
    snapshot: ZapretEngineSnapshot,
    health: ZapretEngineHealth,
}

impl ZapretFailure {
    /// The report for a failure that happened before an engine could be asked anything.
    ///
    /// Unlike a start failure, there is no engine to consult, so the failure *is* the state.
    fn from(error: PublicError) -> Self {
        let plane = plane_after(
            None,
            ZapretEngineHealth::Failed {
                error: error.clone(),
            },
        );
        Self {
            snapshot: plane.snapshot,
            health: plane.health,
            error,
        }
    }
}

/// Milliseconds since the Unix epoch, saturating rather than wrapping.
fn now_ms() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    i64::try_from(millis).unwrap_or(i64::MAX)
}

#[allow(clippy::too_many_arguments)]
fn apply_failure(
    current: &RuntimeSnapshot,
    desired: DesiredRuntime,
    error: PublicError,
    primary: &Option<RunningSlot>,
    tun: &Option<RunningSlot>,
    aux: &Option<RunningSlot>,
    mega: &[RunningSlot],
    plane: &ZapretPlane,
) -> ApplyFailure {
    let mut snapshot = current.clone();
    // Intent follows the plan the caller asked for even when the apply failed; `applied` keeps
    // describing what is really running (`CD-02`, §5.2's failure rule).
    snapshot.chain.intent = desired.chain.is_some();
    snapshot.desired = Some(desired);
    snapshot.applied.status = if snapshot.applied.connections.is_empty() {
        RuntimeStatus::Failed
    } else {
        RuntimeStatus::Degraded
    };
    snapshot.applied.last_error = Some(error.clone());
    // The third level is a fact about processes, not about the plan that failed: a child that this
    // apply stopped must not stay in the snapshot, and a child that was left alone stays.
    let running = mega
        .iter()
        .filter_map(|slot| mega_key(&slot.plan))
        .collect::<Vec<_>>();
    snapshot
        .chain
        .mega
        .retain(|member| running.contains(&member.port));
    if mega.is_empty() {
        snapshot.applied.slots.mega = RuntimeStatus::Stopped;
    }
    snapshot.observed = observed(
        snapshot.observed.owner,
        primary,
        tun,
        aux,
        mega,
        plane,
        &snapshot.applied.connections,
    );
    ApplyFailure { error, snapshot }
}

#[allow(clippy::too_many_arguments)]
async fn apply(
    paths: &AppPaths,
    sing: &SingBoxInfo,
    xray: Option<&XrayInfo>,
    mieru: Option<&SidecarInfo>,
    primary: &mut Option<RunningSlot>,
    primary_xray: &mut Option<RunningXray>,
    tun: &mut Option<RunningSlot>,
    aux: &mut Option<RunningSlot>,
    mega: &mut Vec<RunningSlot>,
    mega_ins: &mut HashMap<(u16, u16), u16>,
    shuffle_ins: &mut HashMap<u16, u16>,
    chain_epoch: &mut u64,
    current: &RuntimeSnapshot,
    desired: DesiredRuntime,
    mut specs: HashMap<ServerId, ServerSpec>,
    profile: Profile,
    split_rules: Vec<SplitRule>,
    tun_route_exclude_endpoints: Vec<Endpoint>,
    mut sidecar_nodes: Vec<ServerId>,
    name_forwarding_sidecars: Vec<ServerId>,
    socks_port: u16,
    controller_port: u16,
    linux_auto_redirect: bool,
    plane: &ZapretPlane,
    log_tx: &broadcast::Sender<RuntimeLogLine>,
) -> Result<RuntimeSnapshot, ApplyFailure> {
    let requested = desired.clone();
    tracing::info!(
        target: "nekoray_diag",
        generation = desired.generation,
        tun_enabled = desired.tun_enabled,
        connections = desired.connections.len(),
        "apply() entered"
    );
    if current.applied.generation > 0 && desired.generation <= current.applied.generation {
        return Err(apply_failure(
            current,
            requested,
            PublicError::new(
                ErrorCode::Conflict,
                "runtime generation is stale; retry from the latest runtime snapshot",
            ),
            primary,
            tun,
            aux,
            mega,
            plane,
        ));
    }
    let mut desired = match desired.normalize() {
        Ok(value) => value,
        Err(message) => {
            return Err(apply_failure(
                current,
                requested,
                PublicError::new(ErrorCode::InvalidArgument, message),
                primary,
                tun,
                aux,
                mega,
                plane,
            ));
        }
    };
    // §1 п.11, the other direction: this activation is the *TUN* side of the exclusion, so the TUN
    // plane is live by definition and the raw-tier engine is the question. Placed after `normalize`
    // so that a request which does not actually enable TUN (`socks_enabled == false` clears it) is
    // not refused for a conflict it never had.
    // Asked only when TUN is actually being requested, so an ordinary SOCKS apply never opens the
    // daemon's socket. The daemon's own state is the source of truth here, not `plane.health` — see
    // [`raw_tier_is_live`].
    let raw_tier_live = if desired.tun_enabled {
        raw_tier_is_live(plane).await
    } else {
        false
    };
    if let Some(error) = mutual_exclusion_error(
        tun_and_raw_tier_are_mutually_exclusive(),
        desired.tun_enabled,
        raw_tier_live,
    ) {
        return Err(apply_failure(
            current, desired, error, primary, tun, aux, mega, plane,
        ));
    }
    preserve_role_ports(&mut desired, current);
    if let Err(error) = assign_missing_ports(&mut desired, current, mega, socks_port) {
        return Err(apply_failure(
            current, desired, error, primary, tun, aux, mega, plane,
        ));
    }
    // The parent check `normalize` had to defer (`ADR-0237`). It runs before port assignment, so a
    // child whose AUX had no port yet was accepted; now every first-level channel has one, and a
    // child pointing at something that is not an AUX channel is refused instead of compiled into a
    // chain with no hop.
    desired = match desired.clone().normalize() {
        Ok(value) => value,
        Err(message) => {
            return Err(apply_failure(
                current,
                desired,
                PublicError::new(ErrorCode::InvalidArgument, message),
                primary,
                tun,
                aux,
                mega,
                plane,
            ));
        }
    };
    if let Err(error) = validate_requested_ports(&desired, current, mega) {
        return Err(apply_failure(
            current, desired, error, primary, tun, aux, mega, plane,
        ));
    }
    // The internal ports each child enters its parent through (`ADR-0240`). Chosen here, before the
    // configs are built, and remembered between applies.
    let mega_in =
        match assign_mega_in_ports(&desired, current, mega, mega_ins, shuffle_ins, socks_port) {
            Ok(value) => value,
            Err(error) => {
                return Err(apply_failure(
                    current, desired, error, primary, tun, aux, mega, plane,
                ));
            }
        };
    // The private entry each channel can be shuffled into (`ADR-0247`). Chosen only while the router
    // actually emits rules: with the router off the plan must stay byte-for-byte the pre-router one,
    // and a private listener nothing can name would be a port with no sender.
    let shuffle_in = match assign_shuffle_in_ports(
        &desired,
        &profile,
        &split_rules,
        current,
        primary.as_ref(),
        aux.as_ref(),
        mega,
        shuffle_ins,
        socks_port,
        &mega_in,
    ) {
        Ok(value) => value,
        Err(error) => {
            return Err(apply_failure(
                current, desired, error, primary, tun, aux, mega, plane,
            ));
        }
    };

    // Xray is an auxiliary egress backend only. sing-box keeps ownership of user-facing SOCKS,
    // routing, TUN and accounting. Only a canonical server whose semantics explicitly require
    // Xray is bridged through a loopback SOCKS sidecar; ordinary nodes remain on sing-box.
    // The question is asked of the **AUX** members by role, and answered before `desired` is moved
    // into the failure path: a plan with no Primary has no `connections[0]` to skip.
    let aux_needs_xray = desired.aux().any(|connection| {
        specs
            .get(&connection.server_id)
            .is_some_and(|spec| spec.required_backend() == RequiredBackend::Xray)
    });
    if aux_needs_xray {
        // Since `ADR-0210` an Xray-required AUX **is** chainable and is carried by its own sidecar,
        // so this arm can only be reached by a caller that skipped the bridge
        // (`AppService::load_runtime_specs`). Refusing loudly is the right answer: the alternative is
        // a sing-box config that names a transport stock sing-box does not implement, which fails at
        // start with a message about `xhttp` rather than about the missing sidecar.
        return Err(apply_failure(
            current,
            desired,
            PublicError::new(
                ErrorCode::Internal,
                "an Xray-backed AUX reached the plan without its sidecar",
            )
            .detail(
                "the AUX is bridged to a loopback SOCKS listener by `ensure_sidecar_for` before the \
                 plan is compiled; this is a defect in the caller, not a node the product cannot run",
            ),
            primary,
            tun,
            aux,
            mega,
            plane,
        ));
    }

    let primary_id = desired.primary().map(|connection| connection.server_id);
    let xray_source_spec = primary_id
        .and_then(|id| specs.get(&id))
        .filter(|spec| spec.required_backend() == RequiredBackend::Xray)
        .cloned();
    let mut candidate_xray = None;
    if let (Some(server_id), Some(source_spec)) = (primary_id, xray_source_spec.as_ref()) {
        let port = if let Some(running) = primary_xray
            .as_ref()
            .filter(|running| running.matches(source_spec, None))
        {
            running.socks_port()
        } else {
            let Some(info) = xray else {
                return Err(apply_failure(
                    current,
                    desired,
                    PublicError::new(
                        ErrorCode::NotFound,
                        "this server requires Xray, but the Xray executable is unavailable",
                    ),
                    primary,
                    tun,
                    aux,
                    mega,
                    plane,
                ));
            };
            match RunningXray::start(
                info,
                &paths.runtime_dir.join("xray-primary"),
                source_spec,
                CancellationToken::new(),
                None,
            )
            .await
            {
                Ok(running) => {
                    let port = running.socks_port();
                    candidate_xray = Some(running);
                    port
                }
                Err(error) => {
                    return Err(apply_failure(
                        current, desired, error, primary, tun, aux, mega, plane,
                    ));
                }
            }
        };
        specs.insert(server_id, synthetic_socks_spec(source_spec, port));
        // Whoever bridges records it, and this is the second place a bridge is made (the control layer's
        // `load_runtime_specs` is the other). The compiler needs the fact to resolve a client's
        // destination name **through** the tunnel instead of letting the sidecar ask the local resolver
        // (`ADR-0164`); a bridge this list does not name would silently keep the old, poisoned path.
        if !sidecar_nodes.contains(&server_id) {
            sidecar_nodes.push(server_id);
        }
    }

    let mut runtime_process_paths = vec![sing.path.to_string_lossy().into_owned()];
    if let Some(info) = xray {
        runtime_process_paths.push(info.path.to_string_lossy().into_owned());
    }
    // The `mieru` process dials its `mita` server directly; under the TUN that dial must not enter
    // the capture (`ADR-0251` decision 5). Xray is already here; the lx build shares the sing-box
    // binary's role, so only the two distinct engine paths are named.
    if let Some(info) = mieru.as_ref() {
        runtime_process_paths.push(info.path.to_string_lossy().into_owned());
    }
    // Handbook §13.3: the sidecar dials out directly, so it must be in the TUN rule's
    // `process_path` list beside sing-box and this process. Without it, `Primary = WARP` with TUN on
    // would route the tunnel's own packets back into the tunnel. Since `ADR-0203` the sidecar **is**
    // Xray, whose path is pushed above, so there is no second engine to name here (`ADR-0207`).
    if let Ok(current_exe) = std::env::current_exe() {
        runtime_process_paths.push(current_exe.to_string_lossy().into_owned());
    }
    // The chain route is the intent, materialised for the compiler (`CD-01`). `None` is the ordinary
    // mode and renders byte-for-byte what it rendered before chain existed (`R3`).
    let chain_route = desired.chain.as_ref().map(ChainRoute::from_session);
    let plan = match compile_plan(&CompileInput {
        desired: desired.clone(),
        specs,
        profile,
        split_rules,
        primary_preferred_port: socks_port,
        controller_port,
        linux_auto_redirect: linux_auto_redirect
            && sing.capabilities.tun_auto_redirect
            && cfg!(target_os = "linux"),
        runtime_process_paths,
        tun_exclude_interfaces: crate::singbox::bypass::tun_exclude_interfaces(),
        tun_route_exclude_endpoints,
        chain: chain_route,
        sidecar_nodes,
        name_forwarding_sidecars,
        mega_in_ports: mega_in,
        shuffle_in_ports: shuffle_in,
    }) {
        Ok(plan) => plan,
        Err(message) => {
            tracing::warn!(target: "nekoray_diag", %message, "compile_plan refused");
            if let Some(running) = candidate_xray.take() {
                let _ = running.stop().await;
            }
            return Err(apply_failure(
                current,
                desired,
                PublicError::new(ErrorCode::SingBoxIncompatible, message),
                primary,
                tun,
                aux,
                mega,
                plane,
            ));
        }
    };
    tracing::info!(
        target: "nekoray_diag",
        has_primary = plan.primary.is_some(),
        has_tun = plan.tun.is_some(),
        has_aux = plan.aux.is_some(),
        "compile_plan produced a plan"
    );

    // Handbook invariant: every changed candidate passes `sing-box check` before we stop a live
    // slot. RunningSlot::start validates again after writing its final private config; this early
    // pass is intentionally redundant and keeps a rejected generated config from causing downtime.
    for result in [
        prevalidate_changed(
            &sing.path,
            &paths.runtime_dir,
            primary.as_ref(),
            plan.primary.as_ref(),
        )
        .await,
        prevalidate_changed(
            &sing.path,
            &paths.runtime_dir,
            aux.as_ref(),
            plan.aux.as_ref(),
        )
        .await,
        prevalidate_changed(
            &sing.path,
            &paths.runtime_dir,
            tun.as_ref(),
            plan.tun.as_ref(),
        )
        .await,
    ] {
        if let Err(error) = result {
            if let Some(running) = candidate_xray.take() {
                let _ = running.stop().await;
            }
            return Err(apply_failure(
                current, desired, error, primary, tun, aux, mega, plane,
            ));
        }
    }

    // Validate/start dependency order: Primary -> AUX -> TUN. Each supervisor validates candidate
    // config before replacing its old slot. TUN always bridges through Primary.
    //
    // The hash before the Primary apply is what tells a (re)start from a reuse, and only a (re)start
    // advances `chain-in`'s `epoch` (`CD-09`).
    let primary_hash_before = primary.as_ref().map(|slot| slot.hash.clone());
    if let Err(error) = apply_slot(
        primary,
        plan.primary.as_ref(),
        &sing.path,
        &paths.runtime_dir.join("primary"),
        log_tx,
    )
    .await
    {
        if let Some(running) = candidate_xray.take() {
            let _ = running.stop().await;
        }
        return Err(apply_failure(
            current, desired, error, primary, tun, aux, mega, plane,
        ));
    }

    // The chain is applied exactly when a route was compiled **and** the Primary that carries it is
    // running (`CD-02`). `applied` is a fact about the slot, not the intent: an AUX-only plan with
    // intent on has no `chain-in` anywhere and reports `applied = false` (`S-A`).
    let applied_chain = match (
        desired.chain.as_ref(),
        desired.primary(),
        plan.primary.as_ref(),
    ) {
        (Some(session), Some(primary_conn), Some(candidate)) => {
            let restarted =
                primary_hash_before.as_deref() != Some(candidate.semantic_hash.as_str());
            if restarted {
                *chain_epoch = chain_epoch.saturating_add(1);
            }
            // §9's `chain.applied`: one record per apply that produced a live `chain-in`. `epoch` is
            // the field that makes the log answerable rather than merely present — it is what the
            // `WGx` sidecar seam keys on (`CD-09`), so "the sidecar restarted for no reason" and "the
            // chain re-applied" are one question read from two sides, and the epoch is what lets a
            // reader join them. `primary_restarted` is derived from the same hash comparison that
            // decides the epoch, so the two cannot disagree.
            tracing::info!(
                target: neko_domain::CHAIN_LOG_TARGET,
                event = neko_domain::CHAIN_LOG_APPLIED,
                applied = true,
                generation = session.generation,
                epoch = *chain_epoch,
                primary = %primary_conn.server_id,
                primary_restarted = restarted,
                "the chain is applied"
            );
            Some(AppliedChain {
                session_generation: session.generation,
                epoch: *chain_epoch,
                primary: primary_conn.server_id,
            })
        }
        _ => {
            if desired.chain.is_some() {
                // Intent on and nothing applied: the plan is waiting for a Primary (`S-A`, `S-G`). Not
                // an error and not a refusal — it is the state the footer calls *pending* — but it is
                // the first thing a "why is my chain doing nothing" report needs to see, and without
                // it the log would be silent in exactly the case that generates the report. Emitted
                // under the same event with `applied = false`, so one query finds both outcomes.
                tracing::debug!(
                    target: neko_domain::CHAIN_LOG_TARGET,
                    event = neko_domain::CHAIN_LOG_APPLIED,
                    applied = false,
                    has_plan_primary = plan.primary.is_some(),
                    "the chain is not applied"
                );
            }
            None
        }
    };

    // The sing-box Primary is now bound to either the new/reused Xray loopback sidecar or directly
    // to the remote server. Only after that handoff is live do we retire the old sidecar.
    if xray_source_spec.is_some() {
        if let Some(new_xray) = candidate_xray.take() {
            if let Some(old_xray) = primary_xray.take()
                && let Err(error) = old_xray.stop().await
            {
                tracing::warn!(code=?error.code, message=%error.message, "failed to stop replaced Xray sidecar");
            }
            *primary_xray = Some(new_xray);
        }
    } else if let Some(old_xray) = primary_xray.take()
        && let Err(error) = old_xray.stop().await
    {
        tracing::warn!(code=?error.code, message=%error.message, "failed to stop unused Xray sidecar");
    }

    if let Err(error) = apply_slot(
        aux,
        plan.aux.as_ref(),
        &sing.path,
        &paths.runtime_dir.join("aux"),
        log_tx,
    )
    .await
    {
        // The children dial `mega-in` listeners that live in the AUX process. With the AUX down they
        // have nowhere to enter, so they go with it rather than keep a public port open for a chain
        // that cannot work.
        stop_mega(mega).await;
        return Err(apply_failure(
            current, desired, error, primary, tun, aux, mega, plane,
        ));
    }

    // `ADR-0240`: the third level comes after the AUX (its listeners are the hop) and before the TUN
    // (which may exit through a child's public channel). A failure here is reported, not fatal: the
    // two-level chain the user already had keeps working.
    //
    // No applied chain means no `chain-in` for the AUX to hop through, so the children cannot work
    // either (`S-A`): a child is stopped rather than started into a chain that is not there.
    let (mega_outcome, mega_planned) = if applied_chain.is_some() {
        (
            apply_mega(mega, &plan.mega, &sing.path, &paths.runtime_dir, log_tx).await,
            plan.mega.len(),
        )
    } else {
        stop_mega(mega).await;
        (
            MegaOutcome {
                applied: Vec::new(),
                error: None,
            },
            0,
        )
    };
    if let Some(error) = mega_outcome.error.as_ref() {
        tracing::warn!(
            target: neko_domain::CHAIN_LOG_TARGET,
            event = "chain.mega_failed",
            code = ?error.code,
            message = %error.message,
            applied = mega_outcome.applied.len(),
            planned = plan.mega.len(),
            "a third-level chain did not start"
        );
    }

    tracing::info!(
        target: "nekoray_diag",
        desired_tun = desired.tun_enabled,
        has_tun_plan = plan.tun.is_some(),
        "about to apply the TUN slot"
    );
    // A TUN whose exit is a third-level channel must not be started when that channel is not
    // running: its config would be valid and its exit dead — the "green badge, no traffic" state the
    // product refuses to report.
    let tun_target_failed = desired.tun_aux_target().is_some_and(|port| {
        desired.mega().any(|child| child.socks_port == Some(port))
            && !mega_outcome.applied.contains(&port)
    });
    let tun_error = if tun_target_failed {
        let stopped = apply_slot(
            tun,
            None,
            &sing.path,
            &paths.runtime_dir.join("tun"),
            log_tx,
        )
        .await;
        stopped.err().or_else(|| {
            Some(
                PublicError::new(
                    ErrorCode::ExternalProcessFailed,
                    "the third-level chain the TUN was to exit through is not running",
                )
                .detail("the TUN was not started; fix the mega-chain failure and apply again"),
            )
        })
    } else {
        apply_slot(
            tun,
            plan.tun.as_ref(),
            &sing.path,
            &paths.runtime_dir.join("tun"),
            log_tx,
        )
        .await
        .err()
    };
    tracing::info!(
        target: "nekoray_diag",
        tun_up = tun.is_some(),
        error = ?tun_error.as_ref().map(|e| e.message.clone()),
        "the TUN slot apply returned"
    );

    // The container-router bypass is reconciled here, on the fast path, so the rule is in the kernel
    // before the snapshot that reports the TUN as ready goes out. A failure is logged and not
    // returned: the TUN the user asked for is up and working, and the cost of a missing rule is an
    // exit whose traffic takes the tunnel — the behaviour before `ADR-0055` — not a broken tunnel.
    //
    // `Prompt::Allowed`: this is the TUN apply the user asked for, so it is the one place that may ask
    // for the authorization (ADR-0057). Every other caller of `sync_container_bypass` is background.
    if tun_error.is_none()
        && let Err(error) = sync_container_bypass(tun.is_some(), elevation::Prompt::Allowed, &paths)
    {
        tracing::warn!(code=?error.code, message=%error.message, "the container-router bypass is not in force");
    }

    let connections = desired
        .connections
        .iter()
        .enumerate()
        .map(|(idx, conn)| {
            let port = conn
                .socks_port
                .unwrap_or(socks_port.saturating_add(u16::try_from(idx).unwrap_or(0)));
            AppliedConnection {
                server_id: conn.server_id,
                socks_addr: SocketAddr::new(
                    if conn.share_lan {
                        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
                    } else {
                        IpAddr::V4(Ipv4Addr::LOCALHOST)
                    },
                    port,
                ),
                // The role comes from the plan, not from the position: an AUX-only set has no
                // Primary to report, and index 0 must not invent one.
                primary: conn.primary,
                share_lan: conn.share_lan,
            }
        })
        .collect::<Vec<_>>();
    // What the UI reads (`§4.2`): intent and applied as separate facts, no password, no `epoch`.
    // `members` is non-empty only while applied, because only then does an AUX go through the chain.
    // Each member carries its channel port so the `m` window can label a route without reconstructing
    // the plan. `mega` names only the chains that actually started: a child that failed is absent,
    // which is what lets the footer count applied chains rather than intended ones (`ADR-0241`).
    let chain_snapshot = ChainSnapshot {
        intent: desired.chain.is_some(),
        applied: applied_chain.is_some(),
        primary: applied_chain.as_ref().map(|chain| chain.primary),
        members: if applied_chain.is_some() {
            desired
                .aux()
                .filter_map(|conn| {
                    conn.socks_port.map(|port| neko_domain::ChainMember {
                        server: conn.server_id,
                        port,
                    })
                })
                .collect()
        } else {
            Vec::new()
        },
        mega: if applied_chain.is_some() {
            desired
                .mega()
                .filter_map(|child| {
                    let child_port = child.socks_port?;
                    if !mega_outcome.applied.contains(&child_port) {
                        return None;
                    }
                    let parent_port = child.parent_port?;
                    let parent = desired
                        .aux()
                        .find(|parent| parent.socks_port == Some(parent_port))?
                        .server_id;
                    Some(ChainMegaMember {
                        parent,
                        parent_port,
                        server: child.server_id,
                        port: child_port,
                    })
                })
                .collect()
        } else {
            Vec::new()
        },
    };
    let mega_error = mega_outcome.error.clone();
    let applied = AppliedRuntime {
        generation: desired.generation,
        plan_hash: Some(plan_hash(&plan)),
        status: if desired.connections.is_empty() {
            RuntimeStatus::Stopped
        } else if tun_error.is_some() || mega_error.is_some() {
            RuntimeStatus::Degraded
        } else {
            RuntimeStatus::Running
        },
        connections,
        slots: SlotStates {
            primary: if primary.is_some() {
                RuntimeStatus::Running
            } else {
                RuntimeStatus::Stopped
            },
            tun: if tun.is_some() {
                RuntimeStatus::Running
            } else {
                RuntimeStatus::Stopped
            },
            aux: if aux.is_some() {
                RuntimeStatus::Running
            } else {
                RuntimeStatus::Stopped
            },
            mega: mega_status(mega_planned, mega_outcome.applied.len()),
            // A `sing-box` apply never starts or stops the raw-tier engine: the two planes are
            // independent (§11.1) and the only link between them is the §1 п.11 refusal above, which
            // happens *before* any slot is touched. So this carries the plane's current status
            // forward rather than resetting it.
            //
            // That refusal cannot fire for the container placement, and it is not supposed to: an
            // exit's `nfqws` runs inside its own network namespace, is started by the control layer
            // rather than by this coordinator, and never touches `plane.health` — so `raw_tier_is_live`
            // is false for it and a TUN apply is admitted alongside it (ADR-0048). What the refusal
            // still covers is the **deprecated host engine** (`enable_host_engine`), where the two
            // really do contend for the host's packet path.
            zapret: runtime_status_for(engine_status_for_health(&plane.health)),
        },
        last_error: tun_error.clone().or(mega_error),
        chain: applied_chain,
    };
    let observed = observed(
        current.observed.owner,
        primary,
        tun,
        aux,
        mega,
        plane,
        &applied.connections,
    );
    let snapshot = RuntimeSnapshot {
        desired: Some(desired),
        applied,
        observed,
        chain: chain_snapshot,
    };
    match tun_error {
        Some(error) => Err(ApplyFailure { error, snapshot }),
        None => Ok(snapshot),
    }
}

fn runtime_journal(
    instance_id: InstanceId,
    primary: &Option<RunningSlot>,
    tun: &Option<RunningSlot>,
    aux: &Option<RunningSlot>,
    mega: &[RunningSlot],
    zapret: Option<&ZapretEngineSlot<HostEngine>>,
) -> Vec<RuntimeJournalRecord> {
    let mut records: Vec<RuntimeJournalRecord> = [primary.as_ref(), tun.as_ref(), aux.as_ref()]
        .into_iter()
        .flatten()
        .chain(mega.iter())
        .map(|slot| slot.journal_record(instance_id))
        .collect();
    // The raw-tier engine is not a `RunningSlot` — it owns no port and its configuration is an argv
    // rather than a file — so its record is built by its own slot rather than by the loop above.
    records.extend(zapret.and_then(|slot| slot.journal_record(instance_id)));
    records
}

fn observed(
    owner: RuntimeOwner,
    primary: &Option<RunningSlot>,
    tun: &Option<RunningSlot>,
    aux: &Option<RunningSlot>,
    mega: &[RunningSlot],
    plane: &ZapretPlane,
    connections: &[AppliedConnection],
) -> ObservedRuntime {
    let mut slots: Vec<ObservedSlot> = [primary.as_ref(), tun.as_ref(), aux.as_ref()]
        .into_iter()
        .flatten()
        .map(|slot| ObservedSlot {
            slot: slot.slot,
            pid: Some(slot.pid),
            ready: true,
        })
        .collect();
    // Each third-level chain is its own process, so each gets its own observation. They share the
    // `Mega` slot name; a reader that needs to tell them apart reads `ChainSnapshot.mega`, which
    // names each chain by its channels.
    slots.extend(mega.iter().map(|slot| ObservedSlot {
        slot: RuntimeSlot::Mega,
        pid: Some(slot.pid),
        ready: true,
    }));
    // The raw-tier engine has no port to probe, so its readiness comes from the supervisor's own
    // observation rather than from a connection test. `is_ready()` is false for `Degraded`, which is
    // the point: an engine that is alive but not capturing must not make the slot look ready, so
    // `runtime_slot_is_ready` reports the plane as up-but-not-ready — the same shape the TUN plane
    // uses when its process is alive but its listener never appeared.
    if plane.health.is_ready() {
        slots.push(ObservedSlot {
            slot: RuntimeSlot::Zapret,
            pid: plane.snapshot.pid,
            ready: true,
        });
    }
    let ports = connections.iter().map(|c| c.socks_addr).collect();
    ObservedRuntime {
        owner,
        slots,
        ports,
        foreign_process_detected: false,
    }
}

fn preserve_role_ports(desired: &mut DesiredRuntime, current: &RuntimeSnapshot) {
    if desired.connections.is_empty() {
        return;
    }
    let old_primary = current
        .applied
        .connections
        .iter()
        .find(|c| c.primary)
        .map(|c| c.socks_addr.port());
    // The role is read off the flag rather than assumed to be index 0: a set may hold no Primary at
    // all, in which case there is no role port to inherit and every member is an ordinary AUX that
    // keeps its own port by server id.
    for conn in &mut desired.connections {
        if conn.socks_port.is_some() {
            continue;
        }
        conn.socks_port = if conn.primary {
            old_primary
        } else {
            current
                .applied
                .connections
                .iter()
                .find(|old| !old.primary && old.server_id == conn.server_id)
                .map(|old| old.socks_addr.port())
        };
    }
}

/// How many ports above the primary's the AUX search may walk.
///
/// # Why it is bounded, and why by this number
///
/// The runtime's SOCKS listeners and the zapret exits publish from **one pool** (ADR-0047): with the
/// default `socks_port` of 2080 the exits take `2081..=2095`, and an AUX connection takes the same
/// numbers, so `2083` means "AUX channel 3" whether a VPN server or a strategy is behind it.
///
/// That makes the pool a namespace with two writers, and a writer that can leave the namespace is a
/// writer the other one cannot reserve against. The search used to walk **128** ports upward, which
/// meant the runtime could place an AUX on 2096 or 2200 — outside the range the exit allocator knows
/// about — and, worse, that the two writers could be *racing* for the same number without either
/// being able to see the other's plan. The bound is the exit side's own span, taken from it rather
/// than written as a literal so the two cannot drift.
///
/// A full pool is now reported as [`ErrorCode::PortBusy`] instead of being escaped, which is the
/// honest answer: the pool holds fifteen AUX channels because the runtime model holds fifteen AUX
/// connections, and an installation that has filled it has filled it.
const AUX_POOL_SPAN: u16 = crate::zapret::exit::HOST_PORT_SPAN;

/// How far the **primary** search may walk, which is a different question from [`AUX_POOL_SPAN`].
///
/// The primary is not an AUX channel: it has no slot number, nothing publishes over it, and its port
/// is the one the user configured. The walk exists only to step over a port something else holds, so
/// it stays wide.
const PRIMARY_PORT_SPAN: u16 = 128;

/// Every port the current runtime already binds: the applied channels plus every listener of a
/// running third-level slot (`mega-in` included).
///
/// A port in this set is not "busy" for this plan — the process that holds it is ours and about to be
/// replaced by this very apply. Without it a mega port would be refused on the second apply that
/// keeps the same chain, which is the common case.
fn owned_ports(current: &RuntimeSnapshot, mega: &[RunningSlot]) -> HashSet<u16> {
    current
        .applied
        .connections
        .iter()
        .map(|c| c.socks_addr.port())
        .chain(
            mega.iter()
                .flat_map(|slot| slot.plan.expected_listeners.iter())
                .map(SocketAddr::port),
        )
        .collect()
}

fn assign_missing_ports(
    desired: &mut DesiredRuntime,
    current: &RuntimeSnapshot,
    mega: &[RunningSlot],
    preferred: u16,
) -> Result<(), PublicError> {
    if desired.connections.is_empty() {
        return Ok(());
    }
    let owned = owned_ports(current, mega);
    let mut used = desired
        .connections
        .iter()
        .filter_map(|c| c.socks_port)
        .collect::<HashSet<_>>();
    // The Primary, when one is held, takes the configured base unless it already has a port. It is
    // looked up by the role flag, not by index, because an AUX-only set has no member to place here.
    if let Some(primary) = desired.connections.iter_mut().find(|c| c.primary)
        && primary.socks_port.is_none()
    {
        let port = find_available_port(preferred, PRIMARY_PORT_SPAN, &owned, &used)?;
        primary.socks_port = Some(port);
        used.insert(port);
    }
    // AUX channels start one above the Primary's port when there is a Primary, and one above the
    // configured base when there is not: the base is the block's origin either way.
    let aux_base = desired
        .connections
        .iter()
        .find(|c| c.primary)
        .and_then(|c| c.socks_port)
        .unwrap_or(preferred);
    for conn in desired
        .connections
        .iter_mut()
        .filter(|c| !c.primary && c.parent_port.is_none())
    {
        if conn.socks_port.is_some() {
            continue;
        }
        let port = find_available_port(aux_base.saturating_add(1), AUX_POOL_SPAN, &owned, &used)?;
        conn.socks_port = Some(port);
        used.insert(port);
    }
    // Third-level members take their **own** run (`base + 1000`, `ADR-0238`), never an AUX port.
    // The slot is the first one the block has free, so a child that arrived without a number still
    // lands on a channel the UI and `shift+<n>` can name. The base is the configured one, not the
    // Primary's possibly-shifted port: the third-level run belongs to the installation.
    for conn in desired
        .connections
        .iter_mut()
        .filter(|c| c.parent_port.is_some())
    {
        if conn.socks_port.is_some() {
            continue;
        }
        let mut placed = None;
        for slot in 1..=neko_domain::ports::MEGA_SLOTS {
            let Some(port) = neko_domain::ports::mega_port(preferred, slot) else {
                continue;
            };
            if used.contains(&port) {
                continue;
            }
            if owned.contains(&port) || crate::ports::is_free(port) {
                placed = Some(port);
                break;
            }
        }
        let port = placed.ok_or_else(|| {
            PublicError::new(ErrorCode::PortBusy, "no free port in the third-level block")
        })?;
        conn.socks_port = Some(port);
        used.insert(port);
    }
    Ok(())
}

/// The internal `mega-in` ports, chosen and remembered (`ADR-0240`).
///
/// `mega_ins` is the actor's memory of the previous answer; it is pruned to the chains that still
/// exist so a removed child releases its listener. `owned` is every port the current runtime already
/// binds — the AUX's `mega-in` listeners included — because those are reusable: the AUX is about to
/// be replaced with the config that names them.
fn assign_mega_in_ports(
    desired: &DesiredRuntime,
    current: &RuntimeSnapshot,
    mega: &[RunningSlot],
    mega_ins: &mut HashMap<(u16, u16), u16>,
    shuffle_ins: &HashMap<u16, u16>,
    base: u16,
) -> Result<HashMap<u16, u16>, PublicError> {
    let mut wanted = desired
        .mega()
        .filter_map(|child| Some((child.parent_port?, child.socks_port?)))
        .collect::<Vec<_>>();
    wanted.sort_unstable();
    let mut reserved = desired
        .connections
        .iter()
        .filter_map(|conn| conn.socks_port)
        .collect::<Vec<_>>();
    reserved.push(neko_domain::tun_bridge_port(base));
    if let Some(session) = desired.chain.as_ref() {
        reserved.push(session.port);
    }
    // The private shuffle entries of the previous apply are ours and still bound while the new
    // configs are built: never hand one to a `mega-in`, and the reverse is enforced by
    // `assign_shuffle_in_ports` reserving the new `mega-in` set.
    reserved.extend(shuffle_ins.values().copied());
    let owned = owned_ports(current, mega).into_iter().collect::<Vec<_>>();
    let remembered = mega_ins
        .iter()
        .map(|(key, port)| (*key, *port))
        .collect::<Vec<_>>();
    let chosen = choose_mega_in_ports(base, &reserved, &wanted, &remembered, &owned)?;
    // Replacing the memory *is* the prune: a chain that no longer exists releases its port, and the
    // ports this apply still wants were already in `remembered` and came back unchanged.
    *mega_ins = chosen.clone();
    Ok(chosen
        .into_iter()
        .map(|((_, child), mega_in)| (child, mega_in))
        .collect())
}

/// The private loopback entry every channel can be shuffled into (`ADR-0247`).
///
/// Allocated only while the router emits rules, and then for **every** connection: the target list is
/// any active channel, not only a served one. The ports are internal — never shown, never stored in
/// the snapshot — and remembered between applies so an unchanged plan keeps its config hash.
///
/// `shuffle_ins` is the actor's memory; it is replaced with this answer, which is what releases the
/// port of a channel that left the plan.
fn assign_shuffle_in_ports(
    desired: &DesiredRuntime,
    profile: &Profile,
    split_rules: &[SplitRule],
    current: &RuntimeSnapshot,
    primary: Option<&RunningSlot>,
    aux: Option<&RunningSlot>,
    mega: &[RunningSlot],
    shuffle_ins: &mut HashMap<u16, u16>,
    base: u16,
    mega_in: &HashMap<u16, u16>,
) -> Result<HashMap<u16, u16>, PublicError> {
    let emits_rules = !profile.ports.is_empty()
        && split_rules
            .iter()
            .any(|rule| rule.enabled && rule.target_port != 0 && !rule.value.trim().is_empty());
    if !emits_rules {
        shuffle_ins.clear();
        return Ok(HashMap::new());
    }
    let mut wanted = desired
        .connections
        .iter()
        .filter_map(|conn| conn.socks_port)
        .collect::<Vec<_>>();
    wanted.sort_unstable();
    wanted.dedup();
    let mut reserved = wanted.clone();
    reserved.push(neko_domain::tun_bridge_port(base));
    if let Some(session) = desired.chain.as_ref() {
        reserved.push(session.port);
    }
    reserved.extend(mega_in.values().copied());
    // The ports the current runtime already binds are ours to reuse even while a probe calls them
    // busy: the slot they belong to is about to be replaced with the config that names them.
    let owned = primary
        .into_iter()
        .chain(aux)
        .chain(mega.iter())
        .flat_map(|slot| slot.plan.expected_listeners.iter())
        .map(SocketAddr::port)
        .chain(
            current
                .applied
                .connections
                .iter()
                .map(|conn| conn.socks_addr.port()),
        )
        .collect::<Vec<_>>();
    let remembered = shuffle_ins
        .iter()
        .map(|(public, private)| (*public, *private))
        .collect::<Vec<_>>();
    let chosen =
        crate::ports::choose_shuffle_in_ports(base, &reserved, &wanted, &remembered, &owned)?;
    *shuffle_ins = chosen.clone();
    Ok(chosen)
}

fn find_available_port(
    start: u16,
    span: u16,
    owned: &HashSet<u16>,
    used: &HashSet<u16>,
) -> Result<u16, PublicError> {
    for delta in 0..=span {
        if let Some(port) = start.checked_add(delta) {
            if used.contains(&port) {
                continue;
            }
            if owned.contains(&port) || crate::ports::is_free(port) {
                return Ok(port);
            }
        }
    }
    Err(PublicError::new(
        ErrorCode::PortBusy,
        format!("no free SOCKS port in bounded range starting at {start}"),
    ))
}

fn validate_requested_ports(
    desired: &DesiredRuntime,
    current: &RuntimeSnapshot,
    mega: &[RunningSlot],
) -> Result<(), PublicError> {
    let owned = owned_ports(current, mega);
    let mut seen = HashSet::new();
    for conn in &desired.connections {
        if let Some(port) = conn.socks_port {
            if !seen.insert(port) {
                return Err(PublicError::new(
                    ErrorCode::PortBusy,
                    format!("SOCKS port {port} is requested twice"),
                ));
            }
            if !owned.contains(&port) && !crate::ports::is_free(port) {
                return Err(PublicError::new(
                    ErrorCode::PortBusy,
                    format!("port {port} is busy by a foreign process"),
                ));
            }
        }
    }
    Ok(())
}

async fn prevalidate_changed(
    binary: &std::path::Path,
    runtime_root: &std::path::Path,
    running: Option<&RunningSlot>,
    candidate: Option<&crate::plan::SlotPlan>,
) -> Result<(), PublicError> {
    let Some(candidate) = candidate else {
        return Ok(());
    };
    if running.is_some_and(|slot| slot.hash == candidate.semantic_hash) {
        return Ok(());
    }
    let dir = runtime_root.join(format!("preflight-{:?}", candidate.slot).to_ascii_lowercase());
    let result = prevalidate_slot(binary, &dir, candidate).await;
    let _ = std::fs::remove_dir(&dir);
    result
}

async fn apply_slot(
    slot: &mut Option<RunningSlot>,
    plan: Option<&crate::plan::SlotPlan>,
    binary: &std::path::Path,
    dir: &std::path::Path,
    log_tx: &broadcast::Sender<RuntimeLogLine>,
) -> Result<(), PublicError> {
    match (plan, slot.as_ref()) {
        (None, None) => Ok(()),
        (None, Some(_)) => {
            let old = slot.take().expect("slot checked");
            old.stop().await
        }
        (Some(candidate), Some(running)) if running.hash == candidate.semantic_hash => Ok(()),
        (Some(candidate), _) => {
            tracing::info!(
                target: "nekoray_diag",
                slot = ?candidate.slot,
                privileged = candidate.privileged,
                listeners = candidate.expected_listeners.len(),
                "apply_slot: starting a candidate"
            );
            // Candidate was prevalidated before we reach this point. Keep the previous semantic
            // plan so a post-stop bind/readiness failure can roll the slot back instead of turning
            // a transient replacement failure into avoidable downtime.
            let previous_plan = slot.as_ref().map(|running| running.plan.clone());
            if let Some(old) = slot.take() {
                old.stop().await?;
            }
            match RunningSlot::start(binary, dir, candidate, log_tx).await {
                Ok(running) => {
                    *slot = Some(running);
                    Ok(())
                }
                Err(start_error) => {
                    if let Some(previous_plan) = previous_plan {
                        match RunningSlot::start(binary, dir, &previous_plan, log_tx).await {
                            Ok(restored) => {
                                *slot = Some(restored);
                                Err(start_error.detail("new slot failed after preflight; previous validated slot was restored"))
                            }
                            Err(rollback_error) => Err(PublicError::new(
                                ErrorCode::ExternalProcessFailed,
                                "new slot failed and rollback could not restore the previous slot",
                            )
                            .detail(format!(
                                "start: {}; rollback: {}",
                                start_error.message, rollback_error.message
                            ))),
                        }
                    } else {
                        Err(start_error)
                    }
                }
            }
        }
    }
}

/// What the third-level pass achieved: the public ports that are running, and why the rest are not.
struct MegaOutcome {
    /// The child ports whose process is running and matches the plan.
    applied: Vec<u16>,
    /// One error summarising every chain that did not start, if any.
    error: Option<PublicError>,
}

/// The port that identifies a third-level slot: the channel it publishes (`ADR-0239`).
fn mega_key(plan: &SlotPlan) -> Option<u16> {
    plan.expected_listeners.first().map(SocketAddr::port)
}

/// Bring every planned third-level chain to the state the plan describes (`ADR-0240`, `ADR-0241`).
///
/// Deliberately **not** built on [`apply_slot`]: that function treats a failure as the apply's
/// failure and rolls the slot back. Here a failure is local — the chain that failed is absent from
/// the result, every other chain and the whole two-level runtime stay as they are — because a third
/// level is an optional extension of a working chain, not a prerequisite for it.
async fn apply_mega(
    slots: &mut Vec<RunningSlot>,
    plans: &[SlotPlan],
    binary: &std::path::Path,
    runtime_root: &std::path::Path,
    log_tx: &broadcast::Sender<RuntimeLogLine>,
) -> MegaOutcome {
    let wanted = plans.iter().filter_map(mega_key).collect::<Vec<_>>();
    // Stop children the plan no longer names first, so their public ports are free for the ones that
    // follow and a removed chain does not keep listening.
    let mut index = 0;
    while index < slots.len() {
        let key = mega_key(&slots[index].plan);
        if key.is_none_or(|port| !wanted.contains(&port)) {
            let slot = slots.remove(index);
            let label = key;
            if let Err(error) = slot.stop().await {
                tracing::warn!(code=?error.code, message=%error.message, port=?label, "failed to stop a removed third-level chain");
            }
        } else {
            index += 1;
        }
    }

    let mut applied = Vec::new();
    let mut failures = Vec::new();
    for plan in plans {
        let key = mega_key(plan);
        // Reuse an identical running slot. The hash includes the hop target, so a child whose parent
        // changed (or whose `mega-in` moved) is rebuilt rather than left pointing at the old port.
        if let Some(running) = slots
            .iter()
            .find(|slot| mega_key(&slot.plan) == key && slot.hash == plan.semantic_hash)
        {
            if let Some(port) = mega_key(&running.plan) {
                applied.push(port);
            }
            continue;
        }
        let dir = runtime_root.join(format!("mega-{}", key.unwrap_or(0)));
        if let Err(error) = prevalidate_slot(binary, &dir, plan).await {
            let _ = std::fs::remove_dir(&dir);
            if let Some(position) = slots.iter().position(|slot| mega_key(&slot.plan) == key) {
                let slot = slots.remove(position);
                let _ = slot.stop().await;
            }
            failures.push(error);
            continue;
        }
        if let Some(position) = slots.iter().position(|slot| mega_key(&slot.plan) == key) {
            let slot = slots.remove(position);
            if let Err(error) = slot.stop().await {
                failures.push(error);
                continue;
            }
        }
        match RunningSlot::start(binary, &dir, plan, log_tx).await {
            Ok(running) => {
                slots.push(running);
                if let Some(port) = key {
                    applied.push(port);
                }
            }
            Err(error) => failures.push(error),
        }
    }
    let error = match failures.len() {
        0 => None,
        1 => failures.pop(),
        count => Some(
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                format!("{count} third-level chains did not start"),
            )
            .detail(
                failures
                    .iter()
                    .map(|error| error.message.clone())
                    .collect::<Vec<_>>()
                    .join("; "),
            ),
        ),
    };
    MegaOutcome { applied, error }
}

/// Stop every third-level chain, in plan order.
async fn stop_mega(slots: &mut Vec<RunningSlot>) {
    for slot in slots.drain(..) {
        if let Err(error) = slot.stop().await {
            tracing::warn!(code=?error.code, message=%error.message, "failed to stop a third-level chain");
        }
    }
}

/// The aggregate [`SlotStates::mega`]: every planned chain running, some, or none.
fn mega_status(planned: usize, applied: usize) -> RuntimeStatus {
    if planned == 0 {
        RuntimeStatus::Stopped
    } else if applied == planned {
        RuntimeStatus::Running
    } else if applied == 0 {
        RuntimeStatus::Failed
    } else {
        RuntimeStatus::Degraded
    }
}

/// What the last container-router reconcile saw.
///
/// Process-wide rather than threaded through the loop, because the thing being watched is: there is
/// one packet-filter anchor per host, one TUN slot per process, and the question "has anything that
/// could change the answer changed?" is the same question wherever it is asked. Keeping it here is
/// also what lets [`apply`] reconcile on the fast path — before the TUN is published as ready —
/// without [`apply`] growing a parameter it would otherwise not need.
#[derive(Debug)]
struct BypassWatch {
    tun_up: bool,
    /// The container routers as `interface=network` pairs, joined. A string rather than a set because
    /// the only question asked of it is equality.
    routers: String,
}

static BYPASS_WATCH: std::sync::Mutex<BypassWatch> = std::sync::Mutex::new(BypassWatch {
    tun_up: false,
    routers: String::new(),
});

/// Bring the container-router bypass into line with the machine and the TUN plane (`ADR-0055`).
///
/// # Why a reconcile rather than a start/stop pair
///
/// The TUN slot is stopped from four places — a plan that no longer has one, a replacement, a
/// detected process exit, and the shutdown path — and a rule whose removal is wired into only some of
/// them is a rule that outlives the plane it was written for. So the question asked here is the
/// *state*, and every caller may ask it as often as it likes.
///
/// # Why it is cheap to ask often
///
/// Two things can change the answer: whether the TUN is up, and which container routers exist. A TUN
/// started before the container runtime has no bridge to name, so the rule cannot be built yet — and
/// the machine that fixes that is the one where the runtime appears later, which no transition of the
/// TUN's own would notice. Watching both is what makes the retry unnecessary to schedule: the health
/// tick asks, the answer is "nothing changed" until something has, and the moment the bridge appears
/// the rule is written. Without that guard a TUN whose runtime never starts would run `pfctl` twice a
/// second for as long as it was up.
///
/// # The decision comes before the authorization (ADR-0057)
///
/// Building the commands is what spends an authorization, so nothing may be built until the answer is
/// known to be "there is work". Two cases have no work and used to build anyway:
///
/// * **no TUN and no rule of ours in the kernel** — there is nothing to clear. This is the state of
///   every machine that never enabled a TUN, and it is the state this function is asked about from the
///   health tick every second. Building commands there asked for an administrator password to run a
///   `pfctl -F` over an anchor that was already empty.
/// * **a TUN with no container router to keep out of it** — `packet_filter_document()` is `None`, so
///   there is no document to load. The old order built the commands first, authorized, and *then*
///   discovered there was nothing to write.
///
/// Both now return having recorded the watch, which is what stops the next tick from asking again.
///
/// # `prompt`
///
/// The bypass is reconciled from the TUN apply, which the user caused, and from the health tick, which
/// nothing caused. Only the first may raise a password dialog; the tick passes [`Prompt::Never`] and
/// fails with [`ErrorCode::TunAuthorizationRequired`] instead, which the caller logs. That is the
/// difference between "one request" and "a request that appears while nothing is happening".
///
/// # Errors
///
/// Whatever the packet filter reports, and [`ErrorCode::TunAuthorizationRequired`] when a
/// non-interactive caller has no live authorization. The caller logs it and carries on: a rule that
/// could not be installed means a tunnel-captured exit, which is the behaviour this product had before
/// any of this and is strictly better than refusing to run the TUN the user asked for.
fn sync_container_bypass(
    tun_running: bool,
    prompt: neko_platform::elevation::Prompt,
    paths: &AppPaths,
) -> Result<(), PublicError> {
    use crate::singbox::bypass;
    if bypass::mechanism() != bypass::BypassMechanism::PacketFilterRoute {
        return Ok(());
    }
    let routers = neko_platform::net::container_router_networks()
        .iter()
        .map(|router| format!("{}={}", router.interface, router.network()))
        .collect::<Vec<_>>()
        .join(",");
    {
        let watch = BYPASS_WATCH
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if watch.tun_up == tun_running && watch.routers == routers {
            return Ok(());
        }
    }

    // What, if anything, has to happen — decided before a single command is built, because building
    // one is what asks for the authorization.
    let clear = !tun_running && bypass::packet_filter_installed();
    let document = if tun_running {
        bypass::packet_filter_document()
    } else {
        None
    };
    if !clear && document.is_none() {
        // Nothing to do, and that is an answer worth remembering: recording the watch here is what
        // makes this a no-op the next time rather than a question asked once a second.
        record_bypass_watch(tun_running, routers);
        return Ok(());
    }

    let commands =
        neko_platform::elevation::tun_bypass_commands(bypass::ANCHOR, &paths.runtime_dir, prompt)?;
    if let Some(document) = document {
        std::fs::write(&commands.document, &document).map_err(|error| {
            PublicError::new(
                ErrorCode::IoError,
                "cannot write the container-router bypass rules",
            )
            .detail(error.to_string())
        })?;
        // Flush before load. A rule from a previous run names a gateway and a subnet set that were
        // true then, and loading over it would leave whichever lines the new document does not happen
        // to repeat.
        run_step(&commands.flush, "clear the container-router bypass")?;
        run_step(&commands.load, "install the container-router bypass")?;
        bypass::set_packet_filter_installed(true);
    } else {
        // `clear`: the anchor is cleared even if this process does not believe it installed one,
        // because the belief is about *this* run and the anchor outlives it. A rule left behind would
        // keep the machine's container traffic off its own TUN after the TUN is gone, which is
        // invisible until someone notices their containers are not using the tunnel they started.
        run_step(&commands.flush, "clear the container-router bypass")?;
        bypass::set_packet_filter_installed(false);
    }

    // Recorded only after the work succeeded, so a step that failed is asked again by the next caller
    // rather than being remembered as done. `stop_all` relies on this: it reconciles after the TUN is
    // down, and it must still try if the health tick's attempt is the one that failed.
    record_bypass_watch(tun_running, routers);
    Ok(())
}

/// Remember the `(tun_up, routers)` pair this reconcile settled, which is what makes the next ask free.
///
/// It cannot fail — the mutex is poisoned-recovered and the fields are plain assignments — so it does
/// not return a `Result`: a caller that had to unwrap an error that cannot happen would be reading a
/// contract that is not there.
fn record_bypass_watch(tun_running: bool, routers: String) {
    let mut watch = BYPASS_WATCH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    watch.tun_up = tun_running;
    watch.routers = routers;
}

/// Run one privileged step to completion, reporting the step's own stderr when it fails.
///
/// Blocking on purpose: both callers are already on paths that wait for a subprocess (the TUN's own
/// authorization is blocking too), the commands are `pfctl` and a `chown`, and making them async
/// would buy nothing but a spawn per call. The child never inherits this process's terminal — see
/// [`neko_platform::process::run_quiet`], which is the single place that rule lives.
fn run_step(
    command: &neko_platform::elevation::ElevatedCommand,
    what: &str,
) -> Result<(), PublicError> {
    let output =
        neko_platform::process::run_quiet_with_env(&command.program, &command.args, &command.env)?;
    if output.status.success() {
        return Ok(());
    }
    Err(
        PublicError::new(ErrorCode::ExternalProcessFailed, format!("{what} failed"))
            .detail(neko_platform::process::stderr_text(&output)),
    )
}

#[allow(clippy::too_many_arguments)]
async fn detect_runtime_exit(
    owner: RuntimeOwner,
    primary: &mut Option<RunningSlot>,
    primary_xray: &mut Option<RunningXray>,
    tun: &mut Option<RunningSlot>,
    aux: &mut Option<RunningSlot>,
    mega: &mut Vec<RunningSlot>,
    current: &RuntimeSnapshot,
    plane: &ZapretPlane,
) -> Result<Option<RuntimeSnapshot>, PublicError> {
    let xray_exit = if let Some(running) = primary_xray.as_mut() {
        let status = running.poll_exit()?;
        if status.is_some() {
            *primary_xray = None;
        }
        status
    } else {
        None
    };
    if let Some(status) = xray_exit {
        if let Some(running) = tun.take()
            && let Err(error) = running.stop().await
        {
            tracing::warn!(code=?error.code, message=%error.message, "failed to stop TUN after Xray exit");
        }
        stop_mega(mega).await;
        if let Some(running) = aux.take()
            && let Err(error) = running.stop().await
        {
            tracing::warn!(code=?error.code, message=%error.message, "failed to stop AUX after Xray exit");
        }
        if let Some(running) = primary.take()
            && let Err(error) = running.stop().await
        {
            tracing::warn!(code=?error.code, message=%error.message, "failed to stop Primary after Xray exit");
        }
        let mut snapshot = current.clone();
        snapshot.applied.connections.clear();
        snapshot.applied.status = RuntimeStatus::Failed;
        // The three `sing-box` planes go down together, but the raw-tier plane does not: §11.1 gives
        // it no socket and no port, so an Xray sidecar dying says nothing about the packet engine.
        // Stopping it here would silently disable filtering for a failure it had no part in.
        snapshot.applied.slots = SlotStates {
            zapret: runtime_status_for(engine_status_for_health(&plane.health)),
            ..SlotStates::default()
        };
        snapshot.applied.last_error = Some(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("Xray sidecar exited unexpectedly: {status}"),
        ));
        // The chain is a fact about a *live* Primary (`CD-02`, `S-G`): with the runtime down it is no
        // longer applied, though the intent survives. Leaving it set would have the UI claim a chain
        // that no process carries.
        snapshot.applied.chain = None;
        snapshot.chain.applied = false;
        snapshot.chain.primary = None;
        snapshot.chain.members.clear();
        snapshot.chain.mega.clear();
        snapshot.observed = observed(
            owner,
            primary,
            tun,
            aux,
            mega,
            plane,
            &snapshot.applied.connections,
        );
        return Ok(Some(snapshot));
    }

    let primary_exit = poll_exit(primary)?;
    let tun_exit = poll_exit(tun)?;
    let aux_exit = poll_exit(aux)?;
    // Each third-level chain is polled on its own: one failing says nothing about the two-level
    // runtime or about its siblings (`ADR-0241`).
    let mut mega_exits = Vec::new();
    let mut index = 0;
    while index < mega.len() {
        if let Some(status) = mega[index].poll_exit()? {
            let slot = mega.remove(index);
            let port = mega_key(&slot.plan);
            mega_exits.push((port, status));
        } else {
            index += 1;
        }
    }
    if primary_exit.is_none() && tun_exit.is_none() && aux_exit.is_none() && mega_exits.is_empty() {
        return Ok(None);
    }

    let mut snapshot = current.clone();
    if let Some(status) = primary_exit {
        if let Some(xray) = primary_xray.take()
            && let Err(error) = xray.stop().await
        {
            tracing::warn!(code=?error.code, message=%error.message, "failed to stop Xray after Primary exit");
        }
        if let Some(slot) = tun.take()
            && let Err(error) = slot.stop().await
        {
            tracing::warn!(code=?error.code, message=%error.message, "failed to stop TUN after Primary exit");
        }
        if let Some(slot) = aux.take()
            && let Err(error) = slot.stop().await
        {
            tracing::warn!(code=?error.code, message=%error.message, "failed to stop AUX after Primary exit");
        }
        stop_mega(mega).await;
        snapshot.applied.connections.clear();
        snapshot.applied.status = RuntimeStatus::Failed;
        snapshot.applied.slots.primary = RuntimeStatus::Failed;
        snapshot.applied.slots.tun = RuntimeStatus::Stopped;
        snapshot.applied.slots.aux = RuntimeStatus::Stopped;
        snapshot.applied.last_error = Some(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("Primary sing-box exited unexpectedly: {status}"),
        ));
        // `S-G`: a dead Primary takes the chain with it, intent preserved.
        snapshot.applied.chain = None;
        snapshot.chain.applied = false;
        snapshot.chain.primary = None;
        snapshot.chain.members.clear();
        snapshot.chain.mega.clear();
    } else {
        let mut failures = Vec::new();
        let aux_failed = aux_exit.is_some();
        if let Some(status) = tun_exit {
            snapshot.applied.slots.tun = RuntimeStatus::Failed;
            failures.push(format!("TUN sing-box exited unexpectedly: {status}"));
        }
        if let Some(status) = aux_exit {
            snapshot
                .applied
                .connections
                .retain(|connection| connection.primary);
            snapshot.applied.slots.aux = RuntimeStatus::Failed;
            failures.push(format!("AUX sing-box exited unexpectedly: {status}"));
            // The children dial listeners inside the AUX. Without it they cannot work, so they are
            // stopped with it rather than left holding public ports.
            stop_mega(mega).await;
            snapshot.chain.mega.clear();
        }
        let had_mega_exits = !mega_exits.is_empty();
        let dead_ports = mega_exits
            .iter()
            .filter_map(|(port, _)| *port)
            .collect::<Vec<_>>();
        for (port, status) in mega_exits {
            failures.push(match port {
                Some(port) => {
                    format!("third-level chain on {port} exited unexpectedly: {status}")
                }
                None => format!("a third-level chain exited unexpectedly: {status}"),
            });
        }
        // A TUN that exits through the chain that just died is a capture with no listener. It is
        // stopped rather than left green over a dead port.
        if current
            .desired
            .as_ref()
            .and_then(|desired| desired.tun_aux_port)
            .is_some_and(|port| dead_ports.contains(&port))
            && let Some(slot) = tun.take()
        {
            if let Err(error) = slot.stop().await {
                failures.push(format!(
                    "the TUN over the dead chain could not be stopped: {error:?}"
                ));
            } else {
                failures.push("the TUN over the dead third-level chain was stopped".to_owned());
            }
            snapshot.applied.slots.tun = RuntimeStatus::Stopped;
        }
        if aux_failed {
            // They were ordered down by the AUX failure, not by a failure of their own.
            snapshot.applied.slots.mega = RuntimeStatus::Stopped;
        } else if had_mega_exits {
            // Read from what is actually running, not from the plan: a child that died is gone from
            // `chain.mega`, which is what the footer and the map count (`ADR-0241`).
            let running = mega
                .iter()
                .filter_map(|slot| mega_key(&slot.plan))
                .collect::<Vec<_>>();
            snapshot
                .chain
                .mega
                .retain(|member| running.contains(&member.port));
            let planned = snapshot
                .desired
                .as_ref()
                .map_or(0, |desired| desired.mega().count());
            snapshot.applied.slots.mega = mega_status(planned, running.len());
        }
        snapshot.applied.status = if primary.is_some() {
            RuntimeStatus::Degraded
        } else {
            RuntimeStatus::Failed
        };
        snapshot.applied.last_error = Some(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            failures.join("; "),
        ));
    }
    snapshot.observed = observed(
        owner,
        primary,
        tun,
        aux,
        mega,
        plane,
        &snapshot.applied.connections,
    );
    Ok(Some(snapshot))
}

fn poll_exit(slot: &mut Option<RunningSlot>) -> Result<Option<String>, PublicError> {
    let Some(running) = slot.as_mut() else {
        return Ok(None);
    };
    let status = running.poll_exit()?;
    if status.is_some() {
        *slot = None;
    }
    Ok(status)
}

#[allow(clippy::too_many_arguments)]
async fn stop_all(
    owner: RuntimeOwner,
    primary: &mut Option<RunningSlot>,
    primary_xray: &mut Option<RunningXray>,
    tun: &mut Option<RunningSlot>,
    aux: &mut Option<RunningSlot>,
    mega: &mut Vec<RunningSlot>,
    zapret: &mut Option<ZapretEngineSlot<HostEngine>>,
    current: &RuntimeSnapshot,
    paths: &AppPaths,
) -> Result<RuntimeSnapshot, PublicError> {
    // The raw-tier engine is stopped first: it is the only plane that keeps capturing packets after
    // everything else is down, so leaving it for last would keep the packet path diverted for as long
    // as the `sing-box` teardown takes.
    if let Some(slot) = zapret.as_mut() {
        slot.stop().await?;
    }
    if let Some(slot) = tun.take() {
        slot.stop().await?;
    }
    // After the TUN is down and before the process can end: the anchor outlives this process, so a
    // rule left in it would keep the machine's container traffic off a TUN that is no longer there.
    // A failure is not fatal to the shutdown — the rule is harmless without the tunnel, and refusing
    // to stop because a packet filter said no would be the worse outcome.
    //
    // `Prompt::Never`: a shutdown is not a place to ask for a password, and it does not have to — a
    // rule that is there to be cleared was installed by this run, which means the authorization was
    // already spent and the helper or the lease is still good.
    if let Err(error) = sync_container_bypass(false, elevation::Prompt::Never, paths) {
        tracing::warn!(code=?error.code, message=%error.message, "the container-router bypass was not cleared");
    }
    // Before the AUX: a child enters through a listener that lives in the AUX process, so the parent
    // is the one that must outlive its children during teardown.
    stop_mega(mega).await;
    if let Some(slot) = aux.take() {
        slot.stop().await?;
    }
    if let Some(slot) = primary.take() {
        slot.stop().await?;
    }
    if let Some(xray) = primary_xray.take() {
        xray.stop().await?;
    }
    let mut snapshot = current.clone();
    snapshot.desired = None;
    snapshot.applied = AppliedRuntime::default();
    snapshot.chain = ChainSnapshot::default();
    snapshot.observed = ObservedRuntime {
        owner,
        ..Default::default()
    };
    Ok(snapshot)
}

fn plan_hash(plan: &RuntimePlan) -> String {
    [plan.primary.as_ref(), plan.tun.as_ref(), plan.aux.as_ref()]
        .into_iter()
        .flatten()
        .chain(plan.mega.iter())
        .map(|p| p.semantic_hash.as_str())
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The AUX search must not leave the pool the zapret exits publish from (ADR-0047).
    ///
    /// The number is *taken from* the exit side rather than restated, because the failure this guards
    /// is silent: a pool the two writers disagree about is a pool neither can reserve against, and the
    /// symptom is a bind failure inside sing-box on a machine with several connections — the reported
    /// "with more than three groups sing-box cannot start, it writes a lot of open ports".
    #[test]
    fn the_aux_pool_is_the_range_the_exits_publish_from() {
        use crate::zapret::exit::HOST_PORT_SPAN;
        use neko_domain::ports;
        assert_eq!(AUX_POOL_SPAN, HOST_PORT_SPAN);
        // With the default base the AUX search therefore covers exactly the exits' own range:
        // `ports::first_aux_port(base)` .. `ports::last_aux_port(base)`.
        let base = ports::DEFAULT_BASE_PORT;
        assert_eq!(
            ports::last_aux_port(base),
            ports::first_aux_port(base) + AUX_POOL_SPAN
        );
        // The base is not the exit range's origin by any second definition — the first AUX port is
        // one above it, and the block is what both writers share.
        assert_eq!(ports::first_aux_port(base), base + 1);
        // And the primary's own walk is deliberately wider: it is not a channel and has no slot.
        assert!(PRIMARY_PORT_SPAN > AUX_POOL_SPAN);
    }

    /// A full AUX pool is reported, not escaped.
    ///
    /// The search used to walk 128 ports, so a pool with every channel taken produced a listener on
    /// 2200 — a port no slot names and the exits' allocator does not know about. The bound makes the
    /// answer `PortBusy`, which is the honest one: the pool holds as many channels as the runtime model
    /// holds AUX connections, and an installation that has filled it has filled it.
    #[test]
    fn a_full_aux_pool_is_refused_rather_than_escaped() {
        // A base far from any service, so the bind probe cannot be answered by the machine itself.
        let start = 45_000u16;
        let span = AUX_POOL_SPAN;

        // The first free channel inside the pool wins.
        let used: HashSet<u16> = [start, start + 1].into_iter().collect();
        assert_eq!(
            find_available_port(start, span, &HashSet::new(), &used).expect("a free slot"),
            start + 2
        );

        // A port the runtime already *owns* is reusable without a bind probe — that is how a plan
        // re-applied without a generation change keeps the ports it already had.
        let owned: HashSet<u16> = [start].into_iter().collect();
        assert_eq!(
            find_available_port(start, span, &owned, &HashSet::new()).expect("an owned port"),
            start
        );

        // Every channel of the pool taken, none of them ours: the walk stops at the pool's edge and
        // the answer is a refusal rather than a port beyond it.
        let used: HashSet<u16> = (start..=start + span).collect();
        let error = find_available_port(start, span, &HashSet::new(), &used)
            .expect_err("a full pool has no port to hand out");
        assert_eq!(error.code, ErrorCode::PortBusy);
    }

    fn plane(health: ZapretEngineHealth) -> ZapretPlane {
        ZapretPlane {
            snapshot: ZapretEngineSnapshot::default(),
            health,
        }
    }

    /// The exclusion is a *platform policy* slot, but no platform is currently permissive
    /// (§1 п.11 as amended by ADR-0030).
    ///
    /// This test used to assert the opposite for macOS, on the strength of a `--exclude-if` flag.
    /// That flag does not exist in the pinned upstream, and the daemon's real gate ("a tunnel holds
    /// the IPv4 default route") is tripped by our own `auto_route: true` TUN profile — so the
    /// carve-out allowed a combination that upstream refuses and would have degraded silently to the
    /// `proxy` transport. A regression that made this permissive again would reintroduce that, so it
    /// is asserted for every platform rather than only the two that used to forbid it.
    #[test]
    fn the_coexistence_policy_refuses_the_combination_everywhere() {
        assert!(
            tun_and_raw_tier_are_mutually_exclusive(),
            "ADR-0030: every platform refuses TUN + raw tier"
        );
        // The permissive branch still exists in the predicate and must still behave, because a later
        // slice may take it again for a split-tunnel TUN (`--allow-vpn`/`--iface`).
        assert!(mutual_exclusion_error(false, true, true).is_none());
    }

    #[tokio::test]
    async fn a_live_plane_needs_no_daemon_probe_to_satisfy_the_exclusion() {
        // When this process owns the engine there is nothing to ask over a socket: the in-memory
        // plane short-circuits, and the answer must not depend on the daemon being installed. Only
        // the `Stopped` case reaches the daemon, so only the live cases are asserted here (the
        // stopped case would do real I/O on a machine that happens to have the daemon).
        assert!(raw_tier_is_live(&plane(ZapretEngineHealth::Running)).await);
        assert!(
            raw_tier_is_live(&plane(ZapretEngineHealth::Degraded {
                reason: "x".to_owned(),
            }))
            .await,
            "a degraded engine still holds the packet path"
        );
    }

    #[test]
    fn the_exclusion_needs_both_planes_live_and_a_policy_that_forbids_it() {
        // Both live on a host that forbids it: the one case that is a conflict.
        assert!(mutual_exclusion_error(true, true, true).is_some());
        // Either plane alone is fine.
        assert!(mutual_exclusion_error(true, false, true).is_none());
        assert!(mutual_exclusion_error(true, true, false).is_none());
        // Both live on a host that allows it is fine too.
        assert!(mutual_exclusion_error(false, true, true).is_none());
    }

    #[test]
    fn the_exclusion_reports_the_specific_zapret_code() {
        // §1 п.11 names `RuntimeConflict` and §9.6 defines `ZapretMutualExclusionTun` for this exact
        // case. The specific code is used, and the message has to name the way out, because the user
        // has to choose which of the two planes to keep.
        let error = mutual_exclusion_error(true, true, true).expect("a conflict");
        assert_eq!(error.code, ErrorCode::ZapretMutualExclusionTun);
        assert!(error.message.contains("TUN"), "{error:?}");
        assert!(
            error.detail.as_deref().is_some_and(|d| d.contains("TUN")),
            "the detail must say which action resolves it: {error:?}"
        );
    }

    #[test]
    fn a_degraded_engine_still_counts_as_alive_for_the_exclusion() {
        // A degraded engine is alive and still holds its NFQUEUE, so the packet path is occupied even
        // though nothing is being filtered. Treating it as absent would let TUN start on top of it.
        let degraded = ZapretEngineHealth::Degraded {
            reason: "no capture rule".to_owned(),
        };
        assert!(degraded.is_alive());
        assert!(
            !degraded.is_ready(),
            "alive is not the same as doing its job"
        );
        assert!(mutual_exclusion_error(true, true, degraded.is_alive()).is_some());
    }

    #[test]
    fn the_status_mapping_is_total() {
        let cases = [
            (ZapretEngineHealth::Running, ZapretEngineStatus::Running),
            (
                ZapretEngineHealth::Degraded {
                    reason: "x".to_owned(),
                },
                ZapretEngineStatus::Running,
            ),
            (ZapretEngineHealth::Stopped, ZapretEngineStatus::Idle),
            (
                ZapretEngineHealth::Failed {
                    error: PublicError::new(ErrorCode::ExternalProcessFailed, "gone"),
                },
                ZapretEngineStatus::Failed,
            ),
        ];
        for (health, expected) in cases {
            assert_eq!(engine_status_for_health(&health), expected, "{health:?}");
        }
        // Every engine status maps to a runtime status, and `Failed` is never flattened into
        // `Stopped`: a plane that died must not look like one that was never started.
        assert_eq!(
            runtime_status_for(ZapretEngineStatus::Failed),
            RuntimeStatus::Failed
        );
        assert_eq!(
            runtime_status_for(ZapretEngineStatus::Idle),
            RuntimeStatus::Stopped
        );
        // An armed tier is *enabled* but not *steering*, and the slot answers the second question.
        // Reading it as `Running` would light the plane in every reader that asks the slot for a
        // machine where no packet is being touched.
        assert_eq!(
            runtime_status_for(ZapretEngineStatus::Armed),
            RuntimeStatus::Stopped
        );
        assert_eq!(
            runtime_status_for(ZapretEngineStatus::Running),
            RuntimeStatus::Running
        );
    }

    #[test]
    fn only_a_ready_engine_appears_in_the_observed_slots() {
        // The readiness helper every consumer uses requires an observed slot *and* a running applied
        // status, so an engine that is alive but not capturing must not produce one. Otherwise the
        // badge would go green for an engine that is filtering nothing.
        let idle = observed(
            RuntimeOwner::None,
            &None,
            &None,
            &None,
            &[],
            &plane(ZapretEngineHealth::Stopped),
            &[],
        );
        assert!(idle.slots.is_empty(), "nothing running, nothing observed");

        let degraded = observed(
            RuntimeOwner::None,
            &None,
            &None,
            &None,
            &[],
            &plane(ZapretEngineHealth::Degraded {
                reason: "no capture rule".to_owned(),
            }),
            &[],
        );
        assert!(
            degraded.slots.is_empty(),
            "a degraded engine must not be reported ready"
        );

        let mut ready_plane = plane(ZapretEngineHealth::Running);
        ready_plane.snapshot.pid = Some(1234);
        let ready = observed(
            RuntimeOwner::None,
            &None,
            &None,
            &None,
            &[],
            &ready_plane,
            &[],
        );
        assert_eq!(ready.slots.len(), 1);
        assert_eq!(ready.slots[0].slot, RuntimeSlot::Zapret);
        assert_eq!(ready.slots[0].pid, Some(1234));
        assert!(ready.slots[0].ready);
        // §11.1: the plane owns no socket, so it contributes no port to the observed runtime. A
        // regression that invented one would make the runtime look like it had a listening proxy.
        assert!(ready.ports.is_empty());
    }

    #[test]
    fn a_refused_request_does_not_mark_the_plane_as_running() {
        let mut current = RuntimeSnapshot::default();
        let conflict = mutual_exclusion_error(true, true, true).expect("a conflict");
        let refused = ZapretFailure::from(conflict);
        let plane = ZapretPlane {
            snapshot: refused.snapshot,
            health: refused.health,
        };

        refresh_zapret(&mut current, &None, &None, &None, &[], &plane);

        assert_eq!(current.applied.slots.zapret, RuntimeStatus::Failed);
        assert!(
            current.observed.slots.is_empty(),
            "a refused request starts no engine, so nothing can be observed"
        );
        // The reason survives into the snapshot even though no slot exists to carry it.
        assert!(
            plane
                .snapshot
                .last_error
                .as_deref()
                .is_some_and(|m| m.contains("TUN")),
            "{:?}",
            plane.snapshot
        );
    }

    #[test]
    fn a_stopped_engine_leaves_the_zapret_slot_stopped() {
        let mut current = RuntimeSnapshot::default();
        refresh_zapret(
            &mut current,
            &None,
            &None,
            &None,
            &[],
            &plane(ZapretEngineHealth::Stopped),
        );
        assert_eq!(current.applied.slots.zapret, RuntimeStatus::Stopped);
    }

    #[test]
    fn a_sing_box_plane_changing_does_not_reset_the_zapret_slot() {
        // The two are independent (§11.1): a TUN apply must not make the raw-tier plane look stopped.
        let mut current = RuntimeSnapshot::default();
        current.applied.slots.tun = RuntimeStatus::Running;
        refresh_zapret(
            &mut current,
            &None,
            &None,
            &None,
            &[],
            &plane(ZapretEngineHealth::Running),
        );
        assert_eq!(current.applied.slots.zapret, RuntimeStatus::Running);
        assert_eq!(
            current.applied.slots.tun,
            RuntimeStatus::Running,
            "refreshing one plane must not disturb another"
        );
    }

    #[test]
    fn the_timestamp_is_a_plausible_epoch_millisecond() {
        // The snapshot is persisted, so a zero or a negative value would look like a never-updated
        // row. 2020-01-01 in milliseconds is a floor that any real clock clears.
        assert!(now_ms() > 1_577_836_800_000);
    }

    // ── the third level (`ADR-0240`, `ADR-0241`) ────────────────────────────────────────────────

    fn member(port: Option<u16>, primary: bool, parent_port: Option<u16>) -> DesiredRuntime {
        DesiredRuntime {
            generation: 1,
            profile_id: neko_domain::ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![neko_domain::RuntimeConnection {
                group_id: neko_domain::GroupId::new(),
                server_id: ServerId::new(),
                profile_id: neko_domain::ProfileId::new(),
                socks_port: port,
                primary,
                share_lan: false,
                parent_port,
            }],
            chain: Some(neko_domain::ChainSession {
                port: 20_417,
                password: neko_domain::SecretString::new("session-secret"),
                generation: 1,
            }),
        }
    }

    /// A base far from any service, so the bind probe cannot be answered by the machine itself and
    /// the expected numbers are stable while the rest of the suite runs in parallel.
    const TEST_BASE: u16 = 45_000;

    fn three_level_plan() -> DesiredRuntime {
        let mut desired = member(Some(TEST_BASE), true, None);
        let aux = member(None, false, None).connections.remove(0);
        let child = member(None, false, Some(TEST_BASE + 1))
            .connections
            .remove(0);
        desired.connections.push(aux);
        desired.connections.push(child);
        desired
    }

    /// A child arrives without a number, so the coordinator places it on the **third-level** run —
    /// `base + 1000 + 1` — and never on an AUX slot.
    #[test]
    fn a_third_level_member_takes_a_port_from_its_own_run() {
        let mut desired = three_level_plan();
        assign_missing_ports(&mut desired, &RuntimeSnapshot::default(), &[], TEST_BASE)
            .expect("the block has room");
        let child = desired.mega().next().expect("one child");
        let child_port = child.socks_port.expect("the child got a port");
        assert!(
            neko_domain::ports::is_mega_port(TEST_BASE, child_port),
            "{child_port} is not in the third-level run"
        );
        let aux_port = desired.aux().next().and_then(|aux| aux.socks_port);
        assert!(
            aux_port.is_some_and(|port| (TEST_BASE + 1..=TEST_BASE + 15).contains(&port)),
            "the AUX stays in its own block: {aux_port:?}"
        );
        assert_ne!(
            Some(child_port),
            aux_port,
            "the child must not share the AUX channel's port"
        );
    }

    /// `normalize` cannot answer "is this parent an AUX channel" before ports exist, so it defers.
    /// The coordinator re-asks once they do — and a parent that names nothing is refused then.
    #[test]
    fn the_deferred_parent_check_is_answered_after_assignment() {
        let mut desired = three_level_plan();
        assert!(
            desired.clone().normalize().is_ok(),
            "the AUX has no port yet, so the question is deferred"
        );
        assign_missing_ports(&mut desired, &RuntimeSnapshot::default(), &[], TEST_BASE)
            .expect("the block has room");
        // The AUX may have been placed above the base if the probe found it busy; the child follows
        // the port the AUX actually got, which is what control passes in the real gesture.
        let aux_port = desired
            .aux()
            .next()
            .and_then(|aux| aux.socks_port)
            .expect("the AUX got a port");
        let child = desired
            .connections
            .iter_mut()
            .find(|conn| conn.parent_port.is_some())
            .expect("one child");
        child.parent_port = Some(aux_port);
        assert!(desired.clone().normalize().is_ok(), "the parent now exists");

        let child = desired
            .connections
            .iter_mut()
            .find(|conn| conn.parent_port.is_some())
            .expect("one child");
        child.parent_port = Some(2099);
        assert!(
            desired.normalize().is_err(),
            "a parent that is not an AUX channel has no hop to enter through"
        );
    }

    /// The internal ports are stable across applies and a removed child releases its own.
    #[test]
    fn the_third_level_entry_ports_are_remembered_and_pruned() {
        let mut desired = three_level_plan();
        let second = member(None, false, Some(2081)).connections.remove(0);
        desired.connections.push(second);
        assign_missing_ports(&mut desired, &RuntimeSnapshot::default(), &[], TEST_BASE)
            .expect("the block has room");
        let mut memory = HashMap::new();
        let first = assign_mega_in_ports(
            &desired,
            &RuntimeSnapshot::default(),
            &[],
            &mut memory,
            &HashMap::new(),
            TEST_BASE,
        )
        .expect("the window has room");
        assert_eq!(first.len(), 2);
        let again = assign_mega_in_ports(
            &desired,
            &RuntimeSnapshot::default(),
            &[],
            &mut memory,
            &HashMap::new(),
            TEST_BASE,
        )
        .expect("the remembered ports are reused");
        assert_eq!(again, first, "an unchanged plan must not move the AUX");

        let second = neko_domain::ports::mega_port(TEST_BASE, 2).expect("slot two");
        desired
            .connections
            .retain(|conn| conn.socks_port != Some(second));
        let pruned = assign_mega_in_ports(
            &desired,
            &RuntimeSnapshot::default(),
            &[],
            &mut memory,
            &HashMap::new(),
            TEST_BASE,
        )
        .expect("one child remains");
        assert_eq!(pruned.len(), 1);
        assert_eq!(memory.len(), 1, "the removed child's port is forgotten");
    }

    /// Private shuffle entries exist exactly while the router emits rules, cover every channel (the
    /// target list is not limited to the served set), and keep their numbers across applies.
    #[test]
    fn shuffle_entries_follow_the_rules_and_are_remembered() {
        let mut desired = three_level_plan();
        assign_missing_ports(&mut desired, &RuntimeSnapshot::default(), &[], TEST_BASE)
            .expect("the block has room");
        let ports: Vec<u16> = desired
            .connections
            .iter()
            .filter_map(|conn| conn.socks_port)
            .collect();
        let router = neko_domain::Profile {
            id: neko_domain::ProfileId::new(),
            name: "router".into(),
            selected_group_id: None,
            selected_server_id: None,
            ports: ports.clone(),
            active: true,
        };
        let rule = neko_domain::SplitRule {
            id: neko_domain::RuleId::new(),
            profile_id: router.id,
            value: ".ru".into(),
            negate: true,
            enabled: true,
            sort_order: 0,
            target_port: ports[0],
        };
        let mut memory = HashMap::new();
        let first = assign_shuffle_in_ports(
            &desired,
            &router,
            std::slice::from_ref(&rule),
            &RuntimeSnapshot::default(),
            None,
            None,
            &[],
            &mut memory,
            TEST_BASE,
            &HashMap::new(),
        )
        .expect("the window has room");
        assert_eq!(first.len(), ports.len(), "every channel can be a target");
        assert_eq!(
            first
                .values()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            ports.len(),
            "one private entry per channel"
        );
        for (public, private) in &first {
            assert!(
                neko_domain::is_chain_port(TEST_BASE, *private),
                "{public} -> {private}"
            );
        }
        let again = assign_shuffle_in_ports(
            &desired,
            &router,
            std::slice::from_ref(&rule),
            &RuntimeSnapshot::default(),
            None,
            None,
            &[],
            &mut memory,
            TEST_BASE,
            &HashMap::new(),
        )
        .expect("the remembered entries are reused");
        assert_eq!(again, first, "an unchanged plan must not restart a channel");

        let none = assign_shuffle_in_ports(
            &desired,
            &router,
            &[],
            &RuntimeSnapshot::default(),
            None,
            None,
            &[],
            &mut memory,
            TEST_BASE,
            &HashMap::new(),
        )
        .expect("no rules, no entries");
        assert!(none.is_empty());
        assert!(
            memory.is_empty(),
            "the entries are released with their rules"
        );
    }

    /// The aggregate is `Stopped` with nothing planned, `Running` when all are up, `Degraded` when
    /// some are, and `Failed` when every planned chain is down.
    #[test]
    fn the_third_level_slot_state_is_the_aggregate() {
        assert_eq!(mega_status(0, 0), RuntimeStatus::Stopped);
        assert_eq!(mega_status(2, 2), RuntimeStatus::Running);
        assert_eq!(mega_status(2, 1), RuntimeStatus::Degraded);
        assert_eq!(mega_status(2, 0), RuntimeStatus::Failed);
    }

    /// The plan hash covers every chain, so a change to one child is an apply the journal can name.
    #[test]
    fn the_plan_hash_names_every_third_level_chain() {
        let chain = |hash: &str| SlotPlan {
            slot: RuntimeSlot::Mega,
            generation: 1,
            privileged: false,
            config: serde_json::json!({}),
            expected_listeners: Vec::new(),
            semantic_hash: hash.to_owned(),
        };
        let mut plan = RuntimePlan::default();
        plan.mega = vec![chain("a"), chain("b")];
        let hash = plan_hash(&plan);
        assert!(hash.contains('a'));
        assert!(hash.contains('b'));
        plan.mega[1] = chain("c");
        assert_ne!(hash, plan_hash(&plan), "one changed child changes the plan");
    }
}
