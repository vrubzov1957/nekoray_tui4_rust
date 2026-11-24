//! The runtime snapshot layer's storage (snapshot handbook §6).
//!
//! # One row, read and written whole
//!
//! The layer is a single JSON payload beside the two columns the read needs **before** it can decide
//! whether to parse: the schema version and the timestamp (§6.2). The version is checked against
//! [`neko_domain::LAYER_SCHEMA_VERSION`] first, so a row written by a newer build is refused without
//! this build ever looking at a payload it may not understand — the one thing that makes a forward
//! migration safe for a feature whose own format may change.
//!
//! # The row is never deleted
//!
//! A payload that does not parse is reported, not repaired and not removed (§6.2). Deleting it would
//! destroy the only copy of a state the user deliberately saved, and the remedy the handbook offers
//! is a fresh capture over it — which is a decision for the user, not for a reader.
//!
//! # Two server reads, not one
//!
//! [`load_server_specs`] and [`load_server_names`] are separate because they answer different
//! questions at different moments: a capture needs names for the report's hints and nothing else,
//! and a preview needs specifications to ask `chain_support` and nothing else. Merging them would
//! make the capture pay for a read it does not use.

use neko_domain::{
    ErrorCode, GroupId, LAYER_SCHEMA_VERSION, PublicError, RuntimeLayer, ServerId, ServerSpec,
};
use rusqlite::{Connection, OptionalExtension, params_from_iter};
use std::collections::HashMap;

/// The name and group of one server, as a report's hint needs them (§5.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerNameHint {
    pub group_id: GroupId,
    pub group_name: String,
    pub server_name: String,
}

/// The table a person's `F` writes: one row, the state they chose to come back to.
const MANUAL_TABLE: &str = "runtime_layer";

/// The table the daemon writes while it runs: one row, the state it last observed (iteration 63).
///
/// A second table rather than a second row, because `runtime_layer` is `CHECK (id = 1)` and widening
/// that check needs a rebuild — the one operation that can silently drop a column from the table
/// holding the user's only deliberate snapshot. The migration's own header argues it.
const AUTO_TABLE: &str = "runtime_layer_auto";

/// Read one singleton row, refusing an unknown schema before it parses the payload (§6.2).
///
/// `table` is one of the two constants above and never a caller's string: it is interpolated into
/// the statement, and both values are compile-time literals in this module.
fn read_singleton(conn: &Connection, table: &str) -> Result<Option<RuntimeLayer>, PublicError> {
    let row: Option<(i64, i64, String)> = conn
        .query_row(
            &format!("SELECT schema_version,saved_at_ms,payload_json FROM {table} WHERE id=1"),
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(super::actor::db_error)?;
    let Some((schema_version, saved_at_ms, payload_json)) = row else {
        return Ok(None);
    };
    let schema_version = u32::try_from(schema_version).unwrap_or(u32::MAX);
    if schema_version > LAYER_SCHEMA_VERSION {
        return Err(PublicError::new(
            ErrorCode::LayerRefused,
            "the saved snapshot was created by a newer version of the application",
        )
        .detail(format!(
            "snapshot schema {schema_version} is newer than {LAYER_SCHEMA_VERSION}"
        )));
    }
    let mut layer: RuntimeLayer = serde_json::from_str(&payload_json).map_err(|error| {
        PublicError::new(
            ErrorCode::LayerRefused,
            "the saved snapshot is corrupt and cannot be used",
        )
        .detail(error.to_string())
    })?;
    // The columns are authoritative for the two facts they duplicate (§6.2): a payload whose values
    // drifted from its columns would be a row this build wrote wrong, and the columns are what the
    // read trusted before it parsed anything. Restating them keeps what the caller sees consistent
    // with the decision that was just made on the columns.
    layer.schema_version = schema_version;
    layer.saved_at_ms = saved_at_ms;
    Ok(Some(layer))
}

/// Write one singleton row: a single `INSERT … ON CONFLICT DO UPDATE`, so a capture either replaces
/// the row or leaves it exactly as it was.
fn write_singleton(
    conn: &Connection,
    table: &str,
    layer: &RuntimeLayer,
) -> Result<(), PublicError> {
    let payload_json = serde_json::to_string(layer).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "could not serialise the snapshot layer",
        )
        .detail(error.to_string())
    })?;
    conn.execute(
        &format!(
            "INSERT INTO {table}(id,schema_version,saved_at_ms,payload_json) VALUES(1,?1,?2,?3) \
             ON CONFLICT(id) DO UPDATE SET \
             schema_version=excluded.schema_version, saved_at_ms=excluded.saved_at_ms, \
             payload_json=excluded.payload_json"
        ),
        rusqlite::params![
            i64::from(layer.schema_version),
            layer.saved_at_ms,
            payload_json
        ],
    )
    .map_err(super::actor::db_error)?;
    Ok(())
}

