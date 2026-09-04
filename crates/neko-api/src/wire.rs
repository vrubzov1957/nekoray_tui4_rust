use neko_domain::{GroupId, GroupKind, ServerId, SourceKind};
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetGroup {
    pub group_id: GroupId,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateGroup {
    pub name: String,
    pub kind: GroupKind,
    pub subscription_url: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewImport {
    pub text: String,
    pub source_kind: SourceKind,
    pub source_name: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyImport {
    pub group_id: GroupId,
    pub expected_revision: u64,
    pub token: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerAction {
    pub server_id: ServerId,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuxAction {
    pub server_id: ServerId,
    pub pinned_port: Option<u16>,
}
