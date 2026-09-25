use crate::{GroupId, SubscriptionId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    Manual,
    Subscription,
    /// A catalog of zapret strategies. Never carries `servers` rows, and no other kind carries
    /// `zapret_strategies` rows — the invariant is enforced inside `neko-store`'s transactions.
    Zapret,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupSummary {
    pub id: GroupId,
    pub name: String,
    pub kind: GroupKind,
    pub revision: u64,
    pub server_count: u32,
    /// Number of strategies in a [`GroupKind::Zapret`] group; always `0` for the other kinds.
    #[serde(default)]
    pub zapret_strategy_count: u32,
    pub traffic_up_total: u64,
    pub traffic_down_total: u64,
    pub last_update_at_ms: Option<i64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subscription {
    pub id: SubscriptionId,
    pub group_id: GroupId,
    pub url: String,
    pub source_type: String,
    pub enabled: bool,
    pub user_agent: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub source_rev: u64,
    pub last_update_at_ms: Option<i64>,
    pub last_error: Option<String>,
}
