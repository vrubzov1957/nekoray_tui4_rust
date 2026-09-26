use crate::{GroupId, ProfileId, ServerId};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeOwner {
    None,
    EmbeddedTui,
    Daemon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeStatus {
    Stopped,
    Starting,
    Running,
    Degraded,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConnection {
    pub group_id: GroupId,
    pub server_id: ServerId,
    pub profile_id: ProfileId,
    pub socks_port: Option<u16>,
    pub primary: bool,
    pub share_lan: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesiredRuntime {
    pub generation: u64,
    pub profile_id: ProfileId,
    pub socks_enabled: bool,
    pub tun_enabled: bool,
    pub connections: Vec<RuntimeConnection>,
}

impl DesiredRuntime {
    pub fn normalize(mut self) -> Result<Self, &'static str> {
        if self.tun_enabled {
            self.socks_enabled = true;
        }
        if self.connections.len() > 16 {
            return Err("at most 16 runtime connections are allowed");
        }
        if self.socks_enabled && self.connections.is_empty() {
            return Err("runtime requires at least one connection");
        }
        if !self.socks_enabled {
            self.connections.clear();
            self.tun_enabled = false;
            return Ok(self);
        }
        let primary_pos = self.connections.iter().position(|c| c.primary).unwrap_or(0);
        self.connections.swap(0, primary_pos);
        for (index, conn) in self.connections.iter_mut().enumerate() {
            conn.primary = index == 0;
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppliedConnection {
    pub server_id: ServerId,
    pub socks_addr: SocketAddr,
    pub primary: bool,
    pub share_lan: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SlotStates {
    pub primary: RuntimeStatus,
    pub tun: RuntimeStatus,
    pub aux: RuntimeStatus,
    /// The zapret raw-tier plane (§11.1). It is `Stopped` whenever no strategy is active, which is
    /// the normal state of an installation that never used the zapret track.
    pub zapret: RuntimeStatus,
}

impl Default for RuntimeStatus {
    fn default() -> Self {
        Self::Stopped
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppliedRuntime {
    pub generation: u64,
    pub plan_hash: Option<String>,
    pub status: RuntimeStatus,
    pub connections: Vec<AppliedConnection>,
    pub slots: SlotStates,
    pub last_error: Option<crate::PublicError>,
}

impl Default for AppliedRuntime {
    fn default() -> Self {
        Self {
            generation: 0,
            plan_hash: None,
            status: RuntimeStatus::Stopped,
            connections: Vec::new(),
            slots: SlotStates::default(),
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservedSlot {
    pub slot: RuntimeSlot,
    pub pid: Option<u32>,
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservedRuntime {
    pub owner: RuntimeOwner,
    pub slots: Vec<ObservedSlot>,
    pub ports: Vec<SocketAddr>,
    pub foreign_process_detected: bool,
}

impl Default for ObservedRuntime {
    fn default() -> Self {
        Self {
            owner: RuntimeOwner::None,
            slots: Vec::new(),
            ports: Vec::new(),
            foreign_process_detected: false,
        }
    }
}

/// One independently supervised runtime plane.
///
/// Base Handbook §25 rule 13 fixes three planes (Primary, TUN, AUX). The Zapret Handbook §11.1 adds a
/// fifth: the raw-tier packet engine, which owns no socket and no port because `WinDivert`, `NFQUEUE`
/// and `pf` operate below the layer at which "a proxy port" exists. Its only interaction with the
/// other planes is mutual exclusion against TUN (§1 п.11), and that is deliberately *not* expressed
/// here — this type names the slot, not the conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSlot {
    Primary,
    Tun,
    Aux,
    Zapret,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeSnapshot {
    pub desired: Option<DesiredRuntime>,
    pub applied: AppliedRuntime,
    pub observed: ObservedRuntime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemProxyStatus {
    Disabled,
    Enabled,
    ExternallyModified,
    Unsupported,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemProxySnapshot {
    pub status: SystemProxyStatus,
    pub endpoint: Option<SocketAddr>,
    pub message: Option<String>,
}

impl Default for SystemProxySnapshot {
    fn default() -> Self {
        Self {
            status: SystemProxyStatus::Disabled,
            endpoint: None,
            message: None,
        }
    }
}
