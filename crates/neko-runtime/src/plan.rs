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
}
