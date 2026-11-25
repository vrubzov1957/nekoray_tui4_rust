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
mod tests;
