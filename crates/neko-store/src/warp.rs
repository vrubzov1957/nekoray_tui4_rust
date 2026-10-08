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
//! * [`ensure_row_for`] — the only writer of a WARP profile's node row. Handbook §11.3 requires the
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
    Endpoint, ErrorCode, GroupId, PublicError, RuntimeCompatibility, ServerDraft, ServerId,
    ServerSpec, SourceKind, SourceMeta, WarpNodeSpec,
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

/// The result of [`ensure_row_for`]: the row's id, and what had to be done to get there.
///
/// `created` and `repaired` are separate because they answer different questions for `doctor` and
/// for the report: `created` means "there was no row" (the common first connect), `repaired` means
/// "the user's edit had to be undone" (the rare one, and the one worth telling somebody about).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarpRowEnsure {
    pub server_id: ServerId,
    pub group_id: GroupId,
    pub created: bool,
    pub repaired: bool,
}

/// Everything one profile's node row has to say, as the caller knows it (`ADR-0113`).
///
/// A struct rather than six positional arguments, because five of them are the row's *contract* and a
/// call site that transposed two `u16`s would compile: `sidecar_port` and the tunnel's port are both
/// `u16`, and "the sidecar listens on the tunnel's port" is a plausible-looking mistake that would
/// dial Cloudflare on loopback. Naming the fields is what makes the mistake impossible to write.
///
/// It carries **no secret**. `profile_id` names a `0600` file (`ADR-0113`); the file is the secret and
/// it never reaches this module (§22.11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarpRowRequest {
    /// The catalogue profile this node publishes. The `0600` file's name, not its contents.
    pub profile_id: String,
    /// What the user sees in the `name` column. Follows the profile, so renaming one renames its row.
    pub profile_name: String,
    /// Which sidecar carries the tunnel, and therefore which `proto` badge the row wears.
    pub transport: WarpTunnelKind,
    /// The Cloudflare endpoint the tunnel is built to — what [`ServerSpec::endpoint`] answers.
    pub tunnel: Endpoint,
    /// The loopback port the sidecar listens on, derived from the profile's slot (§22.19).
    pub sidecar_port: u16,
}

/// Bring **one profile's** node row to its contract, creating it when it is gone (`ADR-0112`).
///
/// One row per profile is the whole of the pivot: a WARP node is an ordinary server row, so the AUX
/// keys, the Primary role, the testers and TUN all work on it with no WARP-specific code anywhere.
/// `request.sidecar_port` is computed by the caller from `neko_domain::ports::warp_port_at` — the
/// store is handed it because the port block moves with `NEKOTUI_BASE_PORT`, and a store that computed
/// it would need a second copy of that rule.
///
/// The row is identified by its **dedupe key** (`warp:sidecar:<profile_id>`), not by its name: a
/// profile's name is a label and the domain says so out loud ("a name is a label, not a key"), while
/// the dedupe key is the profile's ULID and cannot collide. The row's *displayed* name follows the
/// profile's, so renaming a profile renames its row — which is why a name mismatch counts as a repair.
///
/// # Errors
///
/// * [`ErrorCode::NotFound`] when `group_id` does not exist, and [`ErrorCode::InvalidArgument`]
///   when it exists and is not a group servers may live in. WARP's own group is `Manual`, and a
///   `zapret` group is another subsystem's storage partition — refusing it is what keeps this
///   function from turning into "put a server into whatever group has this name".
/// * [`ErrorCode::StaleRevision`] when `expected_revision` no longer matches, which is the ordinary
///   concurrent-edit answer and the reason `ensure` retries like every other write in the product.
///
/// # A row under this key that is not a WARP node is **repaired**, not refused
///
/// The dedupe key [`warp_dedupe_key`] is this subsystem's own namespace — no import, no paste and no
/// URI ever produces a `warp:sidecar:` key — so whatever sits under it is a row **this product**
/// wrote. The second pass wrote `ServerSpec::Socks` rows there (the node was a projection onto the
/// sidecar then, `ADR-0113`), and an installation upgraded from that build carries them to this one:
/// refusing them is what made `w` answer `a WARP row is not a WARP node` on machines whose rows were
/// correct for the build that wrote them. They are stale, not foreign, and
/// [`matches_contract`] already answers `false` for them — so the repair path heals them in place,
/// keeping their id, their traffic counters and their place in the group.
pub(crate) fn ensure_row_for(
    conn: &Connection,
    group_id: GroupId,
    expected_revision: u64,
    request: &WarpRowRequest,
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
            "a WARP node must live in a group servers can live in",
        )
        .detail(format!(
            "group {group_id} has kind {kind:?}; the WARP group is created as `manual` and a \
             `zapret` group is another subsystem's storage"
        )));
    }

    // Read the revision *after* the kind: the write below takes its own check, and reading it first
    // would report a stale revision for a group that does not exist.
    let _ = check_revision(conn, group_id, expected_revision)?;

    if let Some((existing_id, existing_name, existing_spec)) =
        find_row(conn, group_id, &request.profile_id)?
    {
        // `None` is a row this product wrote under its own key that does not read as a spec at all.
        // It cannot match the contract, so it is repaired — the same answer a stale-but-parseable
        // row gets, and for the same reason: the key is ours, so there is nobody else's row to
        // protect here.
        if existing_spec
            .as_ref()
            .is_some_and(|spec| matches_contract(spec, &existing_name, request))
        {
            return Ok(WarpRowEnsure {
                server_id: existing_id,
                group_id,
                created: false,
                repaired: false,
            });
        }
        repair_row(conn, group_id, existing_id, expected_revision, request)?;
        return Ok(WarpRowEnsure {
            server_id: existing_id,
            group_id,
            created: false,
            repaired: true,
        });
    }

    let tx = conn.unchecked_transaction().map_err(db_error)?;
    let stored = warp_server(group_id, ServerId::new(), request);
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

