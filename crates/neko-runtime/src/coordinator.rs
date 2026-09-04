use crate::{
    plan::RuntimePlan,
    singbox::{CompileInput, SingBoxInfo, compile_plan},
    supervisor::RunningSlot,
};
use neko_domain::{
    AppliedConnection, AppliedRuntime, DesiredRuntime, ErrorCode, Profile, PublicError,
    RuntimeOwner, RuntimeSnapshot, RuntimeStatus, ServerId, ServerSpec, SlotStates,
};
use neko_platform::AppPaths;
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
};
use tokio::sync::{mpsc, oneshot, watch};

const RUNTIME_QUEUE: usize = 64;
#[derive(Debug, Clone)]
pub struct RuntimeHandle {
    tx: mpsc::Sender<Command>,
    rx: watch::Receiver<RuntimeSnapshot>,
}
#[derive(Debug)]
enum Command {
    Apply {
        desired: DesiredRuntime,
        specs: HashMap<ServerId, ServerSpec>,
        profile: Profile,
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
        owner: RuntimeOwner,
        socks_port: u16,
        controller_port: u16,
        linux_auto_redirect: bool,
    ) -> RuntimeHandle {
        let (tx, mut rx) = mpsc::channel(RUNTIME_QUEUE);
        let initial = RuntimeSnapshot {
            observed: neko_domain::ObservedRuntime {
                owner,
                ..Default::default()
            },
            ..Default::default()
        };
        let (wtx, wrx) = watch::channel(initial.clone());
        tokio::spawn(async move {
            let mut primary: Option<RunningSlot> = None;
            let mut aux: Option<RunningSlot> = None;
            let mut current = initial;
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    Command::Apply {
                        desired,
                        specs,
                        profile,
                        reply,
                    } => {
                        let r = apply(
                            &paths,
                            &sing_box,
                            &mut primary,
                            &mut aux,
                            &mut current,
                            desired,
                            specs,
                            profile,
                            socks_port,
                            controller_port,
                            linux_auto_redirect,
                        )
                        .await;
                        let _ = reply.send(r.clone());
                        if let Ok(snapshot) = r {
                            current = snapshot;
                            let _ = wtx.send(current.clone());
                        }
                    }
                    Command::Stop { reply } => {
                        let r = stop_all(&mut primary, &mut aux, &mut current).await;
                        let _ = reply.send(r.clone());
                        if let Ok(snapshot) = r {
                            current = snapshot;
                            let _ = wtx.send(current.clone());
                        }
                    }
                }
            }
        });
        RuntimeHandle { tx, rx: wrx }
    }
}
impl RuntimeHandle {
    pub fn subscribe(&self) -> watch::Receiver<RuntimeSnapshot> {
        self.rx.clone()
    }
    pub fn snapshot(&self) -> RuntimeSnapshot {
        self.rx.borrow().clone()
    }
    pub async fn apply(
        &self,
        desired: DesiredRuntime,
        specs: HashMap<ServerId, ServerSpec>,
        profile: Profile,
    ) -> Result<RuntimeSnapshot, PublicError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Command::Apply {
                desired,
                specs,
                profile,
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

async fn apply(
    paths: &AppPaths,
    sing: &SingBoxInfo,
    primary: &mut Option<RunningSlot>,
    aux: &mut Option<RunningSlot>,
    current: &mut RuntimeSnapshot,
    desired: DesiredRuntime,
    specs: HashMap<ServerId, ServerSpec>,
    profile: Profile,
    socks_port: u16,
    controller_port: u16,
    linux_auto_redirect: bool,
) -> Result<RuntimeSnapshot, PublicError> {
    let mut desired = desired
        .normalize()
        .map_err(|e| PublicError::new(ErrorCode::InvalidArgument, e))?;
    preserve_role_ports(&mut desired, current);
    assign_missing_ports(&mut desired, current, socks_port)?;
    validate_requested_ports(&desired, current)?;
    let plan = compile_plan(&CompileInput {
        desired: desired.clone(),
        specs,
        profile,
        primary_preferred_port: socks_port,
        controller_port,
        linux_auto_redirect,
    })
    .map_err(|e| PublicError::new(ErrorCode::SingBoxIncompatible, e))?;
    if plan.tun.is_some() {
        return Err(PublicError::new(
            ErrorCode::TunAuthorizationRequired,
            "TUN elevation is intentionally not auto-elevated by the bootstrap runtime",
        ));
    }
    apply_slot(
        primary,
        plan.primary.as_ref(),
        &sing.path,
        &paths.runtime_dir.join("primary"),
    )
    .await?;
    apply_slot(
        aux,
        plan.aux.as_ref(),
        &sing.path,
        &paths.runtime_dir.join("aux"),
    )
    .await?;
    let mut connections = Vec::new();
    for (idx, c) in desired.connections.iter().enumerate() {
        let port = c
            .socks_port
            .unwrap_or(socks_port.saturating_add(u16::try_from(idx).unwrap_or(0)));
        connections.push(AppliedConnection {
            server_id: c.server_id,
            socks_addr: SocketAddr::new(
                if c.share_lan {
                    IpAddr::V4(Ipv4Addr::UNSPECIFIED)
                } else {
                    IpAddr::V4(Ipv4Addr::LOCALHOST)
                },
                port,
            ),
            primary: idx == 0,
            share_lan: c.share_lan,
        });
    }
    let hash = plan_hash(&plan);
    Ok(RuntimeSnapshot {
        desired: Some(desired.clone()),
        applied: AppliedRuntime {
            generation: desired.generation,
            plan_hash: Some(hash),
            status: RuntimeStatus::Running,
            connections,
            slots: SlotStates {
                primary: if primary.is_some() {
                    RuntimeStatus::Running
                } else {
                    RuntimeStatus::Stopped
                },
                tun: RuntimeStatus::Stopped,
                aux: if aux.is_some() {
                    RuntimeStatus::Running
                } else {
                    RuntimeStatus::Stopped
                },
            },
            last_error: None,
        },
        observed: neko_domain::ObservedRuntime {
            owner: current.observed.owner,
            slots: vec![],
            ports: vec![],
            foreign_process_detected: false,
        },
    })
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
    let owned = current
        .applied
        .connections
        .iter()
        .map(|c| c.socks_addr.port())
        .collect::<std::collections::HashSet<_>>();
    let mut used = desired
        .connections
        .iter()
        .filter_map(|c| c.socks_port)
        .collect::<std::collections::HashSet<_>>();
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
    owned: &std::collections::HashSet<u16>,
    used: &std::collections::HashSet<u16>,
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
        .collect::<std::collections::HashSet<_>>();
    for conn in &desired.connections {
        if let Some(port) = conn.socks_port {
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
async fn apply_slot(
    slot: &mut Option<RunningSlot>,
    plan: Option<&crate::plan::SlotPlan>,
    binary: &std::path::Path,
    dir: &std::path::Path,
) -> Result<(), PublicError> {
    match (plan, slot.as_ref()) {
        (None, None) => Ok(()),
        (None, Some(_)) => {
            let old = slot.take().expect("checked");
            old.stop().await
        }
        (Some(p), Some(r)) if r.hash == p.semantic_hash => Ok(()),
        (Some(p), _) => {
            if let Some(old) = slot.take() {
                old.stop().await?;
            }
            *slot = Some(RunningSlot::start(binary, dir, p).await?);
            Ok(())
        }
    }
}
async fn stop_all(
    primary: &mut Option<RunningSlot>,
    aux: &mut Option<RunningSlot>,
    current: &mut RuntimeSnapshot,
) -> Result<RuntimeSnapshot, PublicError> {
    if let Some(v) = aux.take() {
        v.stop().await?;
    }
    if let Some(v) = primary.take() {
        v.stop().await?;
    }
    let mut s = current.clone();
    s.desired = None;
    s.applied = AppliedRuntime::default();
    Ok(s)
}
fn plan_hash(plan: &RuntimePlan) -> String {
    [plan.primary.as_ref(), plan.aux.as_ref(), plan.tun.as_ref()]
        .into_iter()
        .flatten()
        .map(|p| p.semantic_hash.as_str())
        .collect::<Vec<_>>()
        .join(":")
}
