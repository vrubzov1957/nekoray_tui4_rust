//! Persistence for the one row shape the WARP subsystem owns.
//!
//! # What is here, and what is deliberately gone
//!
//! One writer, [`insert_warp_node`], plus the one-shot fold that migrates an older installation
//! ([`fold_warp_node`], [`drop_warp_profiles_table`], [`drop_warp_state_table`]) and the group
//! helper the acquire path uses ([`ensure_warp_group`]).
//!
//! The **profile catalogue** (`warp_profiles`), the **subsystem state row** (`warp_state`), the
//! per-profile slot allocator and the row-healing contract are gone (`ADR-0117`, `ADR-0118`). Each
//! was a second place to say "which tunnels exist": the catalogue said it once and `servers` said it
//! again, and the two could disagree. A WARP node is an ordinary `servers` row whose `spec_json`
//! carries its own credentials, so `servers` is the only answer.
//!
//! # The row is a node, and the node is the tunnel
//!
//! `ADR-0113` moved this module's row off `ServerSpec::Socks` and onto `ServerSpec::Wg`/`Masque`. That
//! is not a rename: the old shape said the node **was** the sidecar, so the `address` column, the
//! `search_key`, the geo lookup and the tester all pointed at `127.0.0.1` and measured loopback. The
//! node is now the tunnel — `WgWarpSpec::tunnel` is what [`ServerSpec::endpoint`] answers and what
//! the user reads — while the loopback address the plan dials is chosen per start (`ADR-0118`). This
//! module keeps the row consistent; it does not decide either one.
//!
//! # No secret is stored anywhere but the node's own spec
//!
//! Credentials live inside `spec_json`, exactly as `VlessSpec.uuid` does, which is what makes
//! `ConfigBackupV1` carry a working WARP node for free. There is no `0600` file to lose and no
//! `account.json` to fall out of step with the row (rules §22.11/§22.12 are satisfied by there being
//! nowhere else for a secret to go).

use crate::actor::{backend_to_db, check_revision, db_error, parse_id, protocol_to_db};
use crate::catalog::StoredServer;
use crate::migrations::now_ms;
use neko_domain::{
    ErrorCode, GroupId, PublicError, RuntimeCompatibility, ServerDraft, ServerId, ServerSpec,
};
use rusqlite::{Connection, OptionalExtension, params};

/// The id of the group a WARP node is acquired into, creating it if it is not there yet.
///
/// A group is **found by its label**, never by its name (`ADR-0117`): the label is what makes `a`
/// open the acquire modal and what pins the group to the front of the walk, and a user who renames
/// the group keeps both. The name is only used when this product creates the group itself.
///
/// Created as `manual` — the same kind as every other group a user manages — with the label set. It
/// is deliberately not a `GroupKind` of its own: a WARP group holds ordinary servers and is deleted,
/// reordered and renamed like any other, and a kind would have made it a special case in every list
/// that filters by kind.
///
/// # Errors
///
/// [`ErrorCode::Internal`] when the row cannot be written — the same answer every other write gives.
pub(crate) fn ensure_warp_group(conn: &Connection, name: &str) -> Result<GroupId, PublicError> {
    if let Some(existing) = conn
        .query_row(
            "SELECT id FROM groups WHERE warp_label=1 ORDER BY created_at,id LIMIT 1",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(db_error)?
    {
        return existing.parse().map_err(|error| {
            PublicError::new(ErrorCode::Internal, "the WARP group's id is not a group id")
                .detail(format!("{existing}: {error}"))
        });
    }
    let id = GroupId::new();
    let now = now_ms();
    let next_sort: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(sort_order), -10) + 10 FROM groups",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    conn.execute(
        "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,\
         updated_at,sort_order,warp_label) VALUES(?1,?2,'manual',1,0,0,?3,?3,?4,1)",
        params![id.to_string(), name, now, next_sort],
    )
    .map_err(db_error)?;
    Ok(id)
}

