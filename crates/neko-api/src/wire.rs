use neko_domain::{
    GroupId, GroupKind, OperationId, ProfileId, ProfileMode, RuleAction, ServerId, SourceKind,
    SplitRule, TestOrder, ZapretStrategyId,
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
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileAction {
    pub profile_id: ProfileId,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileDraft {
    pub name: String,
    pub mode: ProfileMode,
    pub final_outbound: RuleAction,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplaceRules {
    pub rules: Vec<SplitRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemProxyAction {
    pub enabled: bool,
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

/// The WARP routes (handbook §13.5), named once for the same reason the others are.
///
/// `WARP_STATUS_PATH` **is** registered, unlike the DNS status path: a WARP snapshot is a live
/// process fact rather than a field of `StatusSnapshot`, and a client that needs the phase wants the
/// moment it asked for it. Secrets never ride these responses — [`neko_domain::warp::WarpSnapshot`]
/// cannot hold one (rule §22.11).
///
/// Each of the eight carries its own `cfg` (`ADR-0084`) rather than the group living in a gated
/// module: a route name is part of this crate's published wire surface, and a default build that
/// still exported `/v1/warp/up` would be a build that still advertises the subsystem. The `cfg` on
/// the router in `server.rs` and the `cfg` here are the same decision written twice, on purpose —
/// the alternative is a constant nobody registers, which is how a route name survives a removal.
#[cfg(feature = "warp")]
pub const WARP_STATUS_PATH: &str = "/v1/warp";
#[cfg(feature = "warp")]
pub const WARP_SETUP_PATH: &str = "/v1/warp/setup";
#[cfg(feature = "warp")]
pub const WARP_UP_PATH: &str = "/v1/warp/up";
#[cfg(feature = "warp")]
pub const WARP_DOWN_PATH: &str = "/v1/warp/down";
#[cfg(feature = "warp")]
pub const WARP_TOGGLE_PATH: &str = "/v1/warp/toggle";
#[cfg(feature = "warp")]
pub const WARP_TEST_PATH: &str = "/v1/warp/test";
#[cfg(feature = "warp")]
pub const WARP_DOCTOR_PATH: &str = "/v1/warp/doctor";
#[cfg(feature = "warp")]
pub const WARP_FORGET_PATH: &str = "/v1/warp/forget";
/// The pivot's own route (`ADR-0112`): bring a profile's `servers` row to its contract.
#[cfg(feature = "warp")]
pub const WARP_ENSURE_PATH: &str = "/v1/warp/ensure";

/// The profile catalogue's routes (`ADR-0100` decision 7, supplement §5).
///
/// The catalogue is a collection, so it is addressed as one: `WARP_PROFILES_PATH` is the collection
/// (`GET` to list, `POST` to add) and `WARP_PROFILE_PATH` is one member, with the two verbs that are
/// not `DELETE` hanging off it. The id is a path segment rather than a body field because it *is* the
/// identity — the same shape `/v1/profiles/{id}` already uses for the other catalogue in this API.
///
/// `WARP_PROFILE_PATH` is registered only for `DELETE`: axum carries no method in the path, and the
/// two `POST`s below are separate constants so a typo in one cannot silently point at the other.
#[cfg(feature = "warp")]
pub const WARP_PROFILES_PATH: &str = "/v1/warp/profiles";
#[cfg(feature = "warp")]
pub const WARP_PROFILE_PATH: &str = "/v1/warp/profiles/{id}";
#[cfg(feature = "warp")]
pub const WARP_PROFILE_USE_PATH: &str = "/v1/warp/profiles/{id}/use";
#[cfg(feature = "warp")]
pub const WARP_PROFILE_TEST_PATH: &str = "/v1/warp/profiles/{id}/test";

/// `POST /v1/warp/profiles` — the two ways a profile comes into existence (`ADR-0100`, supplement D5).
///
/// An **internally tagged** enum with **struct** variants, which is the only shape this codebase's
/// serde rule permits for a tagged enum: a newtype over a primitive would serialize but not
/// deserialize, and the failure would never appear in an in-process test. `Generate` carries the
/// transport and an optional egress; `Import` carries a path. `accept_tos` is on the **generate** arm
/// only, for the reason `WarpSetupRequest` requires it: registering a device accepts Cloudflare's
/// terms, and a default of `true` would be this code accepting on the user's behalf. Importing a
/// `.conf` registers nothing and has no terms to accept — the CLI's `warp profile import` has no
/// `--accept-tos` for the same reason, and a wire field that is required but ignored would be a lie
/// about what the request means.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WarpProfileAddRequest {
    Generate {
        transport: neko_domain::warp::WarpTunnelKind,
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

/// `POST /v1/warp/up`. An absent `variant` is `auto` — the service orders `[preferred, last_ok,
/// rest]` (handbook §7.2).
///
/// `profile` names which node to start (`ADR-0112`). An absent `profile` is the **active** one, which
/// is what a bare `nekotui warp up` has always meant — so a caller that predates the pivot sends the
/// same body it always did and gets the same node.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WarpUpRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// `POST /v1/warp/test`. `profile` names which node to sweep; absent is the active one.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WarpTestRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// `POST /v1/warp/ensure` — the `servers` row a profile publishes as (`ADR-0112`).
///
/// The operation the pivot is built on, exposed because the interface's "the group is there and its
/// nodes are listed" step needs it: a profile added in the modal has no row until something asks for
/// one, and the first `Enter` is not the right place for the group to appear out of nowhere.
///
/// `all` ensures **every** profile's row and ignores `profile`, which is what the modal wants: the
/// user added a node and expects to see the whole group, not just the new member.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WarpEnsureRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default)]
    pub all: bool,
}

/// What `POST /v1/warp/ensure` answers.
///
/// `server_id`/`slot`/`port` describe the single profile that was ensured and are absent for `all`:
/// sixteen rows have sixteen ids, and a response that named one of them would be a report the caller
/// could only misread. `ensured` is the count either way.
#[cfg(feature = "warp")]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WarpEnsureResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<neko_domain::ServerId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub ensured: usize,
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
    /// Gated with the eight constants it pins (`ADR-0084`), so it is `cfg`-ed out with them rather
    /// than failing to resolve.
    #[cfg(feature = "warp")]
    #[test]
    fn the_warp_routes_are_distinct_and_namespaced() {
        let paths = [
            WARP_STATUS_PATH,
            WARP_SETUP_PATH,
            WARP_UP_PATH,
            WARP_DOWN_PATH,
            WARP_TOGGLE_PATH,
            WARP_TEST_PATH,
            WARP_DOCTOR_PATH,
            WARP_FORGET_PATH,
            WARP_PROFILES_PATH,
            WARP_PROFILE_PATH,
            WARP_PROFILE_USE_PATH,
            WARP_PROFILE_TEST_PATH,
        ];
        for path in paths {
            assert!(path.starts_with("/v1/warp"), "{path}");
        }
        let mut sorted = paths.to_vec();
        sorted.sort_unstable();
        let before = sorted.len();
        sorted.dedup();
        assert_eq!(sorted.len(), before, "a path is registered twice");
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
            transport: neko_domain::warp::WarpTunnelKind::WireGuard,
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

    /// The three per-profile templates carry the placeholder the client substitutes, and nothing else.
    ///
    /// The client builds a concrete path with `replace("{id}", …)` rather than a `format!` literal, so
    /// the constant is the only place the shape lives — and a template that lost its placeholder would
    /// make `replace` a no-op that quietly requested the *collection* for a single-member verb.
    #[cfg(feature = "warp")]
    #[test]
    fn the_profile_templates_carry_the_placeholder_the_client_fills() {
        for template in [
            WARP_PROFILE_PATH,
            WARP_PROFILE_USE_PATH,
            WARP_PROFILE_TEST_PATH,
        ] {
            assert!(template.contains("{id}"), "{template}");
            let filled = template.replace("{id}", "01J0EXAMPLE");
            assert!(!filled.contains('{'), "{filled}");
            assert!(filled.starts_with("/v1/warp/profiles/"), "{filled}");
            assert_ne!(filled, WARP_PROFILES_PATH, "{filled} names the collection");
        }
    }

    /// The resolver routes are distinct and namespaced, and the status path is **not** one of the
    /// actions.
    ///
    /// `DNS_STATUS_PATH` is named for symmetry with the other three but is deliberately unused by the
    /// router — the state rides in `StatusSnapshot`. Pinning it here anyway is the point: if someone
    /// later registers it, this test still passes, and if someone renames it the client that requests
    /// it breaks loudly rather than silently reading a `404` as "off".
    #[test]
    fn the_dns_routes_are_distinct_and_namespaced() {
        let paths = [
            DNS_STATUS_PATH,
            DNS_ENABLE_PATH,
            DNS_DISABLE_PATH,
            DNS_DOCTOR_PATH,
        ];
        for path in paths {
            assert!(path.starts_with("/v1/dns"), "{path}");
        }
        let mut sorted = paths.to_vec();
        sorted.sort_unstable();
        let before = sorted.len();
        sorted.dedup();
        assert_eq!(sorted.len(), before, "a path is registered twice");
    }

    /// A sweep request with no starting row is expressible on the wire and means "from the top".
    ///
    /// Worth pinning because the field is optional and skipped when absent: a client that sent
    /// `{}` and a server that required the key would disagree only at runtime, on the one request
    /// the TUI sends when its cursor has nowhere to point.
    #[test]
    fn a_zapret_test_request_round_trips_with_and_without_a_starting_row() {
        let from_top = ZapretTestRequest::default();
        let json = serde_json::to_string(&from_top).expect("serialize");
        assert_eq!(json, "{}");
        let back: ZapretTestRequest = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.strategy, None);

        let id = ZapretStrategyId::new();
        let json =
            serde_json::to_string(&ZapretTestRequest { strategy: Some(id) }).expect("serialize");
        let back: ZapretTestRequest = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.strategy, Some(id));
    }

    /// Every `ZapretExitTarget` a client can send survives the round trip — including the strategy
    /// one, which is the reason this test exists.
    ///
    /// `ZapretExitTarget` is internally tagged (`#[serde(tag = "kind")]`), and serde can only flatten
    /// a variant whose payload serialises as a **map**. A two-field *tuple* variant would therefore
    /// have compiled and then failed at serialization time — on the daemon path only, where the TUI
    /// would have read it as "exit down failed" with nothing to say about why. Pinning the JSON here
    /// is what keeps that from being reintroduced by a later edit.
    #[test]
    fn an_exit_down_target_round_trips_in_every_shape() {
        let targets = [
            neko_control::ZapretExitTarget::All,
            neko_control::ZapretExitTarget::Port { port: 2081 },
            neko_control::ZapretExitTarget::Strategy {
                name: "general ALT11 [flowseal]".to_owned(),
                engine: neko_domain::EngineFamily::Nfqws2,
            },
        ];
        for target in targets {
            let json = serde_json::to_string(&ZapretExitDown {
                target: target.clone(),
            })
            .expect("serialize an exit-down target");
            let back: ZapretExitDown = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(back.target, target, "round trip through {json}");
        }
        // The engine travels as its own field rather than being folded into the name: two engines
        // share a strategy name on purpose, and a reader has to be able to tell them apart.
        let json = serde_json::to_string(&ZapretExitDown {
            target: neko_control::ZapretExitTarget::Strategy {
                name: "general".to_owned(),
                engine: neko_domain::EngineFamily::Nfqws1,
            },
        })
        .expect("serialize");
        assert!(json.contains(r#""name":"general""#), "{json}");
        assert!(json.contains(r#""engine":"nfqws1""#), "{json}");
    }

    /// An enable request with no port is expressible on the wire and means "nekotui chooses".
    ///
    /// The same hazard as the sweep request below: the field is optional and skipped when absent, so
    /// a client that sent `{"selector":"x"}` and a server that required the key would disagree only
    /// at runtime — and here that runtime is the moment the user presses `z`.
    #[test]
    fn an_enable_request_round_trips_with_and_without_a_pinned_port() {
        let chosen: ZapretEnable =
            serde_json::from_str(r#"{"selector":"alt9"}"#).expect("deserialize");
        assert_eq!(chosen.selector, "alt9");
        assert_eq!(chosen.port, None, "an absent port means 'choose one'");

        let pinned = ZapretEnable {
            selector: "alt9".into(),
            port: Some(2081),
        };
        let json = serde_json::to_string(&pinned).expect("serialize");
        assert_eq!(json, r#"{"selector":"alt9","port":2081}"#);
        let back: ZapretEnable = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.port, Some(2081));
    }

    /// The catalog is the payload the TUI's strategy list is built from, so its round trip is the
    /// contract that matters: a field that fails to deserialize would arrive as a decode error at
    /// exactly the moment the user presses `z`.
    #[test]
    fn a_zapret_catalog_round_trips_through_json() {
        let catalog = neko_control::ZapretCatalog {
            groups: vec![neko_control::ZapretGroup {
                id: GroupId::new(),
                name: "strategies".to_owned(),
                strategies: vec![neko_domain::ZapretStrategySummary {
                    id: neko_domain::ZapretStrategyId::new(),
                    group_id: GroupId::new(),
                    name: "general-alt9".to_owned(),
                    tier: neko_domain::CapabilityTier::RawRequired,
                    platforms: neko_domain::PlatformMask::default(),
                    active: true,
                    engine: neko_domain::EngineFamily::Nfqws1,
                    last_test: None,
                    last_test_at_ms: None,
                    last_test_degree: None,
                    update_rev: 3,
                }],
            }],
        };
        let json = serde_json::to_string(&catalog).expect("serialize the catalog");
        let back: neko_control::ZapretCatalog =
            serde_json::from_str(&json).expect("deserialize the catalog");
        assert_eq!(back.groups.len(), 1);
        assert_eq!(back.groups[0].strategies.len(), 1);
        assert_eq!(back.groups[0].strategies[0].name, "general-alt9");
        assert!(back.groups[0].strategies[0].active);
        // The counts the TUI renders come from the deserialized value, not the original.
        assert_eq!(back.strategy_count(), 1);
    }

    /// An empty catalog is the state a fresh install is in, and it has to survive the wire as an
    /// empty list rather than as a decode failure — the TUI distinguishes "nothing installed" from
    /// "the subsystem is broken" by exactly this.
    #[test]
    fn an_empty_catalog_round_trips_as_an_empty_list() {
        let json =
            serde_json::to_string(&neko_control::ZapretCatalog::default()).expect("serialize");
        let back: neko_control::ZapretCatalog = serde_json::from_str(&json).expect("deserialize");
        assert!(back.is_empty());
        assert_eq!(back.strategy_count(), 0);
    }

    #[test]
    fn an_enable_request_carries_its_selector() {
        let json = serde_json::to_string(&ZapretEnable {
            selector: "general-alt9".to_owned(),
            port: None,
        })
        .expect("serialize");
        let back: ZapretEnable = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.selector, "general-alt9");
    }
}
