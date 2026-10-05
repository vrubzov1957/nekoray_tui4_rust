//! Persistence for the WARP subsystem's state, and for the one SOCKS row it owns.
//!
//! # What is here, and why it is not in `actor.rs`
//!
//! Two things, and both are the subsystem's **contract** rather than a row shape:
//!
//! * [`WarpPersistedState`] — the single `warp_state` row (handbook §8.2, `ADR-0080` decision 3). It
//!   is read and written whole, like `dns_journal`, because `warp_server_id` and `previous_primary`
//!   are a pair that must not be half-written: §7.3 п.4 is write-ahead, so a save path that wrote one
//!   column per call would leave a window in which Primary is the WARP row and there is nothing
//!   recorded to go back to.
//! * [`ensure_row`] — the only writer of WARP's SOCKS row. Handbook §11.3 requires the row to be
//!   created on `up`, recreated when the user deletes it, and *brought back to the contract* when
//!   the user edits its port. A single owner of that contract is what makes those three the same
//!   operation; a service that patched the row through the generic update path would have two
//!   writers, and the second would be the one that drifts.
//!
//! # No secret comes near this module
//!
//! The account lives in `{data_dir}/warp/account.json` at mode 0600 and reaches neither `SQLite`, nor a
//! backup, nor an export, nor the journal (rules §22.11/§22.12). `device_id` is the one device field
//! kept here, because it is the non-secret half that `doctor` and `forget` name; the token that would
//! let anybody *use* that device is not in this repository, not in this table, and not in any test
//! fixture.

use crate::actor::{check_revision, db_error, invalid_db, parse_id};
use crate::catalog::StoredServer;
use crate::migrations::now_ms;
use neko_domain::{
    Endpoint, ErrorCode, GroupId, PublicError, RuntimeCompatibility, ServerDraft, ServerId,
    ServerSpec, SocksSpec, SocksVersion, SourceKind, SourceMeta, warp::WARP_ROW_NAME,
};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};

/// The whole of `warp_state` (handbook §8.2).
///
/// `#[derive(Default)]` is the state a machine with no WARP files is in, and every field of it is
/// `None`/`0` — which is why [`crate::actor::DbHandle::load_warp_state`] can answer for a database
/// whose row has never been written by this code without a separate "absent" type: the migration
/// seeds the row, and the read never has to invent one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WarpPersistedState {
    /// Bumped by the writer on every change, so a reader can tell a fresh state from a stale one.
    pub generation: u64,
    /// When the user accepted Cloudflare's terms. `None` is what makes `w` refuse with
    /// `WarpTosRequired` before it tries anything (handbook §7.3 п.1).
    pub tos_accepted_at: Option<i64>,
    /// **Справочно** (§8.2): this column does not decide the phase. `Absent` is derived from
    /// `account.json` (see `WarpSnapshot::is_absent_without_account`), so a backup restored onto a
    /// machine with no account file carries this timestamp and is still `Absent` — which is correct.
    pub registered_at: Option<i64>,
    /// The non-secret device identifier, for `doctor` and `forget`.
    pub device_id: Option<String>,
    pub preferred_variant: Option<String>,
    /// The variant that last reached `warp=on|plus`. §7.2 tries it before the untried ones.
    pub last_ok_variant: Option<String>,
    /// The last probe, as [`neko_domain::warp::WarpProbeReport`] JSON. Already redacted at the point
    /// it was produced (handbook §15.2), so the row cannot become a leak path.
    pub last_probe_json: Option<String>,
    /// The SOCKS row in the `WARP` group. No foreign key on purpose (§8.2): the user may delete that
    /// row, and the next `up` heals it.
    pub warp_server_id: Option<ServerId>,
    /// Write-ahead record of the Primary that was replaced (§7.3 п.4). Never the WARP row itself.
    pub previous_primary: Option<ServerId>,
}

/// The result of [`ensure_row`]: the row's id, and what had to be done to get there.
///
/// `created` and `repaired` are separate because they answer different questions for `doctor` and
/// for the report: `created` means "there was no row" (the common first `w`), `repaired` means "the
/// user's edit had to be undone" (the rare one, and the one worth telling somebody about).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarpRowEnsure {
    pub server_id: ServerId,
    pub group_id: GroupId,
    pub created: bool,
    pub repaired: bool,
}

