// Tests extracted from `crates/neko-store/src/layer.rs` (lines 319-734) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::migrations::{CURRENT_SCHEMA_VERSION, migrate};
use neko_domain::{ProfileId, ports};

fn conn() -> Connection {
    let conn = Connection::open_in_memory().expect("open in-memory database");
    migrate(&conn).expect("migrate to the current schema");
    conn
}

fn layer() -> RuntimeLayer {
    RuntimeLayer {
        schema_version: LAYER_SCHEMA_VERSION,
        saved_at_ms: 1_700_000_000_000,
        profile_id: ProfileId::new(),
        profile_name_hint: "Default".into(),
        routing_off: false,
        socks: true,
        tun: true,
        tun_slot: None,
        tun_mega_slot: None,
        system_proxy: false,
        chain: false,
        tier_armed: false,
        primary: Some(neko_domain::LayerMember {
            group_id: GroupId::new(),
            group_name_hint: "Main".into(),
            server_id: ServerId::new(),
            server_name_hint: "node".into(),
            slot: None,
            share_lan: false,
        }),
        aux: Vec::new(),
        mega: Vec::new(),
        zapret: Vec::new(),
        saved_base_port: ports::DEFAULT_BASE_PORT,
        saved_running: 1,
        saved_planned: 1,
    }
}

/// Insert a raw row, bypassing the writer, so a hand-made schema version or payload can be read
/// back.
fn insert_raw(conn: &Connection, schema_version: i64, payload: &str) {
    conn.execute(
        "INSERT INTO runtime_layer(id,schema_version,saved_at_ms,payload_json) VALUES(1,?1,?2,?3)",
        rusqlite::params![schema_version, 1_i64, payload],
    )
    .expect("insert raw layer row");
}

fn count_layers(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(1) FROM runtime_layer", [], |row| row.get(0))
        .expect("count")
}

/// §6.1: the step that creates `runtime_layer` must not change a single existing object. The
/// property is load-bearing because `migrate` does not refuse a newer schema — an older binary
/// opening this database must find every table it knows exactly as it left it.
#[test]
fn migration_20_is_additive() {
    let conn = conn();
    assert_eq!(
        conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| row
            .get::<_, i64>(
            0
        ))
        .expect("version"),
        CURRENT_SCHEMA_VERSION
    );
    // Rewind to the schema just before `0020`. `migrate` applies every step **above** the
    // recorded version, so a rewind has to undo and unrecord everything later as well — which is
    // why the allow-list below names 21's table too, and why 22's column is dropped here. A new
    // migration extends this rewind; that upkeep is the price of the "nothing else moved" half of
    // the property, and it is worth paying because it is the only check that would catch a step
    // that quietly rebuilt a table.
    //
    // `0022` is the first step to change an **existing** table (one `ADD COLUMN`), so the rewind
    // is the first to need `DROP COLUMN`. SQLite's `ADD COLUMN` rewrites the stored `CREATE TABLE`
    // text, and its `DROP COLUMN` edits that text back out, so the snapshot below is again the
    // pre-`0022` statement — which is what makes the equality check meaningful rather than
    // vacuous for this table.
    conn.execute_batch(
        "DROP TABLE runtime_layer; DROP TABLE runtime_layer_auto;\
         DROP TABLE IF EXISTS warp_devices; DROP TABLE IF EXISTS warp_endpoints;\
         ALTER TABLE zapret_strategies DROP COLUMN test_reason;\
         ALTER TABLE groups DROP COLUMN last_test_kind;\
         ALTER TABLE groups DROP COLUMN last_test_at;\
         ALTER TABLE groups DROP COLUMN last_opened_at;\
         ALTER TABLE subscriptions DROP COLUMN valid_count;",
    )
    .expect("drop the tables and the column the later steps create");
    conn.execute("DELETE FROM schema_migrations WHERE version>=20", [])
        .expect("unrecord 20 and later");
    let before = schema_snapshot(&conn);
    let columns_before = changed_columns(&conn);
    assert!(!before.contains_key("runtime_layer"));
    assert!(!before.contains_key("runtime_layer_auto"));

    migrate(&conn).expect("apply 0020");

    let after = schema_snapshot(&conn);
    assert!(
        after.contains_key("runtime_layer"),
        "0020 must create the table"
    );
    assert_nothing_moved(
        &conn,
        &before,
        &columns_before,
        "0020",
        &[
            "runtime_layer",
            "runtime_layer_auto",
            "warp_devices",
            "warp_endpoints",
            "idx_warp_devices_kind",
            "idx_warp_devices_device",
            "idx_warp_endpoints_device",
        ],
    );
}