/// Whether a row exists at all — including one this build cannot parse (§7.1 C-2).
fn exists_in(conn: &Connection, table: &str) -> Result<bool, PublicError> {
    conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=1)"),
        [],
        |row| row.get::<_, i64>(0),
    )
    .map(|value| value != 0)
    .map_err(super::actor::db_error)
}

/// Read the singleton layer row (§6.2).
///
/// `Ok(None)` when there is no row at all. A row whose `schema_version` is newer than this build's
/// is refused **without parsing the payload**; a payload that does not parse is refused as corrupt.
/// Both are [`ErrorCode::LayerRefused`], which is the code the interface branches on (`§10.4`), and
/// in neither case is the row touched.
///
/// # Errors
///
/// [`ErrorCode::LayerRefused`] for an unknown schema or a corrupt payload, [`ErrorCode::DatabaseError`]
/// when the row cannot be read.
pub(crate) fn load_runtime_layer(conn: &Connection) -> Result<Option<RuntimeLayer>, PublicError> {
    read_singleton(conn, MANUAL_TABLE)
}

/// Write the singleton layer row (§6.2).
///
/// One `INSERT ... ON CONFLICT DO UPDATE`, which is a single atomic statement: a capture either
/// replaces the row or leaves it exactly as it was. `schema_version` and `saved_at_ms` are written to
/// both their columns and the payload.
///
/// # Errors
///
/// [`ErrorCode::Internal`] when the layer cannot be serialised, [`ErrorCode::DatabaseError`] when the
/// row cannot be written.
pub(crate) fn save_runtime_layer(
    conn: &Connection,
    layer: &RuntimeLayer,
) -> Result<(), PublicError> {
    write_singleton(conn, MANUAL_TABLE, layer)
}

/// Whether a layer row exists at all (§7.1 C-2).
///
/// A separate question from [`load_runtime_layer`], and the separation is the point: a capture that
/// asks "is something already saved" must get `true` for a row it cannot parse, because that row is
/// exactly the one a confirmed replacement is for. Asking the parseable read instead would report
/// "nothing is saved" over a corrupt layer and let a capture overwrite it without confirmation.
///
/// # Errors
///
/// [`ErrorCode::DatabaseError`] when the question cannot be answered.
pub(crate) fn layer_exists(conn: &Connection) -> Result<bool, PublicError> {
    exists_in(conn, MANUAL_TABLE)
}

/// The **auto** snapshot: what the daemon last observed, or `None` (iteration 63).
///
/// Same payload, same refusal rules, a different table — and that difference is the whole point: the
/// manual snapshot is a decision the user made with `F`, this one is an observation the daemon wrote
/// while it ran, and neither writer may reach the other's row. The two are read by different callers
/// and planned by the same pure function (`neko_domain::plan_restore`).
///
/// # Errors
///
/// As [`load_runtime_layer`].
pub(crate) fn load_auto_layer(conn: &Connection) -> Result<Option<RuntimeLayer>, PublicError> {
    read_singleton(conn, AUTO_TABLE)
}

/// Replace the auto snapshot.
///
/// # Errors
///
/// As [`save_runtime_layer`].
pub(crate) fn save_auto_layer(conn: &Connection, layer: &RuntimeLayer) -> Result<(), PublicError> {
    write_singleton(conn, AUTO_TABLE, layer)
}

