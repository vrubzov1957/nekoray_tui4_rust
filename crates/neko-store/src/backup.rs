use crate::StoredServer;
use neko_domain::{GroupId, GroupKind, Profile, SplitRule, SubscriptionId};

#[derive(Debug, Clone)]
pub struct RestoreSubscription {
    pub id: SubscriptionId,
    pub url: String,
    pub source_type: String,
    pub enabled: bool,
    pub user_agent: Option<String>,
    /// The surviving count the export recorded, or `None` for a document written before the field
    /// existed. It is the source's last offered number, so it may exceed the restored rows when the
    /// user pruned the group by hand — and it is restored verbatim for that reason.
    pub valid_count: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct RestoreGroup {
    pub id: GroupId,
    pub name: String,
    pub kind: GroupKind,
    pub subscription: Option<RestoreSubscription>,
    pub servers: Vec<StoredServer>,
}

#[derive(Debug, Clone)]
pub struct RestoreProfile {
    pub profile: Profile,
    pub rules: Vec<SplitRule>,
}

#[derive(Debug, Clone)]
pub struct ConfigRestorePlan {
    pub current_group_id: GroupId,
    pub groups: Vec<RestoreGroup>,
    pub profiles: Vec<RestoreProfile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigRestoreResult {
    pub groups: usize,
    pub servers: usize,
    pub subscriptions: usize,
    pub profiles: usize,
    pub rules: usize,
}
