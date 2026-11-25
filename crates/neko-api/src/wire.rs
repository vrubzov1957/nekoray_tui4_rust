use neko_domain::{
    GroupId, GroupKind, OperationId, ProfileId, ServerId, SourceKind, SplitRule, TestOrder,
    ZapretStrategyId,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetGroup {
    pub group_id: GroupId,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateGroup {
    pub name: String,
    pub kind: GroupKind,
    pub subscription_url: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenameGroup {
    pub name: String,
    pub expected_revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateGroup {
    pub name: String,
    pub kind: GroupKind,
    pub subscription_url: Option<String>,
    pub expected_revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteGroup {
    pub expected_revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReorderGroups {
    pub ordered_ids: Vec<GroupId>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewImport {
    pub text: String,
    pub source_kind: SourceKind,
    pub source_name: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyImport {
    pub group_id: GroupId,
    pub expected_revision: u64,
    pub token: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerAction {
    pub server_id: ServerId,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateServerText {
    pub group_id: GroupId,
    pub expected_revision: u64,
    pub text: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuxAction {
    pub server_id: ServerId,
    pub pinned_port: Option<u16>,
}

/// The payload for [`MEGA_PATH`]: one third-level gesture (`ADR-0242`).
///
/// Three explicit facts rather than a mode and a row: the **row** is the exit node, `parent_port` is
/// the AUX channel the management mode was armed on, and `target_port` is the third-level slot the
/// number names. The daemon answers add / remove / move / replace from them through
/// `DesiredRuntime::mega_key_intent`, so a client cannot choose a different meaning by sending a
/// different shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MegaAction {
    pub server_id: ServerId,
    /// The public SOCKS port of the AUX channel the chain enters through, e.g. `2082`.
    pub parent_port: u16,
    /// The third-level channel the number names, e.g. `3083`.
    pub target_port: u16,
}

/// The payload for [`LAN_SET_PATH`]: which connection, and whether it should be shared (`D-03`).
///
/// The state is explicit rather than a toggle, and that is not a stylistic choice: the TUI knows
/// which way the user asked from the **applied** state it is looking at, while the daemon's `desired`
/// may hold an intent that was never applied after a refused enable. A toggling request would then
/// turn the feature **off** on what the user meant as a retry. Stating the target also makes the
/// route idempotent, so a retried request cannot flip anything back — the same argument
/// [`ChainAction`] makes for the same field.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanSetAction {
    pub server_id: ServerId,
    pub enabled: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileAction {
    pub profile_id: ProfileId,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileDraft {
    pub name: String,
    /// The local SOCKS ports whose traffic the router shuffles; empty is off (`ADR-0247`).
    #[serde(default)]
    pub ports: Vec<u16>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplaceRules {
    pub rules: Vec<SplitRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemProxyAction {
    pub enabled: bool,
}

/// The payload for [`CHAIN_PATH`] (`CD-01`, `CD-16`, handbook §4.2).
///
/// `enabled` is the **intent**, stated rather than toggled. The TUI knows which way a `Shift+C` press
/// should go from the snapshot it is looking at, and a request that *toggled* would invert whatever
/// the daemon last applied — which is a different thing from what the user is looking at whenever the
/// two disagree (`S-A`/`S-D`). Stating it also makes the route idempotent, so a retried request
/// cannot flip the mode back.
///
/// `expected_generation` is the optimistic-concurrency token (`§4.2`, `§8.3`). `None` means "apply
/// this to whatever the plan currently is"; `Some(g)` means "only if the plan is still generation
/// `g`", and the daemon answers [`neko_domain::ErrorCode::StaleRevision`] otherwise. It is optional
/// rather than required because the daemon is a trusted local channel (`CD-19`) and the CLI's own
/// one-shot invocation has no generation to quote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainAction {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_generation: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkGroupAction {
    pub group_id: GroupId,
    pub expected_revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReorderAction {
    pub group_id: GroupId,
    pub expected_revision: u64,
    pub ordered_ids: Vec<ServerId>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkResult {
    pub changed: usize,
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupUris {
    pub text: String,
    pub skipped: usize,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestModeWire {
    Latency,
    Speed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestScopeWire {
    CurrentGroup,
    AllGroups,
    Server,
    ActiveConnections,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartTest {
    pub mode: TestModeWire,
    pub scope: TestScopeWire,
    pub server_id: Option<ServerId>,
    #[serde(default)]
    pub order: TestOrder,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationAction {
    pub operation_id: OperationId,
}

/// Bring one zapret strategy up.
///
/// `selector` is an id or a name, resolved by `ZapretService::resolve` — the same resolution the CLI
/// performs, so a name that is ambiguous over the API is ambiguous over the CLI too and says so the
/// same way. Switching strategies is this one call rather than a stop followed by a start.
///
/// `port` is the exit's published port, and it is `Option` rather than defaulted so that "let nekotui
/// choose" and "put it on 2082" are different requests on the wire rather than the same one with a
/// magic value. Absent means choose, which is what every caller before the TUI's pinned slots sent —
/// hence `serde(default)`, which keeps an older client's payload valid.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretEnable {
    pub selector: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

/// Start a connectivity sweep over the catalog, from `strategy` down.
///
/// `strategy` is an **id** rather than a selector string, unlike [`ZapretEnable`], and the difference
/// is deliberate. `ZapretService::resolve` accepts a name, and a name can be held by more than one
/// strategy — which the catalog itself reports through `duplicated_names` — so a sweep that addressed
/// its starting row by name would fail partway through a catalog the user can legitimately have. The
/// request names a row, and the TUI has the row's id.
///
/// `None` starts at the top of the catalog. The response is an `OperationSnapshot` rather than a
/// result: a sweep restarts the engine once per strategy and is minutes long, so it is started and
/// watched through `Event::OperationProgress` / `Event::OperationFinished`, and cancelled through
/// `cancel_operation` like every other test.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ZapretTestRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy: Option<ZapretStrategyId>,
}

/// The raw-tier routes, named once.
///
/// `server.rs` registers them and `client.rs` requests them, and the failure this prevents is a
/// silent one: a typo on either side yields a `404` that reads like "the daemon does not support
/// this" rather than like a bug. Two reads because the TUI polls them and three writes because it
/// triggers them; folding them into one verb would make the read path carry a payload it never uses.
pub const ZAPRET_CATALOG_PATH: &str = "/v1/zapret/catalog";
pub const ZAPRET_ENGINE_PATH: &str = "/v1/zapret/engine";
pub const ZAPRET_ENABLE_PATH: &str = "/v1/zapret/enable";
/// Enable the raw tier without choosing a strategy.
///
/// A route of its own rather than `enable` with an empty selector, because the two are different
/// acts with different outcomes: `enable` names a strategy and can report what the compiler dropped
/// for it, this one names none and reports the placement it verified. An empty selector would have
/// made "no strategy" spellable in a field documented as a strategy name, which is the kind of
/// overloading a reader has to be told about and a caller will eventually get wrong.
pub const ZAPRET_ARM_PATH: &str = "/v1/zapret/arm";
pub const ZAPRET_DISABLE_PATH: &str = "/v1/zapret/disable";
pub const ZAPRET_TEST_PATH: &str = "/v1/zapret/test";
/// The container exits, and whether this machine could start one.
///
/// A read beside [`ZAPRET_ENGINE_PATH`] rather than folded into it, because the two answer different
/// questions about different things: the engine snapshot is the single raw-tier plane the supervisor
/// owns, and this is a list of per-strategy containers that outlive any one plane. A client that
/// wants "is the raw tier up" must not have to count containers to find out.
pub const ZAPRET_EXIT_PATH: &str = "/v1/zapret/exit";
/// Stop the exits named by the payload.
///
/// A sibling of [`ZAPRET_EXIT_PATH`] rather than a `DELETE` on it, because the three ways to name an
/// exit — all, a port, a strategy — do not fit a path segment, and because the response is the list
/// of containers that actually went rather than the state that remains.
pub const ZAPRET_EXIT_DOWN_PATH: &str = "/v1/zapret/exit/down";
/// Turn an exit's LAN sharing on or off.
///
/// Its own route rather than a field on [`ZAPRET_ENABLE_PATH`] because it is not an activation: the
/// exit has to be running already, and the only thing that changes is which interface its published
/// port is reachable on. The container is re-created on the same port to change a publish mapping, so
/// it is a write, but it is not a *choice of strategy* — folding it into `enable` would make an
/// older client's payload mean two things.
pub const ZAPRET_EXIT_LAN_PATH: &str = "/v1/zapret/exit/lan";

/// Which exits to stop. Carried as a request body rather than a query parameter so the three cases
/// share one shape, exactly as [`neko_control::ZapretExitTarget`] does.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretExitDown {
    pub target: neko_control::ZapretExitTarget,
}

/// The payload for [`ZAPRET_EXIT_LAN_PATH`]: which strategy's exit, and the state it should be in.
///
/// The state is explicit rather than a toggle, because the TUI knows which way a `shift+-` press
/// should go from the exit list it just read: a server that *toggled* would invert whatever the
/// backend remembered, which can differ from what the user is looking at if the list is stale.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretExitLan {
    pub selector: String,
    pub lan: bool,
}

/// The resolver routes, named once — the same discipline as the raw-tier paths above, and for the
/// same silent failure: a typo on one side yields a `404` that reads like "the daemon does not
/// support this" rather than like a bug.
///
/// The state rides in `StatusSnapshot` (see [`neko_domain::StatusSnapshot::dns`]) rather than having
/// a `GET` of its own, because the header draws it beside the proxy and the runtime from **one**
/// snapshot; a separate read would let the three disagree about which moment they describe. What is
/// here is therefore only the two user actions and the diagnostic — the three things that are not
/// already in the status refresh.
pub const DNS_STATUS_PATH: &str = "/v1/dns";
pub const DNS_ENABLE_PATH: &str = "/v1/dns/enable";
pub const DNS_DISABLE_PATH: &str = "/v1/dns/disable";
pub const DNS_DOCTOR_PATH: &str = "/v1/dns/doctor";

/// The chain route (`CD-01`, `CD-16`, handbook §4.2), named once for the same reason the others are.
///
/// **One** route for both directions, unlike the resolver's pair above. The resolver's enable and
/// disable touch different things (a service and the machine's DNS settings), so they are two acts;
/// chain's two directions are one field of one resource, and giving them two routes would mean two
/// payload shapes for one [`ChainAction`]. The path sits under `/v1/runtime` because that is what it
/// changes — the runtime plan — and because there is no `/v1/runtime/chain` read: the chain state
/// rides in `RuntimeSnapshot.chain` (`§4.2`) and is read with everything else in the status refresh.
pub const CHAIN_PATH: &str = "/v1/runtime/chain";

/// The third-level route (`ADR-0242`, the `shift+<n>` gesture while mega management is armed).
///
/// A separate route from [`CHAIN_PATH`] because it names three things the chain flag does not: a row,
/// the AUX channel it enters through, and the third-level port the number points at. A query string
/// would make those optional and re-open the "which row did you mean" question `TUN_AUX_PATH` closes
/// by carrying a body. The chain's own state still rides in `RuntimeSnapshot.chain`; this route
/// changes it and answers with the new snapshot, like every other runtime gesture.
pub const MEGA_PATH: &str = "/v1/runtime/mega";

/// The route that drops the **Primary** role and keeps everything else (handbook §7.3 `OFF` п.1,
/// §7.5 M-8).
///
/// Its own route rather than a `ServerAction`, because it names a **role** rather than a server: the
/// row it acts on is whichever row holds the role at the time, and the caller does not have to know
/// which one that is. That is also why there is no payload — a body would have to name a server, and
/// naming the wrong one is exactly the mistake the role lookup prevents.
pub const DISCONNECT_PATH: &str = "/v1/runtime/disconnect";

/// Close one group: disconnect its nodes and the plan entries that depend on them (`ADR-0252`).
///
/// Its own route rather than a TUI loop over `toggle_aux`: a third-level child names its parent by
/// **port**, and only the plan knows which children depend on a group whose AUX is going away. The
/// body names the group; the daemon resolves the rest.
pub const GROUP_CLOSE_PATH: &str = "/v1/runtime/group/close";

/// The payload for [`GROUP_CLOSE_PATH`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseGroupAction {
    pub group_id: GroupId,
}

/// The absolute LAN-sharing route (`nekotui-lan-share-implementation-handbook-v1.md` `D-17`, `R-09`).
///
/// A **sibling** of `/v1/runtime/lan` rather than a replacement for it, and the reason is the whole
/// shape of an additive API change: the old route toggles, the new one states. A client of the older
/// build keeps its meaning and keeps working; a client of the newer build uses this one and gets the
/// idempotence the Share modal needs. Removing the old route would break the first client for no gain
/// to the second, so `R-09` forbids it.
///
/// The path is a constant rather than a literal at the one `route` call for the same reason every
/// other path here is: a typo on one side of the wire yields a `404` that reads like "this daemon
/// does not support it" rather than like the bug it is.
pub const LAN_SET_PATH: &str = "/v1/runtime/lan/set";

/// The route that puts the TUN on the server's **AUX channel** rather than on the Primary
/// (`ADR-0169`, the `shift+t` gesture).
///
/// A separate route from `/v1/runtime/tun`, not a flag on it, for the reason `LAN_SET_PATH` is
/// separate from `/v1/runtime/lan`: the two gestures mean different things and only one of them
/// carries a subject. `t` is about the plane — "turn the TUN on or off" — and has no server in it;
/// `shift+t` is about a **row**, and a route without a body would have to guess which one. The old
/// route keeps its meaning and its clients (`R-09`).
pub const TUN_AUX_PATH: &str = "/v1/runtime/tun/aux";

/// The payload for [`TUN_AUX_PATH`]: the server whose AUX channel should carry the TUN.
///
/// A `ServerId` and not a port, because the TUI knows which row is under the cursor and does not
/// know the port: the coordinator allocates it, and a client that named one would be describing
/// state it does not own. The service resolves the port from the applied snapshot, which is also
/// what makes the "this server has no AUX channel" refusal a service answer rather than a client
/// guess.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunAuxAction {
    pub server_id: ServerId,
}

/// The route that points the machine's **system proxy** at the server's AUX channel rather than at
/// the Primary (`ADR-0200`, the `shift+o` gesture).
///
/// A separate route from `/v1/system-proxy` for the reason [`TUN_AUX_PATH`] is separate from
/// `/v1/runtime/tun`: `o` is a statement about the machine ("the OS proxy on or off") and carries no
/// subject, while `shift+o` is a statement about a **row**, and a route without a body would have to
/// guess which one. The old route keeps its meaning and its clients (`R-09`).
pub const SYSTEM_PROXY_AUX_PATH: &str = "/v1/runtime/system-proxy/aux";

/// The payload for [`SYSTEM_PROXY_AUX_PATH`]: the server whose AUX channel the OS proxy should dial.
///
/// A `ServerId` and not a port, for the same reason [`TunAuxAction`] carries one: the AUX slot's port
/// is the coordinator's, and a client that named one would be describing state it does not own. The
/// service resolves it from the applied snapshot, which is what makes "this server has no AUX
/// channel" a service refusal rather than a client guess.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemProxyAuxAction {
    pub server_id: ServerId,
}

/// The snapshot layer's routes (snapshot handbook §10.1), named once for the same reason the others
/// are.
///
/// Four routes, and the shape follows the resource rather than the verbs: a read of the summary, a
/// write that captures the current state, a read that plans a restore, and a write that starts one.
/// The preview is a **read** even though it computes a verdict — it changes nothing, and giving it a
/// `POST` would suggest it might. The restore is a `POST` that answers with an operation rather than
/// waiting for the transaction: a restore can take tens of seconds with WARP nodes, so the caller
/// watches `OperationProgress`/`OperationFinished` like every other long operation.
pub const LAYER_PATH: &str = "/v1/layer";
/// `POST /v1/layer/capture` — save the current state, optionally replacing a saved one.
pub const LAYER_CAPTURE_PATH: &str = "/v1/layer/capture";
/// `GET /v1/layer/preview` — what a restore would do. Takes no lock: it is a read.
pub const LAYER_PREVIEW_PATH: &str = "/v1/layer/preview";
/// `POST /v1/layer/restore` — start the restore transaction.
pub const LAYER_RESTORE_PATH: &str = "/v1/layer/restore";

/// The body of [`LAYER_CAPTURE_PATH`]: the confirmation that a saved snapshot may be replaced.
///
/// `#[serde(default)]` so a body of `{}` means "do not replace" — the safe direction, and the one a
/// hand-written request is most likely to mean. The interface sends `replace = true` only after the
/// user has confirmed (snapshot handbook §14).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LayerCaptureAction {
    #[serde(default)]
    pub replace: bool,
}

/// The body of [`LAYER_RESTORE_PATH`]: the generation the caller's confirmation was made against.
///
/// Required rather than optional, unlike [`ChainAction::expected_generation`]: a restore replaces
/// every connection, and an unqualified request would be one that cannot be refused for staleness at
/// all. The preview carries the value, so a caller always has one to send.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LayerRestoreAction {
    pub expected_generation: u64,
}

/// The WARP routes (`ADR-0117`), named once for the same reason the others are.
///
/// Three routes, and between them they are the whole WARP surface of this API: read what the machine
/// can acquire, register a device, and add or import a node. Everything else a WARP node needs —
/// connect, test, delete, reorder — is the ordinary `/v1/servers` and `/v1/runtime` surface, because
/// a WARP node **is** an ordinary server row.
///
/// Secrets never ride these responses: the node's credentials live inside its `spec_json`, and the
/// acquire replies carry only public identifiers (rule §22.11).
///
/// Each constant carries its own `cfg` (`ADR-0084`) rather than the group living in a gated module: a
/// route name is part of this crate's published wire surface, and a default build that still exported
/// `/v1/warp/up` would be a build that still advertises a route no server registers.
#[cfg(feature = "warp")]
pub const WARP_STATUS_PATH: &str = "/v1/warp";
#[cfg(feature = "warp")]
pub const WARP_SETUP_PATH: &str = "/v1/warp/setup";

/// `POST /v1/warp/acquire` — add or import one node (`ADR-0117`).
///
/// One route with a tagged body rather than two paths: the two ways a node comes into existence
/// differ in a field, not in the resource they address.
#[cfg(feature = "warp")]
pub const WARP_ACQUIRE_PATH: &str = "/v1/warp/acquire";
/// `POST /v1/warp/forget` — drop the labelled group, its nodes and the previous model's files.
#[cfg(feature = "warp")]
pub const WARP_FORGET_PATH: &str = "/v1/warp/forget";

/// The acquire panel's two catalogues and the operations over them (`ADR-0217`).
///
/// Flat paths rather than a nested resource tree because the panel drives them in one sequence and
/// the device id is a body/query value, not a hierarchy the client navigates.
#[cfg(feature = "warp")]
pub const WARP_DEVICES_PATH: &str = "/v1/warp/devices";
#[cfg(feature = "warp")]
pub const WARP_DEVICE_DELETE_PATH: &str = "/v1/warp/devices/delete";
#[cfg(feature = "warp")]
pub const WARP_ENDPOINTS_PATH: &str = "/v1/warp/endpoints";
#[cfg(feature = "warp")]
pub const WARP_SCAN_PATH: &str = "/v1/warp/scan";
#[cfg(feature = "warp")]
pub const WARP_SCAN_CANCEL_PATH: &str = "/v1/warp/scan/cancel";
#[cfg(feature = "warp")]
pub const WARP_ACCEPT_ENDPOINT_PATH: &str = "/v1/warp/accept";

/// `POST /v1/warp/devices` — create or import a device without writing a node (`ADR-0217`).
///
/// Internally tagged with struct variants, the same shape `WarpProfileAddRequest` uses and for the
/// same serde reason.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WarpDeviceAddRequest {
    Generate {
        transport: neko_domain::WarpTunnelKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        via: Option<String>,
        accept_tos: bool,
    },
    Import {
        path: String,
    },
}

/// `POST /v1/warp/devices/delete`.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpDeviceIdRequest {
    pub device_id: String,
}

/// `GET /v1/warp/endpoints?device_id=…`.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpEndpointsQuery {
    pub device_id: String,
}

/// `POST /v1/warp/scan` — measure one batch of candidates (`ADR-0217`).
#[cfg(feature = "warp")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpScanRequest {
    pub device_id: String,
    /// Candidates in this batch. Clamped by the runtime to its own ceiling.
    #[serde(default)]
    pub batch: Option<usize>,
    /// The shuffle seed. The client keeps it so "next" resumes the same order.
    pub seed: u64,
    /// How many batches this seed has already measured; `0` is the first.
    #[serde(default)]
    pub round: usize,
    /// Erase the device's stored measurements before measuring (`r`, not `n`).
    #[serde(default)]
    pub clear: bool,
}

/// `POST /v1/warp/accept` — write a node from a device and one measured endpoint.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpAcceptRequest {
    pub device_id: String,
    pub endpoint: neko_domain::WarpEndpointSummary,
}

/// `POST /v1/warp/profiles` — the two ways a node comes into existence (`ADR-0117`).
///
/// An **internally tagged** enum with **struct** variants, which is the only shape this codebase's
/// serde rule permits for a tagged enum: a newtype over a primitive would serialize but not
/// deserialize, and the failure would never appear in an in-process test. `Generate` carries the
/// transport and an optional egress; `Import` carries a path. `accept_tos` is on the **generate** arm
/// only, for the reason `WarpSetupRequest` requires it: registering a device accepts Cloudflare's
/// terms, and a default of `true` would be this code accepting on the user's behalf. Importing a
/// `.conf` registers nothing and has no terms to accept — the CLI's `warp import` has no
/// `--accept-tos` for the same reason, and a wire field that is required but ignored would be a lie
/// about what the request means.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WarpProfileAddRequest {
    Generate {
        transport: neko_domain::WarpTunnelKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        via: Option<String>,
        accept_tos: bool,
    },
    Import {
        path: String,
    },
}

/// `POST /v1/warp/setup`. `accept_tos` is required and explicit: without it the service refuses
/// **before any request leaves the machine** (handbook §11.4, `WarpTosRequired`).
#[cfg(feature = "warp")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarpSetupRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    pub accept_tos: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The paths are distinct and share the prefix the router groups them under. A duplicate would
    /// silently route two different operations to one handler.
    #[test]
    fn the_zapret_routes_are_distinct_and_namespaced() {
        let paths = [
            ZAPRET_CATALOG_PATH,
            ZAPRET_ENGINE_PATH,
            ZAPRET_ENABLE_PATH,
            ZAPRET_ARM_PATH,
            ZAPRET_DISABLE_PATH,
            ZAPRET_TEST_PATH,
            ZAPRET_EXIT_PATH,
            ZAPRET_EXIT_DOWN_PATH,
        ];
        for path in paths {
            assert!(path.starts_with("/v1/zapret/"), "{path}");
        }
        let mut sorted = paths.to_vec();
        sorted.sort_unstable();
        let before = sorted.len();
        sorted.dedup();
        assert_eq!(sorted.len(), before, "a path is registered twice");
    }

    /// The WARP routes are distinct and namespaced under `/v1/warp`.
    ///
    /// Gated with the constants it pins (`ADR-0084`); trimmed to the surviving routes by
    /// `ADR-0117` (iteration 39).
    #[cfg(feature = "warp")]
    #[test]
    fn the_warp_routes_are_distinct_and_namespaced() {
        let paths = [
            WARP_STATUS_PATH,
            WARP_SETUP_PATH,
            WARP_ACQUIRE_PATH,
            WARP_FORGET_PATH,
        ];
        for path in paths {
            assert!(path.starts_with("/v1/warp"), "{path}");
        }
        let mut sorted = paths.to_vec();
        sorted.sort_unstable();
        let before = sorted.len();
        sorted.dedup();
        assert_eq!(before, sorted.len(), "the routes are distinct: {sorted:?}");
    }

    /// The add request round-trips through serde, and the two arms are told apart by `kind`.
    /// The round trip is the assertion that matters: an internally tagged enum over a *newtype* of a
    /// primitive serializes happily and then fails to deserialize, and no in-process test that only
    /// builds the value would ever see it. Both arms are exercised, and so is the absent `via`, which
    /// is the field a hand-written JSON body is most likely to leave out.
    #[cfg(feature = "warp")]
    #[test]
    fn the_profile_add_request_round_trips() {
        let generate = WarpProfileAddRequest::Generate {
            transport: neko_domain::WarpTunnelKind::WireGuard,
            via: None,
            accept_tos: true,
        };
        let json = serde_json::to_string(&generate).expect("serialize");
        assert!(json.contains("\"kind\":\"generate\""), "{json}");
        assert!(json.contains("\"wireguard\""), "{json}");
        let back: WarpProfileAddRequest = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, generate);

        // A body without `via` at all, which is what a client that never read the schema sends.
        let minimal: WarpProfileAddRequest = serde_json::from_str(
            r#"{"kind":"generate","transport":"wireguard","accept_tos":true}"#,
        )
        .expect("deserialize without via");
        assert_eq!(minimal, generate);

        let import = WarpProfileAddRequest::Import {
            path: "/tmp/WARP.conf".to_owned(),
        };
        let json = serde_json::to_string(&import).expect("serialize");
        assert!(json.contains("\"kind\":\"import\""), "{json}");
        // The import arm carries no consent, and the test says so rather than leaving it implied: a
        // `accept_tos` that reappeared here would be this type claiming the user agreed to something
        // the import path never asks about.
        assert!(!json.contains("accept_tos"), "{json}");
        let back: WarpProfileAddRequest = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, import);
    }

    /// The third-level route is named once and its three facts round-trip.
    #[test]
    fn the_mega_request_round_trips() {
        assert_eq!(MEGA_PATH, "/v1/runtime/mega");
        let action = MegaAction {
            server_id: ServerId::new(),
            parent_port: 2082,
            target_port: 3083,
        };
        let json = serde_json::to_string(&action).expect("serialize");
        let back: MegaAction = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.server_id, action.server_id);
        assert_eq!(back.parent_port, 2082);
        assert_eq!(back.target_port, 3083);
    }

    /// The chain route is named once, and the body round-trips with and without the token.
    ///
    /// The token is optional on purpose (`§4.2`, `CD-19`): a body that omits it must deserialize to
    /// `None` rather than fail, because a client with no snapshot to quote has no generation to send.
    /// The **absent** field is the case a hand-written body is most likely to hit, so it is asserted
    /// rather than assumed — and the round trip is asserted in both directions, because a
    /// `skip_serializing_if` that dropped a *present* token would make the guard unreachable while
    /// every test that only built the value still passed.
    #[test]
    fn the_chain_request_round_trips_with_and_without_the_token() {
        assert_eq!(CHAIN_PATH, "/v1/runtime/chain");

        let stated = ChainAction {
            enabled: true,
            expected_generation: Some(7),
        };
        let json = serde_json::to_string(&stated).expect("serialize");
        assert!(json.contains("\"expected_generation\":7"), "{json}");
        let back: ChainAction = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, stated);

        // What the CLI sends: intent, and no generation to quote.
        let unqualified = ChainAction {
            enabled: false,
            expected_generation: None,
        };
        let json = serde_json::to_string(&unqualified).expect("serialize");
        assert!(
            !json.contains("expected_generation"),
            "an unqualified body must not carry the key at all: {json}"
        );
        let back: ChainAction = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, unqualified);

        // A body written by hand that leaves the key out entirely.
        let minimal: ChainAction =
            serde_json::from_str(r#"{"enabled":true}"#).expect("deserialize without the token");
        assert!(minimal.enabled);
        assert_eq!(minimal.expected_generation, None);
    }

    /// The layer routes are distinct and namespaced, and the two reads are told from the two writes.
    #[test]
    fn the_layer_routes_are_distinct_and_namespaced() {
        for path in [
            LAYER_PATH,
            LAYER_CAPTURE_PATH,
            LAYER_PREVIEW_PATH,
            LAYER_RESTORE_PATH,
        ] {
            assert!(path.starts_with("/v1/layer"), "{path}");
        }
        let mut sorted = [
            LAYER_PATH,
            LAYER_CAPTURE_PATH,
            LAYER_PREVIEW_PATH,
            LAYER_RESTORE_PATH,
        ];
        sorted.sort_unstable();
        let before = sorted.len();
        let mut deduped = sorted.to_vec();
        deduped.dedup();
        assert_eq!(deduped.len(), before, "a layer path is registered twice");
    }

    /// The capture body defaults to "do not replace", and the restore body always carries its token.
    #[test]
    fn the_layer_bodies_round_trip() {
        let empty: LayerCaptureAction = serde_json::from_str("{}").expect("deserialize");
        assert!(!empty.replace, "an absent flag must not mean replace");
        let json = serde_json::to_string(&LayerCaptureAction { replace: true }).expect("serialize");
        assert!(json.contains("\"replace\":true"), "{json}");
        let back: LayerCaptureAction = serde_json::from_str(&json).expect("deserialize");
        assert!(back.replace);

        let action = LayerRestoreAction {
            expected_generation: 7,
        };
        let json = serde_json::to_string(&action).expect("serialize");
        let back: LayerRestoreAction = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.expected_generation, 7);
    }

    /// The runtime routes are namespaced and distinct.
    ///
    /// `disconnect` and `stop` are one word apart in intent and would be one keystroke apart in a
    /// typo, so the two are asserted against each other rather than only against their own literals: a
    /// route that drifted onto `/v1/runtime/stop` would answer `200` with the wrong meaning, which is
    /// worse than a `404`.
    #[test]
    fn the_runtime_routes_are_namespaced_and_distinct() {
        assert_eq!(DISCONNECT_PATH, "/v1/runtime/disconnect");
        for path in [CHAIN_PATH, DISCONNECT_PATH] {
            assert!(path.starts_with("/v1/runtime/"), "{path}");
        }
        assert_ne!(DISCONNECT_PATH, "/v1/runtime/stop");
        assert_ne!(DISCONNECT_PATH, "/v1/runtime/aux");
    }

    /// The absolute LAN route is a sibling of the toggling one, not a rename of it (`D-17`, `R-09`).
    ///
    /// The two facts that matter are asserted together: the new path is namespaced with the others,
    /// and it is **not** the old path. The second is the one a typo would break — if this constant
    /// drifted onto `/v1/runtime/lan`, the route table would carry one path twice, the second `route`
    /// call would win, and the old toggling meaning would disappear from the API while both clients
    /// kept compiling.
    #[test]
    fn the_absolute_lan_route_is_a_sibling_of_the_toggling_one() {
        assert_eq!(LAN_SET_PATH, "/v1/runtime/lan/set");
        assert!(LAN_SET_PATH.starts_with("/v1/runtime/"));
        assert_ne!(LAN_SET_PATH, "/v1/runtime/lan");
        assert_ne!(LAN_SET_PATH, DISCONNECT_PATH);
    }

    /// The payload states the intent rather than toggling it, and round-trips (`D-03`).
    ///
    /// A serde round trip rather than a field-by-field check, because the field names *are* the wire
    /// contract with a client of another build: a rename here is a breaking change that no compiler
    /// would catch on the other side.
    #[test]
    fn the_lan_set_payload_round_trips() {
        let action = LanSetAction {
            server_id: ServerId::new(),
            enabled: true,
        };
        let json = serde_json::to_string(&action).expect("the payload serialises");
        let back: LanSetAction = serde_json::from_str(&json).expect("and deserialises");
        assert_eq!(back.server_id, action.server_id);
        assert!(back.enabled);
        assert!(json.contains("\"enabled\":true"), "{json}");
    }
}