/// Write **one** self-contained WARP node row (`ADR-0117`).
///
/// The old contract machinery is gone: nothing is reconciled, no sidecar port is stored, and there is
/// no per-profile healing. The `a` modal builds the **whole** spec — credentials inside, the same
/// rule every ordinary protocol follows — names it, and writes it once, here. A re-acquisition under
/// the same dedupe key updates the row **in place** (keeping its id, its traffic counters and its
/// position), and a row that already says exactly what this call would write is returned untouched,
/// without bumping the group's revision.
///
/// # Errors
///
/// * [`ErrorCode::NotFound`] when `group_id` does not exist, and [`ErrorCode::InvalidArgument`] when
///   it exists and is not a group servers may live in. WARP's own group is `Manual`, and a `zapret`
///   group is another subsystem's storage partition.
/// * [`ErrorCode::StaleRevision`] when `expected_revision` no longer matches — the ordinary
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
    if let Some((id, existing_spec)) = existing.as_ref()
        && existing_spec == &spec_json
    {
        return parse_id(id.clone()).map_err(db_error);
    }

    let tx = conn.unchecked_transaction().map_err(db_error)?;
    let server_id = if let Some((id, _)) = &existing {
        // Re-acquired node: same key, different material. An `UPDATE`, not a delete-and-insert:
        // the traffic counters are the only record that the old tunnel carried a byte.
        tx.execute(
            "UPDATE servers SET name=?1,protocol=?2,runtime_backend=?3,address=?4,port=?5,\
                 spec_json=?6,search_key=?7,unencrypted=?8,update_rev=update_rev+1,\
                 updated_at=?9 WHERE id=?10",
            params![
                stored.summary.name.as_ref(),
                protocol_to_db(stored.summary.protocol),
                backend_to_db(stored.summary.required_backend),
                stored.summary.address.as_ref(),
                i64::from(stored.summary.port),
                spec_json,
                stored.summary.search_key.as_ref(),
                i64::from(stored.summary.unencrypted),
                now_ms(),
                id
            ],
        )
        .map_err(db_error)?;
        parse_id(id.clone()).map_err(db_error)?
    } else {
        crate::actor::insert_server(&tx, &stored)?;
        stored.summary.id
    };
    tx.execute(
        "UPDATE groups SET revision=revision+1,updated_at=?1 WHERE id=?2",
        params![now_ms(), group_id.to_string()],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(server_id)
}

/// Write one folded node: the iteration-39 migration of an old installation's profile (`ADR-0117`).
///
/// With a recorded row id the fold is an in-place `UPDATE` (the id, the traffic counters and the
/// row's position survive); without one it is an ordinary insert. The spec arrives complete — the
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
        server_id.unwrap_or_default(),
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
    if let Some(id) = server_id {
        conn.execute(
            "UPDATE servers SET name=?1,protocol=?2,runtime_backend=?3,address=?4,port=?5,\
                 spec_json=?6,search_key=?7,unencrypted=?8,updated_at=?9 WHERE id=?10",
            params![
                stored.summary.name.as_ref(),
                protocol_to_db(stored.summary.protocol),
                backend_to_db(stored.summary.required_backend),
                stored.summary.address.as_ref(),
                i64::from(stored.summary.port),
                spec_json,
                stored.summary.search_key.as_ref(),
                i64::from(stored.summary.unencrypted),
                now_ms(),
                id.to_string()
            ],
        )
        .map_err(db_error)?;
        Ok(id)
    } else {
        let tx = conn.unchecked_transaction().map_err(db_error)?;
        crate::actor::insert_server(&tx, &stored)?;
        tx.commit().map_err(db_error)?;
        Ok(stored.summary.id)
    }
}

