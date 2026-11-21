use neko_domain::{RuntimeCompatibility, ServerDraft, ServerId, ServerSpec, ServerSummary};

#[derive(Debug, Clone)]
pub struct StoredServer {
    pub summary: ServerSummary,
    pub spec: ServerSpec,
    pub compatibility: RuntimeCompatibility,
    pub canonical_uri: Option<String>,
    pub dedupe_key: String,
}

impl StoredServer {
    #[must_use]
    pub fn from_draft(
        id: ServerId,
        group_id: neko_domain::GroupId,
        sort_order: i64,
        draft: ServerDraft,
    ) -> Self {
        let endpoint = draft.spec.endpoint().clone();
        let protocol = draft.spec.protocol();
        // Derived before the spec moves into the row: the table's `!` mark and the stored engine both
        // describe the spec, and both are read without it (`ADR-0209`, `ADR-0214`).
        let unencrypted = !draft.spec.is_encrypted();
        let name = if draft.name.trim().is_empty() {
            "noname".to_owned()
        } else {
            draft.name
        };
        let search_key = format!(
            "{} {} {}:{}",
            name.to_lowercase(),
            protocol,
            endpoint.host.to_lowercase(),
            endpoint.port
        );
        Self {
            summary: ServerSummary {
                id,
                group_id,
                protocol,
                required_backend: draft.spec.required_backend(),
                address: endpoint.host.into(),
                port: endpoint.port,
                name: name.into(),
                geo_country_code: None,
                geo_city: None,
                test_status: neko_domain::TestStatus::Unknown,
                latency_ms: None,
                speed_down_mbps: None,
                speed_up_mbps: None,
                traffic_up_total: 0,
                traffic_down_total: 0,
                sort_order,
                search_key: search_key.into(),
                update_rev: 1,
                measured_via_chain: false,
                unencrypted,
                test_degree: None,
                colo: None,
            },
            spec: draft.spec,
            compatibility: draft.compatibility,
            canonical_uri: draft.canonical_uri,
            dedupe_key: draft.dedupe_key,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SubscriptionReplaceResult {
    pub inserted: usize,
    pub updated: usize,
    pub removed: usize,
    pub revision: u64,
}

#[derive(Debug, Clone)]
pub struct SourceImportApplyResult {
    pub group_id: neko_domain::GroupId,
    pub group_created: bool,
    pub inserted: usize,
    pub duplicates: usize,
    pub revision: u64,
}
