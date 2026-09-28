use neko_domain::{GroupId, ProfileId, ServerSpec};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MIGRATION_1: &str = include_str!("../migrations/0001_initial.sql");
const MIGRATION_2: &str = include_str!("../migrations/0002_group_sort_order.sql");
const MIGRATION_3: &str = include_str!("../migrations/0003_runtime_backend.sql");
const MIGRATION_4: &str = include_str!("../migrations/0004_zapret.sql");
const MIGRATION_5: &str = include_str!("../migrations/0005_runtime_journal_zapret_slot.sql");
const MIGRATION_6: &str = include_str!("../migrations/0006_zapret_test_degree.sql");
const MIGRATION_7: &str = include_str!("../migrations/0007_zapret_last_strategy.sql");
pub(crate) const CURRENT_SCHEMA_VERSION: i64 = 7;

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
    if current < 4 {
        // `0004` rebuilds the `groups` table to widen its `kind` CHECK constraint, and that
        // rebuild has to `DROP TABLE groups`. With foreign keys enabled that drop runs an implicit
        // `DELETE FROM groups`, and the `ON DELETE CASCADE` clauses on `servers` and
        // `subscriptions` would take the whole catalog with it. `PRAGMA foreign_keys` is silently
        // ignored inside a transaction, so it is toggled around the transaction, not within it.
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let outcome = apply_zapret_migration(conn);
        // Restore enforcement unconditionally: leaving it off would make every later statement on
        // this connection skip referential checks without reporting anything.
        let restored = conn.execute_batch("PRAGMA foreign_keys = ON;");
        outcome?;
        restored?;
    }
    if current < 5 {
        // `0005` rebuilds `runtime_journal`, which no table references and which references no
        // table. That is the whole difference from `0004`: the implicit `DELETE` that `DROP TABLE`
        // performs has nothing to cascade into, so enforcement can stay on and the batch needs no
        // `foreign_key_check` afterwards. It still runs in a transaction so a failure leaves the
        // journal at version 4 rather than half-rebuilt.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_5)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(5, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 6 {
        // `0006` and `0007` are pure `ALTER TABLE … ADD COLUMN` batches. Nothing is dropped and
        // nothing is rebuilt, so unlike `0004`/`0005` there is no cascade to avoid and no index to
        // recreate — only the added columns' defaults, which is why the two run together: they are
        // one change to how the raw tier records what it has been doing, and a failure between them
        // would leave a database the code below cannot read.
        //
        // `0007` adds a column with a `REFERENCES` clause. SQLite permits that only while the
        // column's default is NULL, which is exactly the state the migration wants: a database that
        // has never chosen a strategy has nothing remembered, and the TUI's fallback chain reads
        // NULL as "never chose".
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_6)?;
        tx.execute_batch(MIGRATION_7)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(6, ?1), (7, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    ensure_seed_data(conn)?;
    Ok(())
}