/// One profile's row, if it still exists: its id, its displayed name and its spec.
///
/// Matched by **dedupe key**, not by name and not by id: the whole point is to heal a row the user
/// deleted and to find a row whose id was lost from the catalogue, and an id match would fail at
/// exactly the moment the repair is needed. The key carries the profile's ULID, so it cannot drift
/// into picking up somebody else's row — and if the user renamed the *row*, the name mismatch below
/// puts it back, which is the contract rather than an error.
///
/// Only the id, the name and the spec come back, because only they are facts about the stored row: a
/// `StoredServer` rebuilt here would carry summary fields this function has not read, and a
/// half-true row is how a repair ends up writing values nobody asked for.
///
/// The spec is an `Option`, and `None` means "a row is here but it does not read". That is **not** an
/// error: `warp:sidecar:` is this subsystem's own key (see [`ensure_row_for`]), so an unreadable row
/// is one *this product* wrote in a shape this build no longer produces — an older build's node, or
/// one damaged since. Neither is the user's row, and both are healed by the repair path, which
/// writes every column from scratch. Refusing instead is what turned an upgrade into a modal.
fn find_row(
    conn: &Connection,
    group_id: GroupId,
    profile_id: &str,
) -> Result<Option<(ServerId, String, Option<ServerSpec>)>, PublicError> {
    let found: Option<(String, String, String)> = conn
        .query_row(
            "SELECT id,name,spec_json FROM servers WHERE group_id=?1 AND dedupe_key=?2",
            params![group_id.to_string(), warp_dedupe_key(profile_id)],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(db_error)?;
    let Some((id, name, spec_json)) = found else {
        return Ok(None);
    };
    Ok(Some((
        parse_id(id).map_err(db_error)?,
        name,
        serde_json::from_str::<ServerSpec>(&spec_json).ok(),
    )))
}

/// Whether the found row already says what [`ensure_row_for`] is here to make it say.
///
/// Five things, and each is a way the row can drift from its profile: the name (the user renamed the
/// row), the **variant** (the profile's transport changed), the profile id (somebody else's row is
/// under this key), the sidecar port (the port block moved, or the user edited the port — §22.19), and
/// the tunnel (the profile was re-pinned to another Cloudflare endpoint).
///
/// The tunnel is in the contract because it is what the user *sees*: `address` is a projection of
/// [`ServerSpec::endpoint`], so a row whose tunnel is stale shows a Cloudflare endpoint the profile no
/// longer dials. Repairing it is one `UPDATE` and it is idempotent, which is cheaper than a table that
/// lies.
fn matches_contract(spec: &ServerSpec, name: &str, request: &WarpRowRequest) -> bool {
    if name != request.profile_name {
        return false;
    }
    let variant_matches = matches!(
        (spec, request.transport),
        (ServerSpec::Wgx(_), WarpTunnelKind::WireGuard)
            | (ServerSpec::Mu(_), WarpTunnelKind::Masque)
    );
    let Some(node) = spec.warp_node() else {
        return false;
    };
    variant_matches
        && node.profile_id == request.profile_id
        && node.sidecar.host == "127.0.0.1"
        && node.sidecar.port == request.sidecar_port
        && node.tunnel == request.tunnel
}

/// Put the row back to the contract, keeping its id, its traffic counters and its position.
///
/// Traffic is the reason this is an `UPDATE` and not a delete-and-insert: the row is an ordinary
/// server, so it has been used by an AUX listener (`+`/`Shift+N`) and its counters are the only
/// record that it was. Rebuilding the row would zero them, and the audit trail would show a WARP
/// tunnel that never carried a byte.
///
/// Every column written here is read off the **one** `StoredServer` the create path also uses
/// ([`warp_server`]), so a repair cannot drift from a create: if the two ever disagreed, the create
/// would be the one that was right and this would silently undo it. `protocol` is among them because
/// the variant can change (`WGx` ↔ `Mu`) and the column is what `protocol_from_db` reads back.
fn repair_row(
    conn: &Connection,
    group_id: GroupId,
    found: ServerId,
    expected_revision: u64,
    request: &WarpRowRequest,
) -> Result<(), PublicError> {
    let tx = conn.unchecked_transaction().map_err(db_error)?;
    check_revision(&tx, group_id, expected_revision)?;
    let stored = warp_server(group_id, found, request);
    let spec_json = serde_json::to_string(&stored.spec).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "could not serialize the WARP node spec",
        )
        .detail(error.to_string())
    })?;
    tx.execute(
        "UPDATE servers SET name=?1,protocol=?2,runtime_backend=?3,address=?4,port=?5,spec_json=?6,\
         search_key=?7,update_rev=update_rev+1,updated_at=?8 WHERE id=?9",
        params![
            stored.summary.name.as_ref(),
            protocol_to_db(stored.summary.protocol),
            backend_to_db(stored.summary.required_backend),
            stored.summary.address.as_ref(),
            i64::from(stored.summary.port),
            spec_json,
            stored.summary.search_key.as_ref(),
            now_ms(),
            found.to_string()
        ],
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

/// One profile's node row, as a `StoredServer` ready to insert or to write back over an existing row.
///
/// Built by a function rather than spelled out at the call site because the row's **contract** is the
/// thing being asserted here, and because both the create path and the repair path have to agree on
/// it: `address`/`port`/`protocol`/`search_key` are all derived from the spec by
/// [`StoredServer::from_draft`], so a repair writes exactly what a create would have. The `id` is a
/// parameter rather than generated here, because a repair must keep the id the user's row already has
/// (its traffic counters and its place in the group are keyed on it).
fn warp_server(group_id: GroupId, id: ServerId, request: &WarpRowRequest) -> StoredServer {
    let draft = ServerDraft {
        name: request.profile_name.clone(),
        spec: warp_node_spec(request),
        compatibility: RuntimeCompatibility::Supported,
        canonical_uri: None,
        dedupe_key: warp_dedupe_key(&request.profile_id),
    };
    StoredServer::from_draft(id, group_id, 0, draft)
}

/// The spec every WARP node carries, and the one place its contract is written down.
///
/// Two addresses, and the split is the whole of `ADR-0113`:
///
/// * `tunnel` — the Cloudflare endpoint the profile dials. It is what [`ServerSpec::endpoint`]
///   answers, so the `address` column, the `search_key` and the geo lookup are about the tunnel.
/// * `sidecar` — `127.0.0.1` on the profile's computed WARP port. It is what the plan's outbound
///   dials, and it is a **derivation** rather than a setting (§22.19): a row whose sidecar port has
///   drifted from `warp_port_at(base, slot)` is repaired, not honoured.
///
/// `transport` picks the variant, and the variant is the `proto` badge: `WGx` for the `xray` sidecar,
/// `Mu` for `usque`. A host other than loopback in `sidecar` would dial the internet instead of the
/// local process, which is the drift a repair is here to undo — so the contract is one expression
/// rather than two copies.
fn warp_node_spec(request: &WarpRowRequest) -> ServerSpec {
    let node = WarpNodeSpec {
        sidecar: Endpoint {
            host: "127.0.0.1".to_owned(),
            port: request.sidecar_port,
        },
        tunnel: request.tunnel.clone(),
        profile_id: request.profile_id.clone(),
        source: SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: None,
            imported_at_ms: now_ms(),
            // `Uri` is what every other hand-built spec in the workspace records, and the field
            // answers "which parser produced this", not "was a parser involved" — the row was
            // generated by our own modal, which is the same answer.
            original_format: neko_domain::ImportFormat::Uri,
        },
    };
    match request.transport {
        WarpTunnelKind::WireGuard => ServerSpec::Wgx(node),
        WarpTunnelKind::Masque => ServerSpec::Mu(node),
    }
}

