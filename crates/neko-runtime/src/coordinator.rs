use crate::{
    plan::RuntimePlan,
    recovery::RuntimeJournalRecord,
    runtime_log::RuntimeLogLine,
    singbox::{CompileInput, SingBoxInfo, compile_plan},
    supervisor::{RunningSlot, prevalidate_slot},
    tester::{ServerTestMode, ServerTestResult, ServerTester},
    xray::{RunningXray, XrayInfo, synthetic_socks_spec},
};
use neko_domain::{
    AppliedConnection, AppliedRuntime, DesiredRuntime, ErrorCode, InstanceId, ObservedRuntime,
    ObservedSlot, Profile, PublicError, RequiredBackend, RuntimeOwner, RuntimeSnapshot,
    RuntimeStatus, ServerId, ServerSpec, SlotStates, SplitRule,
};
use neko_platform::AppPaths;
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, SocketAddr},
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
        reply: oneshot::Sender<Result<RuntimeSnapshot, PublicError>>,
    },
    Stop {
        reply: oneshot::Sender<Result<RuntimeSnapshot, PublicError>>,
    },
}

#[derive(Debug)]
pub struct RuntimeManager;

impl RuntimeManager {
    pub fn spawn(
        paths: AppPaths,
        sing_box: SingBoxInfo,
        xray: Option<XrayInfo>,
        owner: RuntimeOwner,
        instance_id: InstanceId,
        socks_port: u16,
        controller_port: u16,
        linux_auto_redirect: bool,
    ) -> RuntimeHandle {
        let tester = ServerTester::new(sing_box.clone(), xray.clone(), paths.runtime_dir.clone());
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
        let (log_tx, _) = broadcast::channel(RUNTIME_LOG_QUEUE);
        let runtime_log_tx = log_tx.clone();
        tokio::spawn(async move {
            let mut primary: Option<RunningSlot> = None;
            let mut primary_xray: Option<RunningXray> = None;
            let mut tun: Option<RunningSlot> = None;
            let mut aux: Option<RunningSlot> = None;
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
                                reply,
                            } => {
                                let result = apply(
                                    &paths,
                                    &sing_box,
                                    xray.as_ref(),
                                    &mut primary,
                                    &mut primary_xray,
                                    &mut tun,
                                    &mut aux,
                                    &current,
                                    desired,
                                    specs,
                                    profile,
                                    split_rules,
                                    socks_port,
                                    controller_port,
                                    linux_auto_redirect,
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
                                let _ = journal_tx.send(runtime_journal(instance_id, &primary, &tun, &aux));
                                let _ = reply.send(reply_result);
                            }
                            Command::Stop { reply } => {
                                let result =
                                    stop_all(
                                        owner,
                                        &mut primary,
                                        &mut primary_xray,
                                        &mut tun,
                                        &mut aux,
                                        &current,
                                    )
                                    .await;
                                if let Ok(snapshot) = &result {
                                    current = snapshot.clone();
                                }
                                let _ = wtx.send(current.clone());
                                let _ = journal_tx.send(runtime_journal(instance_id, &primary, &tun, &aux));
                                let _ = reply.send(result);
                            }
                        }
                    }
                    _ = health.tick() => {
                        match detect_runtime_exit(
                            owner,
                            &mut primary,
                            &mut primary_xray,
                            &mut tun,
                            &mut aux,
                            &current,
                        ).await {
                            Ok(Some(snapshot)) => {
                                current = snapshot;
                                let _ = wtx.send(current.clone());
                                let _ = journal_tx.send(runtime_journal(instance_id, &primary, &tun, &aux));
                            }
                            Ok(None) => {}
                            Err(error) => {
                                tracing::warn!(code=?error.code, message=%error.message, "runtime health poll failed");
                            }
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
                &current,
            )
            .await;
            let _ = journal_tx.send(Vec::new());
        });
        RuntimeHandle {
            tx,
            rx: wrx,
            journal_rx,
            log_tx,
            tester,
        }
    }
}

