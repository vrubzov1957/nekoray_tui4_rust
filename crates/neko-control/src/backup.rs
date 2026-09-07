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

pub(crate) fn parse_restore(text: &str) -> Result<(AppConfig, ConfigRestorePlan), PublicError> {
    let backup = serde_json::from_str::<ConfigBackupV1>(text).map_err(|error| {
        PublicError::new(
            ErrorCode::ParseFailed,
            "configuration backup is not valid NekoTUI JSON v1",
        )
        .detail(error.to_string())
    })?;
    backup.into_restore()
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
}
