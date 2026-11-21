//! Compatibility adapter for the legacy portable `NekoTUI` JSON export.
//!
//! The Go reference implementation and the pre-iteration-10 Rust builds wrote a flat,
//! identity-free document: `"app": "nekotui"`, groups carrying
//! `subscription_url`/`subscription_type` plus inline server objects, and profiles carrying
//! `mode`/`final_outbound`/`selected_group_name`. That document has no `format`, no stable UUIDs and
//! no `current_group_id`, so the strict `ConfigBackupV1` restore path rejected it with a generic
//! "not valid `NekoTUI` JSON v1" error even though it is valid JSON written by this application
//! family.
//!
//! The adapter below converts that shape into `AppConfig` + `ConfigRestorePlan`. Individual servers
//! are mapped by the compatibility importer's legacy field mapper so the repair policy (TLS
//! inference, Reality validation, transport aliases) stays in exactly one place. Identities are
//! synthesized because the legacy document carries none. One field is deliberately lossy: the legacy
//! `selected_server_key` is an opaque legacy key that cannot be resolved to a synthesized
//! `ServerId`, so a per-profile server selection is dropped (reported as a note) while the group
//! selection is preserved.

use crate::backup::{BACKUP_APP, BACKUP_FORMAT, RestoreDocument};
use neko_domain::{
    ErrorCode, GroupId, GroupKind, ImportFormat, Profile, ProfileId, ProfileMode, PublicError,
    RuleAction, RuleId, RuleKind, ServerId, SourceKind, SourceMeta, SplitRule, SubscriptionId,
};
use neko_import::structured::parse_legacy_neko_server;
use neko_platform::AppConfig;
use neko_store::{
    ConfigRestorePlan, RestoreGroup, RestoreProfile, RestoreSubscription, StoredServer,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// How many distinct unmappable-server reasons are surfaced as restore notes.
const MAX_SKIP_NOTES: usize = 3;

/// True when `value` is the flat legacy portable export rather than the current versioned backup.
///
/// The check is structural instead of version-based because the legacy document has no `format`
/// marker to compare against. A document that advertises the current `format` or the current `app`
/// is never treated as legacy, so a corrupted or future `ConfigBackupV1` still reaches the strict
/// parser and reports its own diagnostics.
pub(crate) fn is_legacy_portable(value: &Value) -> bool {
    if value.get("format").and_then(Value::as_str) == Some(BACKUP_FORMAT) {
        return false;
    }
    if value.get("app").and_then(Value::as_str) == Some(BACKUP_APP) {
        return false;
    }
    value.get("groups").is_some_and(Value::is_array)
}

pub(crate) fn parse_legacy_portable(value: &Value) -> Result<RestoreDocument, PublicError> {
    let document = serde_json::from_value::<LegacyDocument>(value.clone()).map_err(|error| {
        PublicError::new(
            ErrorCode::ParseFailed,
            "legacy NekoTUI JSON export has an unexpected structure",
        )
        .detail(error.to_string())
    })?;
    if document.groups.is_empty() {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "legacy NekoTUI JSON export contains no groups to restore",
        ));
    }
    if document.profiles.is_empty() {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "legacy NekoTUI JSON export contains no profiles to restore",
        ));
    }

    let source = SourceMeta {
        source_kind: SourceKind::Migration,
        source_name: Some("legacy NekoTUI JSON export".to_owned()),
        imported_at_ms: now_ms(),
        original_format: ImportFormat::NekoJson,
    };
    let mut conversion = Conversion::default();
    let groups = conversion.convert_groups(&document, &source);
    let profiles = conversion.convert_profiles(&document);
    if profiles.is_empty() {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "legacy NekoTUI JSON export contains no named profile to restore",
        ));
    }
    let current_group_id = current_group_id(&groups, &profiles)?;

    let mut notes = Vec::with_capacity(4);
    notes.push(format!(
        "legacy NekoTUI JSON export (v{}) converted into the current restore format",
        document.version.or(document.schema_version).unwrap_or(1)
    ));
    conversion.describe(&mut notes);

    Ok(RestoreDocument {
        settings: legacy_settings(&document),
        plan: ConfigRestorePlan {
            current_group_id,
            groups,
            profiles,
        },
        notes,
    })
}

