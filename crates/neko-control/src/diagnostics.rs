use neko_domain::DiagnosticsSnapshot;
#[must_use]
pub fn empty(sing_box_version: Option<String>) -> DiagnosticsSnapshot {
    DiagnosticsSnapshot {
        catalog_size: 0,
        catalog_revision: 0,
        catalog_load_ms_last: 0,
        catalog_snapshot_bytes_last: 0,
        ui_rendered_rows_last: 0,
        dropped_or_coalesced_telemetry: 0,
        event_seq: 0,
        event_replay_size: 0,
        db_queue_depth: 0,
        runtime_restart_count: 0,
        runtime_readiness_failures: 0,
        parser_entries_seen: 0,
        parser_imported: 0,
        parser_invalid: 0,
        sing_box_version,
    }
}
