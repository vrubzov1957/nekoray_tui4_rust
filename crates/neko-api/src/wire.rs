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
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZapretEnable {
    pub selector: String,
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
pub const ZAPRET_DISABLE_PATH: &str = "/v1/zapret/disable";
pub const ZAPRET_TEST_PATH: &str = "/v1/zapret/test";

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
            ZAPRET_DISABLE_PATH,
            ZAPRET_TEST_PATH,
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
        })
        .expect("serialize");
        let back: ZapretEnable = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.selector, "general-alt9");
    }
}
