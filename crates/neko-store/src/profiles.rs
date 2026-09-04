use neko_domain::{ProfileMode, RuleAction};

pub(crate) fn profile_mode_to_db(mode: ProfileMode) -> &'static str {
    match mode {
        ProfileMode::GlobalProxy => "global_proxy",
        ProfileMode::Direct => "direct",
        ProfileMode::Block => "block",
        ProfileMode::RuleBased => "rule_based",
    }
}

pub(crate) fn profile_mode_from_db(value: &str) -> Option<ProfileMode> {
    match value {
        "global_proxy" => Some(ProfileMode::GlobalProxy),
        "direct" => Some(ProfileMode::Direct),
        "block" => Some(ProfileMode::Block),
        "rule_based" => Some(ProfileMode::RuleBased),
        _ => None,
    }
}

pub(crate) fn rule_action_to_db(action: RuleAction) -> &'static str {
    match action {
        RuleAction::Direct => "direct",
        RuleAction::Proxy => "proxy",
        RuleAction::Block => "block",
    }
}

pub(crate) fn rule_action_from_db(value: &str) -> Option<RuleAction> {
    match value {
        "direct" => Some(RuleAction::Direct),
        "proxy" => Some(RuleAction::Proxy),
        "block" => Some(RuleAction::Block),
        _ => None,
    }
}