/// One row of the retired profile catalogue, as the fold reads it (`ADR-0117`).
///
/// Three fields, not the table's seventeen: the fold needs to know **which** old profile it is
/// looking at, what to call the node it becomes, and which `servers` row that profile already owned
/// (so the fold updates that row instead of creating a second one). Everything else the table
/// carried — the transport, the endpoint, the verdict, the slot — is either re-derived from the
/// secrets file or was a fact about a model that no longer exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarpLegacyProfile {
    /// The catalogue id, which is also the secrets file's name.
    pub id: String,
    /// The name the old catalogue gave the profile; it becomes the node's name.
    pub name: String,
    /// The `servers` row this profile published as, when it had one.
    pub server_id: Option<ServerId>,
}

/// Read the retired catalogue. The fold's first step, and this table's **only** reader.
///
/// `Ok(empty)` rather than an error when the table is absent: "the fold has already run" is the
/// ordinary state of every start after the first, and a start that refused because of it would refuse
/// forever. Every other failure is reported — a damaged table is not the same fact as a dropped one.
pub(crate) fn read_legacy_warp_profiles(
    conn: &Connection,
) -> Result<Vec<WarpLegacyProfile>, PublicError> {
    let mut statement = match conn
        .prepare("SELECT id,name,server_id FROM warp_profiles ORDER BY created_at_ms,id")
    {
        Ok(statement) => statement,
        Err(error) if error.to_string().contains("no such table") => return Ok(Vec::new()),
        Err(error) => return Err(db_error(error)),
    };
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    Ok(rows
        .into_iter()
        .map(|(id, name, server_id)| WarpLegacyProfile {
            id,
            name,
            // A row whose `server_id` is unparseable is treated as "no row yet", which is what the
            // fold does with it anyway: it writes a fresh node rather than guessing at a broken id.
            server_id: server_id.and_then(|raw| parse_id(raw).ok()),
        })
        .collect())
}

/// Drop the profile catalogue's table. One way street: the fold has already run, and every node now
/// lives in `servers` with its secrets beside it.
pub(crate) fn drop_warp_profiles_table(conn: &Connection) -> Result<(), PublicError> {
    conn.execute("DROP TABLE IF EXISTS warp_profiles", [])
        .map_err(db_error)?;
    Ok(())
}

/// Drop the subsystem's state row's table. One way street, for the same reason as the catalogue's:
/// everything the row carried is either derived now (the phase) or gone with the model (the slot,
/// the previous Primary, the last probe).
pub(crate) fn drop_warp_state_table(conn: &Connection) -> Result<(), PublicError> {
    conn.execute("DROP TABLE IF EXISTS warp_state", [])
        .map_err(db_error)?;
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// the device and endpoint catalogues (`ADR-0217`)
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// A device as the acquisition panel reads it: the non-secret summary plus the secret material the
/// control layer needs to start a tunnel and write a node.
///
/// Deliberately **not** `Serialize`: `account_json` and `decoy_json` are a private key and its
/// recipe, and nothing on the API surface may ever hold this type. The panel lists
/// [`WarpDeviceSummary`]; only `WarpAcquire` reads this record.
pub struct WarpDeviceRecord {
    pub summary: neko_domain::WarpDeviceSummary,
    /// The serialized `WgAccount`/`MasqueAccount`. A secret.
    pub account_json: String,
    /// The serialized `WarpDecoy`. Empty object when the device had none.
    pub decoy_json: String,
}

impl std::fmt::Debug for WarpDeviceRecord {
    /// Prints the public half only. `account_json` is a private key and `decoy_json` is its recipe;
    /// the `DbMsg` that carries this record derives `Debug`, so the redaction has to live here or a
    /// `{:?}` on a message would put the key in a log (`rule §22.11`).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarpDeviceRecord")
            .field("summary", &self.summary)
            .field("account_json", &"<redacted>")
            .field("decoy_json", &"<redacted>")
            .finish()
    }
}

fn device_kind_from_db(raw: &str) -> Result<neko_domain::WarpTunnelKind, PublicError> {
    match raw {
        "wireguard" => Ok(neko_domain::WarpTunnelKind::WireGuard),
        "masque" => Ok(neko_domain::WarpTunnelKind::Masque),
        other => Err(PublicError::new(
            ErrorCode::Internal,
            format!("the warp_devices row carries an unknown kind: {other}"),
        )),
    }
}

