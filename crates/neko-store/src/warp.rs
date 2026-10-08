//! Persistence for the WARP subsystem's state, and for the one node row it owns.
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
//! * [`insert_warp_node`] — the only writer of a WARP node row (self-contained, `ADR-0117`). Handbook §11.3 requires the
//!   row to be created on the first connect, recreated when the user deletes it, and *brought back to
//!   the contract* when the user edits it. A single owner of that contract is what makes those three
//!   the same operation; a service that patched the row through the generic update path would have
//!   two writers, and the second would be the one that drifts. One profile, one row, one port — the
//!   per-profile pivot (`ADR-0112`), which is what lets a WARP node be an ordinary server row.
//!
//! # The row is a node, and the node is the tunnel
//!
//! `ADR-0113` moved this module's row off `ServerSpec::Socks` and onto `ServerSpec::Wgx`/`Mu`. That
//! is not a rename: the old shape said the node **was** the sidecar, so the `address` column, the
//! `search_key`, the geo lookup and the tester all pointed at `127.0.0.1` and measured loopback.
//! The node is now the tunnel — `WarpNodeSpec::tunnel` is what [`ServerSpec::endpoint`] answers and
//! what the user reads — while `WarpNodeSpec::sidecar` is the loopback address the plan dials. This
//! module keeps the two consistent; it does not decide either one.
//!
//! # No secret comes near this module
//!
//! The account lives in `{data_dir}/warp/account.json` at mode 0600 and reaches neither `SQLite`, nor a
//! backup, nor an export, nor the journal (rules §22.11/§22.12). `device_id` is the one device field
//! kept here, because it is the non-secret half that `doctor` and `forget` name; the token that would
//! let anybody *use* that device is not in this repository, not in this table, and not in any test
//! fixture.

