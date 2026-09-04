use neko_domain::{GroupId, ProfileId};
use rusqlite::{Connection, params};
use std::time::{SystemTime, UNIX_EPOCH};

const MIGRATION_1: &str = include_str!("../migrations/0001_initial.sql");

pub(crate) fn now_ms() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    i64::try_from(millis).unwrap_or(i64::MAX)
}

pub(crate) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;\nPRAGMA journal_mode = WAL;\nPRAGMA synchronous = NORMAL;\nPRAGMA busy_timeout = 5000;",
    )?;
    conn.execute_batch(MIGRATION_1)?;
    let exists: i64 = conn.query_row(
        "SELECT COUNT(1) FROM schema_migrations WHERE version = 1",
        [],
        |row| row.get(0),
    )?;
    if exists == 0 {
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(1, ?1)",
            [now_ms()],
        )?;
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
            "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at) VALUES(?1,'Default','manual',1,0,0,?2,?2)",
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
                "SELECT id FROM groups ORDER BY created_at,id LIMIT 1",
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
                "SELECT id FROM groups ORDER BY created_at,id LIMIT 1",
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