impl RuntimeHandle {
    pub fn subscribe(&self) -> watch::Receiver<RuntimeSnapshot> {
        self.rx.clone()
    }
    pub fn snapshot(&self) -> RuntimeSnapshot {
        self.rx.borrow().clone()
    }
    pub fn subscribe_journal(&self) -> watch::Receiver<Vec<RuntimeJournalRecord>> {
        self.journal_rx.clone()
    }
    pub fn journal_snapshot(&self) -> Vec<RuntimeJournalRecord> {
        self.journal_rx.borrow().clone()
    }
    pub fn subscribe_logs(&self) -> broadcast::Receiver<RuntimeLogLine> {
        self.log_tx.subscribe()
    }
    pub async fn test_server(
        &self,
        spec: &ServerSpec,
        mode: ServerTestMode,
        cancellation: CancellationToken,
    ) -> ServerTestResult {
        self.tester.test(spec, mode, cancellation).await
    }
    pub async fn apply(
        &self,
        desired: DesiredRuntime,
        specs: HashMap<ServerId, ServerSpec>,
        profile: Profile,
        split_rules: Vec<SplitRule>,
    ) -> Result<RuntimeSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Command::Apply {
                desired,
                specs,
                profile,
                split_rules,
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

fn apply_failure(
    current: &RuntimeSnapshot,
    desired: DesiredRuntime,
    error: PublicError,
    primary: &Option<RunningSlot>,
    tun: &Option<RunningSlot>,
    aux: &Option<RunningSlot>,
) -> ApplyFailure {
    let mut snapshot = current.clone();
    snapshot.desired = Some(desired);
    snapshot.applied.status = if snapshot.applied.connections.is_empty() {
        RuntimeStatus::Failed
    } else {
        RuntimeStatus::Degraded
    };
    snapshot.applied.last_error = Some(error.clone());
    snapshot.observed = observed(
        snapshot.observed.owner,
        primary,
        tun,
        aux,
        &snapshot.applied.connections,
    );
    ApplyFailure { error, snapshot }
}

#[allow(clippy::too_many_arguments)]
async fn apply(
    paths: &AppPaths,
    sing: &SingBoxInfo,
    xray: Option<&XrayInfo>,
    primary: &mut Option<RunningSlot>,
    primary_xray: &mut Option<RunningXray>,
    tun: &mut Option<RunningSlot>,
    aux: &mut Option<RunningSlot>,
    current: &RuntimeSnapshot,
    desired: DesiredRuntime,
    mut specs: HashMap<ServerId, ServerSpec>,
    profile: Profile,
    split_rules: Vec<SplitRule>,
    socks_port: u16,
    controller_port: u16,
    linux_auto_redirect: bool,
    log_tx: &broadcast::Sender<RuntimeLogLine>,
) -> Result<RuntimeSnapshot, ApplyFailure> {
    let requested = desired.clone();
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
            ));
        }
    };
    preserve_role_ports(&mut desired, current);
    if let Err(error) = assign_missing_ports(&mut desired, current, socks_port) {
        return Err(apply_failure(current, desired, error, primary, tun, aux));
    }
    if let Err(error) = validate_requested_ports(&desired, current) {
        return Err(apply_failure(current, desired, error, primary, tun, aux));
    }

    // Xray is an auxiliary egress backend only. sing-box keeps ownership of user-facing SOCKS,
    // routing, TUN and accounting. Only a canonical server whose semantics explicitly require
    // Xray is bridged through a loopback SOCKS sidecar; ordinary nodes remain on sing-box.
    for connection in desired.connections.iter().skip(1) {
        if specs
            .get(&connection.server_id)
            .is_some_and(|spec| spec.required_backend() == RequiredBackend::Xray)
        {
            return Err(apply_failure(
                current,
                desired,
                PublicError::new(
                    ErrorCode::UnsupportedProtocol,
                    "Xray-backed AUX connections are not enabled yet; use this node as Primary",
                ),
                primary,
                tun,
                aux,
            ));
        }
    }

    let primary_id = desired
        .connections
        .first()
        .map(|connection| connection.server_id);
    let xray_source_spec = primary_id
        .and_then(|id| specs.get(&id))
        .filter(|spec| spec.required_backend() == RequiredBackend::Xray)
        .cloned();
    let mut candidate_xray = None;
    if let (Some(server_id), Some(source_spec)) = (primary_id, xray_source_spec.as_ref()) {
        let port = if let Some(running) = primary_xray
            .as_ref()
            .filter(|running| running.matches(source_spec))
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
                ));
            };
            match RunningXray::start(
                info,
                &paths.runtime_dir.join("xray-primary"),
                source_spec,
                CancellationToken::new(),
            )
            .await
            {
                Ok(running) => {
                    let port = running.socks_port();
                    candidate_xray = Some(running);
                    port
                }
                Err(error) => {
                    return Err(apply_failure(current, desired, error, primary, tun, aux));
                }
            }
        };
        specs.insert(server_id, synthetic_socks_spec(source_spec, port));
    }

    let mut runtime_process_paths = vec![sing.path.to_string_lossy().into_owned()];
    if let Some(info) = xray {
        runtime_process_paths.push(info.path.to_string_lossy().into_owned());
    }
    if let Ok(current_exe) = std::env::current_exe() {
        runtime_process_paths.push(current_exe.to_string_lossy().into_owned());
    }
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
    }) {
        Ok(plan) => plan,
        Err(message) => {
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
            ));
        }
    };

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
            return Err(apply_failure(current, desired, error, primary, tun, aux));
        }
    }

    // Validate/start dependency order: Primary -> AUX -> TUN. Each supervisor validates candidate
    // config before replacing its old slot. TUN always bridges through Primary.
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
        return Err(apply_failure(current, desired, error, primary, tun, aux));
    }

    // The sing-box Primary is now bound to either the new/reused Xray loopback sidecar or directly
    // to the remote server. Only after that handoff is live do we retire the old sidecar.
    if xray_source_spec.is_some() {
        if let Some(new_xray) = candidate_xray.take() {
            if let Some(old_xray) = primary_xray.take() {
                if let Err(error) = old_xray.stop().await {
                    tracing::warn!(code=?error.code, message=%error.message, "failed to stop replaced Xray sidecar");
                }
            }
            *primary_xray = Some(new_xray);
        }
    } else if let Some(old_xray) = primary_xray.take() {
        if let Err(error) = old_xray.stop().await {
            tracing::warn!(code=?error.code, message=%error.message, "failed to stop unused Xray sidecar");
        }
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
        return Err(apply_failure(current, desired, error, primary, tun, aux));
    }
    let tun_error = apply_slot(
        tun,
        plan.tun.as_ref(),
        &sing.path,
        &paths.runtime_dir.join("tun"),
        log_tx,
    )
    .await
    .err();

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
                primary: idx == 0,
                share_lan: conn.share_lan,
            }
        })
        .collect::<Vec<_>>();
    let applied = AppliedRuntime {
        generation: desired.generation,
        plan_hash: Some(plan_hash(&plan)),
        status: if desired.connections.is_empty() {
            RuntimeStatus::Stopped
        } else if tun_error.is_some() {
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
        },
        last_error: tun_error.clone(),
    };
    let observed = observed(
        current.observed.owner,
        primary,
        tun,
        aux,
        &applied.connections,
    );
    let snapshot = RuntimeSnapshot {
        desired: Some(desired),
        applied,
        observed,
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
) -> Vec<RuntimeJournalRecord> {
    [primary.as_ref(), tun.as_ref(), aux.as_ref()]
        .into_iter()
        .flatten()
        .map(|slot| slot.journal_record(instance_id))
        .collect()
}