/// The row `warp_state` reads, or an error that says the row is missing.
///
/// `query_row` rather than `optional`, deliberately: the migration seeds `warp_state`, so a missing
/// row means the database is damaged, and reporting that as a `NotFound` about *WARP* would send the
/// user looking for an account that is not the problem.
fn row_state(conn: &Connection) -> Result<WarpPersistedState, PublicError> {
    conn.query_row(
        "SELECT generation,tos_accepted_at,registered_at,device_id,preferred_variant,\
         last_ok_variant,last_probe_json,warp_server_id,previous_primary FROM warp_state WHERE id=1",
        [],
        |row| {
            Ok(WarpPersistedState {
                generation: u64::try_from(row.get::<_, i64>(0)?).unwrap_or_default(),
                tos_accepted_at: row.get(1)?,
                registered_at: row.get(2)?,
                device_id: row.get(3)?,
                preferred_variant: row.get(4)?,
                last_ok_variant: row.get(5)?,
                last_probe_json: row.get(6)?,
                warp_server_id: row.get::<_, Option<String>>(7)?.map(parse_id).transpose()?,
                previous_primary: row.get::<_, Option<String>>(8)?.map(parse_id).transpose()?,
            })
        },
    )
    .map_err(db_error)
}

/// Read the singleton row.
pub(crate) fn load_warp_state(conn: &Connection) -> Result<WarpPersistedState, PublicError> {
    row_state(conn)
}

/// Write the singleton row, whole.
///
/// A single `UPDATE` rather than a statement per column: the whole point of the shape is that
/// `warp_server_id` and `previous_primary` move together (§7.3 п.4/п.5). The generation is written
/// by the caller, because "this is the Nth change" is a fact about the transition and not about the
/// columns.
pub(crate) fn save_warp_state(
    conn: &Connection,
    state: &WarpPersistedState,
) -> Result<(), PublicError> {
    conn.execute(
        "UPDATE warp_state SET generation=?1,tos_accepted_at=?2,registered_at=?3,device_id=?4,\
         preferred_variant=?5,last_ok_variant=?6,last_probe_json=?7,warp_server_id=?8,\
         previous_primary=?9,updated_at=?10 WHERE id=1",
        params![
            i64::try_from(state.generation).unwrap_or(i64::MAX),
            state.tos_accepted_at,
            state.registered_at,
            state.device_id,
            state.preferred_variant,
            state.last_ok_variant,
            state.last_probe_json,
            state.warp_server_id.map(|id| id.to_string()),
            state.previous_primary.map(|id| id.to_string()),
            now_ms(),
        ],
    )
    .map_err(db_error)?;
    Ok(())
}

/// Bring WARP's SOCKS row to its contract, creating it when it is gone.
///
/// `port` is the WARP port computed by `neko_domain::ports::warp_port` (rule §22.19) — the caller
/// passes it because the port block moves with `NEKOTUI_BASE_PORT`, and a store that computed it
/// would need a second copy of that rule.
///
/// # Errors
///
/// * [`ErrorCode::NotFound`] when `group_name` does not exist, and [`ErrorCode::InvalidArgument`]
///   when it exists and is not a group servers may live in. WARP's own group is `Manual`, and a
///   `zapret` group is another subsystem's storage partition — refusing it is what keeps `ensure_row`
///   from turning into "put a server into whatever group has this name".
/// * [`ErrorCode::StaleRevision`] when `expected_revision` no longer matches, which is the ordinary
///   concurrent-edit answer and the reason `up` retries like every other write in the product.
/// * [`ErrorCode::DatabaseError`] when a row exists but its `spec_json` cannot be read as a SOCKS
///   spec — a row the user replaced with something else under WARP's name is *their* row, and this
///   refuses rather than overwrites.
pub(crate) fn ensure_row(
    conn: &Connection,
    group_id: GroupId,
    expected_revision: u64,
    port: u16,
) -> Result<WarpRowEnsure, PublicError> {
    let kind: String = conn
        .query_row(
            "SELECT kind FROM groups WHERE id=?1",
            [group_id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?
        .ok_or_else(|| {
            PublicError::new(
                ErrorCode::NotFound,
                format!("group {group_id} does not exist"),
            )
        })?;
    if kind != "manual" && kind != "subscription" {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the WARP row must live in a group servers can live in",
        )
        .detail(format!(
            "group {group_id} has kind {kind:?}; the WARP group is created as `manual` and a \
             `zapret` group is another subsystem's storage"
        )));
    }

    // Read the revision *after* the kind: the write below takes its own check, and reading it first
    // would report a stale revision for a group that does not exist.
    let _ = check_revision(conn, group_id, expected_revision)?;

    if let Some((existing_id, existing_spec)) = find_row(conn, group_id)? {
        if matches_contract(&existing_spec, port) {
            return Ok(WarpRowEnsure {
                server_id: existing_id,
                group_id,
                created: false,
                repaired: false,
            });
        }
        repair_row(conn, group_id, existing_id, expected_revision, port)?;
        return Ok(WarpRowEnsure {
            server_id: existing_id,
            group_id,
            created: false,
            repaired: true,
        });
    }

    let tx = conn.unchecked_transaction().map_err(db_error)?;
    let stored = warp_server(group_id, port);
    crate::actor::insert_server(&tx, &stored)?;
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now_ms(), group_id.to_string()],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(WarpRowEnsure {
        server_id: stored.summary.id,
        group_id,
        created: true,
        repaired: false,
    })
}