/// Picks the restored group the application should open after the replacement.
///
/// The legacy document has no `current_group_id`, so the active profile's group selection is the
/// closest available intent; the first resolvable selection and finally the first group act as
/// fallbacks so the restore always has a valid, existing current group.
fn current_group_id(
    groups: &[RestoreGroup],
    profiles: &[RestoreProfile],
) -> Result<GroupId, PublicError> {
    profiles
        .iter()
        .find(|restored| restored.profile.active)
        .and_then(|restored| restored.profile.selected_group_id)
        .or_else(|| {
            profiles
                .iter()
                .find_map(|restored| restored.profile.selected_group_id)
        })
        .or_else(|| groups.first().map(|group| group.id))
        .ok_or_else(|| {
            PublicError::new(
                ErrorCode::ParseFailed,
                "legacy NekoTUI JSON export has no restorable group",
            )
        })
}

/// Maps the legacy `settings` object onto the current application settings.
///
/// Only ports are shared between the two shapes. `clash_api_port` is the legacy spelling of the
/// current `controller_port`; every other setting keeps its current default because the legacy
/// document does not record it. Ports are parsed leniently and a zero port is ignored rather than
/// written, because `AppConfig::validate` rejects it.
fn legacy_settings(document: &LegacyDocument) -> AppConfig {
    let mut settings = AppConfig::default();
    let Some(raw) = &document.settings else {
        return settings;
    };
    if let Some(port) = setting_port(raw, &["socks_port", "socks-port", "mixed_port"]) {
        settings.socks_port = port;
    }
    if let Some(port) = setting_port(
        raw,
        &[
            "clash_api_port",
            "clash-api-port",
            "controller_port",
            "external_controller_port",
        ],
    ) {
        settings.controller_port = port;
    }
    settings
}

fn setting_port(settings: &Value, names: &[&str]) -> Option<u16> {
    for name in names {
        let Some(raw) = settings.get(*name) else {
            continue;
        };
        let parsed = raw
            .as_u64()
            .and_then(|value| u16::try_from(value).ok())
            .or_else(|| raw.as_str().and_then(|value| value.trim().parse().ok()));
        if let Some(port) = parsed.filter(|port| *port != 0) {
            return Some(port);
        }
    }
    None
}

/// Accumulates conversion statistics and synthesized group identities.
#[derive(Debug, Default)]
struct Conversion {
    group_ids: HashMap<String, GroupId>,
    skipped_groups: usize,
    skipped_servers: usize,
    duplicate_servers: usize,
    skip_reasons: Vec<String>,
    skipped_profiles: usize,
    skipped_rules: usize,
    extra_active_profiles: usize,
    unresolved_group_selection: usize,
    dropped_server_selection: usize,
    activated_first_profile: bool,
}

impl Conversion {
    fn convert_groups(
        &mut self,
        document: &LegacyDocument,
        source: &SourceMeta,
    ) -> Vec<RestoreGroup> {
        let subscriptions = document.subscription_index();
        let mut groups = Vec::with_capacity(document.groups.len());
        for legacy in &document.groups {
            let name = legacy.name.trim();
            if name.is_empty() {
                self.skipped_groups = self.skipped_groups.saturating_add(1);
                continue;
            }
            let group_id = GroupId::new();
            let subscription = legacy.subscription(subscriptions.get(name).copied());
            let servers = self.convert_servers(legacy, group_id, source);
            self.group_ids.insert(name.to_owned(), group_id);
            groups.push(RestoreGroup {
                id: group_id,
                name: name.to_owned(),
                kind: if subscription.is_some() {
                    GroupKind::Subscription
                } else {
                    GroupKind::Manual
                },
                subscription,
                servers,
            });
        }
        groups
    }