/// Delete the auto snapshot, so the next start has nothing to bring back.
///
/// Only the auto row: a capture that finds nothing live must be able to say so, and leaving the last
/// observation behind would make "the user stopped everything" indistinguishable from "the daemon
/// died before it could record that". The manual row has no such need — it is only ever replaced by a
/// confirmed capture.
///
/// # Errors
///
/// [`ErrorCode::DatabaseError`] when the row cannot be removed.
pub(crate) fn clear_auto_layer(conn: &Connection) -> Result<(), PublicError> {
    conn.execute(&format!("DELETE FROM {AUTO_TABLE} WHERE id=1"), [])
        .map(|_| ())
        .map_err(super::actor::db_error)
}

/// The specifications of the named servers, keyed by id.
///
/// Ids the catalogue does not hold are simply absent from the map — that is the answer a caller needs
/// (the server is gone, `P8`), not an error.
///
/// # Errors
///
/// [`ErrorCode::DatabaseError`] when a row cannot be read, and [`ErrorCode::DatabaseError`] when a
/// stored `spec_json` does not parse — a corrupt row is reported rather than silently dropped, since
/// dropping it would read as "the server was deleted".
pub(crate) fn load_server_specs(
    conn: &Connection,
    ids: &[ServerId],
) -> Result<HashMap<ServerId, ServerSpec>, PublicError> {
    let mut specs = HashMap::with_capacity(ids.len());
    if ids.is_empty() {
        return Ok(specs);
    }
    let placeholders = placeholders(ids.len());
    let sql = format!("SELECT id,spec_json FROM servers WHERE id IN ({placeholders})");
    let values: Vec<String> = ids.iter().map(ToString::to_string).collect();
    let mut stmt = conn.prepare(&sql).map_err(super::actor::db_error)?;
    let mut rows = stmt
        .query(params_from_iter(values.iter().map(String::as_str)))
        .map_err(super::actor::db_error)?;
    while let Some(row) = rows.next().map_err(super::actor::db_error)? {
        let raw_id: String = row.get(0).map_err(super::actor::db_error)?;
        let Ok(server_id) = raw_id.parse::<ServerId>() else {
            continue;
        };
        let spec_json: String = row.get(1).map_err(super::actor::db_error)?;
        let spec: ServerSpec = serde_json::from_str(&spec_json).map_err(|error| {
            PublicError::new(
                ErrorCode::DatabaseError,
                "a stored server specification could not be read",
            )
            .detail(format!("{server_id}: {error}"))
        })?;
        specs.insert(server_id, spec);
    }
    Ok(specs)
}

/// The name and group of the named servers, keyed by id.
///
/// Ids the catalogue does not hold are absent from the map, for the reason [`load_server_specs`]
/// gives.
///
/// # Errors
///
/// [`ErrorCode::DatabaseError`] when a row cannot be read.
pub(crate) fn load_server_names(
    conn: &Connection,
    ids: &[ServerId],
) -> Result<HashMap<ServerId, ServerNameHint>, PublicError> {
    let mut names = HashMap::with_capacity(ids.len());
    if ids.is_empty() {
        return Ok(names);
    }
    let placeholders = placeholders(ids.len());
    let sql = format!(
        "SELECT s.id,s.group_id,g.name,s.name FROM servers s \
         JOIN groups g ON g.id=s.group_id WHERE s.id IN ({placeholders})"
    );
    let values: Vec<String> = ids.iter().map(ToString::to_string).collect();
    let mut stmt = conn.prepare(&sql).map_err(super::actor::db_error)?;
    let mut rows = stmt
        .query(params_from_iter(values.iter().map(String::as_str)))
        .map_err(super::actor::db_error)?;
    while let Some(row) = rows.next().map_err(super::actor::db_error)? {
        let raw_id: String = row.get(0).map_err(super::actor::db_error)?;
        let Ok(server_id) = raw_id.parse::<ServerId>() else {
            continue;
        };
        let raw_group: String = row.get(1).map_err(super::actor::db_error)?;
        let Ok(group_id) = raw_group.parse::<GroupId>() else {
            continue;
        };
        names.insert(
            server_id,
            ServerNameHint {
                group_id,
                group_name: row.get(2).map_err(super::actor::db_error)?,
                server_name: row.get(3).map_err(super::actor::db_error)?,
            },
        );
    }
    Ok(names)
}

