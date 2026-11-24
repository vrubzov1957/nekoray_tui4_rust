use crate::{
    DnsSnapshot, GroupId, GroupSummary, InstanceId, OperationSnapshot, Profile, ProfileId,
    RuntimeSnapshot, ServerId, ServerSpec, ServerSummary, Subscription, SystemProxySnapshot,
};
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_base_port() -> u16 {
    crate::ports::DEFAULT_BASE_PORT
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InfoSnapshot {
    pub api_major: u32,
    pub api_minor: u32,
    pub app_version: String,
    pub instance_id: InstanceId,
    pub capabilities: Vec<String>,
    pub sing_box_version: Option<String>,
    #[serde(default)]
    pub xray_version: Option<String>,
    #[serde(default = "default_base_port")]
    pub base_port: u16,
    pub mode: BackendMode,
    #[serde(default = "default_true")]
    pub effects_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendMode {
    Embedded,
    Daemon,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub info: InfoSnapshot,
    pub current_group_id: Option<GroupId>,
    pub current_group_revision: Option<u64>,
    pub current_group_server_count: u32,
    pub active_profile_id: Option<ProfileId>,
    /// Whether the router is parked: the active row keeps its identity and its stored settings, but
    /// applies no rule to any channel (`ADR-0247`).
    ///
    /// Separate from `active_profile_id` because "off" is a row in the list, not the absence of a
    /// router: the selection memory (`selected_primary_server_id`) still belongs to the active
    /// profile while nothing extra is routed. `#[serde(default)]` keeps an older daemon's payload
    /// readable, where routing was always on.
    #[serde(default)]
    pub routing_off: bool,
    pub selected_primary_server_id: Option<ServerId>,
    pub runtime: RuntimeSnapshot,
    pub system_proxy: SystemProxySnapshot,
    /// The resolver's own state, carried in `status()` rather than fetched separately.
    ///
    /// It rides here for the same reason `system_proxy` does: the header draws both buttons from one
    /// snapshot, and a second round trip would let the two disagree about which moment they describe.
    /// `#[serde(default)]` keeps an older peer's payload readable — a TUI talking to a daemon that
    /// predates the subsystem should see "off", not fail to parse.
    #[serde(default)]
    pub dns: DnsSnapshot,
    /// The Cloudflare colos the configuration calls undesirable (`ADR-0217`).
    ///
    /// Carried in the status snapshot for the same reason `dns` and `system_proxy` are: the table
    /// paints a colo from it on every draw, and a second round trip would let the colour and the
    /// value disagree about which moment they describe. `#[serde(default)]` keeps an older peer's
    /// payload readable — a TUI talking to a daemon that predates the field sees no policy, which is
    /// the empty list.
    #[serde(default)]
    pub warp_unwanted_colos: Vec<String>,
    pub operations: Vec<OperationSnapshot>,
    pub health_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogSnapshot {
    pub group_id: GroupId,
    pub revision: u64,
    pub total: usize,
    pub rows: Vec<ServerSummary>,
    /// What the admitted WARP sessions are, as opposed to what the rows last measured (`ADR-0219`).
    ///
    /// A separate list rather than fields on [`ServerSummary`]: these facts describe a running
    /// process, not a stored row — they cannot be patched with an `update_rev`, must not be written by
    /// a test, and must disappear when the session does. `serde(default)` keeps an older peer's
    /// payload readable as "nothing is connected".
    #[serde(default)]
    pub live: Vec<ServerLive>,
}

/// One admitted WARP session's own facts (`ADR-0219`).
///
/// `via` is the attempt that admitted the sidecar — `wg:<address>:<port>` for `WireGuard`, `h2`/`h3`
/// for MASQUE — and `colo` is the edge that answered the admission trace. Both are in-memory only:
/// the row's persisted `colo` remains "the last measurement on the configured endpoint", and a
/// reader that showed only that value could describe an endpoint the session never dialled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerLive {
    pub server_id: ServerId,
    /// The attempt label of the admitted sidecar (`WarpAttempt::label`).
    pub via: String,
    /// `colo=` from the admission (or latest supervisor) trace, when the body carried one.
    pub colo: Option<String>,
}

impl ServerLive {
    /// The concrete `(host, port)` a `WireGuard` session dialled, parsed out of [`Self::via`].
    ///
    /// `None` for MASQUE (`h2`/`h3`), whose pinned endpoint is already the row's address, and for any
    /// label this build does not recognise. The split is on the **last** colon, so an `IPv6` literal
    /// (`wg:[2606:…]:2408`) keeps its brackets and every colon before the port.
    #[must_use]
    pub fn wireguard_endpoint(&self) -> Option<(&str, u16)> {
        let rest = self.via.strip_prefix("wg:")?;
        let (host, port) = rest.rsplit_once(':')?;
        Some((host, port.parse().ok()?))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerDetails {
    pub summary: ServerSummary,
    pub spec: ServerSpec,
    pub compatibility: crate::RuntimeCompatibility,
    pub canonical_uri: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootstrapSnapshot {
    pub info: InfoSnapshot,
    pub status: StatusSnapshot,
    pub groups: Vec<GroupSummary>,
    pub profiles: Vec<Profile>,
    pub subscriptions: Vec<Subscription>,
    pub catalog: Option<CatalogSnapshot>,
    pub log_tail: Vec<crate::PublicLogEntry>,
    /// The saved snapshot's one-line summary, or `None` when there is none (snapshot handbook
    /// §10.2).
    ///
    /// It rides in the bootstrap for the same reason `system_proxy` rides in `StatusSnapshot`: the
    /// second line's `restore` hint is drawn from it, and a second round trip would let the hint
    /// and the runtime disagree about which moment they describe. `#[serde(default)]` keeps an older
    /// peer's payload readable — a TUI talking to a daemon that predates the feature should see "no
    /// snapshot", not fail to parse.
    #[serde(default)]
    pub layer: Option<LayerSummary>,
}

/// The saved snapshot, as the interface reads it (snapshot handbook §10.2).
///
/// Every `*_hint` is a name recorded **when the layer was taken**, not a live lookup: the layer is
/// never cleaned up when a server is deleted (§8.4), so the hint is the only thing left to name a
/// row that is gone.
// The four flags are independent facts about a saved state — SOCKS, TUN, the system proxy and the
// chain are four different subsystems — and folding them into an enum would make "SOCKS on, TUN off,
// chain on" unrepresentable. The same argument `ServiceSnapshot` makes for its own four.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerSummary {
    pub saved_at_ms: i64,
    pub profile_name_hint: String,
    pub primary_name_hint: Option<String>,
    pub aux_count: u16,
    pub zapret_count: u16,
    pub chain: bool,
    pub socks: bool,
    pub tun: bool,
    pub system_proxy: bool,
    pub saved_running: u16,
    pub saved_planned: u16,
}

/// What a restore would do, before it is confirmed (snapshot handbook §10.2).
///
/// `expected_generation` is read at the moment of the preview and quoted back by the confirm, which
/// is what turns "the state moved under the modal" into a `StaleRevision` rather than a restore of
/// the wrong thing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerPreview {
    pub summary: LayerSummary,
    pub expected_generation: u64,
    pub verdict: crate::layer::RestoreVerdict,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsSnapshot {
    pub catalog_size: usize,
    pub catalog_revision: u64,
    pub catalog_load_ms_last: u64,
    pub catalog_snapshot_bytes_last: u64,
    pub ui_rendered_rows_last: usize,
    pub dropped_or_coalesced_telemetry: u64,
    pub event_seq: u64,
    pub event_replay_size: usize,
    pub db_queue_depth: usize,
    pub runtime_restart_count: u64,
    pub runtime_readiness_failures: u64,
    pub parser_entries_seen: u64,
    pub parser_imported: u64,
    pub parser_invalid: u64,
    pub sing_box_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportWarning {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvalidImportEntry {
    pub index: usize,
    pub reason_code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportPreview {
    pub token: String,
    pub detected_format: crate::ImportFormat,
    pub servers: Vec<crate::ServerDraft>,
    pub warnings: Vec<ImportWarning>,
    pub invalid: Vec<InvalidImportEntry>,
    pub duplicates_in_input: usize,
    pub found: usize,
    #[serde(default)]
    pub source_kind: Option<crate::SourceKind>,
    #[serde(default)]
    pub source_name: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportApplyResult {
    pub found: usize,
    pub imported: usize,
    pub duplicates: usize,
    pub invalid: usize,
    pub revision: u64,
    pub group_id: crate::GroupId,
    pub group_created: bool,
    pub subscription_saved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigImportResult {
    pub groups: usize,
    pub servers: usize,
    pub subscriptions: usize,
    pub profiles: usize,
    pub rules: usize,
    /// `true` when restored process-level settings differ from the currently running backend.
    pub restart_required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceAction {
    Install,
    Uninstall,
    Start,
    Stop,
    EnableAutostart,
    DisableAutostart,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeFlowSummary {
    pub id: String,
    pub slot: crate::RuntimeSlot,
    pub network: Option<String>,
    pub source: Option<String>,
    pub destination: Option<String>,
    pub host: Option<String>,
    pub process: Option<String>,
    #[serde(default)]
    pub inbound: Option<String>,
    #[serde(default)]
    pub rule: Option<String>,
    pub upload: u64,
    pub download: u64,
    pub chains: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
// The four flags are independent facts about a service, not a state machine: a service can be
// `installed` without being `running`, and `autostart` is a separate policy from `running`. Folding
// them into an enum would make "installed but stopped with autostart on" unrepresentable.
#[allow(clippy::struct_excessive_bools)]
pub struct ServiceSnapshot {
    pub supported: bool,
    pub installed: bool,
    pub running: bool,
    pub autostart: bool,
    pub program: Option<String>,
    pub expected_program: Option<String>,
    pub message: Option<String>,
    /// What a start of this installation will bring back (iteration 63).
    ///
    /// Part of the service snapshot rather than of a settings screen, because it is the same
    /// question the other four fields answer: "what happens when I am not looking?". The flash the
    /// install key shows quotes it, which is the only moment a user learns that the tunnels they are
    /// looking at will come back by themselves.
    ///
    /// `serde(default)` for the wire: a daemon from before this field answers without it, and the
    /// honest reading of a missing answer is [`RestoreOnStart::Off`] — nothing is restored.
    #[serde(default)]
    pub restore_on_start: crate::RestoreOnStart,
}