    fn convert_servers(
        &mut self,
        legacy: &LegacyGroup,
        group_id: GroupId,
        source: &SourceMeta,
    ) -> Vec<StoredServer> {
        let mut servers = Vec::with_capacity(legacy.servers.len());
        // `servers` has a unique index on (group_id, dedupe_key) and the restore transaction fails
        // on a collision, so a legacy document that repeats a node inside one group is collapsed
        // here instead of aborting the whole restore.
        let mut dedupe = HashSet::new();
        for (index, raw) in legacy.servers.iter().enumerate() {
            let parsed = match parse_legacy_neko_server(raw, source) {
                Ok(parsed) => parsed,
                Err(reason) => {
                    self.record_skip(reason);
                    continue;
                }
            };
            if !dedupe.insert(parsed.draft.dedupe_key.clone()) {
                self.duplicate_servers = self.duplicate_servers.saturating_add(1);
                continue;
            }
            servers.push(StoredServer::from_draft(
                ServerId::new(),
                group_id,
                i64::try_from(index).unwrap_or(i64::MAX),
                parsed.draft,
            ));
        }
        servers
    }

    fn convert_profiles(&mut self, document: &LegacyDocument) -> Vec<RestoreProfile> {
        let mut profiles = Vec::with_capacity(document.profiles.len());
        let mut active_taken = false;
        for legacy in &document.profiles {
            let name = legacy.name.trim();
            if name.is_empty() {
                self.skipped_profiles = self.skipped_profiles.saturating_add(1);
                continue;
            }
            let profile_id = ProfileId::new();
            let selected_group_id = legacy.resolved_group(&self.group_ids);
            if selected_group_id.is_none() && legacy.has_group_selection() {
                self.unresolved_group_selection = self.unresolved_group_selection.saturating_add(1);
            }
            if legacy.selected_server_key.is_some() {
                self.dropped_server_selection = self.dropped_server_selection.saturating_add(1);
            }
            let active = legacy.active && !active_taken;
            if legacy.active && active_taken {
                self.extra_active_profiles = self.extra_active_profiles.saturating_add(1);
            }
            active_taken |= active;
            let rules = self.convert_rules(legacy, profile_id);
            profiles.push(RestoreProfile {
                profile: Profile {
                    id: profile_id,
                    name: name.to_owned(),
                    mode: legacy
                        .mode
                        .as_deref()
                        .and_then(profile_mode)
                        .unwrap_or(ProfileMode::RuleBased),
                    selected_group_id,
                    // The legacy key is not a UUID and the legacy document has no per-server key,
                    // so no server selection can be reconstructed.
                    selected_server_id: None,
                    final_outbound: legacy
                        .final_outbound
                        .as_deref()
                        .and_then(rule_action)
                        .unwrap_or(RuleAction::Proxy),
                    active,
                },
                rules,
            });
        }
        // The restore contract requires exactly one active profile.
        if !active_taken && let Some(first) = profiles.first_mut() {
            first.profile.active = true;
            self.activated_first_profile = true;
        }
        profiles
    }

    fn convert_rules(&mut self, legacy: &LegacyProfile, profile_id: ProfileId) -> Vec<SplitRule> {
        let mut rules = Vec::with_capacity(legacy.rules.len());
        for (index, rule) in legacy.rules.iter().enumerate() {
            let Some(mapped) = rule.to_split_rule(profile_id, index) else {
                self.skipped_rules = self.skipped_rules.saturating_add(1);
                continue;
            };
            rules.push(mapped);
        }
        rules
    }

    fn record_skip(&mut self, reason: String) {
        self.skipped_servers = self.skipped_servers.saturating_add(1);
        if self.skip_reasons.len() < MAX_SKIP_NOTES && !self.skip_reasons.contains(&reason) {
            self.skip_reasons.push(reason);
        }
    }