fn apply_zapret_migration(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(MIGRATION_4)?;
    tx.execute(
        "INSERT INTO schema_migrations(version, applied_at) VALUES(4, ?1)",
        [now_ms()],
    )?;
    tx.commit()?;
    // With enforcement off, the rebuild could not have reported a broken reference. Fail loudly
    // rather than leave a catalog whose rows point at groups that no longer exist.
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let mut rows = stmt.query([])?;
    if let Some(row) = rows.next()? {
        let table: String = row.get(0)?;
        return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(
            std::io::Error::other(format!(
                "migration 0004 left dangling foreign key references in `{table}`"
            )),
        )));
    }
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
    let zapret_engine_count: i64 = conn.query_row(
        "SELECT COUNT(1) FROM zapret_engine_state WHERE id=1",
        [],
        |row| row.get(0),
    )?;
    if zapret_engine_count == 0 {
        conn.execute(
            "INSERT INTO zapret_engine_state(id,active_strategy_id,engine,generation,pid,status,last_error,updated_at) VALUES(1,NULL,NULL,0,NULL,'idle',NULL,?1)",
            [now],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{ServerId, SubscriptionId};

    /// Build a database that is exactly at schema version 3 — the shape a released build left
    /// behind — so the v3 -> v4 upgrade can be exercised against real rows.
    fn open_v3(path: &Path) -> Connection {
        let conn = Connection::open(path).expect("open v3 database");
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .expect("enable foreign keys");
        conn.execute_batch(MIGRATION_1).expect("migration 1");
        conn.execute_batch(MIGRATION_2).expect("migration 2");
        conn.execute_batch(MIGRATION_3).expect("migration 3");
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(1, ?1), (2, ?1), (3, ?1)",
            [now_ms()],
        )
        .expect("record applied versions");
        conn
    }

    /// Build a database that is exactly at schema version 4 — the shape Z0..Z2 left behind — so the
    /// v4 -> v5 journal rebuild can be exercised against real rows.
    ///
    /// `0004` rebuilds `groups`, so it is applied with enforcement relaxed exactly as `migrate` does;
    /// applying it with foreign keys on would cascade the seeded catalog away and the test would be
    /// measuring the wrong thing.
    fn open_v4(path: &Path) -> Connection {
        let conn = open_v3(path);
        conn.execute_batch("PRAGMA foreign_keys = OFF;")
            .expect("relax foreign keys");
        conn.execute_batch(MIGRATION_4).expect("migration 4");
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .expect("restore foreign keys");
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(4, ?1)",
            [now_ms()],
        )
        .expect("record applied version 4");
        conn
    }

    /// Seed a v3 database with one subscription group holding two servers, plus the profile and
    /// `app_state` rows that also point at it.
    fn seed_v3_catalog(conn: &Connection) -> GroupId {
        let now = now_ms();
        let group = GroupId::new();
        conn.execute(
            "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at,sort_order) VALUES(?1,'My Subscription','subscription',3,111,222,?2,?2,10)",
            params![group.to_string(), now],
        )
        .expect("seed group");
        conn.execute(
            "INSERT INTO subscriptions(id,group_id,url,source_type,enabled,source_rev,created_at,updated_at) VALUES(?1,?2,'https://example.com/sub.txt','http',1,1,?3,?3)",
            params![SubscriptionId::new().to_string(), group.to_string(), now],
        )
        .expect("seed subscription");
        for port in [1080u16, 1081] {
            conn.execute(
                "INSERT INTO servers(id,group_id,protocol,address,port,name,dedupe_key,sort_order,search_key,spec_schema_version,spec_json,created_at,updated_at) VALUES(?1,?2,'socks','127.0.0.1',?3,?4,?5,0,?4,1,'{}',?6,?6)",
                params![
                    ServerId::new().to_string(),
                    group.to_string(),
                    i64::from(port),
                    format!("node-{port}"),
                    format!("socks:127.0.0.1:{port}"),
                    now
                ],
            )
            .expect("seed server");
        }
        // Four tables reference `groups`; a rebuild that got the rename wrong would strand these.
        let profile = ProfileId::new();
        conn.execute(
            "INSERT INTO profiles(id,name,mode,selected_group_id,selected_server_id,final_outbound,active,created_at,updated_at) VALUES(?1,'Default','global_proxy',?2,NULL,'proxy',1,?3,?3)",
            params![profile.to_string(), group.to_string(), now],
        )
        .expect("seed profile");
        conn.execute(
            "INSERT INTO app_state(id,current_group_id,current_profile_id,updated_at) VALUES(1,?1,?2,?3)",
            params![group.to_string(), profile.to_string(), now],
        )
        .expect("seed app state");
        group
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0)).expect("count")
    }

    /// Migration 0004 rebuilds `groups` to widen its `kind` CHECK. The rebuild has to `DROP TABLE
    /// groups`, which with foreign keys enabled would cascade through `servers` and
    /// `subscriptions`; this is the regression test for that.
    #[test]
    fn upgrading_a_populated_v3_catalog_to_the_current_schema_preserves_every_row() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v3-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v3(&path);
        let group = seed_v3_catalog(&conn);
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM servers"), 2);

        migrate(&conn).expect("upgrade to the current schema");

        assert_eq!(
            count(&conn, "SELECT MAX(version) FROM schema_migrations"),
            CURRENT_SCHEMA_VERSION
        );
        // The whole point: the cascade that `DROP TABLE groups` would have triggered did not run.
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM servers"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM subscriptions"), 1);
        let (name, kind, revision, up): (String, String, i64, i64) = conn
            .query_row(
                "SELECT name,kind,revision,traffic_up_total FROM groups WHERE id=?1",
                [group.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .expect("group survived");
        assert_eq!(
            (name.as_str(), kind.as_str(), revision, up),
            ("My Subscription", "subscription", 3, 111)
        );
        // Every table that referenced the old `groups` must still resolve after the rename.
        assert_eq!(
            count(
                &conn,
                "SELECT COUNT(1) FROM profiles p JOIN groups g ON g.id=p.selected_group_id"
            ),
            1
        );
        assert_eq!(
            count(
                &conn,
                "SELECT COUNT(1) FROM app_state a JOIN groups g ON g.id=a.current_group_id"
            ),
            1
        );

        drop(conn);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_v4_upgrade_restores_enforcement_and_widens_the_kind_check() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v3-fk-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v3(&path);
        seed_v3_catalog(&conn);
        migrate(&conn).expect("upgrade to the current schema");

        // The index dropped along with the old table must be back.
        assert_eq!(
            count(
                &conn,
                "SELECT COUNT(1) FROM sqlite_master WHERE type='index' AND name='idx_groups_sort_order'"
            ),
            1
        );
        // `PRAGMA foreign_keys` is a no-op inside a transaction, so the migration toggles it around
        // the transaction; forgetting to restore it would silently disable every later check.
        assert_eq!(
            conn.query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))
                .expect("fk pragma"),
            1
        );
        assert!(
            conn.prepare("PRAGMA foreign_key_check")
                .expect("prepare")
                .query([])
                .expect("query")
                .next()
                .expect("no error")
                .is_none(),
            "the rebuilt catalog must not have dangling references"
        );

        // The widened CHECK now admits `zapret` while still rejecting anything else.
        conn.execute(
            "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at,sort_order) VALUES(?1,'Strategies','zapret',1,0,0,?2,?2,20)",
            params![GroupId::new().to_string(), now_ms()],
        )
        .expect("zapret group is accepted after the rebuild");
        assert!(
            conn.execute(
                "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,created_at,updated_at,sort_order) VALUES(?1,'Bogus','wireguard',1,0,0,?2,?2,30)",
                params![GroupId::new().to_string(), now_ms()],
            )
            .is_err(),
            "an unknown group kind must still be rejected"
        );

        // Running the migration again must be a no-op, not a second rebuild.
        migrate(&conn).expect("second migrate is idempotent");
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM servers"), 2);

        drop(conn);
        let _ = std::fs::remove_file(path);
    }

    /// Migration `0005` rebuilds `runtime_journal` to widen its `slot` CHECK. Two failures here are
    /// silent, which is why both are asserted: the copy step can lose rows (crash recovery for every
    /// live slot would then quietly do nothing), and the widened CHECK can be widened too far (a typo
    /// in `runtime_slot_to_db` would land in the table instead of failing).
    #[test]
    fn upgrading_a_populated_v4_journal_to_v5_keeps_every_row_and_admits_zapret() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v4-journal-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v4(&path);
        let now = now_ms();
        for (slot, pid) in [("primary", 100i64), ("tun", 200), ("aux", 300)] {
            conn.execute(
                "INSERT INTO runtime_journal(slot,generation,plan_hash,owner_instance_id,pid,process_start_id,config_path,privileged,status,updated_at) VALUES(?1,7,'hash','owner',?2,'start','/tmp/config.json',0,'running',?3)",
                params![slot, pid, now],
            )
            .expect("seed journal row");
        }

        migrate(&conn).expect("upgrade to v5");

        assert_eq!(
            count(&conn, "SELECT MAX(version) FROM schema_migrations"),
            CURRENT_SCHEMA_VERSION
        );
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM runtime_journal"), 3);
        assert_eq!(
            conn.query_row(
                "SELECT pid FROM runtime_journal WHERE slot='tun'",
                [],
                |row| { row.get::<_, i64>(0) }
            )
            .expect("the tun row survived the rebuild"),
            200
        );
        assert_eq!(
            conn.query_row(
                "SELECT config_path FROM runtime_journal WHERE slot='primary'",
                [],
                |row| row.get::<_, String>(0)
            )
            .expect("every column was copied, not just the key"),
            "/tmp/config.json"
        );

        // The fifth plane is now admissible...
        conn.execute(
            "INSERT INTO runtime_journal(slot,generation,plan_hash,owner_instance_id,pid,process_start_id,config_path,privileged,status,updated_at) VALUES('zapret',1,'hash','owner',400,'start',NULL,0,'running',?1)",
            [now],
        )
        .expect("the zapret slot is accepted after the rebuild");
        // ...and nothing else became admissible along with it.
        assert!(
            conn.execute(
                "INSERT INTO runtime_journal(slot,generation,plan_hash,owner_instance_id,pid,process_start_id,config_path,privileged,status,updated_at) VALUES('aux2',1,'hash','owner',500,'start',NULL,0,'running',?1)",
                [now],
            )
            .is_err(),
            "an unknown slot must still be rejected"
        );

        migrate(&conn).expect("second migrate is idempotent");
        assert_eq!(
            count(&conn, "SELECT COUNT(1) FROM runtime_journal"),
            4,
            "a second migrate must not rebuild (and therefore must not truncate) the journal"
        );

        drop(conn);
        let _ = std::fs::remove_file(path);
    }
}
