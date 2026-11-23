use neko_domain::RuntimeSlot;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlotPlan {
    pub slot: RuntimeSlot,
    pub generation: u64,
    pub privileged: bool,
    pub config: serde_json::Value,
    pub expected_listeners: Vec<SocketAddr>,
    pub semantic_hash: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimePlan {
    pub generation: u64,
    pub primary: Option<SlotPlan>,
    pub tun: Option<SlotPlan>,
    pub aux: Option<SlotPlan>,
    /// One plan per **third-level** chain (`Primary → AUX → AUXM`, `ADR-0240`).
    ///
    /// A `Vec` rather than an `Option` because several chains may run at once, each with its own
    /// public listener, controller and exit node. The order is the plan's member order, so a slot is
    /// identified by the port it listens on — the same identity `parent_port` uses one level up
    /// (`ADR-0239`).
    #[serde(default)]
    pub mega: Vec<SlotPlan>,
}
