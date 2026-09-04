use neko_domain::{DesiredRuntime, RuntimeSlot};

#[derive(Debug, Clone)]
pub struct RuntimePersistedState {
    pub generation: u64,
    pub desired: Option<DesiredRuntime>,
    pub last_apply_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeSlotPersistedState {
    pub slot: RuntimeSlot,
    pub generation: u64,
    pub plan_hash: String,
    pub owner_instance_id: String,
    pub pid: Option<u32>,
    pub process_start_id: Option<String>,
    pub config_path: Option<String>,
    pub privileged: bool,
    pub status: String,
}

#[derive(Debug, Clone, Default)]
pub struct SystemProxyPersistedState {
    pub generation: u64,
    pub backend: Option<String>,
    pub enabled_by_us: bool,
    pub snapshot_json: Option<String>,
    pub applied_state_json: Option<String>,
    pub ownership_fingerprint: Option<String>,
    pub status: String,
}