/// The row WARP owns, if the group still has one: its id and its spec, and nothing else.
///
/// Matched by **name**, not by id: the whole point is to heal a row the user deleted and to find a
/// row whose id was lost from `warp_state`, and an id match would fail at exactly the moment the
/// repair is needed. The name is a constant (`WARP_ROW_NAME`), so the match cannot drift into
/// picking up somebody else's row — and if the user renamed it, the answer is "create it again",
/// which is the contract rather than an error.
///
/// Only the id and the spec come back, because only they are facts about the stored row: a
/// `StoredServer` rebuilt here would carry summary fields this function has not read, and a
/// half-true row is how a repair ends up writing values nobody asked for.
fn find_row(
    conn: &Connection,
    group_id: GroupId,
) -> Result<Option<(ServerId, ServerSpec)>, PublicError> {
    let found: Option<(String, String)> = conn
        .query_row(
            "SELECT id,spec_json FROM servers WHERE group_id=?1 AND name=?2",
            params![group_id.to_string(), WARP_ROW_NAME],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(db_error)?;
    let Some((id, spec_json)) = found else {
        return Ok(None);
    };
    let spec: ServerSpec = serde_json::from_str(&spec_json).map_err(|error| {
        db_error(invalid_db(format!(
            "the WARP row's spec_json could not be read: {error}"
        )))
    })?;
    if !matches!(spec, ServerSpec::Socks(_)) {
        return Err(db_error(invalid_db("the WARP row is not a SOCKS row")));
    }
    Ok(Some((parse_id(id).map_err(db_error)?, spec)))
}

/// Whether the found row already says what `ensure_row` is here to make it say.
fn matches_contract(spec: &ServerSpec, port: u16) -> bool {
    matches!(
        spec,
        ServerSpec::Socks(spec)
            if spec.endpoint.host == "127.0.0.1"
                && spec.endpoint.port == port
                && spec.version == SocksVersion::V5
                && spec.username.is_none()
                && spec.password.is_none()
    )
}

/// Put the row back to the contract, keeping its id, its traffic counters and its position.
///
/// Traffic is the reason this is an `UPDATE` and not a delete-and-insert: the row is an ordinary
/// server, so it has been used by an AUX listener (`+`/`Shift+N`, W9) and its counters are the only
/// record that it was. Rebuilding the row would zero them, and the audit trail would show a WARP
/// tunnel that never carried a byte.
fn repair_row(
    conn: &Connection,
    group_id: GroupId,
    found: ServerId,
    expected_revision: u64,
    port: u16,
) -> Result<(), PublicError> {
    let tx = conn.unchecked_transaction().map_err(db_error)?;
    check_revision(&tx, group_id, expected_revision)?;
    let spec_json = serde_json::to_string(&warp_server(group_id, port).spec).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "could not serialize the WARP SOCKS spec",
        )
        .detail(error.to_string())
    })?;
    tx.execute(
        "UPDATE servers SET address='127.0.0.1',port=?1,spec_json=?2,update_rev=update_rev+1,\
         updated_at=?3 WHERE id=?4",
        params![i64::from(port), spec_json, now_ms(), found.to_string()],
    )
    .map_err(db_error)?;
    // Only a write to the group bumps its revision, and a repair that changed the row *is* a write
    // to the group's content — so a caller holding the pre-repair revision must be told.
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now_ms(), group_id.to_string()],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(())
}