fn device_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, String, String, String, i64, Option<i64>)> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

/// List the devices without their secrets, newest last so the panel's first row is the old one the
/// user has been using.
pub(crate) fn list_warp_devices(
    conn: &Connection,
) -> Result<Vec<neko_domain::WarpDeviceSummary>, PublicError> {
    let mut statement = conn
        .prepare(
            "SELECT id,name,kind,device_id,created_at_ms,last_used_at_ms \
             FROM warp_devices ORDER BY created_at_ms,id",
        )
        .map_err(db_error)?;
    let rows = statement
        .query_map([], device_row)
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    rows.into_iter()
        .map(
            |(id, name, kind, device_id, created_at_ms, last_used_at_ms)| {
                Ok(neko_domain::WarpDeviceSummary {
                    id,
                    name,
                    kind: device_kind_from_db(&kind)?,
                    device_id,
                    created_at_ms,
                    last_used_at_ms,
                })
            },
        )
        .collect()
}

/// Read one device **with** its secrets. The only reader of `account_json`, and only the acquire
/// path calls it.
pub(crate) fn read_warp_device(
    conn: &Connection,
    id: &str,
) -> Result<Option<WarpDeviceRecord>, PublicError> {
    conn.query_row(
        "SELECT id,name,kind,device_id,created_at_ms,last_used_at_ms,account_json,decoy_json \
         FROM warp_devices WHERE id=?1",
        [id],
        |row| {
            let (id, name, kind, device_id, created_at_ms, last_used_at_ms) = device_row(row)?;
            Ok((
                id,
                name,
                kind,
                device_id,
                created_at_ms,
                last_used_at_ms,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
            ))
        },
    )
    .optional()
    .map_err(db_error)?
    .map(
        |(id, name, kind, device_id, created_at_ms, last_used_at_ms, account_json, decoy_json)| {
            Ok(WarpDeviceRecord {
                summary: neko_domain::WarpDeviceSummary {
                    id,
                    name,
                    kind: device_kind_from_db(&kind)?,
                    device_id,
                    created_at_ms,
                    last_used_at_ms,
                },
                account_json,
                decoy_json,
            })
        },
    )
    .transpose()
}

/// Store a device. Idempotent by Cloudflare `device_id`: importing the same `.conf` twice updates
/// the row rather than growing a second copy, which is the same rule the node's dedupe key uses.
pub(crate) fn create_warp_device(
    conn: &Connection,
    name: &str,
    kind: neko_domain::WarpTunnelKind,
    device_id: &str,
    account_json: &str,
    decoy_json: &str,
) -> Result<neko_domain::WarpDeviceSummary, PublicError> {
    let now = now_ms();
    conn.execute(
        "INSERT INTO warp_devices(id,name,kind,device_id,account_json,decoy_json,created_at_ms) \
         VALUES(?1,?2,?3,?4,?5,?6,?7) \
         ON CONFLICT(device_id) DO UPDATE SET name=excluded.name,kind=excluded.kind, \
             account_json=excluded.account_json,decoy_json=excluded.decoy_json",
        params![
            ServerId::new().to_string(),
            name,
            kind.as_str(),
            device_id,
            account_json,
            decoy_json,
            now
        ],
    )
    .map_err(db_error)?;
    conn.query_row(
        "SELECT id,name,kind,device_id,created_at_ms,last_used_at_ms \
         FROM warp_devices WHERE device_id=?1",
        [device_id],
        device_row,
    )
    .map_err(db_error)
    .and_then(
        |(id, name, kind, device_id, created_at_ms, last_used_at_ms)| {
            Ok(neko_domain::WarpDeviceSummary {
                id,
                name,
                kind: device_kind_from_db(&kind)?,
                device_id,
                created_at_ms,
                last_used_at_ms,
            })
        },
    )
}

