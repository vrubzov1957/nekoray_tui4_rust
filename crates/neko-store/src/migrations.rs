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
mod tests {
    use super::*;
    use neko_domain::{ServerId, SubscriptionId, ZapretStrategyId};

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
        // The fixture is a v3 database, so it must write the v3 shape: `0033` adds `ports` and
        // `0035` reshapes the row (`ADR-0247`).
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

    /// Build a database that is exactly at schema version 7 — the shape the `0008` rebuild consumes
    /// — so the rebuild can be exercised against a remembered strategy and a live engine row.
    ///
    /// `0005`..`0007` are applied with enforcement on, as `migrate` applies them: none of the three
    /// drops a table, so there is no cascade to avoid.
    fn open_v7(path: &Path) -> Connection {
        let conn = open_v4(path);
        conn.execute_batch(MIGRATION_5).expect("migration 5");
        conn.execute_batch(MIGRATION_6).expect("migration 6");
        conn.execute_batch(MIGRATION_7).expect("migration 7");
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(5, ?1), (6, ?1), (7, ?1)",
            [now_ms()],
        )
        .expect("record applied versions 5-7");
        conn
    }

    /// One strategy in `group`, so the engine row's two strategy columns have a row to reference.
    ///
    /// The columns the catalog reports on are filled with the cheapest valid values rather than with
    /// realistic ones: nothing in this module reads them, and a fixture that looked like a real
    /// strategy would invite a test that depends on it.
    fn seed_zapret_strategy(conn: &Connection, group: GroupId) -> ZapretStrategyId {
        let id = ZapretStrategyId::new();
        let now = now_ms();
        conn.execute(
            "INSERT INTO zapret_strategies(id,group_id,name,tier,platform_mask,active,test_outcome,last_test_at,sort_order,search_key,update_rev,ir_schema_version,ir_json,provenance_json,created_at,updated_at) VALUES(?1,?2,'general','raw_required',0,0,'unknown',NULL,0,'general',1,1,'{}','{}',?3,?3)",
            params![id.to_string(), group.to_string(), now],
        )
        .expect("seed a strategy");
        id
    }

    /// A table's shape as `PRAGMA table_info` reports it, in column order.
    ///
    /// `cid` is dropped because it *is* the position and the positions are what is being compared; the
    /// name, declared type, nullability, default and primary-key flag are kept, because those are what
    /// a later `INSERT` or `SELECT` depends on.
    fn table_shape(
        conn: &Connection,
        table: &str,
    ) -> Vec<(String, String, i64, Option<String>, i64)> {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .expect("prepare table_info");
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .expect("query table_info");
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .expect("read table_info")
    }

    /// Reproduce the shape the **first** version of `0008` left behind: the widened `status` CHECK,
    /// and no `last_strategy_id`, because its `CREATE TABLE` was written from the pre-`0007` schema and
    /// the copy that followed did not carry the column.
    ///
    /// Spelled out rather than included from a file, because the file it reproduces no longer exists:
    /// `0008` is fixed, and a fixture that kept pace with it would no longer be the bug. This is the
    /// shape a released build left on a user's machine, which is the only input the repair has to
    /// handle — so the fixture has to stay broken even as the migration it mimics is repaired.
    fn rebuild_without_the_remembered_column(conn: &Connection) {
        conn.execute_batch(
            "CREATE TABLE zapret_engine_state_broken (
                 id                  INTEGER PRIMARY KEY CHECK(id = 1),
                 active_strategy_id  TEXT REFERENCES zapret_strategies(id) ON DELETE SET NULL,
                 engine              TEXT CHECK(engine IN ('winws','nfqws','zapretd')),
                 generation          INTEGER NOT NULL DEFAULT 0,
                 pid                 INTEGER,
                 status              TEXT NOT NULL DEFAULT 'idle'
                                         CHECK(status IN ('idle','armed','starting','running','stopping','failed')),
                 last_error          TEXT,
                 updated_at          INTEGER NOT NULL
             ) STRICT;
             INSERT INTO zapret_engine_state_broken(
                     id, active_strategy_id, engine, generation, pid, status, last_error, updated_at)
                 SELECT id, active_strategy_id, engine, generation, pid, status, last_error, updated_at
                 FROM zapret_engine_state;
             DROP TABLE zapret_engine_state;
             ALTER TABLE zapret_engine_state_broken RENAME TO zapret_engine_state;",
        )
        .expect("reproduce the broken rebuild");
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

    /// The `0008` rebuild must carry `last_strategy_id` through the table swap.
    ///
    /// A rebuild's `CREATE TABLE` is a **complete restatement** of the table, not a patch: a column
    /// the old table has and the new one does not is silently deleted, and the copy cannot save it
    /// either. The first version of `0008` was written from the pre-`0007` schema and did exactly
    /// that, which made every read of the engine slot fail with `no such column: last_strategy_id` —
    /// reported as an error on `z`, because that is the key that reads the row.
    ///
    /// This is the regression test for the rebuild half. The repair half has its own, below.
    #[test]
    fn the_armed_rebuild_carries_the_remembered_strategy_through_the_table_swap() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v7-armed-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v7(&path);
        let group = seed_v3_catalog(&conn);
        let strategy = seed_zapret_strategy(&conn, group);
        conn.execute(
            "INSERT INTO zapret_engine_state(id,active_strategy_id,engine,generation,pid,status,last_error,updated_at,last_strategy_id) VALUES(1,NULL,NULL,3,NULL,'idle',NULL,?1,?2)",
            params![now_ms(), strategy.to_string()],
        )
        .expect("seed the engine row with a remembered strategy");

        migrate(&conn).expect("upgrade to the current schema");

        assert_eq!(
            count(&conn, "SELECT MAX(version) FROM schema_migrations"),
            CURRENT_SCHEMA_VERSION
        );
        assert_eq!(
            conn.query_row(
                "SELECT last_strategy_id FROM zapret_engine_state WHERE id=1",
                [],
                |row| row.get::<_, Option<String>>(0)
            )
            .expect("the column survived the rebuild"),
            Some(strategy.to_string()),
            "a rebuild that forgets a column deletes the user's remembered strategy"
        );
        // The CHECK the rebuild exists for is the widened one, and it is still a CHECK.
        conn.execute(
            "UPDATE zapret_engine_state SET status='armed' WHERE id=1",
            [],
        )
        .expect("the widened CHECK admits `armed`");
        assert!(
            conn.execute(
                "UPDATE zapret_engine_state SET status='bogus' WHERE id=1",
                []
            )
            .is_err(),
            "an unknown status must still be rejected"
        );

        drop(conn);
        let _ = std::fs::remove_file(path);
    }

    /// The repair must put the column back on a database the broken `0008` left at v8 — and must do
    /// nothing at all to a database that is already correct.
    ///
    /// Both halves are asserted because the failure modes are opposite and both silent-ish. Without
    /// the repair, every already-upgraded installation stays broken forever, because a migration is
    /// applied once and `0008` is never revisited. Without the *guard*, the unconditional
    /// `ADD COLUMN` is a hard error on every fresh database — so the second half of this test, and
    /// the fact that `migrate` is run twice, are not ceremony.
    ///
    /// The final assertion is the strongest one available: a repaired database and a freshly created
    /// one must have the **same** table. Two schemas that differ only in how they were reached is how
    /// a later migration comes to work on one of them.
    #[test]
    fn a_database_the_broken_armed_rebuild_left_at_v8_gets_the_remembered_column_back() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v8-repair-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v7(&path);
        let group = seed_v3_catalog(&conn);
        let strategy = seed_zapret_strategy(&conn, group);
        // No `last_strategy_id` here: the broken table has no such column. `running` rather than
        // `armed`, because v7's CHECK is the narrow one — `armed` is what `0008` exists to admit.
        conn.execute(
            "INSERT INTO zapret_engine_state(id,active_strategy_id,engine,generation,pid,status,last_error,updated_at) VALUES(1,?1,NULL,5,NULL,'running',NULL,?2)",
            params![strategy.to_string(), now_ms()],
        )
        .expect("seed the engine row");

        rebuild_without_the_remembered_column(&conn);
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(8, ?1)",
            [now_ms()],
        )
        .expect("record version 8");
        // The fixture has to be the shape the broken build left, and that shape has *both* of the
        // broken `0008`'s properties: the widened CHECK, and no `last_strategy_id`.
        conn.execute(
            "UPDATE zapret_engine_state SET status='armed' WHERE id=1",
            [],
        )
        .expect("the fixture carries the widened CHECK");
        assert!(
            !column_exists(&conn, "zapret_engine_state", "last_strategy_id")
                .expect("probe the fixture"),
            "the fixture must reproduce the bug, or this test proves nothing"
        );

        migrate(&conn).expect("the repair runs");

        assert_eq!(
            count(&conn, "SELECT MAX(version) FROM schema_migrations"),
            CURRENT_SCHEMA_VERSION
        );
        assert!(
            column_exists(&conn, "zapret_engine_state", "last_strategy_id").expect("probe"),
            "the repair must restore the column"
        );
        // The repair is additive: the row the broken build left is still there, holding what it held.
        let (active, status): (Option<String>, String) = conn
            .query_row(
                "SELECT active_strategy_id, status FROM zapret_engine_state WHERE id=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("the engine row survived the repair");
        assert_eq!(active, Some(strategy.to_string()));
        assert_eq!(status, "armed");
        // Nothing is remembered on the databases this repairs — the value went with the column — so
        // the restored column starts NULL rather than at some invented default.
        assert_eq!(
            conn.query_row(
                "SELECT last_strategy_id FROM zapret_engine_state WHERE id=1",
                [],
                |row| row.get::<_, Option<String>>(0)
            )
            .expect("read the restored column"),
            None
        );
        assert!(
            conn.prepare("PRAGMA foreign_key_check")
                .expect("prepare")
                .query([])
                .expect("query")
                .next()
                .expect("no error")
                .is_none(),
            "the repaired table must not have dangling references"
        );

        // A repaired database and a fresh one must be the same table — same columns, same order,
        // same constraints. This is what makes the `ADD COLUMN` (rather than a second rebuild) the
        // right shape for the repair.
        let fresh_path = std::env::temp_dir().join(format!(
            "nekotui-migrate-fresh-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let fresh = Connection::open(&fresh_path).expect("open a fresh database");
        migrate(&fresh).expect("build the current schema from empty");
        assert_eq!(
            table_shape(&conn, "zapret_engine_state"),
            table_shape(&fresh, "zapret_engine_state"),
            "a repaired table must be indistinguishable from a freshly created one"
        );

        // And the guard: running `migrate` again on either database must not try to add the column
        // a second time.
        migrate(&conn).expect("a second migrate on the repaired database is idempotent");
        migrate(&fresh).expect("a second migrate on the fresh database is idempotent");

        drop(fresh);
        drop(conn);
        let _ = std::fs::remove_file(fresh_path);
        let _ = std::fs::remove_file(path);
    }

    /// Build a database that is exactly at schema version 9 — the shape iteration 19 left behind — so
    /// the v9 -> v10 upgrade is exercised against a database that has everything except the journal.
    ///
    /// `0008` is applied as `migrate` applies it, and `0009` behind the same guard: on a database built
    /// in order the repair has nothing to do, and reproducing the *broken* v9 shape is what
    /// [`rebuild_without_the_remembered_column`] and its own test are for.
    fn open_v9(path: &Path) -> Connection {
        let conn = open_v7(path);
        conn.execute_batch(MIGRATION_8).expect("migration 8");
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(8, ?1)",
            [now_ms()],
        )
        .expect("record applied version 8");
        if !column_exists(&conn, "zapret_engine_state", "last_strategy_id").expect("probe") {
            conn.execute_batch(REPAIR_9).expect("repair 9");
        }
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(9, ?1)",
            [now_ms()],
        )
        .expect("record applied version 9");
        conn
    }

    /// The DNS journal appears on a database that predates it, and nothing else moves.
    ///
    /// The `CREATE TABLE` is one statement, so the interesting assertions are the ones a table
    /// addition can fail silently:
    ///
    /// * **the seed row has to exist, and has to not claim the machine.** A guard that reads a missing
    ///   row cannot tell "nothing was ever enabled" from "the journal is broken", and
    ///   `enabled_by_us = 0` is the only thing standing between a first run and a rollback of a
    ///   resolver this product never touched.
    /// * **the rest of the catalog has to be untouched.** A v9 database has a populated engine row and
    ///   a remembered strategy; a migration that ran a step twice, or out of order, would take them.
    /// * **a database that arrives at v10 by upgrading must be indistinguishable from one built from
    ///   empty.** Two schemas that differ only in how they were reached is exactly how a later
    ///   migration comes to work on one of them.
    #[test]
    fn upgrading_a_v9_database_creates_the_dns_journal_without_disturbing_the_catalog() {
        // The journal step is still part of the chain; later steps (0011) run after it.
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v9-dns-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v9(&path);
        let group = seed_v3_catalog(&conn);
        let strategy = seed_zapret_strategy(&conn, group);
        conn.execute(
            "INSERT INTO zapret_engine_state(id,active_strategy_id,engine,generation,pid,status,last_error,updated_at,last_strategy_id) VALUES(1,NULL,NULL,3,NULL,'armed',NULL,?1,?2)",
            params![now_ms(), strategy.to_string()],
        )
        .expect("seed the engine row");

        migrate(&conn).expect("upgrade to v10");

        assert_eq!(
            count(&conn, "SELECT MAX(version) FROM schema_migrations"),
            CURRENT_SCHEMA_VERSION
        );
        assert_eq!(
            count(&conn, "SELECT COUNT(1) FROM dns_journal"),
            1,
            "the journal must hold exactly the one row the guard reads"
        );
        let (generation, intent, enabled, status): (i64, i64, i64, String) = conn
            .query_row(
                "SELECT generation,intent,enabled_by_us,status FROM dns_journal WHERE id=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .expect("read the seed row");
        assert_eq!(
            (generation, intent, enabled, status.as_str()),
            (0, 0, 0, "idle"),
            "a journal that starts by claiming the machine would make the guard restore a state it \
             never set — and one that starts with `intent` set would make the guard arm a resolver \
             the user never asked for"
        );
        // Nothing else moved.
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM servers"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM subscriptions"), 1);
        assert_eq!(
            conn.query_row(
                "SELECT last_strategy_id FROM zapret_engine_state WHERE id=1",
                [],
                |row| row.get::<_, Option<String>>(0)
            )
            .expect("the remembered strategy survived the upgrade"),
            Some(strategy.to_string())
        );
        assert!(
            conn.prepare("PRAGMA foreign_key_check")
                .expect("prepare")
                .query([])
                .expect("query")
                .next()
                .expect("no error")
                .is_none(),
            "the upgraded catalog must not have dangling references"
        );

        let fresh_path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v10-fresh-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let fresh = Connection::open(&fresh_path).expect("open a fresh database");
        migrate(&fresh).expect("build the current schema from empty");
        assert_eq!(
            table_shape(&conn, "dns_journal"),
            table_shape(&fresh, "dns_journal"),
            "an upgraded journal must be indistinguishable from a freshly created one"
        );

        // Idempotence: the seed is guarded on the row's presence, so a second `migrate` must not add
        // a second one — and the `id = 1` CHECK would turn that into a hard error rather than a
        // duplicate, which is the point of the check.
        migrate(&conn).expect("a second migrate is idempotent");
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM dns_journal"), 1);

        drop(fresh);
        drop(conn);
        let _ = std::fs::remove_file(fresh_path);
        let _ = std::fs::remove_file(path);
    }

    /// `0011` adds the engine-family projection to a database that predates it, additively.
    ///
    /// The interesting assertions, all of them things an `ALTER TABLE … ADD COLUMN` can get wrong:
    ///
    /// * **an existing row reads as `nfqws1`.** The default is what makes the migration safe for a
    ///   catalog built by the z1-only build; a NULL or a missing default would make every old
    ///   strategy unreadable on the list path.
    /// * **the `CHECK` is real.** A value outside the family set must be refused by the schema, not
    ///   merely by the code above it, because the column is read by a compact query that cannot
    ///   validate every row.
    /// * **the catalog is untouched and no reference dangles.**
    /// * **upgraded and freshly built schemas are indistinguishable**, so a later migration cannot
    ///   behave differently depending on the route.
    #[test]
    fn upgrading_a_v10_database_adds_the_engine_family_projection() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v10-engine-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v9(&path);
        let group = seed_v3_catalog(&conn);
        let strategy = seed_zapret_strategy(&conn, group);
        // Reach v10 exactly as `migrate` does, so the only step under test is `0011`.
        conn.execute_batch(MIGRATION_10).expect("migration 10");
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(10, ?1)",
            [now_ms()],
        )
        .expect("record applied version 10");
        assert!(!column_exists(&conn, "zapret_strategies", "engine_family").expect("probe"));

        migrate(&conn).expect("upgrade to the current schema");

        assert_eq!(
            count(&conn, "SELECT MAX(version) FROM schema_migrations"),
            CURRENT_SCHEMA_VERSION
        );
        assert!(column_exists(&conn, "zapret_strategies", "engine_family").expect("probe"));
        let engine: String = conn
            .query_row(
                "SELECT engine_family FROM zapret_strategies WHERE id=?1",
                [strategy.to_string()],
                |row| row.get(0),
            )
            .expect("read the migrated row's engine");
        assert_eq!(
            engine, "nfqws1",
            "a pre-zapret2 strategy is an nfqws1 strategy"
        );
        // The CHECK is enforced by the schema rather than only by the writers.
        assert!(
            conn.execute(
                "UPDATE zapret_strategies SET engine_family='nfqws3' WHERE id=?1",
                [strategy.to_string()]
            )
            .is_err(),
            "the CHECK must refuse a family the list path cannot read"
        );
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM servers"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM subscriptions"), 1);
        assert!(
            conn.prepare("PRAGMA foreign_key_check")
                .expect("prepare")
                .query([])
                .expect("query")
                .next()
                .expect("no error")
                .is_none(),
            "the upgraded catalog must not have dangling references"
        );

        let fresh_path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v11-fresh-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let fresh = Connection::open(&fresh_path).expect("open a fresh database");
        migrate(&fresh).expect("build the current schema from empty");
        assert_eq!(
            table_shape(&conn, "zapret_strategies"),
            table_shape(&fresh, "zapret_strategies"),
            "an upgraded strategies table must be indistinguishable from a freshly created one"
        );
        migrate(&conn).expect("a second migrate is idempotent");

        drop(fresh);
        drop(conn);
        let _ = std::fs::remove_file(fresh_path);
        let _ = std::fs::remove_file(path);
    }

    /// Build a database that is exactly at schema version 11 — the shape iteration 24 left behind — so
    /// the v11 -> v12 step is exercised against a database that has everything except the WARP row.
    fn open_v11(path: &Path) -> Connection {
        let conn = open_v9(path);
        conn.execute_batch(MIGRATION_10).expect("migration 10");
        conn.execute_batch(MIGRATION_11).expect("migration 11");
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(10, ?1), (11, ?1)",
            [now_ms()],
        )
        .expect("record applied versions 10-11");
        conn
    }

    /// Build a database that is exactly at schema version 12 — the shape iteration 24 left behind —
    /// so the v12 -> v13 step is exercised against a database that has a degree but no partial list.
    fn open_v12(path: &Path) -> Connection {
        let conn = open_v11(path);
        conn.execute_batch(MIGRATION_12).expect("migration 12");
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(12, ?1)",
            [now_ms()],
        )
        .expect("record applied version 12");
        conn
    }

    /// Build a database that is exactly at schema version 13 — the shape iteration 33 left behind —
    /// so the v13 -> v14 rebuild is exercised against a table with rows and an active strategy.
    fn open_v13(path: &Path) -> Connection {
        let conn = open_v12(path);
        conn.execute_batch(MIGRATION_13).expect("migration 13");
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(13, ?1)",
            [now_ms()],
        )
        .expect("record applied version 13");
        conn
    }

    /// `0014` widens the outcome vocabulary, and the three ways a table rebuild goes wrong are what
    /// this asserts against.
    ///
    /// * **A dropped column.** A rebuild restates the schema in full, so a column omitted from the
    ///   `CREATE TABLE` is a column silently *gone* — `0008` lost `last_strategy_id` that way and
    ///   `0009` had to restore it. `table_shape` is compared against a freshly migrated database, so
    ///   a column the rebuild forgets fails here rather than at the first read of it.
    /// * **A lost selection.** `zapret_engine_state.active_strategy_id` references
    ///   `zapret_strategies(id)` with `ON DELETE SET NULL`, so an enforced `DROP TABLE` inside the
    ///   rebuild would run an implicit `DELETE` and clear the user's active strategy. The test seeds
    ///   one and requires it to survive.
    /// * **A vocabulary that still does not fit.** The point of the step: the two values the tester
    ///   can now reach must be writable. `unusable` was already reachable before this migration and
    ///   its write would have failed with a `CHECK` violation, which is why the assertion is on both
    ///   values and not only on the new one.
    ///
    /// It also checks the three indexes the rebuild has to recreate, because `DROP TABLE` takes them
    /// with it and nothing else would notice.
    #[test]
    fn upgrading_a_v13_database_widens_the_outcome_vocabulary_without_losing_a_column_or_a_selection()
     {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v13-outcomes-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v13(&path);
        let group = seed_v3_catalog(&conn);
        let strategy = seed_zapret_strategy(&conn, group);
        // A strategy whose row already carries an observation, so the copy is asserted to carry the
        // values and not only the columns.
        conn.execute(
            "UPDATE zapret_strategies SET test_outcome='unreachable',test_answered=7,test_total=9,\
             test_clear_groups='Discord',test_partial_groups='YouTube',engine_family='nfqws2' \
             WHERE id=?1",
            params![strategy.to_string()],
        )
        .expect("record an observation");
        conn.execute(
            "INSERT INTO zapret_engine_state(id,active_strategy_id,engine,generation,pid,status,last_error,updated_at,last_strategy_id) VALUES(1,?1,'nfqws',4,NULL,'running',NULL,?2,?1)",
            params![strategy.to_string(), now_ms()],
        )
        .expect("seed the engine slot");

        // The old vocabulary really is the old one, so the assertions below are about this step and
        // not about a `CHECK` that was already wide enough.
        for value in ["harmful", "unusable"] {
            assert!(
                conn.execute(
                    "UPDATE zapret_strategies SET test_outcome=?1 WHERE id=?2",
                    params![value, strategy.to_string()],
                )
                .is_err(),
                "`{value}` must be rejected before 0014 — otherwise this test proves nothing"
            );
        }

        let before = table_shape(&conn, "zapret_strategies");
        migrate(&conn).expect("upgrade v13 -> v14");

        // Every outcome the domain can now reach is writable, and the row still reads back.
        for value in ["harmful", "unusable", "unreachable"] {
            conn.execute(
                "UPDATE zapret_strategies SET test_outcome=?1 WHERE id=?2",
                params![value, strategy.to_string()],
            )
            .unwrap_or_else(|error| panic!("`{value}` must be writable after 0014: {error}"));
        }
        conn.execute(
            "UPDATE zapret_strategies SET test_outcome='unreachable' WHERE id=?1",
            params![strategy.to_string()],
        )
        .expect("restore the stored observation");

        let stored: (i64, i64, String, String, String) = conn
            .query_row(
                "SELECT test_answered,test_total,test_clear_groups,test_partial_groups,engine_family FROM zapret_strategies WHERE id=?1",
                params![strategy.to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .expect("read the row back");
        assert_eq!(
            stored,
            (
                7,
                9,
                "Discord".to_owned(),
                "YouTube".to_owned(),
                "nfqws2".to_owned()
            ),
            "the rebuild must copy every column's value, not only its declaration"
        );

        let active: Option<String> = conn
            .query_row(
                "SELECT active_strategy_id FROM zapret_engine_state WHERE id=1",
                [],
                |row| row.get(0),
            )
            .expect("read the engine slot");
        assert_eq!(
            active.as_deref(),
            Some(strategy.to_string().as_str()),
            "the rebuild must not clear the user's active strategy"
        );

        let fresh_path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v13-fresh-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let fresh = Connection::open(&fresh_path).expect("open a fresh database");
        migrate(&fresh).expect("build the current schema from empty");
        // Every column the pre-migration table had must still be there, in the same place, with the
        // same declaration and default — that is the "a rebuild must not drop a column" property this
        // test exists for. It is compared as a **prefix** rather than as the whole shape because a
        // later additive step legitimately appends: `0022` adds `test_reason`, and `ALTER TABLE …
        // ADD COLUMN` always appends. Comparing the whole shape would make every future additive
        // column a failure of a test about `0014`'s rebuild, which is the wrong signal.
        let after = table_shape(&conn, "zapret_strategies");
        assert_eq!(
            before,
            after[..before.len()],
            "a rebuild that widens a CHECK must not change the table's shape"
        );
        assert_eq!(
            after,
            table_shape(&fresh, "zapret_strategies"),
            "an upgraded strategies table must be indistinguishable from a freshly created one"
        );
        for index in [
            "idx_zapret_strategies_group_order",
            "idx_zapret_strategies_group_name",
            "idx_zapret_strategies_one_active",
        ] {
            for (label, connection) in [("upgraded", &conn), ("fresh", &fresh)] {
                let present: i64 = connection
                    .query_row(
                        "SELECT COUNT(1) FROM sqlite_master WHERE type='index' AND name=?1",
                        params![index],
                        |row| row.get(0),
                    )
                    .expect("count the index");
                assert_eq!(present, 1, "`{index}` must exist on the {label} database");
            }
        }
        migrate(&conn).expect("a second migrate is idempotent");

        drop(fresh);
        drop(conn);
        let _ = std::fs::remove_file(fresh_path);
        let _ = std::fs::remove_file(path);
    }

    /// The WARP state row appears on a database that predates it, and it carries no secret.
    ///
    /// Three assertions, one per thing this step can get wrong:
    ///
    /// * **the row exists and claims nothing.** `0012` ships its own `INSERT OR IGNORE` rather than
    ///   relying on [`ensure_seed_data`], because the row is read by the very first status line of a
    ///   fresh installation; a database whose row is missing would make "not registered" and "the
    ///   table is broken" indistinguishable at exactly the moment the user asks what is wrong.
    /// * **no column can hold a secret** (rule §22.11). The account lives in `account.json` at mode
    ///   0600; this is asserted against the *declared* column list, so a later migration that adds a
    ///   `token` column fails here rather than shipping in a backup.
    /// * **the rest of the catalog is untouched**, and an upgraded table is indistinguishable from a
    ///   freshly created one — the property every `0010`/`0011` test asserts for its own step, kept
    ///   for the step that follows them.
    #[test]
    fn upgrading_a_v11_database_creates_the_warp_state_row_without_a_secret() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v11-warp-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v11(&path);
        let group = seed_v3_catalog(&conn);
        let strategy = seed_zapret_strategy(&conn, group);
        conn.execute(
            "INSERT INTO zapret_engine_state(id,active_strategy_id,engine,generation,pid,status,last_error,updated_at,last_strategy_id) VALUES(1,NULL,NULL,3,NULL,'armed',NULL,?1,?2)",
            params![now_ms(), strategy.to_string()],
        )
        .expect("seed the engine row");
        assert!(!column_exists(&conn, "warp_state", "generation").expect("probe"));

        migrate(&conn).expect("upgrade to the current schema");

        assert_eq!(
            count(&conn, "SELECT MAX(version) FROM schema_migrations"),
            CURRENT_SCHEMA_VERSION
        );
        assert_eq!(
            count(&conn, "SELECT COUNT(1) FROM warp_state"),
            1,
            "the subsystem is a singleton; the row must exist from the first read"
        );
        let (generation, registered, tos, server_id, previous, updated): (
            i64,
            Option<String>,
            Option<i64>,
            Option<String>,
            Option<String>,
            i64,
        ) = conn
            .query_row(
                "SELECT generation,registered_at,tos_accepted_at,warp_server_id,previous_primary,updated_at FROM warp_state WHERE id=1",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .expect("read the seed row");
        assert_eq!(
            (generation, registered, tos, server_id, previous, updated),
            (0, None, None, None, None, 0),
            "a fresh row must not claim a registration, a device, a row or a previous Primary"
        );
        // Rule §22.11 asserted against the schema itself, not against the code that writes it.
        let columns: Vec<String> = table_shape(&conn, "warp_state")
            .into_iter()
            .map(|(name, ..)| name)
            .collect();
        for forbidden in [
            "access_token",
            "private_key",
            "license",
            "password",
            "token",
            "endpoint_v4",
            "ipv4",
            "ipv6",
        ] {
            assert!(
                !columns.iter().any(|name| name == forbidden),
                "warp_state must not be able to hold `{forbidden}` (it has {columns:?})"
            );
        }
        // The `id = 1` CHECK is what makes the singleton a guarantee rather than a convention.
        assert!(
            conn.execute("INSERT INTO warp_state(id,updated_at) VALUES(2,0)", [])
                .is_err(),
            "a second WARP state row must be refused by the schema"
        );
        // The catalog is untouched.
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM servers"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM subscriptions"), 1);
        assert_eq!(
            conn.query_row(
                "SELECT last_strategy_id FROM zapret_engine_state WHERE id=1",
                [],
                |row| row.get::<_, Option<String>>(0)
            )
            .expect("the remembered strategy survived the upgrade"),
            Some(strategy.to_string())
        );
        assert!(
            conn.prepare("PRAGMA foreign_key_check")
                .expect("prepare")
                .query([])
                .expect("query")
                .next()
                .expect("no error")
                .is_none(),
            "the upgraded catalog must not have dangling references"
        );

        let fresh_path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v12-fresh-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let fresh = Connection::open(&fresh_path).expect("open a fresh database");
        migrate(&fresh).expect("build the current schema from empty");
        assert_eq!(
            table_shape(&conn, "warp_state"),
            table_shape(&fresh, "warp_state"),
            "an upgraded warp_state must be indistinguishable from a freshly created one"
        );
        // Idempotence: the seed is `OR IGNORE`, so a second `migrate` must not add a second row.
        migrate(&conn).expect("a second migrate is idempotent");
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM warp_state"), 1);

        drop(fresh);
        drop(conn);
        let _ = std::fs::remove_file(fresh_path);
        let _ = std::fs::remove_file(path);
    }

    /// `0013` adds the partial-group list to a database that predates it, additively.
    ///
    /// Three assertions, one per thing an `ALTER TABLE … ADD COLUMN` can get wrong:
    ///
    /// * **a degree recorded before the column existed reads as "no partial group".** That is the
    ///   only honest reading — the code that wrote it could not produce one — and it is what makes the
    ///   `DEFAULT ''` a statement about meaning rather than a filler value. A `NULL` default would
    ///   make every pre-existing row unreadable on the list path instead.
    /// * **the clear list is not disturbed.** The two lists are separate columns, so the migration
    ///   cannot have rewritten the one that was already there.
    /// * **upgraded and freshly built schemas are indistinguishable**, so a later migration cannot
    ///   behave differently depending on the route a database took.
    #[test]
    fn upgrading_a_v12_database_adds_the_partial_group_list() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v12-partial-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v12(&path);
        let group = seed_v3_catalog(&conn);
        let strategy = seed_zapret_strategy(&conn, group);
        // A degree as a pre-`0013` build recorded one: counts and a clear list, no partial list.
        conn.execute(
            "UPDATE zapret_strategies SET test_outcome='unreachable',last_test_at=?2,test_answered=7,test_total=9,test_clear_groups='Discord,Google' WHERE id=?1",
            params![strategy.to_string(), now_ms()],
        )
        .expect("seed a recorded degree");
        assert!(
            !column_exists(&conn, "zapret_strategies", "test_partial_groups").expect("probe"),
            "the fixture must predate the column, or this test proves nothing"
        );

        migrate(&conn).expect("upgrade to the current schema");

        assert_eq!(
            count(&conn, "SELECT MAX(version) FROM schema_migrations"),
            CURRENT_SCHEMA_VERSION
        );
        let (answered, total, clear, partial): (i64, i64, String, String) = conn
            .query_row(
                "SELECT test_answered,test_total,test_clear_groups,test_partial_groups FROM zapret_strategies WHERE id=?1",
                [strategy.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .expect("read the migrated row");
        assert_eq!(
            (answered, total, clear.as_str(), partial.as_str()),
            (7, 9, "Discord,Google", ""),
            "an existing degree keeps its counts and its clear list, and has no partial group — \
             which is what a build without this column could have observed"
        );
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM servers"), 2);

        let fresh_path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v13-fresh-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let fresh = Connection::open(&fresh_path).expect("open a fresh database");
        migrate(&fresh).expect("build the current schema from empty");
        assert_eq!(
            table_shape(&conn, "zapret_strategies"),
            table_shape(&fresh, "zapret_strategies"),
            "an upgraded strategies table must be indistinguishable from a freshly created one"
        );
        migrate(&conn).expect("a second migrate is idempotent");

        drop(fresh);
        drop(conn);
        let _ = std::fs::remove_file(fresh_path);
        let _ = std::fs::remove_file(path);
    }

    /// Build a database that is exactly at schema version 17 — the shape the fold left behind — so
    /// the v17 -> v18 backfill is exercised against a database that already holds the duplicate.
    fn open_v17(path: &Path) -> Connection {
        let conn = open_v13(path);
        for (version, sql) in [
            (14, MIGRATION_14),
            (15, MIGRATION_15),
            (16, MIGRATION_16),
            (17, MIGRATION_17),
        ] {
            conn.execute_batch(sql)
                .unwrap_or_else(|error| panic!("migration {version}: {error}"));
        }
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) \
             VALUES(14, ?1), (15, ?1), (16, ?1), (17, ?1)",
            [now_ms()],
        )
        .expect("record applied versions 14-17");
        conn
    }

    /// One `manual` group called `WARP`, with the given label, and `nodes` servers in it.
    fn seed_warp_group(conn: &Connection, label: i64, sort_order: i64, nodes: usize) -> GroupId {
        let now = now_ms();
        let group = GroupId::new();
        conn.execute(
            "INSERT INTO groups(id,name,kind,revision,traffic_up_total,traffic_down_total,\
             created_at,updated_at,sort_order,warp_label) \
             VALUES(?1,'WARP','manual',1,0,0,?2,?2,?3,?4)",
            params![group.to_string(), now, sort_order, label],
        )
        .expect("seed a WARP group");
        for index in 0..nodes {
            conn.execute(
                "INSERT INTO servers(id,group_id,protocol,address,port,name,dedupe_key,sort_order,\
                 search_key,spec_schema_version,spec_json,created_at,updated_at) \
                 VALUES(?1,?2,'wgx','162.159.192.10',2408,?3,?4,0,?3,1,'{\"protocol\":\"wgx\"}',?5,?5)",
                params![
                    ServerId::new().to_string(),
                    group.to_string(),
                    format!("WARP (WireGuard) {index}"),
                    format!("warp:wgx:{index}"),
                    now
                ],
            )
            .expect("seed a WARP node");
        }
        group
    }

    /// `0018` merges the second `WARP` group the fold created beside the previous model's one.
    ///
    /// The defect it exists for, measured on the maintainer's own installation: `0017` added
    /// `groups.warp_label` defaulting to `0` and nothing backfilled it, so the previous model's
    /// `WARP` group — the one created **by name**, holding the nodes — stayed unlabelled, and the
    /// fold, which looks the group up *by label*, created an empty `WARP` beside it. The user saw two
    /// groups: an empty one pinned to the front of the walk, and the one with the servers at its old
    /// position near the end of the list.
    ///
    /// Four assertions, one per way the repair can go wrong:
    ///
    /// * **exactly one label.** Two would be the same defect with the sign flipped: `group_order`
    ///   pins *every* labelled group, so two would pin two.
    /// * **the nodes moved.** They are the reason the group exists, and a repair that labelled the
    ///   right group but left them behind would be worse than the duplicate.
    /// * **no node was lost.** `servers.group_id` is `ON DELETE CASCADE`, so deleting the duplicate
    ///   before the move takes every node with it — the reason the two statements are in this order,
    ///   and the reason the delete carries its own "the group is empty" guard. The count is taken
    ///   over the whole `servers` table rather than over the surviving group, because a cascade is
    ///   invisible in a per-group count of the group that remains.
    /// * **the duplicate is gone**, which is the half the user can see.
    #[test]
    fn upgrading_a_v17_database_merges_the_duplicate_warp_group_into_the_labelled_one() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v17-warp-label-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v17(&path);
        let _ = seed_v3_catalog(&conn);
        // The previous model's group first, so it is the *older* of the two and the one the repair
        // picks up — the order the fold leaves behind, and the order the SQL's `ORDER BY` assumes.
        let legacy = seed_warp_group(&conn, 0, 2730, 4);
        let labelled = seed_warp_group(&conn, 1, 2740, 0);
        let before = count(&conn, "SELECT COUNT(1) FROM servers");

        migrate(&conn).expect("upgrade to the current schema");

        assert_eq!(
            count(&conn, "SELECT COUNT(1) FROM groups WHERE warp_label=1"),
            1,
            "exactly one group carries the label, or `group_order` pins two"
        );
        assert_eq!(
            count(
                &conn,
                &format!("SELECT COUNT(1) FROM servers WHERE group_id='{labelled}'")
            ),
            4,
            "the nodes must have moved onto the labelled group"
        );
        assert_eq!(
            count(&conn, "SELECT COUNT(1) FROM servers"),
            before,
            "`servers.group_id` is ON DELETE CASCADE: a delete before the move takes every node"
        );
        assert_eq!(
            count(
                &conn,
                &format!("SELECT COUNT(1) FROM groups WHERE id='{legacy}'")
            ),
            0,
            "the duplicate is gone, which is the half the user can see"
        );

        // The two properties the fresh-database replay in `scripts/verify-static.py` depends on: the
        // file is a no-op on a database with nothing to repair, and `migrate` is idempotent.
        let fresh_path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v18-fresh-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let fresh = Connection::open(&fresh_path).expect("open a fresh database");
        migrate(&fresh).expect("build the current schema from empty");
        assert_eq!(
            count(&fresh, "SELECT COUNT(1) FROM groups WHERE warp_label=1"),
            0,
            "an empty database has no WARP group to repair, and none may be invented"
        );
        migrate(&conn).expect("a second migrate is idempotent");

        drop(fresh);
        drop(conn);
        let _ = std::fs::remove_file(fresh_path);
        let _ = std::fs::remove_file(path);
    }

    /// Build a database that is exactly at schema version 18 — the shape that predates chain mode's
    /// result mark — so the v18 -> v19 step is exercised against a database that already holds
    /// measured rows.
    fn open_v18(path: &Path) -> Connection {
        let conn = open_v17(path);
        conn.execute_batch(MIGRATION_18)
            .expect("migration 18 is guarded and a no-op on a database with no duplicate");
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(18, ?1)",
            [now_ms()],
        )
        .expect("record applied version 18");
        conn
    }

    /// `0019` adds one additive column, and every row a pre-chain database holds reads `0`.
    ///
    /// The claim is the migration's whole justification (`ADR-0133`): a database that never ran chain
    /// mode must read every measurement as "not through chain", and it must do so **without a
    /// backfill** — the column default is the answer, not a repair. The test therefore measures a
    /// populated database rather than an empty one: an empty database would pass a test that a
    /// forgotten `DEFAULT` also passes.
    ///
    /// The last two assertions are the properties the fresh-database replay in
    /// `scripts/verify-static.py` depends on: `migrate` is idempotent, and it builds the current
    /// schema from empty.
    #[test]
    fn upgrading_a_v18_database_marks_every_existing_measurement_as_not_through_chain() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v18-chain-measured-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v18(&path);
        let group = seed_v3_catalog(&conn);
        let now = now_ms();
        // A row with a **complete** result, which is the shape a pre-migration measurement leaves:
        // if the column were added without its default, or backfilled wrongly, this is the row that
        // would show it. The count is taken over the whole table rather than over this row alone,
        // because `seed_v3_catalog` puts rows there too and a cascade would be invisible in a
        // per-row check.
        let measured_id = ServerId::new();
        conn.execute(
            "INSERT INTO servers(id,group_id,protocol,address,port,name,dedupe_key,sort_order,\
             search_key,spec_schema_version,spec_json,created_at,updated_at,test_status,latency_ms,\
             speed_down_mbps,speed_up_mbps,last_test_at) \
             VALUES(?1,?2,'vless','example.com',443,'measured','vless:1',0,'measured',1,\
             '{\"protocol\":\"vless\"}',?3,?3,'available',42,88.0,7.0,?3)",
            params![measured_id.to_string(), group.to_string(), now],
        )
        .expect("seed a measured server");
        let before = count(&conn, "SELECT COUNT(1) FROM servers");
        assert!(
            !column_exists(&conn, "servers", "measured_via_chain").expect("read the table shape"),
            "the fixture must predate the column, or the test proves nothing"
        );

        migrate(&conn).expect("upgrade to the current schema");

        assert!(
            column_exists(&conn, "servers", "measured_via_chain").expect("read the table shape"),
            "0019 must add the column"
        );
        assert_eq!(
            count(
                &conn,
                "SELECT COUNT(1) FROM servers WHERE measured_via_chain <> 0"
            ),
            0,
            "a database that never ran chain mode reads every measurement as direct"
        );
        assert_eq!(
            count(&conn, "SELECT COUNT(1) FROM servers"),
            before,
            "the migration is additive: no row is rebuilt, moved or dropped"
        );
        assert_eq!(
            count(
                &conn,
                &format!("SELECT COUNT(1) FROM servers WHERE id='{measured_id}' AND latency_ms=42")
            ),
            1,
            "the measured row kept its numbers, not just its place in the table"
        );
        // The column is writable, which is the other half of an additive step: a migration that
        // added a read-only projection would pass every assertion above and still be useless.
        conn.execute(
            "UPDATE servers SET measured_via_chain=1 WHERE id=?1",
            [measured_id.to_string()],
        )
        .expect("the column takes a write");
        assert_eq!(
            count(
                &conn,
                &format!(
                    "SELECT COUNT(1) FROM servers WHERE id='{measured_id}' AND measured_via_chain=1"
                )
            ),
            1
        );

        // Idempotent, and the schema builds from empty — the two properties `verify-static.py`'s
        // fresh-database replay relies on.
        migrate(&conn).expect("a second migrate is idempotent");
        let fresh_path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v19-fresh-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let fresh = Connection::open(&fresh_path).expect("open a fresh database");
        migrate(&fresh).expect("build the current schema from empty");
        assert!(
            column_exists(&fresh, "servers", "measured_via_chain").expect("read the table shape")
        );

        drop(fresh);
        drop(conn);
        let _ = std::fs::remove_file(fresh_path);
        let _ = std::fs::remove_file(path);
    }

    /// Build a database that is exactly at schema version 21 — the shape that predates
    /// `zapret_strategies.test_reason` — so the v21 -> v22 step is exercised against a catalog that
    /// already holds a tested row.
    fn open_v21(path: &Path) -> Connection {
        let conn = open_v18(path);
        for (version, sql) in [(19, MIGRATION_19), (20, MIGRATION_20), (21, MIGRATION_21)] {
            conn.execute_batch(sql)
                .unwrap_or_else(|error| panic!("migration {version}: {error}"));
        }
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) \
             VALUES(19, ?1), (20, ?1), (21, ?1)",
            [now_ms()],
        )
        .expect("record applied versions 19-21");
        conn
    }

    /// `0022` adds one additive column, and every row a database that predates it holds reads "no
    /// reason recorded".
    ///
    /// The claim is the column's whole justification (`zapret-strategy-audit-2026-11-11` §4.3): a
    /// verdict with no numbers — `unusable`, `harmful` — used to carry its explanation only in a
    /// `tracing::warn!` and in the text of one CLI invocation, so a row was one word with nothing
    /// behind it and a re-run that reached the same verdict looked identical to the previous one. The
    /// default is the answer for a database whose tests ran before the reason was kept, and there is
    /// no backfill: nobody can reconstruct a reason that was never stored.
    ///
    /// The fixture holds a **tested** row with a verdict that has no numbers, because that is the row
    /// the column is for — a `test_outcome='unusable'` with `test_answered=0`, `test_total=0`. If the
    /// step had rebuilt the table instead of altering it, this is the row that would show the loss.
    #[test]
    fn upgrading_a_v21_database_reads_every_verdict_as_having_no_reason() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v21-test-reason-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v21(&path);
        let group = seed_v3_catalog(&conn);
        let now = now_ms();
        let strategy = uuid::Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO zapret_strategies(id,group_id,name,tier,sort_order,search_key,\
             ir_schema_version,ir_json,provenance_json,created_at,updated_at,test_outcome,\
             last_test_at,test_answered,test_total) \
             VALUES(?1,?2,'general ALT11','raw_required',10,'general alt11',1,'{}','{}',?3,?3,\
             'unusable',?3,0,0)",
            params![strategy, group.to_string(), now],
        )
        .expect("seed a tested strategy");
        assert!(
            !column_exists(&conn, "zapret_strategies", "test_reason")
                .expect("read the table shape"),
            "the fixture must predate the column, or the test proves nothing"
        );
        let before = count(&conn, "SELECT COUNT(1) FROM zapret_strategies");

        migrate(&conn).expect("upgrade to the current schema");

        assert!(
            column_exists(&conn, "zapret_strategies", "test_reason").expect("read the table shape"),
            "0022 must add the column"
        );
        assert_eq!(
            count(
                &conn,
                "SELECT COUNT(1) FROM zapret_strategies WHERE test_reason <> ''"
            ),
            0,
            "a database that predates the column has no reason to show for any verdict"
        );
        assert_eq!(
            count(&conn, "SELECT COUNT(1) FROM zapret_strategies"),
            before,
            "the migration is additive: no row is rebuilt, moved or dropped"
        );
        assert_eq!(
            count(
                &conn,
                &format!(
                    "SELECT COUNT(1) FROM zapret_strategies WHERE id='{strategy}' \
                     AND test_outcome='unusable' AND last_test_at={now}"
                )
            ),
            1,
            "the tested row kept its verdict and its timestamp, not just its place in the table"
        );
        // The column is writable, which is the other half of an additive step: a migration that added
        // a read-only projection would pass every assertion above and still be useless.
        conn.execute(
            "UPDATE zapret_strategies SET test_reason=?1 WHERE id=?2",
            params!["could not mod tls", strategy],
        )
        .expect("the column takes a write");
        let stored: String = conn
            .query_row(
                "SELECT test_reason FROM zapret_strategies WHERE id=?1",
                [strategy],
                |row| row.get(0),
            )
            .expect("read the reason back");
        assert_eq!(stored, "could not mod tls");

        // Idempotent, and the schema builds from empty — the two properties `verify-static.py`'s
        // fresh-database replay relies on.
        migrate(&conn).expect("a second migrate is idempotent");
        let fresh_path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v22-fresh-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let fresh = Connection::open(&fresh_path).expect("open a fresh database");
        migrate(&fresh).expect("build the current schema from empty");
        assert!(column_exists(&fresh, "zapret_strategies", "test_reason").expect("read the shape"));

        drop(fresh);
        drop(conn);
        let _ = std::fs::remove_file(fresh_path);
        let _ = std::fs::remove_file(path);
    }

    /// `0023` widens the catalogue's engine CHECK and `0024` narrows it again, and between them
    /// every row, column and index survives (`ADR-0203`, `ADR-0207`).
    ///
    /// The fixture is a v21 database, so the table the rebuilds touch is the one `0015` and `0016`
    /// wrote — including `server_id`/`sidecar_slot`, the two columns a careless rebuild is most
    /// likely to forget. The end state is what matters here: a `usque` row is **converted** to
    /// `xray` (its secrets are an ordinary MASQUE account), `masque + xray` is legal, and both
    /// spellings that named the removed engine are refused.
    #[test]
    fn migration_23_and_24_leave_one_engine_and_keep_every_row() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v23-warp-profiles-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v21(&path);
        // A row in each shape the old condition allowed, one of them with the `0016` columns set, so
        // the copy has something to lose.
        conn.execute_batch(
            "INSERT INTO warp_profiles(id,name,source,transport,engine,endpoint,decoy,\
             created_at_ms,updated_at,server_id,sidecar_slot) \
             VALUES('legacy-usque','legacy','generated','masque','usque','162.159.198.2:443',\
             NULL,1000,1000,'server-legacy',3);\
             INSERT INTO warp_profiles(id,name,source,transport,engine,created_at_ms,updated_at) \
             VALUES('legacy-wg','plain','generated','wireguard','xray',1001,1001);",
        )
        .expect("seed the pre-0023 catalogue");

        migrate(&conn).expect("upgrade to the current schema");

        assert_eq!(
            count(&conn, "SELECT COUNT(1) FROM warp_profiles"),
            2,
            "the rebuild must copy every row"
        );
        let (engine, server, slot): (String, Option<String>, Option<i64>) = conn
            .query_row(
                "SELECT engine, server_id, sidecar_slot FROM warp_profiles WHERE id='legacy-usque'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("the legacy row survives the rebuild with 0016's columns");
        assert_eq!(
            engine, "xray",
            "0024 converts the removed engine's row instead of dropping a registration"
        );
        assert_eq!(server.as_deref(), Some("server-legacy"));
        assert_eq!(slot, Some(3));

        // The product's pair is legal, and the removed engine is refused under both transports.
        conn.execute(
            "INSERT INTO warp_profiles(id,name,source,transport,engine,created_at_ms,updated_at) \
             VALUES('new-xray','new','generated','masque','xray',1002,1002)",
            [],
        )
        .expect("the product's masque + xray pair must be accepted");
        for (id, transport) in [("bad-masque", "masque"), ("bad-wireguard", "wireguard")] {
            assert!(
                conn.execute(
                    "INSERT INTO warp_profiles(id,name,source,transport,engine,created_at_ms,updated_at) \
                     VALUES(?1,?1,'generated',?2,'usque',1004,1004)",
                    params![id, transport],
                )
                .is_err(),
                "the removed engine must be refused for {transport}"
            );
        }

        for index in [
            "idx_warp_profiles_active",
            "idx_warp_profiles_created",
            "idx_warp_profiles_server",
            "idx_warp_profiles_slot",
        ] {
            assert_eq!(
                count(
                    &conn,
                    &format!(
                        "SELECT COUNT(1) FROM sqlite_master WHERE type='index' AND name='{index}'"
                    )
                ),
                1,
                "the rebuild must recreate `{index}`"
            );
        }

        drop(conn);
        let _ = std::fs::remove_file(path);
    }

    /// `0023`/`0024` are **no-ops** on the state every machine that has started a build since the
    /// `ADR-0117` fold is in: schema 22, and `warp_profiles` already dropped after the one-shot
    /// fold.
    ///
    /// This is the regression that made the packaged 0.1.74 build refuse to start with the generic
    /// "SQLite operation failed" (`no such table: warp_profiles` inside `0023`). The version must
    /// still be recorded, or the next start would retry the same step forever, and the table must
    /// **not** come back: the retired catalogue is not resurrected by a migration.
    #[test]
    fn the_catalogue_steps_are_no_ops_when_the_catalogue_was_already_folded_away() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v23-folded-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = open_v21(&path);
        // 0022 is additive; applying it by hand reaches the schema of a real v22 database without
        // running the whole chain twice.
        conn.execute_batch(MIGRATION_22)
            .expect("apply 0022 to reach the real v22 shape");
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(22, ?1)",
            [now_ms()],
        )
        .expect("record version 22");
        conn.execute("DROP TABLE warp_profiles", [])
            .expect("simulate the fold's drop after the catalogue was read");

        migrate(&conn).expect("a folded installation upgrades to the current schema");

        for version in [23, 24] {
            assert_eq!(
                count(
                    &conn,
                    &format!("SELECT COUNT(1) FROM schema_migrations WHERE version = {version}")
                ),
                1,
                "the step must be recorded even when it had nothing to rebuild"
            );
        }
        assert!(
            !table_exists(&conn, "warp_profiles").expect("sqlite_master is readable"),
            "the retired catalogue must not be recreated"
        );

        drop(conn);
        let _ = std::fs::remove_file(path);
    }

    /// `0026` is a data repair: it moves only the rows whose stored engine cannot render its own
    /// spec, and it moves them to the engine the classifier names (`ADR-0213`).
    ///
    /// The fixture is a current-schema database with version 26 removed, which is the exact state a
    /// v25 installation presents to the step. Four shapes are checked against the live catalogue's
    /// classes: the broken no-TLS XHTTP row, the working TLS XHTTP row, a no-TLS node an older build
    /// had written to Xray, and a stale `sing_box` row that carries XHTTP.
    #[test]
    fn migration_26_moves_only_the_rows_xray_cannot_render() {
        use neko_domain::{
            Endpoint, ImportFormat, SecretString, SourceKind, SourceMeta, TlsMode, TlsOptions,
            Transport, VlessSpec, XhttpMode,
        };

        fn source() -> SourceMeta {
            SourceMeta {
                source_kind: SourceKind::Manual,
                source_name: None,
                imported_at_ms: 0,
                original_format: ImportFormat::Uri,
            }
        }

        fn vless(transport: Transport, mode: TlsMode, flow: Option<&str>) -> ServerSpec {
            ServerSpec::Vless(VlessSpec {
                endpoint: Endpoint {
                    host: "example.com".into(),
                    port: 443,
                },
                uuid: SecretString::new("11111111-1111-4111-8111-111111111111"),
                flow: flow.map(str::to_owned),
                encryption: None,
                transport,
                tls: TlsOptions {
                    mode,
                    ..TlsOptions::default()
                },
                packet_encoding: None,
                source: source(),
            })
        }

        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-v26-xhttp-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = Connection::open(&path).expect("open a fresh database");
        migrate(&conn).expect("build the current schema from empty");
        // Present the v25 state: neither data step has run, and `unencrypted` (added by `0027`) does
        // not exist yet, so `migrate` executes both of them in order rather than skipping ahead.
        conn.execute("DELETE FROM schema_migrations WHERE version >= 26", [])
            .expect("present the v25 state to the data step");
        // The columns `0027` and `0028` add are re-created by their own steps, so a test that
        // pretends to be v25 must not already have them. Without the `0028` drops its
        // `ALTER TABLE ... ADD COLUMN` would fail on a duplicate.
        conn.execute_batch(
            "ALTER TABLE servers DROP COLUMN unencrypted;\
             ALTER TABLE servers DROP COLUMN test_answered;\
             ALTER TABLE servers DROP COLUMN test_total;\
             ALTER TABLE servers DROP COLUMN test_clear_groups;\
             ALTER TABLE servers DROP COLUMN test_partial_groups;\
             ALTER TABLE servers DROP COLUMN colo;\
             ALTER TABLE groups DROP COLUMN last_test_kind;\
             ALTER TABLE groups DROP COLUMN last_test_at;\
             ALTER TABLE groups DROP COLUMN last_opened_at;\
             ALTER TABLE subscriptions DROP COLUMN valid_count;\
             DROP TABLE IF EXISTS warp_devices; DROP TABLE IF EXISTS warp_endpoints;",
        )
        .expect("drop the columns `0027` and `0028` add, and the tables `0029` adds");
        let group: String = conn
            .query_row("SELECT id FROM groups LIMIT 1", [], |row| row.get(0))
            .expect("the seeded default group");

        let xhttp = || Transport::Xhttp {
            path: "/".into(),
            host: None,
            mode: XhttpMode::Auto,
            extra: None,
        };
        let cases = [
            (
                "broken-no-tls-xhttp",
                vless(xhttp(), TlsMode::Disabled, None),
                "xray",
                "sing_box_lx",
                true,
            ),
            (
                "working-tls-xhttp",
                vless(xhttp(), TlsMode::Tls, None),
                "xray",
                "xray",
                false,
            ),
            (
                "stale-no-tls-tcp",
                vless(Transport::Tcp, TlsMode::Disabled, None),
                "xray",
                "sing_box",
                true,
            ),
            (
                "stale-sing-box-xhttp",
                vless(xhttp(), TlsMode::Disabled, None),
                "sing_box",
                "sing_box_lx",
                true,
            ),
            (
                "vision-udp443-keeps-xray",
                vless(
                    Transport::Tcp,
                    TlsMode::Tls,
                    Some("xtls-rprx-vision-udp443"),
                ),
                "xray",
                "xray",
                false,
            ),
        ];
        for (id, spec, stored, _, _) in &cases {
            conn.execute(
                "INSERT INTO servers(id,group_id,protocol,runtime_backend,address,port,name,\
                 dedupe_key,sort_order,search_key,spec_schema_version,spec_json,created_at,updated_at) \
                 VALUES(?1,?2,'vless',?3,'example.com',443,?1,?1,0,?1,1,?4,0,0)",
                params![
                    *id,
                    group,
                    *stored,
                    serde_json::to_string(spec).expect("serialize the spec")
                ],
            )
            .expect("seed a server row");
        }

        migrate(&conn).expect("run the data step");

        for (id, _, stored, expected, unencrypted) in &cases {
            let (after, marked): (String, i64) = conn
                .query_row(
                    "SELECT runtime_backend, unencrypted FROM servers WHERE id=?1",
                    [*id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .expect("read the backend back");
            assert_eq!(
                after, *expected,
                "{id} started as {stored} and must end as {expected}"
            );
            assert_eq!(
                marked != 0,
                *unencrypted,
                "{id}: `0027` must derive the `!` mark from the spec, not from the engine"
            );
        }
        assert_eq!(
            count(
                &conn,
                "SELECT COUNT(1) FROM schema_migrations WHERE version = 26"
            ),
            1
        );

        // Idempotent: a second run has no version-26 work and cannot move a working row.
        migrate(&conn).expect("a second migrate is a no-op for the data step");
        for (id, _, _, expected, unencrypted) in &cases {
            let (after, marked): (String, i64) = conn
                .query_row(
                    "SELECT runtime_backend, unencrypted FROM servers WHERE id=?1",
                    [*id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .expect("read the backend back");
            assert_eq!(after, *expected, "{id} must not move twice");
            assert_eq!(marked != 0, *unencrypted, "{id} must not re-mark twice");
        }

        drop(conn);
        let _ = std::fs::remove_file(path);
    }

    /// `0035`: a v34 database becomes a router-shuffle database without losing a profile.
    ///
    /// The old `split_rules` had `action`/`kind` and an optional target; the new one has a required
    /// `target_port` and `negate`. A row with no target cannot be expressed, so it is dropped; a row
    /// with one survives and becomes a positive condition. The profile keeps its id, name, inbound
    /// set, selection and active flag.
    #[test]
    fn the_router_shuffle_step_keeps_profiles_and_expressible_rules() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-35-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = Connection::open(&path).expect("open db");
        migrate(&conn).expect("fresh schema");

        // Put the database back into the v34 shape. The columns 0035 drops are added back, and
        // `split_rules` is recreated as 0033 left it.
        conn.execute_batch(
            "ALTER TABLE profiles ADD COLUMN mode TEXT NOT NULL DEFAULT 'rule_based';
             ALTER TABLE profiles ADD COLUMN final_outbound TEXT NOT NULL DEFAULT 'proxy';
             ALTER TABLE profiles ADD COLUMN final_port INTEGER;
             DROP TABLE split_rules;
             CREATE TABLE split_rules (
                 id TEXT PRIMARY KEY,
                 profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                 action TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 value TEXT NOT NULL,
                 enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
                 sort_order INTEGER NOT NULL,
                 target_port INTEGER,
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL
             ) STRICT;
             CREATE INDEX idx_split_rules_profile_order
                 ON split_rules(profile_id, sort_order, id);",
        )
        .expect("v34 shape");
        let profile: String = conn
            .query_row("SELECT id FROM profiles LIMIT 1", [], |row| row.get(0))
            .expect("seed profile");
        let now = now_ms();
        conn.execute(
            "INSERT INTO split_rules(id,profile_id,action,kind,value,enabled,sort_order,target_port,created_at,updated_at) VALUES(?1,?2,'proxy','suffix','yandex.ru',1,10,2081,?3,?3)",
            params![uuid::Uuid::now_v7().to_string(), profile, now],
        )
        .expect("a rule with a target");
        conn.execute(
            "INSERT INTO split_rules(id,profile_id,action,kind,value,enabled,sort_order,target_port,created_at,updated_at) VALUES(?1,?2,'direct','domain','old.example',1,20,NULL,?3,?3)",
            params![uuid::Uuid::now_v7().to_string(), profile, now],
        )
        .expect("a legacy rule without a target");
        conn.execute("DELETE FROM schema_migrations WHERE version >= 35", [])
            .expect("rewind the record");

        migrate(&conn).expect("upgrade to the shuffle schema");

        assert_eq!(
            count(&conn, "SELECT MAX(version) FROM schema_migrations"),
            CURRENT_SCHEMA_VERSION
        );
        for column in ["mode", "final_outbound", "final_port"] {
            assert!(
                !column_exists(&conn, "profiles", column).expect("probe"),
                "{column} is not part of the shuffle row"
            );
        }
        for column in ["action", "kind"] {
            assert!(
                !column_exists(&conn, "split_rules", column).expect("probe"),
                "{column} is not part of the shuffle rule"
            );
        }
        assert!(column_exists(&conn, "split_rules", "negate").expect("probe"));
        assert!(column_exists(&conn, "split_rules", "target_port").expect("probe"));
        let (value, negate, target): (String, i64, i64) = conn
            .query_row(
                "SELECT value,negate,target_port FROM split_rules",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("the expressible rule survives");
        assert_eq!((value.as_str(), negate, target), ("yandex.ru", 0, 2081));
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM split_rules"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(1) FROM profiles"), 1);

        drop(conn);
        let _ = std::fs::remove_file(path);
    }

    /// `0036`: the v35 catalog accepts a `mieru` backend, and the rebuild keeps every later column.
    ///
    /// The interesting half is not the widened CHECK — it is the rebuild. `servers` gained six
    /// columns after `0025` (the encryption bit, the WARP test degree and `colo`), and a
    /// `CREATE TABLE … SELECT` copy that forgot one of them would upgrade the database and silently
    /// drop user data. The row below fills each of those columns so the assertion can tell a real
    /// copy from a `DEFAULT`-filled one.
    #[test]
    fn the_mieru_backend_step_widens_the_check_without_losing_a_column() {
        let path = std::env::temp_dir().join(format!(
            "nekotui-migrate-36-{}.sqlite3",
            uuid::Uuid::now_v7()
        ));
        let conn = Connection::open(&path).expect("open db");
        migrate(&conn).expect("fresh schema");

        // Back to the v25 table shape: the three-value CHECK and none of the later columns.
        conn.execute_batch(MIGRATION_25)
            .expect("rebuild the servers table as 0025 left it");
        conn.execute_batch(
            "ALTER TABLE servers ADD COLUMN unencrypted INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE servers ADD COLUMN test_answered INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE servers ADD COLUMN test_total INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE servers ADD COLUMN test_clear_groups TEXT NOT NULL DEFAULT '';
             ALTER TABLE servers ADD COLUMN test_partial_groups TEXT NOT NULL DEFAULT '';
             ALTER TABLE servers ADD COLUMN colo TEXT;",
        )
        .expect("restore the columns 0027-0029 added");

        let group: String = conn
            .query_row("SELECT id FROM groups LIMIT 1", [], |row| row.get(0))
            .expect("the seed group");
        let id = ServerId::new();
        let now = now_ms();
        conn.execute(
            "INSERT INTO servers(id,group_id,protocol,address,port,name,dedupe_key,sort_order,             search_key,spec_schema_version,spec_json,created_at,updated_at,runtime_backend,             unencrypted,test_answered,test_total,test_clear_groups,test_partial_groups,colo)              VALUES(?1,?2,'vless','example.com',443,'kept',?3,0,'kept',1,'{}',?4,?4,'xray',1,9,9,'a,b','c','ARN')",
            params![id.to_string(), group, "vless:example.com:443", now],
        )
        .expect("a row that predates the widening");
        conn.execute(
            "UPDATE profiles SET selected_server_id=?1",
            [id.to_string()],
        )
        .expect("select the row");
        // The old CHECK still refuses the new value, which is what makes the migration meaningful.
        let refused = conn.execute(
            "INSERT INTO servers(id,group_id,protocol,address,port,name,dedupe_key,sort_order,             search_key,spec_schema_version,spec_json,created_at,updated_at,runtime_backend)              VALUES(?1,?2,'mieru','example.com',443,'new',?3,0,'new',1,'{}',?4,?4,'mieru')",
            params![ServerId::new().to_string(), group, "mieru:example.com:443", now],
        );
        assert!(refused.is_err(), "a v35 CHECK cannot hold `mieru`");

        conn.execute("DELETE FROM schema_migrations WHERE version >= 36", [])
            .expect("rewind the record");
        migrate(&conn).expect("apply 0036");

        assert_eq!(
            count(&conn, "SELECT MAX(version) FROM schema_migrations"),
            CURRENT_SCHEMA_VERSION
        );
        let (backend, unencrypted, answered, total, clear, partial, colo): (
            String,
            i64,
            i64,
            i64,
            String,
            String,
            String,
        ) = conn
            .query_row(
                "SELECT runtime_backend,unencrypted,test_answered,test_total,                 test_clear_groups,test_partial_groups,colo FROM servers WHERE id=?1",
                [id.to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .expect("the row survives the rebuild");
        assert_eq!(backend, "xray");
        assert_eq!(
            (
                unencrypted,
                answered,
                total,
                clear.as_str(),
                partial.as_str(),
                colo.as_str()
            ),
            (1, 9, 9, "a,b", "c", "ARN"),
            "every post-0025 column kept its value, not its default"
        );
        let selected: Option<String> = conn
            .query_row(
                "SELECT selected_server_id FROM profiles LIMIT 1",
                [],
                |row| row.get(0),
            )
            .expect("the selection is still there");
        assert_eq!(
            selected.as_deref(),
            Some(id.to_string().as_str()),
            "the rebuild must not blank the selected server"
        );

        conn.execute(
            "INSERT INTO servers(id,group_id,protocol,address,port,name,dedupe_key,sort_order,             search_key,spec_schema_version,spec_json,created_at,updated_at,runtime_backend)              VALUES(?1,?2,'mieru','example.com',443,'new',?3,0,'new',1,'{}',?4,?4,'mieru')",
            params![ServerId::new().to_string(), group, "mieru:example.com:443", now],
        )
        .expect("the widened CHECK admits mieru");
        assert!(
            conn.execute(
                "INSERT INTO servers(id,group_id,protocol,address,port,name,dedupe_key,sort_order,                 search_key,spec_schema_version,spec_json,created_at,updated_at,runtime_backend)                  VALUES(?1,?2,'socks','example.com',443,'bad',?3,0,'bad',1,'{}',?4,?4,'bogus')",
                params![ServerId::new().to_string(), group, "socks:example.com:443", now],
            )
            .is_err(),
            "the CHECK still refuses a value no engine can serve"
        );

        drop(conn);
        let _ = std::fs::remove_file(path);
    }
}