/// The dedupe key of one profile's row.
///
/// Namespace-qualified so `dedupe_group` cannot merge it with a user's own `socks://127.0.0.1:2096`
/// row — they are different things that happen to share an address, and a merge would delete one of
/// them. The profile's id is in the key rather than its port, because the **profile** is what the row
/// belongs to: moving the block changes the row's address, and a port-keyed identity would turn that
/// into a delete-and-insert.
fn warp_dedupe_key(profile_id: &str) -> String {
    format!("warp:sidecar:{profile_id}")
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
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {PROFILE_COLUMNS} FROM warp_profiles ORDER BY created_at_ms, rowid"
        ))
        .map_err(db_error)?;
    let rows = stmt
        .query_map([], read_profile)
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    Ok(rows)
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

// ─────────────────────────────────────────────────────────────────────────────
// Upgrades: what an older build left under this subsystem's own key
// ─────────────────────────────────────────────────────────────────────────────

/// The one criterion `ADR-0113` added on top of `ADR-0112`, and the one that produced a modal.
///
/// `warp:sidecar:<id>` is **this subsystem's** key — no import, no paste and no URI ever produces it
/// — so every row under it was written by this product. An installation carried forward from the
/// second pass therefore holds `socks` rows there, because that pass published the sidecar as if it
/// were the node. The reported symptom was the consequence: `w` answered `a WARP row is not a WARP
/// node` and the group stayed hidden behind a modal, on a machine whose rows were correct for the
/// build that wrote them.
///
/// These three tests are the upgrade path: a stale row is healed in place, a row that no longer reads
/// at all is healed in place, and a compliant row is left alone. The first two are the regression
/// guard; the third is what stops "heal" from becoming "rewrite on every connect", which would bump
/// the group's revision under the user's feet.
#[cfg(test)]
mod upgrade_tests {
    use super::*;
    use neko_domain::{SocksSpec, SocksVersion};

