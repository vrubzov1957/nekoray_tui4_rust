use crate::{GroupId, SubscriptionId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    Manual,
    Subscription,
    /// A catalog of zapret strategies. Never carries `servers` rows, and no other kind carries
    /// `zapret_strategies` rows — the invariant is enforced inside `neko-store`'s transactions.
    ///
    /// **It is not a group a user manages.** A `groups` row of this kind is the raw tier's *storage
    /// partition*: `zapret_strategies.group_id` is a non-null foreign key, so the strategies need a
    /// row to hang from, and this kind is that row. What the user sees is the **virtual `Zapret`
    /// group** (ADR-0036), a view over the strategies in every partition — so a partition that is
    /// also listed as an ordinary group is the same catalog shown twice, once under a name that
    /// looks manageable and once as the view that actually is. [`GroupKind::is_user_group`] is the
    /// predicate that keeps the two apart, and it is deliberately the only place that answers the
    /// question.
    Zapret,
}

impl GroupKind {
    /// Whether a group of this kind is one a user creates, renames, reorders and deletes.
    ///
    /// `false` for [`GroupKind::Zapret`], for the reason on the variant: a partition is storage, and
    /// the raw tier's surface is the virtual view rather than the row behind it. Every list a user
    /// reads — the group manager, the `[`/`]` walk, `/v1/groups` — is filtered by this, and every
    /// mutation the group API accepts is refused by it.
    #[must_use]
    pub const fn is_user_group(self) -> bool {
        matches!(self, Self::Manual | Self::Subscription)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupTestKind {
    /// A latency sweep (`l`).
    Latency,
    /// A speed sweep (`s`).
    Speed,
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
    /// Whether this group is the one WARP nodes are acquired into (`ADR-0117`).
    ///
    /// A **label on an ordinary group**, not a kind: the group is a `manual` row that a user may
    /// rename, reorder, fill with ordinary servers and delete like any other. The flag does exactly
    /// two things — `a` inside the group opens the acquire modal, and the group is pinned to the
    /// front of the `[`/`]` walk — and neither of them is a property of the group's storage.
    ///
    /// It defaults to `false` on the wire so a client built before the column existed still decodes a
    /// group it is sent.
    #[serde(default)]
    pub warp_label: bool,
    pub traffic_up_total: u64,
    pub traffic_down_total: u64,
    pub last_update_at_ms: Option<i64>,
    pub last_error: Option<String>,
    /// When a tester last completed a measurement in this group, and which tester it was.
    ///
    /// The group's own columns rather than an aggregate over `servers`: the group list is drawn
    /// from this row alone, and a `MAX(last_test_at)` per group would put a scan of every server
    /// behind every refresh. `None` means no measurement has been recorded since the columns were
    /// introduced (or ever), and a pre-migration measurement has the time but no kind.
    #[serde(default)]
    pub last_test_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_test_kind: Option<GroupTestKind>,
    /// The number of servers the subscription's **last refresh** produced after the importer's own
    /// deduplication and rejection (`Option` because a group that is manual, or a subscription never
    /// refreshed since the column existed, has no such number).
    ///
    /// It is deliberately not `server_count`: the row prints both, and the surviving count is what a
    /// reader compares against the one the source offered, to judge which sources are worth keeping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_valid: Option<u32>,
    /// When the user last opened this group, at a coarse resolution (see `set_current_group`).
    ///
    /// The group list puts a mark on a row whose last measurement is newer than this — "tested, and
    /// the result has not been read". `None` means the group has not been opened since the column
    /// existed, which is the same state the first open will move it out of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_opened_at_ms: Option<i64>,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The predicate the whole "the zapret partition is not a group" rule rests on.
    ///
    /// The two user kinds are the ones a person can create, and the raw tier's partition is not: it
    /// exists because `zapret_strategies.group_id` is a non-null foreign key, and the surface the
    /// user gets for those strategies is the virtual `Zapret` group rather than the row they hang
    /// from. A third user kind added later fails this test until someone decides the question
    /// deliberately, which is the point of asserting the whole set rather than the one variant.
    #[test]
    fn only_the_manual_and_subscription_kinds_are_user_groups() {
        assert!(GroupKind::Manual.is_user_group());
        assert!(GroupKind::Subscription.is_user_group());
        assert!(
            !GroupKind::Zapret.is_user_group(),
            "a zapret group is the raw tier's storage partition, not a group the user manages"
        );
    }
}
