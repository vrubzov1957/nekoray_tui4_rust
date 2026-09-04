use neko_domain::{ProfileMode, RuleAction, RuleKind};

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
pub(crate) fn rule_kind_to_db(kind: RuleKind) -> &'static str {
    match kind {
        RuleKind::Domain => "domain",
        RuleKind::Suffix => "suffix",
        RuleKind::Keyword => "keyword",
        RuleKind::Regex => "regex",
        RuleKind::IpCidr => "ip_cidr",
        RuleKind::ProcessName => "process_name",
        RuleKind::PackageName => "package_name",
        RuleKind::Geosite => "geosite",
        RuleKind::GeoIp => "geoip",
    }
}
pub(crate) fn rule_kind_from_db(value: &str) -> Option<RuleKind> {
    match value {
        "domain" => Some(RuleKind::Domain),
        "suffix" | "domain_suffix" => Some(RuleKind::Suffix),
        "keyword" | "domain_keyword" => Some(RuleKind::Keyword),
        "regex" | "domain_regex" => Some(RuleKind::Regex),
        "ip" | "cidr" | "ip_cidr" => Some(RuleKind::IpCidr),
        "processName" | "process_name" => Some(RuleKind::ProcessName),
        "packageName" | "package_name" => Some(RuleKind::PackageName),
        "geosite" => Some(RuleKind::Geosite),
        "geoip" => Some(RuleKind::GeoIp),
        _ => None,
    }
}
