use neko_domain::{
    ErrorCode, GroupId, GroupKind, Profile, PublicError, RuntimeCompatibility, ServerDraft,
    ServerId, ServerSpec, SplitRule, SubscriptionId,
};
use neko_platform::AppConfig;
use neko_store::{
    ConfigRestorePlan, RestoreGroup, RestoreProfile, RestoreSubscription, StoredServer,
};
use serde::{Deserialize, Serialize};

pub(crate) const BACKUP_APP: &str = "nekotui-rs";
pub(crate) const BACKUP_SCHEMA: &str = "nekotui.config";
pub(crate) const BACKUP_FORMAT: &str = "nekotui-rs-json-v1";
pub(crate) const BACKUP_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ConfigBackupV1 {
    pub app: String,
    pub schema: String,
    pub version: u32,
    pub schema_version: u32,
    pub format: String,
    pub exported_at_ms: i64,
    pub current_group_id: GroupId,
    pub settings: AppConfig,
    pub groups: Vec<BackupGroup>,
    pub profiles: Vec<BackupProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct BackupGroup {
    pub id: GroupId,
    pub name: String,
    pub kind: GroupKind,
    pub subscription: Option<BackupSubscription>,
    pub servers: Vec<BackupServer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct BackupSubscription {
    pub id: SubscriptionId,
    pub url: String,
    pub source_type: String,
    pub enabled: bool,
    pub user_agent: Option<String>,
    /// The count the last refresh (or the add that created the group) produced after the importer's
    /// deduplication and rejection. `None` for a group never refreshed and for exports written
    /// before the field existed, so an old document still loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_count: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct BackupServer {
    pub id: ServerId,
    pub name: String,
    pub sort_order: i64,
    pub spec: ServerSpec,
    pub compatibility: RuntimeCompatibility,
    pub canonical_uri: Option<String>,
    pub dedupe_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct BackupProfile {
    pub profile: Profile,
    pub rules: Vec<SplitRule>,
}

impl ConfigBackupV1 {
    pub(crate) fn into_restore(self) -> Result<(AppConfig, ConfigRestorePlan), PublicError> {
        self.validate_header()?;
        self.settings.validate()?;

        let groups = self
            .groups
            .into_iter()
            .map(|group| {
                let group_id = group.id;
                let subscription = group.subscription.map(|subscription| RestoreSubscription {
                    id: subscription.id,
                    url: subscription.url,
                    source_type: subscription.source_type,
                    enabled: subscription.enabled,
                    user_agent: subscription.user_agent,
                    valid_count: subscription.valid_count,
                });
                let servers = group
                    .servers
                    .into_iter()
                    .map(|server| {
                        StoredServer::from_draft(
                            server.id,
                            group_id,
                            server.sort_order,
                            ServerDraft {
                                name: server.name,
                                spec: server.spec,
                                compatibility: server.compatibility,
                                canonical_uri: server.canonical_uri,
                                dedupe_key: server.dedupe_key,
                            },
                        )
                    })
                    .collect();
                RestoreGroup {
                    id: group_id,
                    name: group.name,
                    kind: group.kind,
                    subscription,
                    servers,
                }
            })
            .collect();
        let profiles = self
            .profiles
            .into_iter()
            .map(|profile| RestoreProfile {
                profile: profile.profile,
                rules: profile.rules,
            })
            .collect();

        Ok((
            self.settings,
            ConfigRestorePlan {
                current_group_id: self.current_group_id,
                groups,
                profiles,
            },
        ))
    }

    fn validate_header(&self) -> Result<(), PublicError> {
        if self.app != BACKUP_APP
            || self.schema != BACKUP_SCHEMA
            || self.version != BACKUP_VERSION
            || self.schema_version != 1
            || self.format != BACKUP_FORMAT
        {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "unsupported NekoTUI configuration backup format or version",
            ));
        }
        Ok(())
    }
}

/// A validated full-restore document plus the conversion notes the caller should surface.
///
/// `notes` is empty for a native `ConfigBackupV1` document. It carries the compatibility adapter's
/// observations for a legacy portable export so the operator learns what the conversion changed
/// instead of silently receiving a partially different catalog.
#[derive(Debug)]
pub(crate) struct RestoreDocument {
    pub settings: AppConfig,
    pub plan: ConfigRestorePlan,
    pub notes: Vec<String>,
}

pub(crate) fn parse_restore(text: &str) -> Result<RestoreDocument, PublicError> {
    // Parse to `Value` first so a syntax error, an unsupported schema and a legacy document are
    // reported as three distinct failures instead of one generic "not valid NekoTUI JSON v1".
    let value = serde_json::from_str::<serde_json::Value>(text).map_err(|error| {
        PublicError::new(
            ErrorCode::ParseFailed,
            "configuration backup is not valid JSON",
        )
        .detail(error.to_string())
    })?;
    if crate::legacy_backup::is_legacy_portable(&value) {
        return crate::legacy_backup::parse_legacy_portable(&value);
    }
    let backup = serde_json::from_value::<ConfigBackupV1>(value).map_err(|error| {
        PublicError::new(
            ErrorCode::ParseFailed,
            "configuration backup is not valid NekoTUI JSON v1",
        )
        .detail(error.to_string())
    })?;
    let (settings, plan) = backup.into_restore()?;
    Ok(RestoreDocument {
        settings,
        plan,
        notes: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_legacy_server_only_export_as_full_backup() {
        let error = parse_restore(r#"{"schema":1,"format":"nekotui-rs-json-v1"}"#)
            .expect_err("legacy export is not lossless enough for full restore");
        assert_eq!(error.code, ErrorCode::ParseFailed);
    }

    #[test]
    fn syntax_error_is_reported_separately_from_an_unsupported_schema() {
        let error = parse_restore("{ not json").expect_err("broken syntax");
        assert_eq!(error.message, "configuration backup is not valid JSON");

        let error = parse_restore(r#"{"app":"nekotui-rs","schema":"nekotui.config"}"#)
            .expect_err("unsupported schema");
        assert_eq!(
            error.message,
            "configuration backup is not valid NekoTUI JSON v1"
        );
    }

    #[test]
    fn a_subscription_count_survives_export_and_an_old_document_still_loads() {
        let modern = BackupSubscription {
            id: SubscriptionId::new(),
            url: "https://example.com/nodes.txt".into(),
            source_type: "http".into(),
            enabled: true,
            user_agent: None,
            valid_count: Some(70_000),
        };
        let text = serde_json::to_string(&modern).expect("the subscription serializes");
        assert!(
            text.contains("\"valid_count\":70000"),
            "the surviving count is part of the export: {text}"
        );
        let back: BackupSubscription = serde_json::from_str(&text).expect("the export reads back");
        assert_eq!(back.valid_count, Some(70_000));

        // A document written before the field existed has no `valid_count`; `serde(default)` is what
        // keeps it restorable instead of turning the whole backup into a parse failure.
        let old: BackupSubscription = serde_json::from_value(serde_json::json!({
            "id": SubscriptionId::new(),
            "url": "https://example.com/nodes.txt",
            "source_type": "http",
            "enabled": true,
            "user_agent": null,
        }))
        .expect("an old subscription loads");
        assert_eq!(old.valid_count, None);
    }

    #[test]
    fn legacy_portable_export_reaches_the_compatibility_adapter() {
        let text = r#"{
          "app": "nekotui",
          "version": 1,
          "settings": {"socks_port": 2081, "clash_api_port": 9098},
          "groups": [{"name": "g", "servers": [{"name": "n", "type": "vless",
            "address": "example.com", "port": 443, "uuid": "00000000-0000-0000-0000-000000000001"}]}],
          "profiles": [{"name": "p", "mode": "global_proxy", "final_outbound": "proxy",
            "active": true, "selected_group_name": "g"}]
        }"#;
        let document = parse_restore(text).expect("legacy portable export is restorable");
        assert_eq!(document.settings.socks_port, 2081);
        assert_eq!(document.settings.controller_port, 9098);
        assert_eq!(document.plan.groups.len(), 1);
        assert_eq!(document.plan.groups[0].servers.len(), 1);
        assert_eq!(document.plan.profiles.len(), 1);
        assert!(!document.notes.is_empty());
    }
}