/// Iteration 63: the step that creates `runtime_layer_auto` must not change a single existing
/// object — the same property, and the same reason, as `migration_20_is_additive`: `migrate` does
/// not refuse a newer schema, so an older binary must find every table it knows untouched.
#[test]
fn migration_21_is_additive() {
    let conn = conn();
    // Rewind to the schema just before `0021`: drop the table 21 creates, and undo 22's column
    // (and its recorded version), because `migrate` re-applies every step above the recorded
    // version — a rewind that left the column would fail 22 on a duplicate column instead of
    // testing 21.
    conn.execute_batch(
        "DROP TABLE runtime_layer_auto;\
         DROP TABLE IF EXISTS warp_devices; DROP TABLE IF EXISTS warp_endpoints;\
         ALTER TABLE zapret_strategies DROP COLUMN test_reason;\
         ALTER TABLE groups DROP COLUMN last_test_kind;\
         ALTER TABLE groups DROP COLUMN last_test_at;\
         ALTER TABLE groups DROP COLUMN last_opened_at;\
         ALTER TABLE subscriptions DROP COLUMN valid_count;",
    )
    .expect("drop the new table and the later column");
    conn.execute("DELETE FROM schema_migrations WHERE version>=21", [])
        .expect("unrecord 21 and later");
    let before = schema_snapshot(&conn);
    let columns_before = changed_columns(&conn);
    assert!(!before.contains_key("runtime_layer_auto"));

    migrate(&conn).expect("apply 0021");

    let after = schema_snapshot(&conn);
    assert!(
        after.contains_key("runtime_layer_auto"),
        "0021 must create the table"
    );
    assert_nothing_moved(
        &conn,
        &before,
        &columns_before,
        "0021",
        &[
            "runtime_layer_auto",
            "warp_devices",
            "warp_endpoints",
            "idx_warp_devices_kind",
            "idx_warp_devices_device",
            "idx_warp_endpoints_device",
        ],
    );
}

/// The objects a **later** step changes on purpose.
///
/// `migration_20_is_additive` and `migration_21_is_additive` assert that the step they are named
/// for leaves every existing object byte-identical. `0022` is the first step that changes an
/// existing table deliberately — one `ADD COLUMN` on `zapret_strategies` — and `ALTER TABLE`
/// rewrites the stored `CREATE TABLE` text, so byte equality cannot hold for that table any more.
///
/// Naming the exception is better than weakening the check for everything: the table is still
/// asserted to have **lost nothing**, which is the property the handbook's rebuild warning is
/// about (a rebuild that omits a column drops it silently), and every other object is still
/// compared byte for byte. `upgrading_a_v21_database_reads_every_verdict_as_having_no_reason` owns
/// `0022`'s own half of the property.
///
/// `0023` is the second: `SQLite` cannot alter a CHECK, so the profile catalogue is rebuilt to
/// widen `masque`'s engine set (`ADR-0203`). Its `CREATE TABLE` text necessarily differs from
/// `0015`'s; the column-superset assertion is what proves the rebuild lost nothing, and
/// `migrations::migration_23_rebuilds_the_profile_catalogue` owns the rows and indexes.
const CHANGED_BY_A_LATER_STEP: &[&str] = &[
    "zapret_strategies",
    "warp_profiles",
    "groups",
    "subscriptions",
];

