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

/// What the DNS guard reads to put the machine back (`dns_journal`, schema 10).
///
/// [`SystemProxyPersistedState`]'s twin, and the three fields it adds are the ones DNS has and the
/// proxy does not:
///
/// * `intent` — **the user wants the resolver on.** Ownership and intent are two different questions
///   and the whole boot sequence depends on them staying apart: a rollback clears `enabled_by_us` (we
///   are no longer the ones holding the OS setting) but must not clear `intent`, because otherwise the
///   subsystem would switch itself off at every reboot and never come back. Only an explicit disable
///   clears it.
/// * `upstreams_json` — the resolvers the container was told to use. They are recorded here rather
///   than re-read from the container's config file because AdGuard Home rewrites that file itself, so
///   the file is a cache and this row is the record.
/// * `last_incident_json` — the last failure, for `nekotui dns doctor`. The guard does not read it; a
///   human does, which is why it is stored as JSON rather than as a sentence.
///
/// `enabled_by_us` is the ownership flag and the reason this type exists at all: without it the guard
/// cannot tell a resolver we changed from one the user configured, and putting the second one back
/// from a snapshot we never took would destroy a setting we never touched.
#[derive(Debug, Clone, Default)]
pub struct DnsPersistedState {
    pub generation: u64,
    /// Whether the user wants the resolver on. Survives a rollback; cleared only by a disable.
    pub intent: bool,
    pub backend: Option<String>,
    pub enabled_by_us: bool,
    pub snapshot_json: Option<String>,
    pub applied_state_json: Option<String>,
    pub upstreams_json: Option<String>,
    pub last_incident_json: Option<String>,
    pub status: String,
}
