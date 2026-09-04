use crate::{GroupId, ProfileId, RuleId, ServerId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileMode {
    GlobalProxy,
    Direct,
    Block,
    RuleBased,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleAction {
    Direct,
    Proxy,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    Domain,
    Suffix,
    Keyword,
    Regex,
    IpCidr,
    ProcessName,
    PackageName,
    Geosite,
    GeoIp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    pub mode: ProfileMode,
    pub selected_group_id: Option<GroupId>,
    pub selected_server_id: Option<ServerId>,
    pub final_outbound: RuleAction,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitRule {
    pub id: RuleId,
    pub profile_id: ProfileId,
    pub action: RuleAction,
    pub kind: RuleKind,
    pub value: String,
    pub enabled: bool,
    pub sort_order: i64,
}