fn observed(
    owner: RuntimeOwner,
    primary: &Option<RunningSlot>,
    tun: &Option<RunningSlot>,
    aux: &Option<RunningSlot>,
    connections: &[AppliedConnection],
) -> ObservedRuntime {
    let slots = [primary.as_ref(), tun.as_ref(), aux.as_ref()]
        .into_iter()
        .flatten()
        .map(|slot| ObservedSlot {
            slot: slot.slot,
            pid: Some(slot.pid),
            ready: true,
        })
        .collect();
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
    if desired.connections[0].socks_port.is_none() {
        desired.connections[0].socks_port = old_primary;
    }
    for conn in desired.connections.iter_mut().skip(1) {
        if conn.socks_port.is_none() {
            conn.socks_port = current
                .applied
                .connections
                .iter()
                .find(|old| !old.primary && old.server_id == conn.server_id)
                .map(|old| old.socks_addr.port());
        }
    }
}

fn assign_missing_ports(
    desired: &mut DesiredRuntime,
    current: &RuntimeSnapshot,
    preferred: u16,
) -> Result<(), PublicError> {
    if desired.connections.is_empty() {
        return Ok(());
    }
    let owned = current
        .applied
        .connections
        .iter()
        .map(|c| c.socks_addr.port())
        .collect::<HashSet<_>>();
    let mut used = desired
        .connections
        .iter()
        .filter_map(|c| c.socks_port)
        .collect::<HashSet<_>>();
    if desired.connections[0].socks_port.is_none() {
        let port = find_available_port(preferred, &owned, &used)?;
        desired.connections[0].socks_port = Some(port);
        used.insert(port);
    }
    let primary_port = desired.connections[0].socks_port.unwrap_or(preferred);
    for conn in desired.connections.iter_mut().skip(1) {
        if conn.socks_port.is_some() {
            continue;
        }
        let port = find_available_port(primary_port.saturating_add(1), &owned, &used)?;
        conn.socks_port = Some(port);
        used.insert(port);
    }
    Ok(())
}