    fn describe(&self, notes: &mut Vec<String>) {
        if self.skipped_groups > 0 {
            notes.push(format!(
                "{} unnamed legacy group(s) were skipped",
                self.skipped_groups
            ));
        }
        if self.skipped_profiles > 0 {
            notes.push(format!(
                "{} unnamed legacy profile(s) were skipped",
                self.skipped_profiles
            ));
        }
        if self.skipped_servers > 0 {
            notes.push(format!(
                "{} legacy server(s) could not be mapped and were skipped",
                self.skipped_servers
            ));
            for reason in &self.skip_reasons {
                notes.push(format!("skipped legacy server: {reason}"));
            }
        }
        if self.duplicate_servers > 0 {
            notes.push(format!(
                "{} duplicate legacy server(s) inside a group were collapsed",
                self.duplicate_servers
            ));
        }
        if self.skipped_rules > 0 {
            notes.push(format!(
                "{} legacy split rule(s) were skipped as empty or unknown",
                self.skipped_rules
            ));
        }
        if self.unresolved_group_selection > 0 {
            notes.push(format!(
                "{} legacy profile group selection(s) referenced a missing group and were cleared",
                self.unresolved_group_selection
            ));
        }
        if self.dropped_server_selection > 0 {
            notes.push(format!(
                "{} legacy profile server selection(s) could not be mapped to a synthesized server id and were cleared",
                self.dropped_server_selection
            ));
        }
        if self.extra_active_profiles > 0 {
            notes.push(format!(
                "{} additional legacy active profile(s) were deactivated",
                self.extra_active_profiles
            ));
        }
        if self.activated_first_profile {
            notes.push(
                "the legacy export had no active profile; the first profile was activated"
                    .to_owned(),
            );
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyDocument {
    version: Option<u32>,
    schema_version: Option<u32>,
    settings: Option<Value>,
    groups: Vec<LegacyGroup>,
    subscriptions: Vec<LegacySubscription>,
    profiles: Vec<LegacyProfile>,
}

impl LegacyDocument {
    fn subscription_index(&self) -> HashMap<&str, &LegacySubscription> {
        self.subscriptions
            .iter()
            .map(|entry| (entry.name.trim(), entry))
            .filter(|(name, _)| !name.is_empty())
            .collect()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyGroup {
    name: String,
    subscription_url: Option<String>,
    subscription_type: Option<String>,
    servers: Vec<Value>,
}

impl LegacyGroup {
    /// Rebuilds the subscription from the group-embedded fields, falling back to the mirrored
    /// top-level `subscriptions` entry for exports that only populate one of the two places.
    fn subscription(&self, external: Option<&LegacySubscription>) -> Option<RestoreSubscription> {
        let embedded = self
            .subscription_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty());
        let url = embedded.or_else(|| {
            external
                .map(|entry| entry.url.trim())
                .filter(|url| !url.is_empty())
        })?;
        let source_type = self
            .subscription_type
            .as_deref()
            .or_else(|| external.and_then(|entry| entry.source_type.as_deref()))
            .and_then(normalize_source_type)
            .unwrap_or_else(|| "auto".to_owned());
        Some(RestoreSubscription {
            id: SubscriptionId::new(),
            url: url.to_owned(),
            source_type,
            enabled: external.and_then(|entry| entry.enabled).unwrap_or(true),
            user_agent: external.and_then(|entry| entry.user_agent.clone()),
        })
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacySubscription {
    name: String,
    url: String,
    #[serde(rename = "type")]
    source_type: Option<String>,
    enabled: Option<bool>,
    user_agent: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyProfile {
    name: String,
    mode: Option<String>,
    final_outbound: Option<String>,
    active: bool,
    selected_group_name: Option<String>,
    selected_server_key: Option<String>,
    rules: Vec<LegacyRule>,
}

impl LegacyProfile {
    fn has_group_selection(&self) -> bool {
        self.selected_group_name
            .as_deref()
            .is_some_and(|name| !name.trim().is_empty())
    }

    fn resolved_group(&self, group_ids: &HashMap<String, GroupId>) -> Option<GroupId> {
        self.selected_group_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .and_then(|name| group_ids.get(name).copied())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyRule {
    action: Option<String>,
    kind: Option<String>,
    value: String,
    enabled: Option<bool>,
}

impl LegacyRule {
    fn to_split_rule(&self, profile_id: ProfileId, index: usize) -> Option<SplitRule> {
        let value = self.value.trim();
        if value.is_empty() {
            return None;
        }
        let kind = self.kind.as_deref().and_then(rule_kind)?;
        Some(SplitRule {
            id: RuleId::new(),
            profile_id,
            action: self
                .action
                .as_deref()
                .and_then(rule_action)
                .unwrap_or(RuleAction::Direct),
            kind,
            value: value.to_owned(),
            enabled: self.enabled.unwrap_or(true),
            sort_order: i64::try_from(index).unwrap_or(i64::MAX),
        })
    }
}

/// The restore transaction only accepts `auto`, `file` or `http` as a subscription source type.
fn normalize_source_type(raw: &str) -> Option<String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "http" | "https" | "url" | "remote" => Some("http".to_owned()),
        "file" | "local" => Some("file".to_owned()),
        "auto" => Some("auto".to_owned()),
        _ => None,
    }
}

fn profile_mode(raw: &str) -> Option<ProfileMode> {
    match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "global_proxy" | "global" | "proxy" => Some(ProfileMode::GlobalProxy),
        "direct" => Some(ProfileMode::Direct),
        "block" => Some(ProfileMode::Block),
        "rule_based" | "rule" | "rules" => Some(ProfileMode::RuleBased),
        _ => None,
    }
}

fn rule_action(raw: &str) -> Option<RuleAction> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "direct" | "bypass" => Some(RuleAction::Direct),
        "proxy" | "proxied" => Some(RuleAction::Proxy),
        "block" | "reject" => Some(RuleAction::Block),
        _ => None,
    }
}

fn rule_kind(raw: &str) -> Option<RuleKind> {
    match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "domain" | "domain_full" => Some(RuleKind::Domain),
        "suffix" | "domain_suffix" => Some(RuleKind::Suffix),
        "keyword" | "domain_keyword" => Some(RuleKind::Keyword),
        "regex" | "domain_regex" => Some(RuleKind::Regex),
        "ip" | "cidr" | "ip_cidr" => Some(RuleKind::IpCidr),
        "process" | "process_name" | "processname" => Some(RuleKind::ProcessName),
        "package" | "package_name" | "packagename" => Some(RuleKind::PackageName),
        "geosite" => Some(RuleKind::Geosite),
        "geoip" => Some(RuleKind::GeoIp),
        _ => None,
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| {
            i64::try_from(value.as_millis()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::parse_restore;
    use neko_domain::{RequiredBackend, TestStatus};

    /// Committed legacy portable export fixture (see `fixtures/import/nekotui-legacy-export`).
    /// Kept as a file so the store-level restore test and these unit tests share one source. The
    /// fixture is deliberately redundant: a repeated node, an unsupported protocol, a transport that
    /// only the auxiliary Xray backend can render and an empty split rule keep the adapter's repair
    /// path covered.
    const LEGACY_EXPORT: &str =
        include_str!("../../../fixtures/import/nekotui-legacy-export/input.txt");

    fn legacy_value() -> Value {
        serde_json::from_str(LEGACY_EXPORT).expect("legacy fixture")
    }

    #[test]
    fn legacy_portable_export_is_detected_but_current_backup_is_not() {
        assert!(is_legacy_portable(&legacy_value()));
        assert!(!is_legacy_portable(&serde_json::json!({
            "app": "nekotui-rs",
            "schema": "nekotui.config",
            "version": 1,
            "format": "nekotui-rs-json-v1",
            "groups": []
        })));
        assert!(!is_legacy_portable(&serde_json::json!({"schema": 1})));
    }

    #[test]
    fn legacy_export_maps_groups_servers_profiles_and_settings() {
        let document = parse_legacy_portable(&legacy_value()).expect("legacy restore document");

        assert_eq!(document.settings.socks_port, 1081);
        // `clash_api_port` is the legacy spelling of the current `controller_port`.
        assert_eq!(document.settings.controller_port, 9098);
        assert_eq!(document.plan.groups.len(), 3);
        assert_eq!(document.plan.profiles.len(), 2);

        let default = &document.plan.groups[0];
        assert_eq!(default.name, "Default");
        assert_eq!(default.kind, GroupKind::Manual);
        assert!(default.subscription.is_none());
        assert!(default.servers.is_empty());

        let http_group = &document.plan.groups[1];
        assert_eq!(http_group.kind, GroupKind::Subscription);
        let subscription = http_group.subscription.as_ref().expect("subscription");
        assert_eq!(subscription.url, "https://example.com/sub-http.txt");
        assert_eq!(subscription.source_type, "http");
        // The duplicated node is collapsed and the unsupported WireGuard entry is skipped, so the
        // (group_id, dedupe_key) unique index cannot be violated by a legacy export. The VMess/ws
        // node maps normally, so two of the four legacy entries survive.
        assert_eq!(http_group.servers.len(), 2);
        let server = &http_group.servers[0];
        assert_eq!(server.summary.group_id, http_group.id);
        assert_eq!(server.summary.address.as_ref(), "netraidly.ru");
        assert_eq!(server.summary.port, 40443);
        assert_eq!(server.summary.test_status, TestStatus::Unknown);
        assert!(server.canonical_uri.is_some());

        let file_group = &document.plan.groups[2];
        assert_eq!(file_group.name, "local-manual");
        assert_eq!(file_group.kind, GroupKind::Subscription);
        assert_eq!(
            file_group
                .subscription
                .as_ref()
                .expect("subscription")
                .source_type,
            "file"
        );
        // Shadowsocks, Trojan and Hysteria2 map; the xhttp node maps too, as a typed canonical
        // transport that the classifier routes to the auxiliary `sing-box-lx` sidecar.
        assert_eq!(file_group.servers.len(), 4);
        let xhttp = file_group
            .servers
            .iter()
            .find(|server| server.summary.name.as_ref() == "xhttp-1")
            .expect("the xhttp node must survive the legacy restore");
        assert_eq!(xhttp.summary.address.as_ref(), "xhttp.example.com");
        assert_eq!(xhttp.summary.required_backend, RequiredBackend::SingBoxLx);

        let active = document
            .plan
            .profiles
            .iter()
            .find(|restored| restored.profile.active)
            .expect("active profile");
        assert_eq!(active.profile.name, "AllProxy");
        assert_eq!(active.profile.mode, ProfileMode::RuleBased);
        assert_eq!(active.profile.final_outbound, RuleAction::Proxy);
        assert_eq!(active.profile.selected_group_id, Some(http_group.id));
        assert_eq!(active.profile.selected_server_id, None);
        // The empty-value regex rule is dropped; the remaining three survive in source order.
        assert_eq!(active.rules.len(), 3);
        assert_eq!(active.rules[0].kind, RuleKind::Domain);
        assert_eq!(active.rules[0].value, "google.com");
        assert_eq!(active.rules[0].action, RuleAction::Direct);
        assert_eq!(active.rules[0].profile_id, active.profile.id);
        assert_eq!(active.rules[1].kind, RuleKind::ProcessName);
        assert_eq!(active.rules[2].kind, RuleKind::PackageName);
        assert!(!active.rules[2].enabled);

        let inactive = document
            .plan
            .profiles
            .iter()
            .find(|restored| !restored.profile.active)
            .expect("inactive profile");
        assert_eq!(inactive.profile.name, "Default");
        assert_eq!(inactive.profile.mode, ProfileMode::GlobalProxy);
        assert_eq!(inactive.profile.selected_group_id, Some(default.id));

        // The legacy document has no current group, so the active profile's selection wins.
        assert_eq!(document.plan.current_group_id, http_group.id);
        assert!(
            document
                .notes
                .iter()
                .any(|note| note.contains("duplicate legacy server"))
        );
        assert!(
            document
                .notes
                .iter()
                .any(|note| note.contains("could not be mapped to a synthesized"))
        );
    }

    #[test]
    fn legacy_export_without_active_profile_activates_the_first_one() {
        let mut value = legacy_value();
        value["profiles"][0]
            .as_object_mut()
            .expect("object")
            .remove("active");
        let document = parse_legacy_portable(&value).expect("legacy restore document");
        let active = document
            .plan
            .profiles
            .iter()
            .filter(|restored| restored.profile.active)
            .count();
        assert_eq!(active, 1);
        assert!(document.plan.profiles[0].profile.active);
    }

    #[test]
    fn legacy_export_group_name_resolves_subscription_from_top_level_list() {
        let mut value = legacy_value();
        let group = value["groups"][1].as_object_mut().expect("group object");
        group.remove("subscription_url");
        group.remove("subscription_type");
        let document = parse_legacy_portable(&value).expect("legacy restore document");
        let subscription = document.plan.groups[1]
            .subscription
            .as_ref()
            .expect("top-level subscription fallback");
        assert_eq!(subscription.url, "https://example.com/sub-http.txt");
        assert_eq!(document.plan.groups[1].kind, GroupKind::Subscription);
    }

    /// Full restore path: adapter output must satisfy every `restore_config` invariant, so this
    /// exercises the real SQLite transaction and reads the restored catalog back.
    #[tokio::test]
    async fn legacy_export_restores_into_a_real_catalog() {
        let RestoreDocument {
            settings,
            plan,
            notes,
        } = parse_restore(LEGACY_EXPORT).expect("legacy export must be restorable");
        assert_eq!(settings.socks_port, 1081);
        // `clash_api_port` is the legacy spelling of `controller_port`.
        assert_eq!(settings.controller_port, 9098);
        assert!(
            notes
                .iter()
                .any(|note| note.contains("duplicate legacy server"))
        );
        assert!(
            notes
                .iter()
                .any(|note| note.contains("could not be mapped"))
        );

        let db_path = std::env::temp_dir().join(format!(
            "nekotui-legacy-restore-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = neko_store::DbHandle::open(db_path.clone()).expect("open db");
        let result = db.restore_config(plan).await.expect("restore must succeed");
        assert_eq!(result.groups, 3);
        assert_eq!(result.profiles, 2);
        assert_eq!(result.subscriptions, 2);
        assert_eq!(result.servers, 6);
        assert_eq!(result.rules, 3);

        let mut stored = 0usize;
        for group in db.list_groups().await.expect("groups") {
            let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
            stored += rows.len();
        }
        assert_eq!(stored, result.servers);
        let active = db
            .active_profile()
            .await
            .expect("active profile query")
            .expect("exactly one restored profile is active");
        assert_eq!(active.name, "AllProxy");
        assert!(active.selected_group_id.is_some());

        let _ = std::fs::remove_file(&db_path);
    }

    /// Manual harness for an arbitrary real legacy export, e.g. the 463 KiB file this adapter was
    /// written for. It is `#[ignore]`d so the suite never silently depends on a local path.
    ///
    /// `NEKOTUI_LEGACY_EXPORT=/path/to/nekotui-export.json cargo test -p neko-control -- --ignored
    /// --nocapture manual_probe`
    #[tokio::test]
    #[ignore = "manual probe: requires NEKOTUI_LEGACY_EXPORT"]
    async fn manual_probe_real_export_restores_end_to_end() {
        let path = std::env::var_os("NEKOTUI_LEGACY_EXPORT")
            .expect("set NEKOTUI_LEGACY_EXPORT to the legacy export path");
        let text = std::fs::read_to_string(&path).expect("read legacy export");
        let RestoreDocument {
            settings,
            plan,
            notes,
        } = parse_restore(&text).expect("legacy export must be restorable");
        println!("settings: {settings:?}");
        println!(
            "groups: {} profiles: {} servers: {}",
            plan.groups.len(),
            plan.profiles.len(),
            plan.groups
                .iter()
                .map(|group| group.servers.len())
                .sum::<usize>()
        );
        for note in &notes {
            println!("note: {note}");
        }

        let db_path = std::env::temp_dir().join(format!(
            "nekotui-legacy-probe-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let db = neko_store::DbHandle::open(db_path.clone()).expect("open db");
        let result = db.restore_config(plan).await.expect("restore must succeed");
        println!("restored: {result:?}");
        let mut stored = 0usize;
        for group in db.list_groups().await.expect("groups") {
            let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
            stored += rows.len();
        }
        assert_eq!(stored, result.servers);
        let _ = std::fs::remove_file(&db_path);
    }
}