/// The SOCKS row this subsystem owns, as a `StoredServer` ready to insert.
///
/// Built by a function rather than spelled out at the call site because the row's **contract** is the
/// thing being asserted here: loopback, the computed WARP port, SOCKS v5, no credentials, and a
/// `dedupe_key` that no subscription could collide with. A SOCKS row with a username would send the
/// sidecar's authentication somewhere nobody configured.
fn warp_server(group_id: GroupId, port: u16) -> StoredServer {
    let draft = ServerDraft {
        name: WARP_ROW_NAME.to_owned(),
        spec: ServerSpec::Socks(SocksSpec {
            endpoint: Endpoint {
                host: "127.0.0.1".to_owned(),
                port,
            },
            version: SocksVersion::V5,
            username: None,
            password: None,
            source: SourceMeta {
                source_kind: SourceKind::Manual,
                source_name: None,
                imported_at_ms: now_ms(),
                // `Uri` is what every other hand-built spec in the workspace records, and the field
                // answers "which parser produced this", not "was a parser involved" — the row was
                // typed out, which is the same answer.
                original_format: neko_domain::ImportFormat::Uri,
            },
        }),
        compatibility: RuntimeCompatibility::Supported,
        canonical_uri: None,
        dedupe_key: warp_dedupe_key(port),
    };
    StoredServer::from_draft(ServerId::new(), group_id, 0, draft)
}

/// The dedupe key of the WARP row.
///
/// Namespace-qualified so `dedupe_group` cannot merge it with a user's own `socks://127.0.0.1:2096`
/// row — they are different things that happen to share an address, and a merge would delete one of
/// them. It includes the port so a move of the block is a different key, matching the row-rebuild
/// rather than reusing the old row at the old address.
fn warp_dedupe_key(port: u16) -> String {
    format!("warp:sidecar:socks:127.0.0.1:{port}")
}

/// Read every stored field back out, for `forget`'s "clear the columns" step.
///
/// A single `UPDATE` that names every column rather than a struct the caller fills in: the point is
/// to clear **all** of them, and a `WarpPersistedState { generation, ..Default }` at the call site
/// silently keeps whatever the struct is given — so a column added to the table next year would
/// survive a `forget` and then be read as evidence of a registration that no longer exists.
pub(crate) fn clear_warp_state(conn: &Connection, generation: u64) -> Result<(), PublicError> {
    conn.execute(
        "UPDATE warp_state SET generation=?1,tos_accepted_at=NULL,registered_at=NULL,\
         device_id=NULL,preferred_variant=NULL,last_ok_variant=NULL,last_probe_json=NULL,\
         warp_server_id=NULL,previous_primary=NULL,updated_at=?2 WHERE id=1",
        params![i64::try_from(generation).unwrap_or(i64::MAX), now_ms()],
    )
    .map_err(db_error)?;
    Ok(())
}

/// Whether any of `candidates` is still a row in the catalog.
///
/// The question `warp down` and `forget` must ask before restoring `previous_primary`: the id in
/// `warp_state` is not a foreign key (§8.2), so the row may be gone, and restoring it would ask the
/// runtime to apply a plan naming a server that does not exist.
pub(crate) fn any_survives(
    conn: &Connection,
    candidates: &[ServerId],
) -> Result<bool, PublicError> {
    let Some(first) = candidates.first() else {
        return Ok(false);
    };
    let rest: Vec<String> = candidates.iter().skip(1).map(ToString::to_string).collect();
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM servers WHERE id IN ({}))",
        std::iter::repeat_n("?", candidates.len())
            .collect::<Vec<_>>()
            .join(",")
    );
    let mut bound: Vec<String> = Vec::with_capacity(candidates.len());
    bound.push(first.to_string());
    bound.extend(rest);
    conn.query_row(&sql, params_from_iter(bound.iter()), |row| row.get(0))
        .map_err(db_error)
}
