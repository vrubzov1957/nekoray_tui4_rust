use neko_domain::{
    GroupId, GroupKind, OperationId, ProfileId, ProfileMode, RuleAction, ServerId, SourceKind,
    SplitRule, TestOrder,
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