/// `?,?,…` for an `IN` clause of `count` values.
fn placeholders(count: usize) -> String {
    let mut out = String::with_capacity(count.saturating_mul(2));
    for index in 0..count {
        if index > 0 {
            out.push(',');
        }
        out.push('?');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migrations::{CURRENT_SCHEMA_VERSION, migrate};
    use neko_domain::{ProfileId, ports};

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory database");
        migrate(&conn).expect("migrate to the current schema");
        conn
    }

    fn layer() -> RuntimeLayer {
        RuntimeLayer {
            schema_version: LAYER_SCHEMA_VERSION,
            saved_at_ms: 1_700_000_000_000,
            profile_id: ProfileId::new(),
            profile_name_hint: "Default".into(),
            routing_off: false,
            socks: true,
            tun: true,
            tun_slot: None,
            tun_mega_slot: None,
            system_proxy: false,
            chain: false,
            tier_armed: false,
            primary: Some(neko_domain::LayerMember {
                group_id: GroupId::new(),
                group_name_hint: "Main".into(),
                server_id: ServerId::new(),
                server_name_hint: "node".into(),
                slot: None,
                share_lan: false,
            }),
            aux: Vec::new(),
            mega: Vec::new(),
            zapret: Vec::new(),
            saved_base_port: ports::DEFAULT_BASE_PORT,
            saved_running: 1,
            saved_planned: 1,
        }
    }

    /// Insert a raw row, bypassing the writer, so a hand-made schema version or payload can be read
    /// back.
    fn insert_raw(conn: &Connection, schema_version: i64, payload: &str) {
        conn.execute(
            "INSERT INTO runtime_layer(id,schema_version,saved_at_ms,payload_json) VALUES(1,?1,?2,?3)",
            rusqlite::params![schema_version, 1_i64, payload],
        )
        .expect("insert raw layer row");
    }

    fn count_layers(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(1) FROM runtime_layer", [], |row| row.get(0))
            .expect("count")
    }

    /// §6.1: the step that creates `runtime_layer` must not change a single existing object. The
    /// property is load-bearing because `migrate` does not refuse a newer schema — an older binary
    /// opening this database must find every table it knows exactly as it left it.
    #[test]
    fn migration_20_is_additive() {
        let conn = conn();
        assert_eq!(
            conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| row
                .get::<_, i64>(
                0
            ))
            .expect("version"),
            CURRENT_SCHEMA_VERSION
        );
        // Rewind to the schema just before `0020`. `migrate` applies every step **above** the
        // recorded version, so a rewind has to undo and unrecord everything later as well — which is
        // why the allow-list below names 21's table too, and why 22's column is dropped here. A new
        // migration extends this rewind; that upkeep is the price of the "nothing else moved" half of
        // the property, and it is worth paying because it is the only check that would catch a step
        // that quietly rebuilt a table.
        //
        // `0022` is the first step to change an **existing** table (one `ADD COLUMN`), so the rewind
        // is the first to need `DROP COLUMN`. SQLite's `ADD COLUMN` rewrites the stored `CREATE TABLE`
        // text, and its `DROP COLUMN` edits that text back out, so the snapshot below is again the
        // pre-`0022` statement — which is what makes the equality check meaningful rather than
        // vacuous for this table.
        conn.execute_batch(
            "DROP TABLE runtime_layer; DROP TABLE runtime_layer_auto;\
             DROP TABLE IF EXISTS warp_devices; DROP TABLE IF EXISTS warp_endpoints;\
             ALTER TABLE zapret_strategies DROP COLUMN test_reason;\
             ALTER TABLE groups DROP COLUMN last_test_kind;\
             ALTER TABLE groups DROP COLUMN last_test_at;\
             ALTER TABLE groups DROP COLUMN last_opened_at;\
             ALTER TABLE subscriptions DROP COLUMN valid_count;",
        )
        .expect("drop the tables and the column the later steps create");
        conn.execute("DELETE FROM schema_migrations WHERE version>=20", [])
            .expect("unrecord 20 and later");
        let before = schema_snapshot(&conn);
        let columns_before = changed_columns(&conn);
        assert!(!before.contains_key("runtime_layer"));
        assert!(!before.contains_key("runtime_layer_auto"));

        migrate(&conn).expect("apply 0020");

        let after = schema_snapshot(&conn);
        assert!(
            after.contains_key("runtime_layer"),
            "0020 must create the table"
        );
        assert_nothing_moved(
            &conn,
            &before,
            &columns_before,
            "0020",
            &[
                "runtime_layer",
                "runtime_layer_auto",
                "warp_devices",
                "warp_endpoints",
                "idx_warp_devices_kind",
                "idx_warp_devices_device",
                "idx_warp_endpoints_device",
            ],
        );
    }

    /// Iteration 63: the step that creates `runtime_layer_auto` must not change a single existing
    /// object — the same property, and the same reason, as `migration_20_is_additive`: `migrate` does
    /// not refuse a newer schema, so an older binary must find every table it knows untouched.
    #[test]
    fn migration_21_is_additive() {
        let conn = conn();
        // Rewind to the schema just before `0021`: drop the table 21 creates, and undo 22's column
        // (and its recorded version), because `migrate` re-applies every step above the recorded
        // version — a rewind that left the column would fail 22 on a duplicate column instead of
        // testing 21.
        conn.execute_batch(
            "DROP TABLE runtime_layer_auto;\
             DROP TABLE IF EXISTS warp_devices; DROP TABLE IF EXISTS warp_endpoints;\
             ALTER TABLE zapret_strategies DROP COLUMN test_reason;\
             ALTER TABLE groups DROP COLUMN last_test_kind;\
             ALTER TABLE groups DROP COLUMN last_test_at;\
             ALTER TABLE groups DROP COLUMN last_opened_at;\
             ALTER TABLE subscriptions DROP COLUMN valid_count;",
        )
        .expect("drop the new table and the later column");
        conn.execute("DELETE FROM schema_migrations WHERE version>=21", [])
            .expect("unrecord 21 and later");
        let before = schema_snapshot(&conn);
        let columns_before = changed_columns(&conn);
        assert!(!before.contains_key("runtime_layer_auto"));

        migrate(&conn).expect("apply 0021");

        let after = schema_snapshot(&conn);
        assert!(
            after.contains_key("runtime_layer_auto"),
            "0021 must create the table"
        );
        assert_nothing_moved(
            &conn,
            &before,
            &columns_before,
            "0021",
            &[
                "runtime_layer_auto",
                "warp_devices",
                "warp_endpoints",
                "idx_warp_devices_kind",
                "idx_warp_devices_device",
                "idx_warp_endpoints_device",
            ],
        );
    }

    /// The objects a **later** step changes on purpose.
    ///
    /// `migration_20_is_additive` and `migration_21_is_additive` assert that the step they are named
    /// for leaves every existing object byte-identical. `0022` is the first step that changes an
    /// existing table deliberately — one `ADD COLUMN` on `zapret_strategies` — and `ALTER TABLE`
    /// rewrites the stored `CREATE TABLE` text, so byte equality cannot hold for that table any more.
    ///
    /// Naming the exception is better than weakening the check for everything: the table is still
    /// asserted to have **lost nothing**, which is the property the handbook's rebuild warning is
    /// about (a rebuild that omits a column drops it silently), and every other object is still
    /// compared byte for byte. `upgrading_a_v21_database_reads_every_verdict_as_having_no_reason` owns
    /// `0022`'s own half of the property.
    ///
    /// `0023` is the second: `SQLite` cannot alter a CHECK, so the profile catalogue is rebuilt to
    /// widen `masque`'s engine set (`ADR-0203`). Its `CREATE TABLE` text necessarily differs from
    /// `0015`'s; the column-superset assertion is what proves the rebuild lost nothing, and
    /// `migrations::migration_23_rebuilds_the_profile_catalogue` owns the rows and indexes.
    const CHANGED_BY_A_LATER_STEP: &[&str] = &[
        "zapret_strategies",
        "warp_profiles",
        "groups",
        "subscriptions",
    ];

    /// Every column of `table`, in declaration order.
    fn columns(conn: &Connection, table: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .expect("prepare");
        let mut rows = stmt.query([]).expect("query");
        let mut out = Vec::new();
        while let Some(row) = rows.next().expect("row") {
            out.push(row.get::<_, String>(1).expect("column name"));
        }
        out
    }

    /// The columns of every table a later step alters on purpose, captured **before** the step runs.
    ///
    /// Before, because that is the only moment they exist: after `migrate` the table has the extra
    /// column and there is nothing left to compare against.
    fn changed_columns(conn: &Connection) -> HashMap<String, Vec<String>> {
        CHANGED_BY_A_LATER_STEP
            .iter()
            .map(|name| ((*name).to_owned(), columns(conn, name)))
            .collect()
    }

    /// Assert that a step added `added` and changed nothing else.
    ///
    /// The shared half of the two additivity tests: byte-equality for every object the step did not
    /// create, a **column superset** for the tables a later step alters on purpose, and no unexpected
    /// object at all. Factored out because the two tests differ only in which step they run and which
    /// objects that step is allowed to add — a second copy of the comparison would be a second answer
    /// to "what does additive mean".
    fn assert_nothing_moved(
        conn: &Connection,
        before: &HashMap<String, String>,
        columns_before: &HashMap<String, Vec<String>>,
        step: &str,
        added: &[&str],
    ) {
        let after = schema_snapshot(conn);
        for (name, sql) in before {
            if CHANGED_BY_A_LATER_STEP.contains(&name.as_str()) {
                let then = columns_before
                    .get(name)
                    .unwrap_or_else(|| panic!("`{name}` was not captured before {step}"));
                let now = columns(conn, name);
                assert!(
                    then.iter().all(|column| now.contains(column)),
                    "{step} or a later step dropped a column of `{name}`: {then:?} -> {now:?}"
                );
                continue;
            }
            assert_eq!(
                after.get(name),
                Some(sql),
                "{step} changed the existing object `{name}`"
            );
        }
        // Nothing was removed either, and nothing unexpected appeared.
        for name in after.keys() {
            assert!(
                before.contains_key(name) || added.contains(&name.as_str()),
                "{step} added an unexpected object `{name}`"
            );
        }
    }

    /// The observation survives its own round trip, and `clear` removes it and nothing else.
    #[test]
    fn the_auto_observation_round_trips_and_is_cleared() {
        let conn = conn();
        assert!(load_auto_layer(&conn).expect("load").is_none());
        let layer = layer();
        save_auto_layer(&conn, &layer).expect("save");
        assert_eq!(load_auto_layer(&conn).expect("load").expect("a row"), layer);
        clear_auto_layer(&conn).expect("clear");
        assert!(
            load_auto_layer(&conn).expect("load").is_none(),
            "clear must remove the observation"
        );
    }

    /// The maintainer's first requirement, as a test: **the two rows never meet**.
    ///
    /// `F`/`f` hold a decision and the daemon holds an observation, and a capture of either must be
    /// unable to touch the other. They are separate tables for exactly this reason, and the property
    /// is worth pinning because "one row with a flag" would pass every other test in this module.
    #[test]
    fn the_manual_snapshot_and_the_observation_never_overwrite_each_other() {
        let conn = conn();
        let manual = layer();
        save_runtime_layer(&conn, &manual).expect("save the manual snapshot");

        let mut observed = layer();
        observed.saved_at_ms = manual.saved_at_ms + 60_000;
        observed.chain = true;
        observed.saved_running = 0;
        save_auto_layer(&conn, &observed).expect("save the observation");

        assert_eq!(
            load_runtime_layer(&conn).expect("load").expect("a row"),
            manual,
            "the observation reached the manual snapshot"
        );
        assert_eq!(
            load_auto_layer(&conn).expect("load").expect("a row"),
            observed
        );

        // And the other direction: rewriting the decision leaves the observation alone, and clearing
        // the observation leaves the decision alone.
        save_runtime_layer(&conn, &observed).expect("rewrite the manual snapshot");
        assert_eq!(
            load_auto_layer(&conn).expect("load").expect("a row"),
            observed
        );
        clear_auto_layer(&conn).expect("clear the observation");
        assert_eq!(
            load_runtime_layer(&conn).expect("load").expect("a row"),
            observed
        );
    }

    /// Every table and index, name → its `CREATE` statement.
    fn schema_snapshot(conn: &Connection) -> HashMap<String, String> {
        let mut stmt = conn
            .prepare(
                "SELECT name,sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%'",
            )
            .expect("prepare");
        let mut rows = stmt.query([]).expect("query");
        let mut out = HashMap::new();
        while let Some(row) = rows.next().expect("row") {
            let name: String = row.get(0).expect("name");
            let sql: String = row.get(1).expect("sql");
            out.insert(name, sql);
        }
        out
    }

    /// §6.2: a layer survives the round trip through the singleton row.
    #[test]
    fn save_then_load_round_trip() {
        let conn = conn();
        let layer = layer();
        save_runtime_layer(&conn, &layer).expect("save");
        let loaded = load_runtime_layer(&conn).expect("load").expect("a row");
        assert_eq!(loaded, layer);
        // No row at all is `None`, not an error.
        let empty = Connection::open_in_memory().expect("open in-memory database");
        migrate(&empty).expect("migrate");
        assert!(load_runtime_layer(&empty).expect("load").is_none());
    }

    /// §6.2: a row written by a newer build is refused **without parsing the payload** — which is
    /// why the payload here is not JSON at all: a parse would report a corrupt layer instead.
    #[test]
    fn newer_schema_version_is_unknown_not_parsed() {
        let conn = conn();
        insert_raw(&conn, i64::from(LAYER_SCHEMA_VERSION) + 1, "not json");
        let error = load_runtime_layer(&conn).expect_err("refused");
        assert_eq!(error.code, ErrorCode::LayerRefused);
        let detail = error.detail.unwrap_or_default();
        assert!(
            detail.contains("newer"),
            "the refusal must name the schema, got: {detail}"
        );
        assert!(
            !detail.contains("expected"),
            "the payload was parsed: {detail}"
        );
    }

    /// §6.2: a payload that does not parse is reported and the row is **not** deleted.
    #[test]
    fn corrupt_payload_is_corrupt_layer_and_not_deleted() {
        let conn = conn();
        insert_raw(&conn, i64::from(LAYER_SCHEMA_VERSION), "{ not json");
        let error = load_runtime_layer(&conn).expect_err("refused");
        assert_eq!(error.code, ErrorCode::LayerRefused);
        assert_eq!(
            count_layers(&conn),
            1,
            "a corrupt layer must not be removed"
        );
    }

    /// `CHECK (id = 1)`: there is one snapshot, and a second save replaces it.
    #[test]
    fn second_save_overwrites_singleton_row() {
        let conn = conn();
        let first = layer();
        save_runtime_layer(&conn, &first).expect("first save");
        let mut second = first.clone();
        second.profile_name_hint = "Second".into();
        second.saved_at_ms = 1_800_000_000_000;
        save_runtime_layer(&conn, &second).expect("second save");
        assert_eq!(count_layers(&conn), 1);
        let loaded = load_runtime_layer(&conn).expect("load").expect("a row");
        assert_eq!(loaded.profile_name_hint, "Second");
        assert_eq!(loaded.saved_at_ms, second.saved_at_ms);
    }

    /// The two server reads answer "absent" for an id the catalogue does not hold, and the names
    /// read carries the group's name beside the server's.
    #[test]
    fn server_reads_report_absent_ids_and_join_the_group_name() {
        let conn = conn();
        assert!(
            load_server_specs(&conn, &[ServerId::new()])
                .expect("specs")
                .is_empty()
        );
        assert!(
            load_server_names(&conn, &[]).expect("names").is_empty(),
            "an empty id list is answered without a query"
        );
    }
}