/// Delete a device and its endpoint measurements. Nodes are snapshots and are untouched.
pub(crate) fn delete_warp_device(conn: &Connection, id: &str) -> Result<(), PublicError> {
    let device_id: Option<String> = conn
        .query_row(
            "SELECT device_id FROM warp_devices WHERE id=?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let Some(device_id) = device_id else {
        return Err(PublicError::new(
            ErrorCode::NotFound,
            "the WARP device is not in the catalogue",
        ));
    };
    conn.execute(
        "DELETE FROM warp_endpoints WHERE device_id=?1",
        [&device_id],
    )
    .map_err(db_error)?;
    conn.execute("DELETE FROM warp_devices WHERE id=?1", [id])
        .map_err(db_error)?;
    Ok(())
}

/// Mark a device as used, so the panel can put it first after a restart if that is ever wanted.
pub(crate) fn touch_warp_device(conn: &Connection, id: &str) -> Result<(), PublicError> {
    conn.execute(
        "UPDATE warp_devices SET last_used_at_ms=?1 WHERE id=?2",
        params![now_ms(), id],
    )
    .map_err(db_error)?;
    Ok(())
}

/// The columns [`list_warp_endpoints`] reads, named so the row mapper does not restate a five-tuple
/// at two call sites.
type EndpointRow = (String, i64, Option<String>, Option<i64>, i64);

fn endpoint_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<EndpointRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ))
}

/// Every measured endpoint of one device, best first.
pub(crate) fn list_warp_endpoints(
    conn: &Connection,
    device_id: &str,
) -> Result<Vec<neko_domain::WarpEndpointSummary>, PublicError> {
    let mut statement = conn
        .prepare(
            "SELECT address,port,colo,latency_ms,measured_at_ms FROM warp_endpoints \
             WHERE device_id=?1 ORDER BY latency_ms IS NULL, latency_ms, address, port",
        )
        .map_err(db_error)?;
    let rows = statement
        .query_map([device_id], endpoint_row)
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    rows.into_iter()
        .map(|(address, port, colo, latency_ms, measured_at_ms)| {
            Ok(neko_domain::WarpEndpointSummary {
                address,
                port: u16::try_from(port).map_err(|_| {
                    PublicError::new(
                        ErrorCode::Internal,
                        "a warp_endpoints row has an invalid port",
                    )
                })?,
                colo,
                latency_ms: latency_ms.and_then(|value| u32::try_from(value).ok()),
                measured_at_ms,
            })
        })
        .collect()
}

/// Record measurements for one device. Called with only the rows that answered; a failure is not a
/// row (the panel must not offer an endpoint nobody reached).
pub(crate) fn record_warp_endpoints(
    conn: &Connection,
    device_id: &str,
    rows: &[neko_domain::WarpEndpointSummary],
    seed: Option<&str>,
) -> Result<(), PublicError> {
    for row in rows {
        conn.execute(
            "INSERT INTO warp_endpoints(id,device_id,address,port,colo,latency_ms,measured_at_ms,seed) \
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8) \
             ON CONFLICT(device_id,address,port) DO UPDATE SET colo=excluded.colo, \
                 latency_ms=excluded.latency_ms,measured_at_ms=excluded.measured_at_ms, \
                 seed=excluded.seed",
            params![
                ServerId::new().to_string(),
                device_id,
                row.address,
                i64::from(row.port),
                row.colo,
                row.latency_ms.map(i64::from),
                row.measured_at_ms,
                seed
            ],
        )
        .map_err(db_error)?;
    }
    Ok(())
}

/// Forget every measured endpoint of a device — the `r` key's "erase the list and rescan".
pub(crate) fn delete_warp_endpoints(conn: &Connection, device_id: &str) -> Result<(), PublicError> {
    conn.execute("DELETE FROM warp_endpoints WHERE device_id=?1", [device_id])
        .map_err(db_error)?;
    Ok(())
}