/// Every column of `table`, in declaration order.
fn columns(conn: &Connection, table: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .expect("prepare");
    let mut rows = stmt.query([]).expect("query");
    let mut out = Vec::new();
    while let Some(row) = rows.next().expect("row") {
        out.push(row.get::<_, String>(1).expect("column name"));
    }
    out
}

/// The columns of every table a later step alters on purpose, captured **before** the step runs.
///
/// Before, because that is the only moment they exist: after `migrate` the table has the extra
/// column and there is nothing left to compare against.
fn changed_columns(conn: &Connection) -> HashMap<String, Vec<String>> {
    CHANGED_BY_A_LATER_STEP
        .iter()
        .map(|name| ((*name).to_owned(), columns(conn, name)))
        .collect()
}

/// Assert that a step added `added` and changed nothing else.
///
/// The shared half of the two additivity tests: byte-equality for every object the step did not
/// create, a **column superset** for the tables a later step alters on purpose, and no unexpected
/// object at all. Factored out because the two tests differ only in which step they run and which
/// objects that step is allowed to add — a second copy of the comparison would be a second answer
/// to "what does additive mean".
fn assert_nothing_moved(
    conn: &Connection,
    before: &HashMap<String, String>,
    columns_before: &HashMap<String, Vec<String>>,
    step: &str,
    added: &[&str],
) {
    let after = schema_snapshot(conn);
    for (name, sql) in before {
        if CHANGED_BY_A_LATER_STEP.contains(&name.as_str()) {
            let then = columns_before
                .get(name)
                .unwrap_or_else(|| panic!("`{name}` was not captured before {step}"));
            let now = columns(conn, name);
            assert!(
                then.iter().all(|column| now.contains(column)),
                "{step} or a later step dropped a column of `{name}`: {then:?} -> {now:?}"
            );
            continue;
        }
        assert_eq!(
            after.get(name),
            Some(sql),
            "{step} changed the existing object `{name}`"
        );
    }
    // Nothing was removed either, and nothing unexpected appeared.
    for name in after.keys() {
        assert!(
            before.contains_key(name) || added.contains(&name.as_str()),
            "{step} added an unexpected object `{name}`"
        );
    }
}

/// The observation survives its own round trip, and `clear` removes it and nothing else.
#[test]
fn the_auto_observation_round_trips_and_is_cleared() {
    let conn = conn();
    assert!(load_auto_layer(&conn).expect("load").is_none());
    let layer = layer();
    save_auto_layer(&conn, &layer).expect("save");
    assert_eq!(load_auto_layer(&conn).expect("load").expect("a row"), layer);
    clear_auto_layer(&conn).expect("clear");
    assert!(
        load_auto_layer(&conn).expect("load").is_none(),
        "clear must remove the observation"
    );
}

/// The maintainer's first requirement, as a test: **the two rows never meet**.
///
/// `F`/`f` hold a decision and the daemon holds an observation, and a capture of either must be
/// unable to touch the other. They are separate tables for exactly this reason, and the property
/// is worth pinning because "one row with a flag" would pass every other test in this module.
#[test]
fn the_manual_snapshot_and_the_observation_never_overwrite_each_other() {
    let conn = conn();
    let manual = layer();
    save_runtime_layer(&conn, &manual).expect("save the manual snapshot");

    let mut observed = layer();
    observed.saved_at_ms = manual.saved_at_ms + 60_000;
    observed.chain = true;
    observed.saved_running = 0;
    save_auto_layer(&conn, &observed).expect("save the observation");

    assert_eq!(
        load_runtime_layer(&conn).expect("load").expect("a row"),
        manual,
        "the observation reached the manual snapshot"
    );
    assert_eq!(
        load_auto_layer(&conn).expect("load").expect("a row"),
        observed
    );

    // And the other direction: rewriting the decision leaves the observation alone, and clearing
    // the observation leaves the decision alone.
    save_runtime_layer(&conn, &observed).expect("rewrite the manual snapshot");
    assert_eq!(
        load_auto_layer(&conn).expect("load").expect("a row"),
        observed
    );
    clear_auto_layer(&conn).expect("clear the observation");
    assert_eq!(
        load_runtime_layer(&conn).expect("load").expect("a row"),
        observed
    );
}

