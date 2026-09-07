use neko_domain::{GroupId, ProfileId, ServerSpec};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MIGRATION_1: &str = include_str!("../migrations/0001_initial.sql");
const MIGRATION_2: &str = include_str!("../migrations/0002_group_sort_order.sql");
const MIGRATION_3: &str = include_str!("../migrations/0003_runtime_backend.sql");
pub(crate) const CURRENT_SCHEMA_VERSION: i64 = 3;

pub(crate) fn now_ms() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    i64::try_from(millis).unwrap_or(i64::MAX)
}

/// Before changing an existing schema, checkpoint WAL and copy the database plus any
/// remaining WAL/SHM sidecars. Fresh/empty databases do not need a backup.
pub(crate) fn prepare_migration_backup(path: &Path) -> Result<Option<PathBuf>, rusqlite::Error> {
    if !path.is_file() || std::fs::metadata(path).map_or(true, |m| m.len() == 0) {
        return Ok(None);
    }
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let has_migrations: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='schema_migrations')",
        [],
        |row| row.get(0),
    )?;
    let current = if has_migrations {
        conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get::<_, Option<i64>>(0)
        })?
        .unwrap_or(0)
    } else {
        0
    };
    if current >= CURRENT_SCHEMA_VERSION {
        return Ok(None);
    }
    // A checkpoint makes the main DB a complete snapshot. We still copy sidecars if they
    // remain, which is useful for post-mortem diagnosis and follows the handbook's rule.
    let _: Option<(i64, i64, i64)> = conn
        .query_row("PRAGMA wal_checkpoint(FULL)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    drop(conn);

    let stamp = now_ms();
    let file_name = path
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or("catalog-v1.sqlite3");
    let backup = path.with_file_name(format!("{file_name}.backup-{stamp}"));
    std::fs::copy(path, &backup)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    for suffix in ["-wal", "-shm"] {
        let source = PathBuf::from(format!("{}{suffix}", path.display()));
        if source.is_file() {
            let target = PathBuf::from(format!("{}{suffix}", backup.display()));
            std::fs::copy(&source, &target)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        }
    }
    Ok(Some(backup))
}

pub(crate) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;\nPRAGMA journal_mode = WAL;\nPRAGMA synchronous = NORMAL;\nPRAGMA busy_timeout = 5000;",
    )?;

    // Migration 1 is idempotent so it also bootstraps the migration table on a fresh DB.
    conn.execute_batch(MIGRATION_1)?;
    let mut current: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;
    if current == 0 {
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(1, ?1)",
            [now_ms()],
        )?;
        current = 1;
    }
    if current < 2 {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_2)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(2, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
        current = 2;
    }
    if current < 3 {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_3)?;
        {
            let mut stmt = tx.prepare("SELECT id,spec_json FROM servers")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut updates = Vec::new();
            for row in rows {
                let (id, spec_json) = row?;
                if let Ok(spec) = serde_json::from_str::<ServerSpec>(&spec_json) {
                    updates.push((id, spec.required_backend().to_string().replace('-', "_")));
                }
            }
            drop(stmt);
            for (id, backend) in updates {
                tx.execute(
                    "UPDATE servers SET runtime_backend=?1 WHERE id=?2",
                    rusqlite::params![backend, id],
                )?;
            }
        }
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(3, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    ensure_seed_data(conn)?;
    Ok(())
}

fn ensure_seed_data(conn: &Connection) -> rusqlite::Result<()> {
    let group_count: i64 = conn.query_row("SELECT COUNT(1) FROM groups", [], |row| row.get(0))?;
    let now = now_ms();
    let mut current_group = None;
    if group_count == 0 {
        let id = GroupId::new();
        conn.execute(
            "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at,sort_order) VALUES(?1,'Default','manual',1,0,0,?2,?2,0)",
            params![id.to_string(), now],
        )?;
        current_group = Some(id);
    }

    let profile_count: i64 =
        conn.query_row("SELECT COUNT(1) FROM profiles", [], |row| row.get(0))?;
    let mut current_profile = None;
    if profile_count == 0 {
        let id = ProfileId::new();
        let group = current_group.or_else(|| {
            conn.query_row(
                "SELECT id FROM groups ORDER BY sort_order,created_at,id LIMIT 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .and_then(|s| s.parse().ok())
        });
        conn.execute(
            "INSERT INTO profiles(id,name,mode,selected_group_id,selected_server_id,final_outbound,active,created_at,updated_at) VALUES(?1,'Default','global_proxy',?2,NULL,'proxy',1,?3,?3)",
            params![id.to_string(), group.map(|g| g.to_string()), now],
        )?;
        current_profile = Some(id);
    }

    let app_state_count: i64 =
        conn.query_row("SELECT COUNT(1) FROM app_state WHERE id=1", [], |row| {
            row.get(0)
        })?;
    if app_state_count == 0 {
        let group = current_group.or_else(|| {
            conn.query_row(
                "SELECT id FROM groups ORDER BY sort_order,created_at,id LIMIT 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .and_then(|s| s.parse().ok())
        });
        let profile = current_profile.or_else(|| {
            conn.query_row(
                "SELECT id FROM profiles WHERE active=1 LIMIT 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .and_then(|s| s.parse().ok())
        });
        conn.execute(
            "INSERT INTO app_state(id,current_group_id,current_profile_id,updated_at) VALUES(1,?1,?2,?3)",
            params![group.map(|g| g.to_string()), profile.map(|p| p.to_string()), now],
        )?;
    }

    let runtime_count: i64 =
        conn.query_row("SELECT COUNT(1) FROM runtime_state WHERE id=1", [], |row| {
            row.get(0)
        })?;
    if runtime_count == 0 {
        conn.execute(
            "INSERT INTO runtime_state(id,desired_generation,desired_json,last_apply_error,updated_at) VALUES(1,0,'null',NULL,?1)",
            [now],
        )?;
    }
    let proxy_count: i64 = conn.query_row(
        "SELECT COUNT(1) FROM system_proxy_journal WHERE id=1",
        [],
        |row| row.get(0),
    )?;
    if proxy_count == 0 {
        conn.execute(
            "INSERT INTO system_proxy_journal(id,generation,enabled_by_us,status,updated_at) VALUES(1,0,0,'idle',?1)",
            [now],
        )?;
    }
    Ok(())
}
