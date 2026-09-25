use neko_domain::{GroupKind, GroupSummary, Subscription};

pub(crate) fn group_kind_to_db(kind: GroupKind) -> &'static str {
    match kind {
        GroupKind::Manual => "manual",
        GroupKind::Subscription => "subscription",
        GroupKind::Zapret => "zapret",
    }
}

pub(crate) fn group_kind_from_db(value: &str) -> Option<GroupKind> {
    match value {
        "manual" => Some(GroupKind::Manual),
        "subscription" => Some(GroupKind::Subscription),
        "zapret" => Some(GroupKind::Zapret),
        _ => None,
    }
}

#[allow(dead_code)]
pub(crate) fn _type_anchor(_: &GroupSummary, _: &Subscription) {}