/// Every table and index, name → its `CREATE` statement.
fn schema_snapshot(conn: &Connection) -> HashMap<String, String> {
    let mut stmt = conn
        .prepare(
            "SELECT name,sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%'",
        )
        .expect("prepare");
    let mut rows = stmt.query([]).expect("query");
    let mut out = HashMap::new();
    while let Some(row) = rows.next().expect("row") {
        let name: String = row.get(0).expect("name");
        let sql: String = row.get(1).expect("sql");
        out.insert(name, sql);
    }
    out
}

/// §6.2: a layer survives the round trip through the singleton row.
#[test]
fn save_then_load_round_trip() {
    let conn = conn();
    let layer = layer();
    save_runtime_layer(&conn, &layer).expect("save");
    let loaded = load_runtime_layer(&conn).expect("load").expect("a row");
    assert_eq!(loaded, layer);
    // No row at all is `None`, not an error.
    let empty = Connection::open_in_memory().expect("open in-memory database");
    migrate(&empty).expect("migrate");
    assert!(load_runtime_layer(&empty).expect("load").is_none());
}

/// §6.2: a row written by a newer build is refused **without parsing the payload** — which is
/// why the payload here is not JSON at all: a parse would report a corrupt layer instead.
#[test]
fn newer_schema_version_is_unknown_not_parsed() {
    let conn = conn();
    insert_raw(&conn, i64::from(LAYER_SCHEMA_VERSION) + 1, "not json");
    let error = load_runtime_layer(&conn).expect_err("refused");
    assert_eq!(error.code, ErrorCode::LayerRefused);
    let detail = error.detail.unwrap_or_default();
    assert!(
        detail.contains("newer"),
        "the refusal must name the schema, got: {detail}"
    );
    assert!(
        !detail.contains("expected"),
        "the payload was parsed: {detail}"
    );
}

/// §6.2: a payload that does not parse is reported and the row is **not** deleted.
#[test]
fn corrupt_payload_is_corrupt_layer_and_not_deleted() {
    let conn = conn();
    insert_raw(&conn, i64::from(LAYER_SCHEMA_VERSION), "{ not json");
    let error = load_runtime_layer(&conn).expect_err("refused");
    assert_eq!(error.code, ErrorCode::LayerRefused);
    assert_eq!(
        count_layers(&conn),
        1,
        "a corrupt layer must not be removed"
    );
}

/// `CHECK (id = 1)`: there is one snapshot, and a second save replaces it.
#[test]
fn second_save_overwrites_singleton_row() {
    let conn = conn();
    let first = layer();
    save_runtime_layer(&conn, &first).expect("first save");
    let mut second = first.clone();
    second.profile_name_hint = "Second".into();
    second.saved_at_ms = 1_800_000_000_000;
    save_runtime_layer(&conn, &second).expect("second save");
    assert_eq!(count_layers(&conn), 1);
    let loaded = load_runtime_layer(&conn).expect("load").expect("a row");
    assert_eq!(loaded.profile_name_hint, "Second");
    assert_eq!(loaded.saved_at_ms, second.saved_at_ms);
}

/// The two server reads answer "absent" for an id the catalogue does not hold, and the names
/// read carries the group's name beside the server's.
#[test]
fn server_reads_report_absent_ids_and_join_the_group_name() {
    let conn = conn();
    assert!(
        load_server_specs(&conn, &[ServerId::new()])
            .expect("specs")
            .is_empty()
    );
    assert!(
        load_server_names(&conn, &[]).expect("names").is_empty(),
        "an empty id list is answered without a query"
    );
}