fn find_available_port(
    start: u16,
    owned: &HashSet<u16>,
    used: &HashSet<u16>,
) -> Result<u16, PublicError> {
    for delta in 0..=127u16 {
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
) -> Result<(), PublicError> {
    let owned = current
        .applied
        .connections
        .iter()
        .map(|c| c.socks_addr.port())
        .collect::<HashSet<_>>();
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

async fn detect_runtime_exit(
    owner: RuntimeOwner,
    primary: &mut Option<RunningSlot>,
    primary_xray: &mut Option<RunningXray>,
    tun: &mut Option<RunningSlot>,
    aux: &mut Option<RunningSlot>,
    current: &RuntimeSnapshot,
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
        if let Some(running) = tun.take() {
            if let Err(error) = running.stop().await {
                tracing::warn!(code=?error.code, message=%error.message, "failed to stop TUN after Xray exit");
            }
        }
        if let Some(running) = aux.take() {
            if let Err(error) = running.stop().await {
                tracing::warn!(code=?error.code, message=%error.message, "failed to stop AUX after Xray exit");
            }
        }
        if let Some(running) = primary.take() {
            if let Err(error) = running.stop().await {
                tracing::warn!(code=?error.code, message=%error.message, "failed to stop Primary after Xray exit");
            }
        }
        let mut snapshot = current.clone();
        snapshot.applied.connections.clear();
        snapshot.applied.status = RuntimeStatus::Failed;
        snapshot.applied.slots = SlotStates::default();
        snapshot.applied.last_error = Some(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("Xray sidecar exited unexpectedly: {status}"),
        ));
        snapshot.observed = observed(owner, primary, tun, aux, &snapshot.applied.connections);
        return Ok(Some(snapshot));
    }

    let primary_exit = poll_exit(primary)?;
    let tun_exit = poll_exit(tun)?;
    let aux_exit = poll_exit(aux)?;
    if primary_exit.is_none() && tun_exit.is_none() && aux_exit.is_none() {
        return Ok(None);
    }

    let mut snapshot = current.clone();
    if let Some(status) = primary_exit {
        if let Some(xray) = primary_xray.take() {
            if let Err(error) = xray.stop().await {
                tracing::warn!(code=?error.code, message=%error.message, "failed to stop Xray after Primary exit");
            }
        }
        if let Some(slot) = tun.take() {
            if let Err(error) = slot.stop().await {
                tracing::warn!(code=?error.code, message=%error.message, "failed to stop TUN after Primary exit");
            }
        }
        if let Some(slot) = aux.take() {
            if let Err(error) = slot.stop().await {
                tracing::warn!(code=?error.code, message=%error.message, "failed to stop AUX after Primary exit");
            }
        }
        snapshot.applied.connections.clear();
        snapshot.applied.status = RuntimeStatus::Failed;
        snapshot.applied.slots.primary = RuntimeStatus::Failed;
        snapshot.applied.slots.tun = RuntimeStatus::Stopped;
        snapshot.applied.slots.aux = RuntimeStatus::Stopped;
        snapshot.applied.last_error = Some(PublicError::new(
            ErrorCode::ExternalProcessFailed,
            format!("Primary sing-box exited unexpectedly: {status}"),
        ));
    } else {
        let mut failures = Vec::new();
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
    snapshot.observed = observed(owner, primary, tun, aux, &snapshot.applied.connections);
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

async fn stop_all(
    owner: RuntimeOwner,
    primary: &mut Option<RunningSlot>,
    primary_xray: &mut Option<RunningXray>,
    tun: &mut Option<RunningSlot>,
    aux: &mut Option<RunningSlot>,
    current: &RuntimeSnapshot,
) -> Result<RuntimeSnapshot, PublicError> {
    if let Some(slot) = tun.take() {
        slot.stop().await?;
    }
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
        .map(|p| p.semantic_hash.as_str())
        .collect::<Vec<_>>()
        .join(":")
}
