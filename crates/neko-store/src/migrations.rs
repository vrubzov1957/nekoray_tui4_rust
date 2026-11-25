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
const MIGRATION_8: &str = include_str!("../migrations/0008_zapret_armed_status.sql");
const MIGRATION_10: &str = include_str!("../migrations/0010_dns_journal.sql");
const MIGRATION_11: &str = include_str!("../migrations/0011_zapret_engine_family.sql");
const MIGRATION_12: &str = include_str!("../migrations/0012_warp_state.sql");
const MIGRATION_13: &str = include_str!("../migrations/0013_zapret_partial_groups.sql");
const MIGRATION_14: &str = include_str!("../migrations/0014_zapret_outcome_vocabulary.sql");
const MIGRATION_15: &str = include_str!("../migrations/0015_warp_profiles.sql");
const MIGRATION_16: &str = include_str!("../migrations/0016_warp_profile_rows.sql");
const MIGRATION_17: &str = include_str!("../migrations/0017_warp_label.sql");
const MIGRATION_18: &str = include_str!("../migrations/0018_warp_group_label_backfill.sql");
const MIGRATION_19: &str = include_str!("../migrations/0019_chain_measured.sql");
const MIGRATION_20: &str = include_str!("../migrations/0020_runtime_layer.sql");
const MIGRATION_21: &str = include_str!("../migrations/0021_runtime_layer_auto.sql");
const MIGRATION_22: &str = include_str!("../migrations/0022_zapret_test_reason.sql");
const MIGRATION_23: &str = include_str!("../migrations/0023_warp_masque_on_xray.sql");
const MIGRATION_24: &str = include_str!("../migrations/0024_warp_one_engine.sql");
const MIGRATION_25: &str = include_str!("../migrations/0025_sing_box_lx_backend.sql");
/// `0026` is data-only, but it still has a file: the schema version and a registered step must not
/// drift apart (`verify-static.py`'s `schema_step_is_current`). See the file's own header.
const MIGRATION_26: &str = include_str!("../migrations/0026_xhttp_backend_repair.sql");
const MIGRATION_27: &str = include_str!("../migrations/0027_server_unencrypted.sql");
const MIGRATION_28: &str = include_str!("../migrations/0028_server_test_degree.sql");
const MIGRATION_29: &str = include_str!("../migrations/0029_warp_devices_endpoints.sql");
const MIGRATION_30: &str = include_str!("../migrations/0030_group_last_test.sql");
const MIGRATION_31: &str = include_str!("../migrations/0031_runtime_journal_mega_slot.sql");
const MIGRATION_32: &str = include_str!("../migrations/0032_group_row_facts.sql");
const MIGRATION_33: &str = include_str!("../migrations/0033_router_ports_and_targets.sql");
const MIGRATION_34: &str = include_str!("../migrations/0034_router_off.sql");
const MIGRATION_35: &str = include_str!("../migrations/0035_router_shuffle.sql");
const MIGRATION_36: &str = include_str!("../migrations/0036_mieru_backend.sql");
/// A **repair**, not a schema step — see the block in [`migrate`] and the file's own header for why
/// it lives outside `migrations/`.
const REPAIR_9: &str = include_str!("../repairs/0009_zapret_last_strategy_restored.sql");
/// `0026` is a **data** step, not a schema one: `0025` already widened the CHECK, so there is no SQL
/// file. It moves only the rows whose stored engine cannot render their own spec (`ADR-0213`).
pub(crate) const CURRENT_SCHEMA_VERSION: i64 = 36;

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
    if current < 8 {
        // `0008` rebuilds `zapret_engine_state` to widen its `status` CHECK constraint, the way `0004`
        // rebuilt `groups` to widen `kind` — but it needs none of `0004`'s care, and the difference is
        // the reason enforcement stays on here. No table references `zapret_engine_state`, so the
        // implicit `DELETE` that `DROP TABLE` performs has nothing to cascade into; it owns no
        // indexes, so there is none to recreate; and the outgoing `REFERENCES zapret_strategies(id)`
        // is carried onto the new table verbatim. It still runs in a transaction, so a failure leaves
        // the table at version 7 rather than half-rebuilt.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_8)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(8, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 9 {
        // `0009` restores a column that the **first** version of `0008` dropped. `0008` is a rebuild,
        // and a rebuild restates the table in full: the first version was written from the schema as
        // it stood before `0007`, so its `CREATE TABLE` omitted `last_strategy_id` and its copy did
        // not carry it. Every read of the engine slot then failed with
        // `no such column: last_strategy_id`, which took the `z` control down with it.
        //
        // `0008` is fixed, so a database upgrading from v7 in one go never loses the column and this
        // batch has nothing to do. The guard is here rather than in the SQL because SQLite has no
        // `ADD COLUMN IF NOT EXISTS` and a duplicate `ADD COLUMN` is a hard error — running it
        // unguarded would break every *correct* database, which is the failure mode this migration
        // exists to prevent. `PRAGMA table_info` is the check, and it is the same question a reader
        // would ask by hand.
        //
        // The batch is not in `migrations/`, and that is a contract rather than a filing preference:
        // the files there are the recipe for building the **current** schema, applied in order to an
        // empty database — `scripts/verify-static.py` does exactly that — so an unconditional
        // `ADD COLUMN` among them would fail on a fresh database, where `0008` already added the
        // column. A batch that only makes sense against one *broken* shape belongs in `repairs/`.
        let tx = conn.unchecked_transaction()?;
        if !column_exists(&tx, "zapret_engine_state", "last_strategy_id")? {
            tx.execute_batch(REPAIR_9)?;
        }
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(9, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 10 {
        // `0010` is a plain `CREATE TABLE IF NOT EXISTS` — the whole of the DNS journal, and the
        // simplest migration in this file. It carries no data because it has no predecessor: nothing
        // references the table and it references nothing, so unlike `0004` and `0005` there is no
        // cascade to avoid, no table to rebuild and no rows to move. The seed row is inserted with the
        // others in [`ensure_seed_data`], which is also what makes a database that reaches v10 by any
        // route end up in the same shape.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_10)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(10, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 11 {
        // `0011` is a single `ALTER TABLE … ADD COLUMN` plus an index — the additive shape, like
        // `0006`/`0007`. The added column is `NOT NULL DEFAULT 'nfqws1'`, which every existing row
        // already is, so there is nothing to backfill and no table to rebuild; a failure leaves the
        // schema at version 10 rather than half-migrated.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_11)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(11, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 12 {
        // `0012` is `CREATE TABLE IF NOT EXISTS` plus its own seed row — the same shape as `0010`,
        // and for the same reason it is the simplest kind of step: nothing references `warp_state`
        // and it references nothing, so there is no cascade to dodge and no table to rebuild. The
        // difference from `0010` is that the seed row ships **with** the migration instead of in
        // [`ensure_seed_data`]: this table is read on the first status line of a fresh installation,
        // and a row that only appeared during seeding would make "the row is missing" a state the
        // reader has to handle for no reason.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_12)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(12, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 13 {
        // `0013` is a single `ALTER TABLE … ADD COLUMN` — the additive shape, like `0006`/`0007` and
        // `0011`, and for the same reason it needs none of `0004`'s care: nothing is dropped, nothing
        // is rebuilt, and there is no cascade to avoid. The added column is `NOT NULL DEFAULT ''`,
        // which is what every existing row already means — a degree recorded before this column
        // existed has no partial group by construction — so there is nothing to backfill. A failure
        // leaves the schema at version 12 rather than half-migrated.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_13)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(13, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 14 {
        // `0014` widens `zapret_strategies.test_outcome` to admit `harmful` and `unusable`, which
        // means rebuilding the table — SQLite has no way to redefine a `CHECK`. The rebuild needs
        // enforcement off, and the reason is *not* the one `0004` had: nothing cascades **out of**
        // `zapret_strategies`, but `zapret_engine_state.active_strategy_id` references it with
        // `ON DELETE SET NULL`, so an enforced `DROP TABLE` would run an implicit `DELETE` and clear
        // the user's active strategy. `apply_zapret_migration` is the shared helper for exactly this
        // shape — toggle outside the transaction, run, restore, `PRAGMA foreign_key_check`.
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let outcome = apply_outcome_vocabulary_migration(conn);
        let restored = conn.execute_batch("PRAGMA foreign_keys = ON;");
        outcome?;
        restored?;
    }
    if current < 15 {
        // `0015` is `CREATE TABLE IF NOT EXISTS` plus two indexes — the additive shape, like `0010`
        // and `0012`, and for the same reason it needs none of `0004`'s care: nothing is dropped,
        // nothing is rebuilt, and nothing references the new table. There is no seed row: an empty
        // catalogue is a true and ordinary state, and a machine that has never added a profile has no
        // profile — which is exactly what `warp_state` already says through `registered_at` being
        // NULL. The legacy `account.json` is materialised into a row **in code**, lazily, because it
        // is idempotent by name and because a row created here could not hold the secrets file that
        // makes the row usable.
        //
        // The table is created whether or not this build has the `warp` feature (`ADR-0084`), the way
        // `0012` is: three binaries share one database, and a schema that depended on a build flag
        // would make "what version is this database" depend on which binary last opened it.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_15)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(15, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 16 {
        // `0016` is two `ALTER TABLE … ADD COLUMN` statements plus two partial indexes — the additive
        // shape, like `0006`/`0007`, `0011` and `0013`, and for the same reason it needs none of
        // `0004`'s care: nothing is dropped, nothing is rebuilt, and nothing references the new
        // columns. Both are nullable with no default, which is what every existing row already means —
        // a profile recorded before this column existed has no row and no slot — so there is nothing
        // to backfill. A failure leaves the schema at version 15 rather than half-migrated.
        //
        // The `is_active` unique index is deliberately **not** touched: it answers "which profile a
        // bare `warp up` starts", which stays single. Several sidecars running at once is a fact about
        // the engine, not about this column, and the file's own header says so.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_16)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(16, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 17 {
        // `0017` — the WARP group's label (`ADR-0117`). One `ALTER TABLE … ADD COLUMN` with a
        // default: the additive shape, like `0006`/`0007`, `0011` and `0013`, so nothing is dropped,
        // nothing is rebuilt and no existing row changes shape. `warp_label=0` is exactly the old
        // behaviour for every group that is not the WARP group.
        //
        // The **tables** the old model used (`warp_profiles`, `warp_state`) are not dropped here.
        // They are dropped by the fold, in code, because the fold has to read them first and because
        // it must be able to stop half-way on a machine whose secrets files cannot be read — a
        // migration that dropped them would take the credentials with it. See `fold_profiles`.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_17)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(17, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 18 {
        // `0018` — the label `0017` added was never backfilled, and the fold looks the WARP group up
        // **by label** (`ADR-0119`). On a machine that predates the column the previous model's
        // `WARP` group is still sitting there unlabelled with the nodes in it, so the fold created a
        // second `WARP` beside it: an empty one pinned to the front of the walk, and the one holding
        // the servers at its old position.
        //
        // A **data** step rather than a schema one, and it belongs here rather than in `repairs/`
        // because `0017` shipped in this iteration: every database that can hold the duplicate is
        // below version 18, so the version gate is exactly the right guard. (A repair in `repairs/`
        // exists for the other case — a database that already ran the broken step and is therefore
        // *at* or *above* the version that would carry the fix.)
        //
        // Both statements are guarded, so a correct database is untouched and an empty one is a
        // no-op — the property the fresh-database replay in `scripts/verify-static.py` depends on.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_18)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(18, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 19 {
        // `0019` — a measurement taken through a chain is marked on its own result row (`CD-14`,
        // `ADR-0133`). A pure schema step: one additive column with a default, so a database that
        // predates it reads every row as `0`, which is the correct answer for a database that never
        // ran chain mode.
        //
        // Unlike `0018` this needs no guard beyond the version gate: `ALTER TABLE ... ADD COLUMN` is
        // already a no-op on a database that has the column, and the version gate is what keeps it
        // from running twice.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_19)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(19, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 20 {
        // `0020` — the runtime snapshot layer's singleton row (snapshot handbook §6.1). A **new
        // table** and nothing else, which is what the early return above requires: an older binary
        // opening this database is not refused a newer schema, so a step that changed an existing
        // table would hand that binary a shape it does not know. `migration_20_is_additive` asserts
        // the property rather than trusting it.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_20)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(20, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 21 {
        // `0021` — the **auto** snapshot (iteration 63). A new table again, and deliberately not a
        // second row in `runtime_layer`: that table is `CHECK (id = 1)` and widening the check needs
        // a rebuild, which is the one operation that can silently drop a column from the table
        // holding the user's only deliberate snapshot. The reasoning is in the file's own header;
        // `migration_21_is_additive` asserts that nothing else moved.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_21)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(21, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 22 {
        // `0022` — the reason a non-numeric verdict was reached (iteration 69). One additive column
        // with a `NOT NULL DEFAULT ''`, the same shape `0006`/`0007`, `0011`, `0013` and `0019` used:
        // nothing is rebuilt, and a database that predates it reads every row as "no reason
        // recorded", which is true of a test that ran before the reason was kept. The display is
        // untouched — `unusable`/`harmful` still read as one word in the row (`ADR-0092`); the column
        // exists so the reason survives the log's rotation and can be read with `sqlite3`.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_22)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(22, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 23 {
        // `0023` — `masque + xray` becomes a legal `warp_profiles` row (`ADR-0203`, iteration 74).
        // This is the **second** step that rewrites an existing table on purpose: SQLite cannot
        // alter a CHECK, so the table is rebuilt with the condition widened to
        // `engine IN ('xray', 'usque')`. The copy names every column `0015`/`0016` created, and the
        // four indexes are recreated with their original names, so no row, column or index is lost;
        // `migration_23_rebuilds_the_profile_catalogue` and the additivity tests own those halves.
        //
        // The table is **not always there**. `ADR-0117` retires the catalogue after the one-shot
        // fold, and an installation whose runtime has already folded and dropped it reaches this
        // version with nothing to widen — the ordinary state of every machine that has started a
        // build since the fold landed. Running the rebuild unconditionally failed exactly there with
        // `no such table: warp_profiles`, which surfaced as the generic "SQLite operation failed" on
        // launch. The guard is the difference between "the table exists and needs a new CHECK" and
        // "the table is gone and its absence is the finished state": the version is recorded either
        // way, and nothing is recreated.
        let tx = conn.unchecked_transaction()?;
        if table_exists(&tx, "warp_profiles")? {
            tx.execute_batch(MIGRATION_23)?;
        }
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(23, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 24 {
        // `0024` — one engine, spelled `xray` (`ADR-0207`, iteration 76). The rebuild narrows the
        // CHECK `0023` widened and converts every `engine = 'usque'` row to `xray`: the secrets are
        // an ordinary MASQUE account the Xray `masque` outbound renders, so the row is migrated
        // rather than dropped.
        //
        // Follows `0023`'s guard for the same reason: the catalogue is retired after the one-shot
        // fold (`ADR-0117`), and a machine that has already folded arrives here with no table. The
        // version is recorded either way; nothing recreates the retired catalogue.
        let tx = conn.unchecked_transaction()?;
        if table_exists(&tx, "warp_profiles")? {
            tx.execute_batch(MIGRATION_24)?;
        }
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(24, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 25 {
        // `0025` — a third engine name, `sing_box_lx` (`ADR-0209`, iteration 78). The rebuild only
        // widens `servers.runtime_backend`'s CHECK; no row changes value.
        //
        // `profiles.selected_server_id` references `servers(id) ON DELETE SET NULL`, so the rebuild's
        // `DROP TABLE servers` would blank the user's selection with enforcement on. The pragma is
        // silently ignored inside a transaction, hence the toggle around it — the same shape `0004`
        // uses for `groups`, and `foreign_key_check` afterwards for the same reason: with enforcement
        // off nothing would report a copy that broke a reference.
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let outcome = apply_servers_backend_migration(conn);
        let restored = conn.execute_batch("PRAGMA foreign_keys = ON;");
        outcome?;
        restored?;
    }
    if current < 26 {
        // `0026` — a **data** repair, not a schema change: `0025` already admits `sing_box_lx`, so
        // there is no SQL file. It moves only the rows whose stored engine cannot render its own
        // spec (`ADR-0212`, `ADR-0213`): on the live catalogue that is the 281 `vless|xhttp|disabled`
        // rows, because Xray 26 refuses VLESS without TLS and lx accepts it.
        //
        // Working rows are not touched. A stored `xray` row that Xray can render keeps its engine and
        // its `x` badge even though the classifier now sends a *new* XHTTP import to lx; that is the
        // per-row compatibility rule, and it is why this step reads specs rather than re-deriving
        // every backend from `required_backend()` the way `0003` did.
        //
        // Idempotent by construction: it only updates a row that still fails its engine, so a second
        // run (or a database that already ran it) writes nothing.
        apply_xhttp_backend_migration(conn)?;
    }
    if current < 27 {
        // `0027` — one derived bit for the table's `!` mark (`ADR-0214`). The column is additive and
        // defaults to 0 (no warning); the Rust half backfills it from `spec_json`, because the
        // predicate is `ServerSpec::is_encrypted()` and a second copy in SQL would drift.
        apply_encryption_flag_migration(conn)?;
    }
    if current < 28 {
        // `0028` — the per-service degree a WARP node's own tunnel produced (`ADR-0215`). Four
        // additive columns, the same shape `0006`/`0013` gave `zapret_strategies`; no row is
        // backfilled, because a node measured before this iteration has no suite to reconstruct and
        // `test_total = 0` already reads as "never measured".
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_28)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(28, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 29 {
        // `0029` — the device and endpoint catalogues, and the colo a WARP node's last measurement
        // saw (`ADR-0217`). Additive for `servers.colo`; the two tables are new, so an existing
        // installation starts with none and measures on demand.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_29)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(29, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 30 {
        // `0030` — the group's last tester and its kind. Two additive columns plus a one-time
        // backfill of the time from the servers already measured; the kind is not recoverable and
        // stays NULL for those rows.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_30)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(30, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 31 {
        // `0031` — the third-level plane. `0005`'s rebuild pattern, again: no table references the
        // journal, so the implicit delete a `DROP TABLE` performs has nothing to cascade into, and
        // enforcement stays on.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_31)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(31, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 32 {
        // `0032` — the subscription's last valid count and the group's last opening. Two additive
        // columns, both nullable; an older database reads "unknown", never zero.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(MIGRATION_32)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(32, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 33 {
        // `0033` — the router's port set and its two target columns (`ADR-0247`). Three
        // additive columns: `ports` is a JSON array with an empty default, which is exactly the new
        // "off everywhere" state, and the two target columns are nullable. Nothing is rebuilt and
        // nothing cascades.
        //
        // Each column is guarded by `column_exists` rather than run as one batch. The steps are
        // additive but not idempotent, and the store's own rewind tests delete a migration's
        // *record* without undoing every column a later step added (`migration_26` does exactly
        // that). A duplicate-column error there would be a failure of the test's upkeep, not of the
        // step, and this guard is what makes the step safe to re-run.
        let tx = conn.unchecked_transaction()?;
        let fresh = !column_exists(&tx, "profiles", "ports")?
            && !column_exists(&tx, "profiles", "final_port")?
            && !column_exists(&tx, "split_rules", "target_port")?;
        if fresh {
            tx.execute_batch(MIGRATION_33)?;
        } else {
            if !column_exists(&tx, "profiles", "ports")? {
                tx.execute_batch(
                    "ALTER TABLE profiles ADD COLUMN ports TEXT NOT NULL DEFAULT '[]';",
                )?;
            }
            if !column_exists(&tx, "profiles", "final_port")? {
                tx.execute_batch("ALTER TABLE profiles ADD COLUMN final_port INTEGER;")?;
            }
            if !column_exists(&tx, "split_rules", "target_port")? {
                tx.execute_batch("ALTER TABLE split_rules ADD COLUMN target_port INTEGER;")?;
            }
        }
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(33, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 34 {
        // `0034` — the routers list's `Off` entry (`ADR-0247`). One additive column on the singleton
        // row, defaulting to "routing on". Guarded like `0033`: a rewind test can remove the record
        // without undoing the column, and a duplicate-column error there would be the test's upkeep
        // failing rather than the step.
        let tx = conn.unchecked_transaction()?;
        if !column_exists(&tx, "app_state", "routing_off")? {
            tx.execute_batch(MIGRATION_34)?;
        }
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(34, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 35 {
        // `0035` — the profile is a router-shuffle table (`ADR-0247`): the rules drop `action` and
        // `kind` in favour of a required `target_port` plus `negate`, and the profile drops `mode`,
        // `final_outbound` and `final_port`. `split_rules` is rebuilt because SQLite cannot add a
        // `NOT NULL` constraint in place; nothing references it, so the drop has no cascade. The
        // three profile columns are dropped in place.
        //
        // Both halves are guarded: a rewind test can remove the record without undoing the schema,
        // and `DROP COLUMN` is a hard error on a column that is already gone.
        let tx = conn.unchecked_transaction()?;
        if column_exists(&tx, "split_rules", "action")?
            || column_exists(&tx, "split_rules", "kind")?
            || !column_exists(&tx, "split_rules", "negate")?
        {
            tx.execute_batch(MIGRATION_35)?;
        } else {
            for column in ["mode", "final_outbound", "final_port"] {
                if column_exists(&tx, "profiles", column)? {
                    tx.execute_batch(&format!("ALTER TABLE profiles DROP COLUMN {column};"))?;
                }
            }
        }
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(35, ?1)",
            [now_ms()],
        )?;
        tx.commit()?;
    }
    if current < 36 {
        // `0036` — a fourth engine name, `mieru` (`ADR-0251`). The rebuild only widens
        // `servers.runtime_backend`'s CHECK; no row changes value. The pragma dance is `0025`'s:
        // `profiles.selected_server_id` is `ON DELETE SET NULL`, and `DROP TABLE servers` would blank
        // it with enforcement on.
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let outcome = apply_servers_mieru_migration(conn);
        let restored = conn.execute_batch("PRAGMA foreign_keys = ON;");
        outcome?;
        restored?;
    }
    ensure_seed_data(conn)?;
    Ok(())
}

/// Whether a table with this name exists in the database.
///
/// `sqlite_master` rather than a probe `SELECT`: a missing table is a legitimate answer for a step
/// whose subject was deliberately dropped (`0023` after the `ADR-0117` fold), and a probe would
/// report it as an error the caller has to tell apart from a real one.
fn table_exists(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
}

/// Whether `table` has a column named `column`.
///
/// `PRAGMA table_info` rather than a `SELECT` of the column: a probe query would answer the same
/// question but report a missing column as an error, and the caller here is asking a question whose
/// answer is legitimately "no". The pragma's second field is the name.
fn column_exists(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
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
    verify_foreign_keys(conn, "0004")
}

/// `0025`: rebuild `servers` so `runtime_backend` admits the `sing_box_lx` engine (`ADR-0209`).
///
/// Split out for the reason [`apply_zapret_migration`] is: the caller toggles `PRAGMA foreign_keys`
/// **around** the transaction, and `profiles.selected_server_id`'s `ON DELETE SET NULL` is why — the
/// rebuild drops the table the profile row points into.
fn apply_servers_backend_migration(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(MIGRATION_25)?;
    tx.execute(
        "INSERT INTO schema_migrations(version, applied_at) VALUES(25, ?1)",
        [now_ms()],
    )?;
    tx.commit()?;
    verify_foreign_keys(conn, "0025")
}

/// `0026`: move only the rows whose stored engine cannot render their own spec (`ADR-0213`).
///
/// Two shapes are repaired:
///
/// * `stored = sing_box` and the classifier now says `sing_box_lx` (an XHTTP row written by a build
///   that did not classify it): stock sing-box would refuse its transport, so it cannot stay;
/// * `stored = xray` and [`neko_domain::ServerSpec::xray_can_render`] is `false` (VLESS without TLS,
///   the measured Xray 26 refusal): the row is moved to whatever the classifier says it needs —
///   `sing_box` for an ordinary no-TLS node, `sing_box_lx` for XHTTP.
///
/// Everything else is deliberately left alone, including an `xray` row that Xray can render.
/// `0036`: widen `servers.runtime_backend` for the `mieru` engine (`ADR-0251`).
fn apply_servers_mieru_migration(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(MIGRATION_36)?;
    tx.execute(
        "INSERT INTO schema_migrations(version, applied_at) VALUES(36, ?1)",
        [now_ms()],
    )?;
    tx.commit()?;
    verify_foreign_keys(conn, "0036")
}

fn apply_xhttp_backend_migration(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    // The file is comments only; executing it is what keeps the step's file and its version coupled.
    tx.execute_batch(MIGRATION_26)?;
    {
        let mut stmt = tx.prepare("SELECT id,spec_json,runtime_backend FROM servers")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut updates = Vec::new();
        for row in rows {
            let (id, spec_json, stored) = row?;
            let Ok(spec) = serde_json::from_str::<ServerSpec>(&spec_json) else {
                continue;
            };
            let wanted = spec.required_backend();
            let target =
                if stored == "sing_box" && wanted == neko_domain::RequiredBackend::SingBoxLx {
                    Some("sing_box_lx".to_owned())
                } else if stored == "xray" && !spec.xray_can_render() {
                    Some(wanted.to_string().replace('-', "_"))
                } else {
                    None
                };
            if let Some(target) = target {
                updates.push((id, target));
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
        "INSERT INTO schema_migrations(version, applied_at) VALUES(26, ?1)",
        [now_ms()],
    )?;
    tx.commit()
}

/// `0027`: add `servers.unencrypted` and fill it from each row's spec (`ADR-0214`).
///
/// The DDL makes the column; the Rust half is the migration: `ServerSpec::is_encrypted()` decides
/// which rows get the mark, and it is the **same** function the store uses when a spec is written. A
/// SQL `CASE` over `json_extract` would be a second classifier that has to be kept in step with the
/// domain.
fn apply_encryption_flag_migration(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(MIGRATION_27)?;
    {
        let mut stmt = tx.prepare("SELECT id,spec_json FROM servers")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut updates = Vec::new();
        for row in rows {
            let (id, spec_json) = row?;
            let Ok(spec) = serde_json::from_str::<ServerSpec>(&spec_json) else {
                continue;
            };
            updates.push((id, i64::from(!spec.is_encrypted())));
        }
        drop(stmt);
        for (id, unencrypted) in updates {
            tx.execute(
                "UPDATE servers SET unencrypted=?1 WHERE id=?2",
                rusqlite::params![unencrypted, id],
            )?;
        }
    }
    tx.execute(
        "INSERT INTO schema_migrations(version, applied_at) VALUES(27, ?1)",
        [now_ms()],
    )?;
    tx.commit()
}

/// `0014`: rebuild `zapret_strategies` so its `test_outcome` `CHECK` admits `harmful` and `unusable`.
///
/// Split out from the block in [`migrate`] for the same reason [`apply_zapret_migration`] is: the
/// caller has to toggle `PRAGMA foreign_keys` **around** the transaction — the pragma is silently
/// ignored inside one — and a helper is what keeps the toggle, the batch and the verification in one
/// readable place. The `PRAGMA foreign_key_check` at the end is not decoration: with enforcement off
/// nothing would have reported a copy that broke a reference, and the table it rebuilds is the one
/// `zapret_engine_state.active_strategy_id` points into.
fn apply_outcome_vocabulary_migration(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(MIGRATION_14)?;
    tx.execute(
        "INSERT INTO schema_migrations(version, applied_at) VALUES(14, ?1)",
        [now_ms()],
    )?;
    tx.commit()?;
    verify_foreign_keys(conn, "0014")
}

/// Refuse to leave a rebuilt schema whose references do not resolve.
///
/// `step` names the migration in the error, because the two callers rebuild different tables and a
/// reader needs to know which one left the catalog inconsistent.
fn verify_foreign_keys(conn: &Connection, step: &str) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let mut rows = stmt.query([])?;
    if let Some(row) = rows.next()? {
        let table: String = row.get(0)?;
        return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(
            std::io::Error::other(format!(
                "migration {step} left dangling foreign key references in `{table}`"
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
            "INSERT INTO profiles(id,name,selected_group_id,selected_server_id,active,ports,created_at,updated_at) VALUES(?1,'Default',?2,NULL,1,'[]',?3,?3)",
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
    let dns_count: i64 =
        conn.query_row("SELECT COUNT(1) FROM dns_journal WHERE id=1", [], |row| {
            row.get(0)
        })?;
    if dns_count == 0 {
        // `enabled_by_us = 0` is the load-bearing default: it says this row is not a claim on the
        // machine, so a guard that starts before anything has ever been enabled restores nothing.
        conn.execute(
            "INSERT INTO dns_journal(id,generation,enabled_by_us,status,updated_at) VALUES(1,0,0,'idle',?1)",
            [now],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