use crate::actor::{backend_to_db, check_revision, db_error, parse_id, protocol_to_db};
use crate::catalog::StoredServer;
use crate::migrations::now_ms;
use neko_domain::{
    ErrorCode, GroupId, PublicError, RuntimeCompatibility, ServerDraft, ServerId, ServerSpec,
    warp::{WarpProfileSource, WarpTunnelKind},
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

/// Write **one** self-contained WARP node row (`ADR-0117`).
///
/// The old contract machinery is gone: nothing is reconciled, no sidecar port is stored, and
/// there is no per-profile healing. The `a` modal builds the **whole** spec - credentials inside, the
/// same rule every ordinary protocol follows - names it, and writes it once, here. A re-acquisition
/// under the same dedupe key updates the row **in place** (keeping its id, its traffic counters and
/// its position), and a row that already says exactly what this call would write is returned
/// untouched, without bumping the group's revision.
///
/// # Errors
///
/// * [`ErrorCode::NotFound`] when `group_id` does not exist, and [`ErrorCode::InvalidArgument`]
///   when it exists and is not a group servers may live in. WARP's own group is `Manual`, and a
///   `zapret` group is another subsystem's storage partition.
/// * [`ErrorCode::StaleRevision`] when `expected_revision` no longer matches - the ordinary
///   concurrent-edit answer.
pub(crate) fn insert_warp_node(
    conn: &Connection,
    group_id: GroupId,
    expected_revision: u64,
    name: &str,
    dedupe_key: &str,
    spec: ServerSpec,
) -> Result<ServerId, PublicError> {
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
            "a WARP node must live in a group servers can live in",
        )
        .detail(format!(
            "group {group_id} has kind {kind:?}; the WARP group is created as `manual` and a \
             `zapret` group is another subsystem's storage"
        )));
    }
    let _ = check_revision(conn, group_id, expected_revision)?;

    let stored = StoredServer::from_draft(
        ServerId::new(),
        group_id,
        0,
        ServerDraft {
            name: name.to_owned(),
            spec,
            compatibility: RuntimeCompatibility::Supported,
            canonical_uri: None,
            dedupe_key: dedupe_key.to_owned(),
        },
    );
    let spec_json = serde_json::to_string(&stored.spec).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "could not serialize the WARP node spec",
        )
        .detail(error.to_string())
    })?;

    let existing: Option<(String, String)> = conn
        .query_row(
            "SELECT id,spec_json FROM servers WHERE group_id=?1 AND dedupe_key=?2",
            params![group_id.to_string(), dedupe_key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(db_error)?;

    // Compliant already: answer the id and write nothing, so a reader holding this group's revision
    // is not invalidated by a call that changed nothing.
    if let Some((id, existing_spec)) = existing.as_ref() {
        if existing_spec == &spec_json {
            return Ok(parse_id(id.clone()).map_err(db_error)?);
        }
    }

    let tx = conn.unchecked_transaction().map_err(db_error)?;
    let server_id = match &existing {
        Some((id, _)) => {
            // Re-acquired node: same key, different material. An `UPDATE`, not a delete-and-insert:
            // the traffic counters are the only record that the old tunnel carried a byte.
            tx.execute(
                "UPDATE servers SET name=?1,protocol=?2,runtime_backend=?3,address=?4,port=?5,\
                 spec_json=?6,search_key=?7,update_rev=update_rev+1,updated_at=?8 WHERE id=?9",
                params![
                    stored.summary.name.as_ref(),
                    protocol_to_db(stored.summary.protocol),
                    backend_to_db(stored.summary.required_backend),
                    stored.summary.address.as_ref(),
                    i64::from(stored.summary.port),
                    spec_json,
                    stored.summary.search_key.as_ref(),
                    now_ms(),
                    id
                ],
            )
            .map_err(db_error)?;
            parse_id(id.clone()).map_err(db_error)?
        }
        None => {
            crate::actor::insert_server(&tx, &stored)?;
            stored.summary.id
        }
    };
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now_ms(), group_id.to_string()],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(server_id)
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

/// The lowest WARP port slot no profile holds, or `None` when the block is full.
///
/// Allocated once, when a profile's row is first created, and stored on the profile: the port a row
/// names has to mean the same thing in every plan that contains it, and a slot derived from a
/// profile's position in the catalogue would renumber every row after a deletion. `None` is the
/// honest answer for a full block — sixteen connections is the model's own ceiling, so a seventeenth
/// profile cannot be connected anyway, and inventing a slot outside the block would put a sidecar on
/// a port another subsystem owns.
pub(crate) fn next_free_slot(conn: &Connection) -> Result<Option<u16>, PublicError> {
    let taken: Vec<i64> = {
        let mut stmt = conn
            .prepare("SELECT sidecar_slot FROM warp_profiles WHERE sidecar_slot IS NOT NULL")
            .map_err(db_error)?;
        stmt.query_map([], |row| row.get::<_, i64>(0))
            .map_err(db_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_error)?
    };
    Ok((0..i64::from(neko_domain::ports::WARP_SLOTS))
        .find(|slot| !taken.contains(slot))
        .and_then(|slot| u16::try_from(slot).ok()))
}

/// Record the row and the slot a profile was given.
///
/// Written together because they are one fact — "this profile publishes on this port, as this row" —
/// and a profile with a row but no slot (or the reverse) is a profile whose port cannot be computed.
pub(crate) fn set_profile_row(
    conn: &Connection,
    id: &str,
    server_id: ServerId,
    slot: u16,
) -> Result<(), PublicError> {
    conn.execute(
        "UPDATE warp_profiles SET server_id=?2, sidecar_slot=?3, updated_at=?4 WHERE id=?1",
        params![id, server_id.to_string(), i64::from(slot), now_ms()],
    )
    .map_err(db_error)?;
    Ok(())
}

/// The profile a `servers` row belongs to, if it belongs to one.
///
/// The question the connect path asks before it dials a row: a WARP row's peer is a local process this
/// product owns, so a row that names a profile has to have that profile's sidecar running before the
/// runtime can dial it. `None` for every ordinary row, which is what keeps the hook from costing
/// anything on the paths that are not WARP's.
pub(crate) fn profile_by_server(
    conn: &Connection,
    server_id: ServerId,
) -> Result<Option<String>, PublicError> {
    conn.query_row(
        "SELECT id FROM warp_profiles WHERE server_id=?1",
        params![server_id.to_string()],
        |row| row.get(0),
    )
    .optional()
    .map_err(db_error)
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

// ─────────────────────────────────────────────────────────────────────────────
// The profile catalogue (`0015_warp_profiles.sql`; supplement v2 D4, `ADR-0100`)
// ─────────────────────────────────────────────────────────────────────────────

/// One `warp_profiles` row.
///
/// Deliberately **not** [`WarpProfileSummary`]: that type is what the interface shows and it carries
/// the domain's own enums, while this one is what SQLite holds — the same discipline
/// [`WarpPersistedState`] follows for `warp_state`. The conversion between them is one function, in
/// one direction, so a column that cannot be represented in the domain fails at the read rather
/// than becoming a silently defaulted field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarpProfileRow {
    pub id: String,
    pub name: String,
    pub source: String,
    pub transport: String,
    pub engine: String,
    pub endpoint: Option<String>,
    pub decoy: Option<String>,
    pub has_client_id: bool,
    pub third_party_key: bool,
    pub created_at_ms: i64,
    pub last_ok_at_ms: Option<i64>,
    pub last_ok_variant: Option<String>,
    pub verdict: Option<String>,
    pub is_active: bool,
    /// The `servers` row this profile's sidecar is published as (`ADR-0112`). `None` until the row
    /// has been created — a profile the user has never connected has no row yet.
    pub server_id: Option<ServerId>,
    /// Which port of the WARP block the sidecar listens on, as an index rather than a port number.
    /// `None` until the slot has been allocated, which happens with the row. The port is derived
    /// (`ports::warp_port_at(base, slot)`), so moving the block moves every sidecar with it.
    pub sidecar_slot: Option<u16>,
}

const PROFILE_COLUMNS: &str = "id,name,source,transport,engine,endpoint,decoy,has_client_id,\
     third_party_key,created_at_ms,last_ok_at_ms,last_ok_variant,verdict,is_active,server_id,\
     sidecar_slot";

/// What `add` writes. Every field the row needs and none the row derives.
///
/// `id` is supplied by the caller rather than generated here, because the legacy `account.json`
/// materialises into a row with a **fixed** id (`WARP_LEGACY_PROFILE_ID`) and the migration is
/// idempotent by it. A store that minted ids would make "is this the legacy profile" unanswerable.
#[derive(Debug, Clone)]
pub struct WarpProfileDraft {
    pub id: String,
    pub name: String,
    pub source: WarpProfileSource,
    pub tunnel: WarpTunnelKind,
    pub endpoint: Option<String>,
    pub decoy: Option<String>,
    pub has_client_id: bool,
    pub third_party_key: bool,
    pub created_at_ms: i64,
}

/// Read every profile, oldest first — the order the catalogue lists them in.
///
/// Ties on `created_at_ms` are broken by insertion order (`rowid`), not by id. Ids are UUID v7 and
/// normally sort chronologically, but a row adopted from an import or a fixture can carry any id at
/// all, and a list that reordered two same-instant rows by an opaque string would make the catalogue
/// visibly shuffle between reads.
pub(crate) fn list_profiles(conn: &Connection) -> Result<Vec<WarpProfileRow>, PublicError> {
    // After the iteration-39 fold the table is **gone**, and an empty catalogue is the honest
    // answer: every node lives in `servers` now. Missing-table maps to `Ok(empty)`, not to an error.
    let mut stmt = match conn.prepare(&format!(
        "SELECT {PROFILE_COLUMNS} FROM warp_profiles ORDER BY created_at_ms, rowid"
    )) {
        Ok(stmt) => stmt,
        Err(error) if is_missing_table(&error) => return Ok(Vec::new()),
        Err(error) => return Err(db_error(error)),
    };
    let rows = stmt
        .query_map([], read_profile)
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    Ok(rows)
}

/// Whether an SQLite error is "the table is not there" - the fold's own idempotence signal.
fn is_missing_table(error: &rusqlite::Error) -> bool {
    error.to_string().contains("no such table")
}

/// Read one profile by id. `Ok(None)` when there is no such row.
pub(crate) fn profile_by_id(
    conn: &Connection,
    id: &str,
) -> Result<Option<WarpProfileRow>, PublicError> {
    conn.query_row(
        &format!("SELECT {PROFILE_COLUMNS} FROM warp_profiles WHERE id=?1"),
        params![id],
        read_profile,
    )
    .optional()
    .map_err(db_error)
}

/// The profile `up` should use: the active one, or the only one.
///
/// The fallback to "the only one" is what makes the legacy machine work before anything has ever been
/// marked active: a machine that carried `account.json` into this version has one profile and no
/// `is_active`, and refusing to start until the user picks one would look like a regression.
pub(crate) fn active_profile(conn: &Connection) -> Result<Option<WarpProfileRow>, PublicError> {
    let mut all = list_profiles(conn)?;
    Ok(all
        .iter()
        .find(|row| row.is_active)
        .cloned()
        .or_else(|| (all.len() == 1).then(|| all.remove(0))))
}

fn read_profile(row: &rusqlite::Row<'_>) -> rusqlite::Result<WarpProfileRow> {
    Ok(WarpProfileRow {
        id: row.get(0)?,
        name: row.get(1)?,
        source: row.get(2)?,
        transport: row.get(3)?,
        engine: row.get(4)?,
        endpoint: row.get(5)?,
        decoy: row.get(6)?,
        has_client_id: row.get::<_, i64>(7)? != 0,
        third_party_key: row.get::<_, i64>(8)? != 0,
        created_at_ms: row.get(9)?,
        last_ok_at_ms: row.get(10)?,
        last_ok_variant: row.get(11)?,
        verdict: row.get(12)?,
        is_active: row.get::<_, i64>(13)? != 0,
        server_id: row
            .get::<_, Option<String>>(14)?
            .map(parse_id)
            .transpose()?,
        sidecar_slot: row
            .get::<_, Option<i64>>(15)?
            .and_then(|slot| u16::try_from(slot).ok()),
    })
}

/// Insert a profile, inactive.
///
/// Inactive on purpose: `add` is not `use`. A profile that became active as a side effect of being
/// added would move the emergency channel the moment the user imported a file, which is the kind of
/// thing `w` must never do without being asked.
///
/// # Errors
///
/// [`ErrorCode::Conflict`] when the id is taken — which is how the legacy materialisation is
/// idempotent: it tries to add the same id on every launch and ignores this error.
pub(crate) fn add_profile(conn: &Connection, draft: &WarpProfileDraft) -> Result<(), PublicError> {
    if profile_by_id(conn, &draft.id)?.is_some() {
        return Err(PublicError::new(
            ErrorCode::Conflict,
            "a WARP profile with this id already exists",
        )
        .detail(format!("id {:?}", draft.id)));
    }
    conn.execute(
        "INSERT INTO warp_profiles(id,name,source,transport,engine,endpoint,decoy,has_client_id,\
         third_party_key,created_at_ms,is_active,updated_at) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,0,?10)",
        params![
            draft.id,
            draft.name,
            draft.source.as_str(),
            draft.tunnel.as_str(),
            draft.tunnel.engine().as_str(),
            draft.endpoint,
            draft.decoy,
            i64::from(draft.has_client_id),
            i64::from(draft.third_party_key),
            draft.created_at_ms,
        ],
    )
    .map_err(db_error)?;
    Ok(())
}

/// Make `id` the active profile and deactivate the rest, in one transaction.
///
/// One transaction because the intermediate states are all lies: two active profiles is a state the
/// partial unique index forbids anyway, and zero active profiles between two statements would be a
/// window in which `up` answers "no profile" for a machine that has one.
///
/// # Errors
///
/// [`ErrorCode::WarpProfileNotFound`] when there is no such profile — the one answer that names the
/// id, because "the profile you asked for is not in the catalogue" and "the catalogue is empty" are
/// different problems.
pub(crate) fn set_active_profile(conn: &Connection, id: &str) -> Result<(), PublicError> {
    let tx = conn.unchecked_transaction().map_err(db_error)?;
    if profile_by_id(&tx, id)?.is_none() {
        return Err(PublicError::new(
            ErrorCode::WarpProfileNotFound,
            "no WARP profile with this id",
        )
        .detail(format!("{id:?} is not in warp_profiles")));
    }
    tx.execute("UPDATE warp_profiles SET is_active=0 WHERE is_active=1", [])
        .map_err(db_error)?;
    tx.execute(
        "UPDATE warp_profiles SET is_active=1, updated_at=?2 WHERE id=?1",
        params![id, now_ms()],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)
}

/// Record what a probe of `id` produced.
///
/// `last_ok_variant` and `last_ok_at_ms` are written **only** when the verdict is tunnelled, which is
/// `ADR-0083`'s rule: the remembered variant is the one a probe saw working, and a sweep that starts
/// from a remembered-broken variant is a sweep that tries the known failure first.
pub(crate) fn record_profile_probe(
    conn: &Connection,
    id: &str,
    at_ms: i64,
    verdict: &str,
    variant: Option<&str>,
) -> Result<(), PublicError> {
    let tunnelled = verdict == "on" || verdict == "plus";
    conn.execute(
        "UPDATE warp_profiles SET verdict=?2, last_ok_variant=CASE WHEN ?3 THEN ?4 \
         ELSE last_ok_variant END, last_ok_at_ms=CASE WHEN ?3 THEN ?1 ELSE last_ok_at_ms END, \
         updated_at=?1 WHERE id=?5",
        params![at_ms, verdict, i64::from(tunnelled), variant, id],
    )
    .map_err(db_error)?;
    Ok(())
}

/// Remove a profile.
///
/// Returns whether a row was actually deleted, so a caller can tell "removed" from "was never here"
/// without a second read — the same shape `ensure_row` reports `created`/`repaired` for.
///
/// The **secrets file** is not removed here: this module cannot see it, and a profile whose row is
/// gone while its `0600` file remains is a file the next launch sweeps rather than a secret the
/// store deleted without being able to prove it.
pub(crate) fn remove_profile(conn: &Connection, id: &str) -> Result<bool, PublicError> {
    let deleted = conn
        .execute("DELETE FROM warp_profiles WHERE id=?1", params![id])
        .map_err(db_error)?;
    Ok(deleted > 0)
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

/// Write one folded node: the iteration-39 migration of an old installation's profile (`ADR-0117`).
///
/// With a recorded row id the fold is an in-place `UPDATE` (the id, the traffic counters and the
/// row's position survive); without one it is an ordinary insert. The spec arrives complete - the
/// fold read the secrets file and closed it.
pub(crate) fn fold_warp_node(
    conn: &Connection,
    server_id: Option<ServerId>,
    group_id: GroupId,
    name: &str,
    dedupe_key: &str,
    spec: ServerSpec,
) -> Result<ServerId, PublicError> {
    let stored = StoredServer::from_draft(
        server_id.unwrap_or_else(ServerId::new),
        group_id,
        0,
        ServerDraft {
            name: name.to_owned(),
            spec,
            compatibility: RuntimeCompatibility::Supported,
            canonical_uri: None,
            dedupe_key: dedupe_key.to_owned(),
        },
    );
    let spec_json = serde_json::to_string(&stored.spec).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "could not serialize the folded WARP node spec",
        )
        .detail(error.to_string())
    })?;
    match server_id {
        Some(id) => {
            conn.execute(
                "UPDATE servers SET name=?1,protocol=?2,runtime_backend=?3,address=?4,port=?5,\
                 spec_json=?6,search_key=?7,updated_at=?8 WHERE id=?9",
                params![
                    stored.summary.name.as_ref(),
                    protocol_to_db(stored.summary.protocol),
                    backend_to_db(stored.summary.required_backend),
                    stored.summary.address.as_ref(),
                    i64::from(stored.summary.port),
                    spec_json,
                    stored.summary.search_key.as_ref(),
                    now_ms(),
                    id.to_string()
                ],
            )
            .map_err(db_error)?;
            Ok(id)
        }
        None => {
            let tx = conn.unchecked_transaction().map_err(db_error)?;
            crate::actor::insert_server(&tx, &stored)?;
            tx.commit().map_err(db_error)?;
            Ok(stored.summary.id)
        }
    }
}

/// Drop the profile catalogue's table. One way street: the fold has already run, and every
/// node now lives in `servers` with its secrets beside it.
pub(crate) fn drop_warp_profiles_table(conn: &Connection) -> Result<(), PublicError> {
    conn.execute("DROP TABLE IF EXISTS warp_profiles", [])
        .map_err(db_error)?;
    Ok(())
}