    /// A migrated database with one `manual` group in it — the shape `ensure_group` produces.
    struct Fixture {
        conn: Connection,
        group: GroupId,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "nekotui-warp-row-{label}-{}.sqlite3",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&path);
            let conn = Connection::open(&path).expect("open the database");
            crate::migrations::migrate(&conn).expect("migrate the database");
            let group = GroupId::new();
            conn.execute(
                "INSERT INTO groups(id,name,kind,revision,created_at,updated_at) \
                 VALUES(?1,'WARP','manual',1,0,0)",
                params![group.to_string()],
            )
            .expect("insert the WARP group");
            Self { conn, group }
        }

        /// Write a `servers` row the way the second pass did: the sidecar as the node, under this
        /// subsystem's key. `spec_json` is a parameter so the unreadable case can share it.
        fn seed(&self, profile_id: &str, name: &str, spec_json: &str) -> ServerId {
            let id = ServerId::new();
            self.conn
                .execute(
                    "INSERT INTO servers(id,group_id,protocol,address,port,name,dedupe_key,\
                     sort_order,search_key,update_rev,spec_schema_version,spec_json,\
                     created_at,updated_at) \
                     VALUES(?1,?2,'socks','127.0.0.1',2096,?3,?4,0,?3,1,1,?5,0,0)",
                    params![
                        id.to_string(),
                        self.group.to_string(),
                        name,
                        warp_dedupe_key(profile_id),
                        spec_json
                    ],
                )
                .expect("insert the legacy row");
            id
        }

        fn revision(&self) -> u64 {
            self.conn
                .query_row(
                    "SELECT revision FROM groups WHERE id=?1",
                    params![self.group.to_string()],
                    |row| row.get::<_, i64>(0),
                )
                .expect("read the revision")
                .try_into()
                .expect("the revision is positive")
        }

        fn protocol(&self, id: ServerId) -> String {
            self.conn
                .query_row(
                    "SELECT protocol FROM servers WHERE id=?1",
                    params![id.to_string()],
                    |row| row.get(0),
                )
                .expect("read the protocol column")
        }

        fn request(&self, profile_id: &str) -> WarpRowRequest {
            WarpRowRequest {
                profile_id: profile_id.to_owned(),
                profile_name: "WARP (WireGuard)".to_owned(),
                transport: WarpTunnelKind::WireGuard,
                tunnel: Endpoint {
                    host: "162.159.192.10".to_owned(),
                    port: 2408,
                },
                sidecar_port: 2096,
            }
        }

        /// The spec the second pass wrote: a SOCKS row on loopback, which is what the table read as
        /// `SOCKS 127.0.0.1:2096` about a tunnel to Cloudflare.
        fn legacy_spec_json() -> String {
            let spec = ServerSpec::Socks(SocksSpec {
                endpoint: Endpoint {
                    host: "127.0.0.1".to_owned(),
                    port: 2096,
                },
                version: SocksVersion::V5,
                username: None,
                password: None,
                source: SourceMeta {
                    source_kind: SourceKind::Manual,
                    source_name: None,
                    imported_at_ms: 0,
                    original_format: neko_domain::ImportFormat::Uri,
                },
            });
            serde_json::to_string(&spec).expect("serialize the legacy spec")
        }
    }

    /// A row an older build wrote under this subsystem's key is **healed**, not refused.
    ///
    /// The id is kept — this is why the repair is an `UPDATE` and not a delete-and-insert: the row
    /// has traffic counters and a place in the group, and the audit trail would otherwise show a WARP
    /// tunnel that never carried a byte.
    #[test]
    fn a_legacy_row_is_repaired_rather_than_refused() {
        let fixture = Fixture::new("legacy");
        let profile = "01J8ZZ0000000000000000000Z";
        let id = fixture.seed(profile, "WARP (WireGuard)", &Fixture::legacy_spec_json());

        let ensured = ensure_row_for(
            &fixture.conn,
            fixture.group,
            fixture.revision(),
            &fixture.request(profile),
        )
        .expect("an upgraded row must not be an error");

        assert_eq!(ensured.server_id, id, "the row keeps its id");
        assert!(ensured.repaired, "the stale shape had to be rewritten");
        assert!(!ensured.created);
        assert_eq!(
            fixture.protocol(id),
            "wgx",
            "the `protocol` column is what `protocol_from_db` reads back, so a repair must move it"
        );
    }

    /// A row whose `spec_json` cannot be read at all is healed the same way.
    ///
    /// It is not a third kind of row: the key is ours, so this is damage rather than somebody else's
    /// content, and the repair writes every column from scratch anyway.
    #[test]
    fn an_unreadable_row_is_repaired_rather_than_refused() {
        let fixture = Fixture::new("unreadable");
        let profile = "01J8ZZ0000000000000000000Y";
        let id = fixture.seed(profile, "WARP (WireGuard)", "{");

        let ensured = ensure_row_for(
            &fixture.conn,
            fixture.group,
            fixture.revision(),
            &fixture.request(profile),
        )
        .expect("a damaged row must not be an error");

        assert_eq!(ensured.server_id, id);
        assert!(ensured.repaired);
    }

    /// A compliant row is left alone — the second call writes nothing.
    ///
    /// This is the half that keeps the fix from becoming churn: a repair bumps the group's revision,
    /// so a table that "heals" a row on every `w` would invalidate every other reader's view of the
    /// group once per keypress.
    #[test]
    fn a_compliant_row_is_left_alone() {
        let fixture = Fixture::new("compliant");
        let profile = "01J8ZZ0000000000000000000X";
        let id = fixture.seed(profile, "WARP (WireGuard)", &Fixture::legacy_spec_json());
        let request = fixture.request(profile);

        ensure_row_for(&fixture.conn, fixture.group, fixture.revision(), &request)
            .expect("the first call repairs");
        let revision = fixture.revision();
        let second = ensure_row_for(&fixture.conn, fixture.group, revision, &request)
            .expect("the second call is a no-op");

        assert_eq!(second.server_id, id);
        assert!(!second.repaired, "nothing drifted, so nothing was written");
        assert!(!second.created);
        assert_eq!(fixture.revision(), revision, "no revision was bumped");
    }
}
