// Tests extracted from `crates/neko-store/src/actor.rs` (lines 5049-7591) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

fn test_stored_server(group_id: GroupId, port: u16) -> StoredServer {
    let draft = neko_domain::ServerDraft {
        name: format!("node-{port}"),
        spec: neko_domain::ServerSpec::Socks(neko_domain::SocksSpec {
            endpoint: neko_domain::Endpoint {
                host: "127.0.0.1".into(),
                port,
            },
            version: neko_domain::SocksVersion::V5,
            username: None,
            password: None,
            source: neko_domain::SourceMeta {
                source_kind: neko_domain::SourceKind::Url,
                source_name: Some("sub.txt".into()),
                imported_at_ms: 0,
                original_format: neko_domain::ImportFormat::Uri,
            },
        }),
        compatibility: RuntimeCompatibility::Supported,
        canonical_uri: None,
        dedupe_key: format!("socks:127.0.0.1:{port}"),
    };
    StoredServer::from_draft(ServerId::new(), group_id, 0, draft)
}

/// The protocol column writes the protocol's own name and reads the old spellings (`ADR-0236`):
/// a saved `mx`/`mu` row must still list, test and export, and a new row is written `masque`.
#[test]
fn the_warp_protocol_spellings_round_trip() {
    for spelling in ["masque", "mx", "mu"] {
        assert_eq!(
            protocol_from_db(spelling).expect("legacy MASQUE spelling reads"),
            neko_domain::ProtocolKind::Masque
        );
    }
    assert_eq!(protocol_to_db(neko_domain::ProtocolKind::Masque), "masque");
    assert_eq!(
        protocol_from_db("wgx").expect("legacy WG spelling reads"),
        neko_domain::ProtocolKind::Wg
    );
    assert_eq!(
        protocol_from_db("wg").expect("WG reads"),
        neko_domain::ProtocolKind::Wg
    );
    assert_eq!(protocol_to_db(neko_domain::ProtocolKind::Wg), "wg");
}

#[tokio::test]
async fn source_import_creates_and_reuses_subscription_group_atomically() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-source-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let default_group = db.list_groups().await.expect("groups").remove(0);
    let first = db
        .apply_source_import(
            "sub.txt".into(),
            "https://example.com/sub.txt".into(),
            "http".into(),
            vec![test_stored_server(default_group.id, 1080)],
        )
        .await
        .expect("first source import");
    assert!(first.group_created);
    assert_ne!(first.group_id, default_group.id);
    assert_eq!(first.inserted, 1);
    let subscription = db
        .subscription_for_group(first.group_id)
        .await
        .expect("subscription")
        .expect("subscription exists");
    assert_eq!(subscription.url, "https://example.com/sub.txt");
    assert_eq!(subscription.source_type, "http");

    let (_, rows) = db.list_summaries(first.group_id).await.expect("summaries");
    let first_server = rows.first().expect("first imported server").clone();
    db.patch_latency(first_server.id, TestStatus::Available, Some(42), None)
        .await
        .expect("patch latency before re-import");
    let mut reimported = test_stored_server(default_group.id, 1080);
    reimported.summary.name = "renamed-node".into();
    let second = db
        .apply_source_import(
            "sub.txt".into(),
            "https://example.com/sub.txt".into(),
            "http".into(),
            vec![reimported],
        )
        .await
        .expect("second source import");
    assert!(!second.group_created);
    assert_eq!(second.group_id, first.group_id);
    assert_eq!(second.inserted, 0);
    assert_eq!(second.duplicates, 1);
    let (_, rows) = db.list_summaries(first.group_id).await.expect("summaries");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, first_server.id);
    assert_eq!(rows[0].name.as_ref(), "renamed-node");
    assert_eq!(rows[0].test_status, TestStatus::Available);
    assert_eq!(rows[0].latency_ms, Some(42));

    let third = db
        .apply_source_import(
            "sub.txt".into(),
            "https://example.com/sub.txt".into(),
            "http".into(),
            vec![test_stored_server(default_group.id, 1081)],
        )
        .await
        .expect("third source import");
    assert!(!third.group_created);
    assert_eq!(third.group_id, first.group_id);
    assert_eq!(third.inserted, 1);
    let (_, rows) = db.list_summaries(first.group_id).await.expect("summaries");
    assert_eq!(rows.len(), 2);

    let renamed = db
        .apply_source_import(
            "Renamed By User".into(),
            "https://example.com/sub.txt".into(),
            "http".into(),
            vec![test_stored_server(default_group.id, 1082)],
        )
        .await
        .expect("same URL with independent source name");
    assert!(renamed.group_created);
    assert_ne!(renamed.group_id, first.group_id);
    assert_eq!(renamed.inserted, 1);

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn full_config_restore_replaces_config_in_one_database_transaction() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-restore-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let old_group = db.list_groups().await.expect("groups").remove(0);

    let group_id = GroupId::new();
    let server = test_stored_server(group_id, 1180);
    let server_id = server.summary.id;
    let profile_id = ProfileId::new();
    let profile = Profile {
        id: profile_id,
        name: "Restored".into(),
        selected_group_id: Some(group_id),
        selected_server_id: Some(server_id),
        ports: vec![2080],
        active: true,
    };
    let rule = SplitRule {
        id: RuleId::new(),
        profile_id,
        value: "example.com".into(),
        negate: false,
        enabled: true,
        sort_order: 0,
        target_port: 2082,
    };
    let restored = db
        .restore_config(ConfigRestorePlan {
            current_group_id: group_id,
            groups: vec![crate::RestoreGroup {
                id: group_id,
                name: "Restored group".into(),
                kind: GroupKind::Manual,
                subscription: None,
                servers: vec![server],
            }],
            profiles: vec![crate::RestoreProfile {
                profile,
                rules: vec![rule],
            }],
        })
        .await
        .expect("restore config");

    assert_eq!(restored.groups, 1);
    assert_eq!(restored.servers, 1);
    assert_eq!(restored.profiles, 1);
    assert_eq!(restored.rules, 1);
    assert_eq!(
        db.current_group().await.expect("current group"),
        Some(group_id)
    );
    let groups = db.list_groups().await.expect("restored groups");
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].id, group_id);
    assert_ne!(groups[0].id, old_group.id);
    let (_, rows) = db
        .list_summaries(group_id)
        .await
        .expect("restored summaries");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, server_id);
    let profiles = db.list_profiles().await.expect("restored profiles");
    assert_eq!(profiles.len(), 1);
    assert!(profiles[0].active);
    assert_eq!(profiles[0].selected_server_id, Some(server_id));
    // `ADR-0247`: a config backup carries the router's inbound set and its shuffle targets, or
    // a restore would silently turn every router off.
    assert_eq!(profiles[0].ports, vec![2080]);
    let rules = db
        .list_split_rules(profile_id)
        .await
        .expect("restored rules");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].target_port, 2082);
    assert!(!rules[0].negate);

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// `0032`: a refresh records the number it **offered**, and the group row reads it back.
///
/// The number is the import's own output — the rows that survived deduplication and rejection —
/// and it is deliberately not the surviving `server_count`: the whole reason to keep it is that
/// the two differ once the user prunes the group by hand.
#[tokio::test]
async fn a_refresh_records_the_count_it_offered_and_the_group_row_returns_it() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-valid-count-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group(
            "Remote".into(),
            GroupKind::Subscription,
            Some("https://example.com/nodes.txt".into()),
        )
        .await
        .expect("create the subscription group");
    let listed = db
        .list_groups()
        .await
        .expect("groups")
        .into_iter()
        .find(|candidate| candidate.id == group.id)
        .expect("the new group is listed");
    assert_eq!(
        listed.subscription_valid, None,
        "never refreshed: unknown, not zero"
    );

    let subscription = db
        .subscription_for_group(group.id)
        .await
        .expect("subscription")
        .expect("subscription exists");
    db.replace_subscription(
        group.id,
        subscription.source_rev,
        vec![
            test_stored_server(group.id, 1080),
            test_stored_server(group.id, 1081),
            test_stored_server(group.id, 1082),
        ],
        None,
        None,
    )
    .await
    .expect("refresh");

    let listed = db
        .list_groups()
        .await
        .expect("groups")
        .into_iter()
        .find(|candidate| candidate.id == group.id)
        .expect("the group is listed");
    assert_eq!(listed.subscription_valid, Some(3));
    assert_eq!(
        listed.server_count, 3,
        "the two numbers agree after a refresh"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// `0032`: an **add** records the count it offered, not only a refresh — and a restore keeps it.
///
/// Before this, `apply_source_import` inserted the subscription without `valid_count`, so a freshly
/// added multi-node source showed no surviving count until the first `U`. The number is the offered
/// one (what the importer accepted), which is why a two-node add followed by a one-node re-import
/// reads `1` while the group still holds two rows.
#[tokio::test]
async fn an_add_records_the_count_it_offered_and_a_restore_keeps_it() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-add-valid-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let default_group = db.list_groups().await.expect("groups").remove(0);
    let added = db
        .apply_source_import(
            "sub.txt".into(),
            "https://example.com/sub.txt".into(),
            "http".into(),
            vec![
                test_stored_server(default_group.id, 1080),
                test_stored_server(default_group.id, 1081),
            ],
        )
        .await
        .expect("the add");

    let listed = db
        .list_groups()
        .await
        .expect("groups")
        .into_iter()
        .find(|candidate| candidate.id == added.group_id)
        .expect("the added group is listed");
    assert_eq!(listed.subscription_valid, Some(2));
    assert_eq!(listed.server_count, 2);

    db.apply_source_import(
        "sub.txt".into(),
        "https://example.com/sub.txt".into(),
        "http".into(),
        vec![test_stored_server(default_group.id, 1082)],
    )
    .await
    .expect("the re-import");
    let listed = db
        .list_groups()
        .await
        .expect("groups")
        .into_iter()
        .find(|candidate| candidate.id == added.group_id)
        .expect("the group is listed");
    assert_eq!(
        listed.subscription_valid,
        Some(1),
        "the offered count follows the import, not the rows it now holds"
    );

    // A full restore writes the exported number verbatim, including one larger than the rows when
    // the user pruned the group by hand.
    let group_id = GroupId::new();
    let profile_id = ProfileId::new();
    let profile = Profile {
        id: profile_id,
        name: "Restored".into(),
        selected_group_id: Some(group_id),
        selected_server_id: None,
        ports: vec![2080],
        active: true,
    };
    db.restore_config(ConfigRestorePlan {
        current_group_id: group_id,
        groups: vec![crate::RestoreGroup {
            id: group_id,
            name: "Restored".into(),
            kind: GroupKind::Subscription,
            subscription: Some(crate::RestoreSubscription {
                id: SubscriptionId::new(),
                url: "https://example.com/restored.txt".into(),
                source_type: "http".into(),
                enabled: true,
                user_agent: None,
                valid_count: Some(700),
            }),
            servers: vec![test_stored_server(group_id, 1090)],
        }],
        profiles: vec![crate::RestoreProfile {
            profile,
            rules: Vec::new(),
        }],
    })
    .await
    .expect("restore config");
    let listed = db
        .list_groups()
        .await
        .expect("groups")
        .into_iter()
        .find(|candidate| candidate.id == group_id)
        .expect("the restored group is listed");
    assert_eq!(listed.subscription_valid, Some(700));
    assert_eq!(listed.server_count, 1);

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn opening_a_group_records_the_time_once_per_window() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-opened-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db.list_groups().await.expect("groups").remove(0);
    assert_eq!(group.last_opened_at_ms, None, "never opened");

    db.set_current_group(group.id)
        .await
        .expect("open the group");
    let opened = db
        .list_groups()
        .await
        .expect("groups")
        .into_iter()
        .find(|candidate| candidate.id == group.id)
        .expect("the group is listed")
        .last_opened_at_ms
        .expect("the opening is recorded");
    assert!(opened > 0);

    // Inside the window the stored value is left alone, so the second press is a read.
    db.set_current_group(group.id).await.expect("open it again");
    let again = db
        .list_groups()
        .await
        .expect("groups")
        .into_iter()
        .find(|candidate| candidate.id == group.id)
        .expect("the group is listed")
        .last_opened_at_ms
        .expect("the opening is recorded");
    assert_eq!(again, opened, "the debounce kept the row untouched");

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn group_settings_switch_manual_and_subscription_atomically() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-group-settings-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db.list_groups().await.expect("groups").remove(0);

    let subscribed = db
        .update_group(
            group.id,
            "Remote nodes".into(),
            GroupKind::Subscription,
            Some("https://example.com/a.txt".into()),
            group.revision,
        )
        .await
        .expect("switch to subscription");
    assert_eq!(subscribed.kind, GroupKind::Subscription);
    assert_eq!(subscribed.name, "Remote nodes");
    assert_eq!(subscribed.revision, group.revision + 1);
    let first_subscription = db
        .subscription_for_group(group.id)
        .await
        .expect("subscription query")
        .expect("subscription exists");
    assert_eq!(first_subscription.url, "https://example.com/a.txt");

    let updated = db
        .update_group(
            group.id,
            "Remote nodes".into(),
            GroupKind::Subscription,
            Some("https://example.com/b.txt".into()),
            subscribed.revision,
        )
        .await
        .expect("update subscription URL");
    let second_subscription = db
        .subscription_for_group(group.id)
        .await
        .expect("subscription query")
        .expect("subscription exists");
    assert_eq!(second_subscription.id, first_subscription.id);
    assert_eq!(second_subscription.url, "https://example.com/b.txt");
    assert_eq!(
        second_subscription.source_rev,
        first_subscription.source_rev + 1
    );

    let manual = db
        .update_group(
            group.id,
            "Local nodes".into(),
            GroupKind::Manual,
            None,
            updated.revision,
        )
        .await
        .expect("switch to manual");
    assert_eq!(manual.kind, GroupKind::Manual);
    assert!(
        db.subscription_for_group(group.id)
            .await
            .expect("subscription query")
            .is_none()
    );

    let stale = db
        .update_group(
            group.id,
            "stale".into(),
            GroupKind::Manual,
            None,
            group.revision,
        )
        .await
        .expect_err("old revision must fail");
    assert_eq!(stale.code, ErrorCode::StaleRevision);

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn drop_unavailable_keeps_reachable_and_error_evidence() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-drop-unavailable-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db.list_groups().await.expect("groups").remove(0);

    let mut unavailable = test_stored_server(group.id, 1080);
    unavailable.summary.test_status = TestStatus::Unavailable;
    let unavailable_id = unavailable.summary.id;
    let mut reachable = test_stored_server(group.id, 1081);
    reachable.summary.test_status = TestStatus::Reachable;
    let reachable_id = reachable.summary.id;
    let mut error = test_stored_server(group.id, 1082);
    error.summary.test_status = TestStatus::Error;
    let error_id = error.summary.id;

    let (inserted, duplicates, applied_revision) = db
        .apply_import(
            group.id,
            group.revision,
            vec![unavailable, reachable, error],
        )
        .await
        .expect("seed rows");
    assert_eq!(inserted, 3);
    assert_eq!(duplicates, 0);
    let (removed, revision) = db
        .drop_unavailable(group.id, applied_revision)
        .await
        .expect("drop unavailable");
    assert_eq!(removed, 1);
    assert_eq!(revision, applied_revision + 1);

    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    let ids = rows.iter().map(|row| row.id).collect::<Vec<_>>();
    assert!(!ids.contains(&unavailable_id));
    assert!(ids.contains(&reachable_id));
    assert!(ids.contains(&error_id));

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn speed_verdict_overrides_old_reachable_without_erasing_geo() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-speed-geo-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db.list_groups().await.expect("groups").remove(0);

    let mut server = test_stored_server(group.id, 1083);
    server.summary.test_status = TestStatus::Reachable;
    server.summary.latency_ms = Some(71);
    server.summary.speed_down_mbps = Some(12.5);
    server.summary.geo_country_code = Some("DE".into());
    server.summary.geo_city = Some("Frankfurt".into());
    let server_id = server.summary.id;
    db.apply_import(group.id, group.revision, vec![server])
        .await
        .expect("seed server");

    db.patch_speed(
        server_id,
        SpeedSample {
            status: TestStatus::Unavailable,
            latency_ms: None,
            down_mbps: None,
            up_mbps: None,
            geo_country_code: None,
            geo_city: None,
            measured_via_chain: None,
        },
    )
    .await
    .expect("failed speed verdict");
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    let row = rows.iter().find(|row| row.id == server_id).expect("server");
    assert_eq!(row.test_status, TestStatus::Unavailable);
    assert_eq!(row.latency_ms, Some(71));
    assert_eq!(row.speed_down_mbps, None);
    assert_eq!(row.speed_up_mbps, None);
    assert_eq!(row.geo_country_code.as_deref(), Some("DE"));
    assert_eq!(row.geo_city.as_deref(), Some("Frankfurt"));

    db.patch_latency(server_id, TestStatus::Error, None, None)
        .await
        .expect("failed latency verdict");
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    let row = rows.iter().find(|row| row.id == server_id).expect("server");
    assert_eq!(row.test_status, TestStatus::Error);
    assert_eq!(row.geo_country_code.as_deref(), Some("DE"));
    assert_eq!(row.geo_city.as_deref(), Some("Frankfurt"));

    db.patch_speed(
        server_id,
        SpeedSample {
            status: TestStatus::Available,
            latency_ms: Some(33),
            down_mbps: Some(88.0),
            up_mbps: Some(7.0),
            geo_country_code: Some("JP".into()),
            geo_city: Some("Tokyo".into()),
            measured_via_chain: None,
        },
    )
    .await
    .expect("successful speed geo refresh");
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    let row = rows.iter().find(|row| row.id == server_id).expect("server");
    assert_eq!(row.test_status, TestStatus::Available);
    assert_eq!(row.latency_ms, Some(33));
    assert_eq!(row.geo_country_code.as_deref(), Some("JP"));
    assert_eq!(row.geo_city.as_deref(), Some("Tokyo"));

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// An `error` written for a row we now refuse to probe can be cleared, and clearing it claims no
/// measurement: the status and latency go, the group's `last_test_at` stays (`ADR-0244`).
#[tokio::test]
async fn clearing_a_stale_error_claims_no_measurement() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-clear-stale-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db.list_groups().await.expect("groups").remove(0);
    let server = test_stored_server(group.id, 1085);
    let server_id = server.summary.id;
    db.apply_import(group.id, group.revision, vec![server])
        .await
        .expect("seed server");

    db.patch_latency(server_id, TestStatus::Error, None, None)
        .await
        .expect("write the stale error");
    let after_error = db.list_groups().await.expect("groups").remove(0);
    assert!(after_error.last_test_at_ms.is_some());

    let rev = db
        .clear_stale_error(server_id)
        .await
        .expect("clear the stale error");
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    let row = rows.iter().find(|row| row.id == server_id).expect("server");
    assert_eq!(row.test_status, TestStatus::Unknown);
    assert_eq!(row.latency_ms, None);
    let after_clear = db.list_groups().await.expect("groups").remove(0);
    assert_eq!(
        after_clear.last_test_at_ms, after_error.last_test_at_ms,
        "no test ran, so the group's stamp must not move"
    );

    // The clear is a no-op on a row with no `error`, and a real verdict survives it.
    db.patch_latency(server_id, TestStatus::Available, Some(7), None)
        .await
        .expect("write a real verdict");
    db.clear_stale_error(server_id)
        .await
        .expect("clear does nothing here");
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    let row = rows.iter().find(|row| row.id == server_id).expect("server");
    assert_eq!(row.test_status, TestStatus::Available);
    assert_eq!(row.latency_ms, Some(7));
    assert!(rev > 0);

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// A group's last-tester aggregate is written by the same transaction as the measurement, and a
/// `Running` status — the only non-measurement the sweep writes — does not move it.
#[tokio::test]
async fn a_group_records_the_last_tester_and_its_kind() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-group-test-kind-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db.list_groups().await.expect("groups").remove(0);
    assert_eq!(group.last_test_at_ms, None);
    assert_eq!(group.last_test_kind, None);

    let server = test_stored_server(group.id, 1084);
    let server_id = server.summary.id;
    db.apply_import(group.id, group.revision, vec![server])
        .await
        .expect("seed server");

    db.patch_latency(server_id, TestStatus::Running, None, None)
        .await
        .expect("start a latency probe");
    let after_running = db.list_groups().await.expect("groups").remove(0);
    assert_eq!(
        after_running.last_test_at_ms, None,
        "starting a sweep is not a measurement"
    );

    db.patch_latency(server_id, TestStatus::Available, Some(12), None)
        .await
        .expect("finish a latency probe");
    let after_latency = db.list_groups().await.expect("groups").remove(0);
    assert!(after_latency.last_test_at_ms.is_some());
    assert_eq!(
        after_latency.last_test_kind,
        Some(GroupTestKind::Latency),
        "the row says which tester ran, not merely that one did"
    );

    db.patch_speed(
        server_id,
        SpeedSample {
            status: TestStatus::Available,
            latency_ms: Some(11),
            down_mbps: Some(42.0),
            up_mbps: Some(5.0),
            geo_country_code: None,
            geo_city: None,
            measured_via_chain: None,
        },
    )
    .await
    .expect("finish a speed probe");
    let after_speed = db.list_groups().await.expect("groups").remove(0);
    assert!(
        after_speed.last_test_at_ms >= after_latency.last_test_at_ms,
        "the newer test is the one the row names"
    );
    assert_eq!(after_speed.last_test_kind, Some(GroupTestKind::Speed));

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// A sweep that ends without a verdict takes its transient `running` back (`ADR-0263`).
///
/// `running` is a statement about **this process**, not a measurement, so it must not outlive the
/// sweep that wrote it. The test also pins the two halves that make the repair safe: only rows still
/// `running` change (a final verdict written by another sweep is not overwritten), and the returned
/// revisions are the ones the interface must publish so the table leaves `testing…` immediately.
#[tokio::test]
async fn clearing_a_running_status_leaves_every_other_verdict_alone() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-running-reset-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db.list_groups().await.expect("groups").remove(0);
    let interrupted = test_stored_server(group.id, 1084);
    let interrupted_id = interrupted.summary.id;
    let measured = test_stored_server(group.id, 1085);
    let measured_id = measured.summary.id;
    db.apply_import(group.id, group.revision, vec![interrupted, measured])
        .await
        .expect("seed servers");

    db.patch_latency(interrupted_id, TestStatus::Running, None, None)
        .await
        .expect("an interrupted probe leaves its row running");
    db.patch_latency(measured_id, TestStatus::Available, Some(21), None)
        .await
        .expect("a finished probe writes its verdict");

    let changed = db
        .clear_running_tests(vec![interrupted_id, measured_id])
        .await
        .expect("clear the interrupted rows");
    assert_eq!(
        changed.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![interrupted_id],
        "a final verdict is not a transient status and must not be cleared"
    );

    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    let row = |id: ServerId| {
        rows.iter()
            .find(|row| row.id == id)
            .expect("the row exists")
            .test_status
    };
    assert_eq!(row(interrupted_id), TestStatus::Unknown);
    assert_eq!(
        row(measured_id),
        TestStatus::Available,
        "the measured row keeps its verdict"
    );

    // The startup repair is the same rule over every row: a `running` from a previous process has no
    // operation behind it on this boot.
    db.patch_latency(measured_id, TestStatus::Running, None, None)
        .await
        .expect("another interrupted probe");
    assert_eq!(db.reset_running_tests().await.expect("reset at startup"), 1);
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    assert!(
        rows.iter()
            .all(|row| row.test_status != TestStatus::Running),
        "no row survives a restart claiming a measurement"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// The `measured_via_chain` mark is tri-state at the write, and the third state is the point
/// (`CD-14`, `ADR-0133`).
///
/// The tester's verdict is `Some(bool)`; every other write on this path — the `Running` status,
/// a cancelled probe restoring the previous verdict, the compatibility pre-check that never ran a
/// probe — passes `None`. If `None` wrote `false` instead of leaving the column alone, a status
/// flip would silently erase the mark a real measurement left, which is the one thing the column
/// exists to prevent. So the test walks the whole cycle: unset, set, preserved across a
/// non-measurement write, cleared by a genuine direct measurement, and set again by speed.
#[tokio::test]
async fn a_non_measurement_write_preserves_the_chain_mark() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-chain-mark-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db.list_groups().await.expect("groups").remove(0);
    let server = test_stored_server(group.id, 1084);
    let server_id = server.summary.id;
    db.apply_import(group.id, group.revision, vec![server])
        .await
        .expect("seed server");

    let marked = |rows: &[ServerSummary], id: ServerId| {
        rows.iter()
            .find(|row| row.id == id)
            .expect("the row exists")
            .measured_via_chain
    };
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    assert!(!marked(&rows, server_id), "a fresh row has never chained");

    // A real measurement through a chain sets it.
    db.patch_latency(server_id, TestStatus::Available, Some(12), Some(true))
        .await
        .expect("a chained latency verdict");
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    assert!(
        marked(&rows, server_id),
        "a chained measurement marks the row"
    );

    // `Running` is not a measurement: it must not clear the mark.
    db.patch_latency(server_id, TestStatus::Running, None, None)
        .await
        .expect("the running status");
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    assert!(
        marked(&rows, server_id),
        "a `Running` write is not a measurement and must preserve the mark"
    );

    // A direct measurement is: it clears the mark, because the row now describes a direct run.
    db.patch_latency(server_id, TestStatus::Available, Some(9), Some(false))
        .await
        .expect("a direct latency verdict");
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    assert!(!marked(&rows, server_id), "a direct measurement clears it");

    // The speed path carries the same tri-state, through its own SQL.
    db.patch_speed(
        server_id,
        SpeedSample {
            status: TestStatus::Available,
            latency_ms: Some(8),
            down_mbps: Some(50.0),
            up_mbps: Some(5.0),
            geo_country_code: None,
            geo_city: None,
            measured_via_chain: Some(true),
        },
    )
    .await
    .expect("a chained speed verdict");
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    assert!(marked(&rows, server_id), "speed sets it too");
    db.patch_speed(
        server_id,
        SpeedSample {
            status: TestStatus::Available,
            latency_ms: Some(8),
            down_mbps: Some(50.0),
            up_mbps: Some(5.0),
            geo_country_code: None,
            geo_city: None,
            measured_via_chain: None,
        },
    )
    .await
    .expect("a speed write that is not a measurement");
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    assert!(
        marked(&rows, server_id),
        "a speed write with `None` preserves the mark as well"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// `0028` (`ADR-0215`): a service degree survives a round trip through the summary query, and a
/// row that was never measured stays `None` rather than becoming `0/0`.
///
/// The second half is the one worth a test: a zeroed degree and "never measured" are the same
/// four default columns, and only `test_total = 0` separates them. If this ever wrote a degree for
/// an unmeasured row, the table would show `0/9` beside every new WARP node — a claim that nine
/// endpoints were exercised and none answered.
#[tokio::test]
async fn a_service_degree_round_trips_and_never_measured_stays_none() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-test-degree-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db.list_groups().await.expect("groups").remove(0);
    let server = test_stored_server(group.id, 1085);
    let server_id = server.summary.id;
    db.apply_import(group.id, group.revision, vec![server])
        .await
        .expect("seed server");

    let degree_of = |rows: &[ServerSummary]| {
        rows.iter()
            .find(|row| row.id == server_id)
            .expect("the row exists")
            .test_degree
            .clone()
    };
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    assert_eq!(degree_of(&rows), None, "a fresh row has no observation");

    let degree = ZapretTestDegree {
        answered: 4,
        total: 9,
        clear_groups: vec!["Discord".to_owned()],
        partial_groups: vec!["YouTube".to_owned()],
    };
    db.patch_test_degree(server_id, degree.clone())
        .await
        .expect("record the suite");
    let (_, rows) = db.list_summaries(group.id).await.expect("summaries");
    assert_eq!(degree_of(&rows), Some(degree));

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn summary_query_does_not_select_spec_json() {
    let path = std::env::temp_dir().join(format!("nekotui-store-{}.sqlite3", uuid::Uuid::now_v7()));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db.list_groups().await.expect("groups").remove(0);
    let plan = db.explain_summary_query(group.id).await.expect("plan");
    assert!(!plan.is_empty());
    drop(db);
    let _ = std::fs::remove_file(path);
}

// -----------------------------------------------------------------------------------------
// Z0 — zapret strategy catalog (domain + storage only, no runtime/import/UI)
// -----------------------------------------------------------------------------------------

/// A probe degree for a test that does not care which endpoints answered.
///
/// Every recording call has to pass one, so a helper keeps the tests about the *thing under
/// test* rather than about §9.4's target set. It has no partial group, which is what the tests
/// that call it are asserting about; `test_degree_partial` is the other half.
fn test_degree(answered: u32, total: u32, clear: &[&str]) -> ZapretTestDegree {
    test_degree_partial(answered, total, clear, &[])
}

/// A probe degree that also names the groups which came back only half-way.
fn test_degree_partial(
    answered: u32,
    total: u32,
    clear: &[&str],
    partial: &[&str],
) -> ZapretTestDegree {
    ZapretTestDegree {
        answered,
        total,
        clear_groups: clear.iter().map(|group| (*group).to_owned()).collect(),
        partial_groups: partial.iter().map(|group| (*group).to_owned()).collect(),
    }
}

fn test_zapret_spec(name: &str) -> ZapretStrategySpec {
    ZapretStrategySpec {
        id: ZapretStrategyId::new(),
        name: name.into(),
        description: Some("Z0 acceptance fixture".into()),
        window: neko_domain::WindowSpec {
            tcp: vec![neko_domain::PortSpec::new("443").expect("port")],
            udp: vec![neko_domain::PortSpec::new("443-65535").expect("port")],
            inbound: false,
        },
        profiles: vec![neko_domain::ZapretProfile {
            name: "udp-discord".into(),
            filter: neko_domain::FilterSet {
                proto: neko_domain::Proto::Udp,
                ports: vec![neko_domain::PortSpec::new("443-65535").expect("port")],
                l3: None,
                l7: vec!["discord".into()],
                hostlist: Vec::new(),
                hostlist_exclude: Vec::new(),
                hostlist_domains: Vec::new(),
                hostlist_exclude_domains: Vec::new(),
                ipset: Vec::new(),
                ipset_exclude: Vec::new(),
            },
            // `Fake` injects packets, so the whole spec is `RawRequired`.
            ops: vec![neko_domain::Technique::Fake {
                repeats: Some(2),
                fooling: vec![neko_domain::Fooling::BadSeq],
                any_protocol: false,
                tls_mod: None,
                badseq_increment: None,
                fake: neko_domain::FakePayloads {
                    quic: vec![neko_domain::FakePayload::Asset {
                        asset: AssetRef {
                            sha256: [0xAB; 32],
                            name: "quic_initial.bin".into(),
                            size: 1200,
                        },
                    }],
                    ..neko_domain::FakePayloads::default()
                },
            }],
            cutoff: Some("d1".into()),
        }],
        hostlists: Vec::new(),
        payloads: Vec::new(),
        provenance: StrategyProvenance::BatConvert {
            source_file: "general (ALT11).bat".into(),
            upstream_tag: "1.10.3".into(),
        },
        engine: neko_domain::EngineFamily::Nfqws1,
        nfqws2: None,
        engine_compat: Vec::new(),
        ir_schema_version: neko_domain::IR_SCHEMA_VERSION,
    }
}

/// A zapret2 strategy stored in the same group reads back with its engine family, without the
/// list path ever materialising `ir_json` (handbook §8.1 rule 2).
#[tokio::test]
async fn a_zapret2_strategy_projects_its_engine_family() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret2-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("Zapret Strategies".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");

    let spec = neko_domain::ZapretStrategySpec {
        id: ZapretStrategyId::new(),
        name: "general ALT".into(),
        description: None,
        window: neko_domain::WindowSpec {
            tcp: vec![neko_domain::PortSpec::new("443").expect("port")],
            udp: Vec::new(),
            inbound: false,
        },
        profiles: Vec::new(),
        hostlists: Vec::new(),
        payloads: Vec::new(),
        provenance: neko_domain::StrategyProvenance::Pack {
            pack_id: "2026.10.1".into(),
            slug: "flowseal-z2-alt".into(),
            source: "zapretgui@abc123".into(),
            license: "MIT".into(),
            superseded: false,
        },
        engine_compat: Vec::new(),
        engine: neko_domain::EngineFamily::Nfqws2,
        nfqws2: Some(neko_domain::Nfqws2Program {
            lua: Vec::new(),
            globals: Vec::new(),
            blobs: Vec::new(),
            profiles: vec![neko_domain::Nfqws2Profile {
                name: "tcp443".into(),
                filter: neko_domain::FilterSet {
                    proto: neko_domain::Proto::Tcp,
                    ports: vec![neko_domain::PortSpec::new("443").expect("port")],
                    l3: None,
                    l7: Vec::new(),
                    hostlist: Vec::new(),
                    hostlist_exclude: Vec::new(),
                    hostlist_domains: Vec::new(),
                    hostlist_exclude_domains: Vec::new(),
                    ipset: Vec::new(),
                    ipset_exclude: Vec::new(),
                },
                steps: vec![neko_domain::Nfqws2Step::Desync {
                    call: neko_domain::Nfqws2Call {
                        func: "multisplit".into(),
                        args: Vec::new(),
                    },
                }],
            }],
        }),
        ir_schema_version: neko_domain::IR_SCHEMA_VERSION,
    };
    let id = spec.id;
    db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
        .await
        .expect("insert z2 strategy");

    let summaries = db
        .zapret_list_summaries(group.id)
        .await
        .expect("list summaries");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].engine, neko_domain::EngineFamily::Nfqws2);
    assert_eq!(summaries[0].platforms, neko_domain::PlatformMask::LINUX);
    assert_eq!(
        db.zapret_get_spec(id).await.expect("get spec"),
        spec,
        "the full IR round-trips byte-for-byte"
    );

    // Re-inserting the same strategy keeps the row and its engine family.
    let replaced = db
        .zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
        .await
        .expect("replace z2 strategy");
    assert!(replaced.replaced);
    assert_eq!(
        db.zapret_list_summaries(group.id).await.expect("rows")[0].engine,
        neko_domain::EngineFamily::Nfqws2
    );
    drop(db);
    let _ = std::fs::remove_file(path);
}

/// ADR-0086: a display name is identity **within one engine**, and a row stored under the name
/// it had before ADR-0086 is renamed in place when the import comes back with the new one.
///
/// Both halves exist because `zapret-ctr-setup` runs the z1 import and the pack install into
/// the same group on every setup: without engine scoping the z1 import would rewrite the pack's
/// row (same display name, and the pack's row sorts first), and without the legacy alias every
/// setup would double the catalog.
#[tokio::test]
async fn a_name_is_identity_within_an_engine_and_a_legacy_slug_renames_in_place() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-name-engine-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("zapret".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");

    // The pack's row sorts first, so a name match that ignores the engine would find it first.
    let pack_twin = neko_domain::ZapretStrategySpec {
        name: "general ALT11 [flowseal]".into(),
        engine: neko_domain::EngineFamily::Nfqws2,
        provenance: StrategyProvenance::Pack {
            pack_id: "2026.10.6".into(),
            slug: "flowseal-z2-general-alt11".into(),
            source: "flowseal-z2@local".into(),
            license: "MIT".into(),
            superseded: false,
        },
        nfqws2: Some(neko_domain::Nfqws2Program {
            lua: Vec::new(),
            globals: Vec::new(),
            blobs: Vec::new(),
            profiles: vec![neko_domain::Nfqws2Profile {
                name: "tcp443".into(),
                filter: neko_domain::FilterSet {
                    proto: neko_domain::Proto::Tcp,
                    ports: vec![neko_domain::PortSpec::new("443").expect("port")],
                    l3: None,
                    l7: Vec::new(),
                    hostlist: Vec::new(),
                    hostlist_exclude: Vec::new(),
                    hostlist_domains: Vec::new(),
                    hostlist_exclude_domains: Vec::new(),
                    ipset: Vec::new(),
                    ipset_exclude: Vec::new(),
                },
                steps: vec![neko_domain::Nfqws2Step::Desync {
                    call: neko_domain::Nfqws2Call {
                        func: "multidisorder".into(),
                        args: Vec::new(),
                    },
                }],
            }],
        }),
        ..test_zapret_spec("general ALT11 [flowseal]")
    };
    let pack_id = pack_twin.id;
    let pack_row = db
        .zapret_insert(
            group.id,
            pack_twin.clone(),
            pack_twin.provenance.clone(),
            vec![],
        )
        .await
        .expect("insert the pack row");
    assert_eq!(pack_row.id, pack_id);

    // The z1 row as a pre-ADR-0086 catalog holds it: named by the slug of its source file.
    let legacy = test_zapret_spec("general-alt11");
    let legacy_id = legacy.id;
    let first = db
        .zapret_insert(group.id, legacy.clone(), legacy.provenance.clone(), vec![])
        .await
        .expect("insert the legacy row");
    assert_eq!(first.id, legacy_id);
    assert!(!first.replaced);

    // The renamed re-import finds the legacy row by its former name and keeps its id.
    let renamed = neko_domain::ZapretStrategySpec {
        name: "general ALT11 [flowseal]".into(),
        ..legacy.clone()
    };
    let second = db
        .zapret_insert(
            group.id,
            renamed.clone(),
            renamed.provenance.clone(),
            vec!["general-alt11".to_owned()],
        )
        .await
        .expect("rename the legacy row");
    assert!(second.replaced);
    assert_eq!(second.id, legacy_id, "renamed in place, not doubled");

    // And from now on the new name alone finds the z1 row, never the pack's twin: without the
    // engine scope this call would rewrite `pack_id`, which sorts first.
    let third = db
        .zapret_insert(
            group.id,
            renamed.clone(),
            renamed.provenance.clone(),
            vec![],
        )
        .await
        .expect("re-import under the new name");
    assert!(third.replaced);
    assert_eq!(third.id, legacy_id, "the engine scope picks the z1 row");
    assert_eq!(
        db.zapret_get_spec(pack_id).await.expect("pack row"),
        pack_twin,
        "the pack's row is untouched"
    );

    let summaries = db
        .zapret_list_summaries(group.id)
        .await
        .expect("list summaries");
    assert_eq!(summaries.len(), 2, "two engines, one group, no duplicates");
    assert!(summaries.iter().all(|row| row.name == renamed.name));
    drop(db);
    let _ = std::fs::remove_file(path);
}

/// The Z0 exit criterion, verbatim: create a `GroupKind::Zapret` group, insert a
/// `ZapretStrategySpec`, read the `ZapretStrategySummary` list, delete — all through
/// `neko-store`, with no runtime, importer or UI in the loop.
#[tokio::test]
async fn zapret_catalog_round_trips_through_the_store() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");

    let group = db
        .create_group("Zapret Strategies".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");
    assert_eq!(group.kind, GroupKind::Zapret);
    assert_eq!(group.zapret_strategy_count, 0);
    let revision_after_create = group.revision;

    let spec = test_zapret_spec("general (ALT11)");
    let spec_id = spec.id;
    let inserted = db
        .zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
        .await
        .expect("insert strategy");
    assert_eq!(inserted.id, spec_id);
    assert!(
        !inserted.replaced,
        "a name the group did not hold is an insert, not a replacement"
    );

    let summaries = db
        .zapret_list_summaries(group.id)
        .await
        .expect("list summaries");
    assert_eq!(summaries.len(), 1);
    let summary = &summaries[0];
    assert_eq!(summary.id, spec_id);
    assert_eq!(summary.group_id, group.id);
    assert_eq!(summary.name, "general (ALT11)");
    assert_eq!(summary.tier, neko_domain::CapabilityTier::RawRequired);
    assert_eq!(
        summary.platforms,
        neko_domain::PlatformMask::WINDOWS
            .union(neko_domain::PlatformMask::LINUX)
            .union(neko_domain::PlatformMask::MACOS_DIVERT)
    );
    assert!(!summary.active);
    assert_eq!(summary.engine, neko_domain::EngineFamily::Nfqws1);
    // No probe has run yet, so there is no observation to report.
    assert_eq!(summary.last_test, None);
    assert_eq!(summary.update_rev, 1);

    // The full IR only ever comes back through the explicit get, byte-for-byte.
    let fetched = db.zapret_get_spec(spec_id).await.expect("get spec");
    assert_eq!(fetched, spec);

    let groups = db.list_groups().await.expect("groups");
    let stored = groups
        .iter()
        .find(|candidate| candidate.id == group.id)
        .expect("zapret group");
    assert_eq!(stored.zapret_strategy_count, 1);
    assert!(stored.revision > revision_after_create);
    // The default group must not have picked up the zapret count.
    assert_eq!(
        groups
            .iter()
            .find(|candidate| candidate.kind == GroupKind::Zapret)
            .map(|candidate| candidate.zapret_strategy_count),
        Some(1)
    );

    db.zapret_delete(spec_id).await.expect("delete strategy");
    assert!(
        db.zapret_list_summaries(group.id)
            .await
            .expect("summaries after delete")
            .is_empty()
    );
    assert_eq!(
        db.zapret_get_spec(spec_id)
            .await
            .expect_err("deleted strategy is gone")
            .code,
        ErrorCode::NotFound
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn zapret_summary_ordering_follows_insertion_order() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-order-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("Ordered".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");

    let mut ids = Vec::new();
    for name in ["first", "second", "third"] {
        let spec = test_zapret_spec(name);
        ids.push(spec.id);
        db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert");
    }
    let summaries = db
        .zapret_list_summaries(group.id)
        .await
        .expect("list summaries");
    let names: Vec<&str> = summaries.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["first", "second", "third"]);
    let listed: Vec<ZapretStrategyId> = summaries.iter().map(|row| row.id).collect();
    assert_eq!(listed, ids);

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn re_importing_a_name_replaces_its_row_instead_of_adding_one() {
    // The defect this pins: `nekotui zapret import <release>` run twice used to leave 44
    // strategies in a group of 22 names, and `enable general-alt9` then refused because the name
    // matched two rows. A name is how a strategy is selected, so a group holds one row per name.
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-upsert-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("Upsert".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");

    let first = test_zapret_spec("general");
    let inserted = db
        .zapret_insert(group.id, first.clone(), first.provenance.clone(), vec![])
        .await
        .expect("insert");
    assert!(!inserted.replaced);

    // A second import of the *same* bytes: same name, same IR, a different spec id because the
    // importer mints one per conversion.
    let again = test_zapret_spec("general");
    assert_ne!(again.id, first.id, "each conversion mints a fresh id");
    let replaced = db
        .zapret_insert(group.id, again.clone(), again.provenance.clone(), vec![])
        .await
        .expect("replace");
    assert!(replaced.replaced);
    assert_eq!(
        replaced.id, first.id,
        "the row keeps its id, so the active marker and the engine snapshot still resolve"
    );

    let summaries = db
        .zapret_list_summaries(group.id)
        .await
        .expect("list summaries");
    assert_eq!(summaries.len(), 1, "one name, one row");
    assert_eq!(summaries[0].name, "general");
    assert_eq!(summaries[0].id, first.id);
    // `update_rev` is how a UI learns the row changed; a replacement is a change.
    assert_eq!(summaries[0].update_rev, 2);
    // The stored IR is the one that was just imported — under the row's own id, so the spec a
    // caller reads back always names the row it came from.
    let mut expected = again.clone();
    expected.id = first.id;
    assert_eq!(db.zapret_get_spec(first.id).await.expect("spec"), expected);

    // A *different* name is still an insert — the rule is per name, not per group.
    let other = test_zapret_spec("general-alt");
    assert!(
        !db.zapret_insert(group.id, other.clone(), other.provenance.clone(), vec![])
            .await
            .expect("insert sibling")
            .replaced
    );
    assert_eq!(
        db.zapret_list_summaries(group.id)
            .await
            .expect("summaries")
            .len(),
        2
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn replacing_a_strategy_drops_a_probe_result_only_when_the_strategy_changed() {
    // A probe outcome describes the strategy that was probed. Re-importing the same release must
    // not discard the tests that were just run; re-importing a *different* strategy under the
    // same name must, because the old result is now about something else.
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-replace-test-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("Replace".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");

    let spec = test_zapret_spec("general");
    db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
        .await
        .expect("insert");
    db.zapret_record_test(
        spec.id,
        TestOutcome::Reachable,
        test_degree(9, 9, &["Discord", "YouTube"]),
        None,
    )
    .await
    .expect("record");
    let summary = |rows: Vec<ZapretStrategySummary>| rows.into_iter().next().expect("a row");
    let recorded = summary(db.zapret_list_summaries(group.id).await.expect("summaries"));
    assert_eq!(recorded.last_test, Some(TestOutcome::Reachable));

    // Identical bytes under the same name: the observation still describes the strategy.
    let identical = test_zapret_spec("general");
    db.zapret_insert(
        group.id,
        identical.clone(),
        identical.provenance.clone(),
        vec![],
    )
    .await
    .expect("re-import");
    assert_eq!(
        summary(db.zapret_list_summaries(group.id).await.expect("rows")).last_test,
        Some(TestOutcome::Reachable),
        "an unchanged strategy keeps its probe result"
    );

    // A different strategy under the same name: the observation is about the old one.
    let mut changed = test_zapret_spec("general");
    changed.description = Some("a different strategy entirely".to_owned());
    db.zapret_insert(
        group.id,
        changed.clone(),
        changed.provenance.clone(),
        vec![],
    )
    .await
    .expect("replace with different bytes");
    assert_eq!(
        summary(db.zapret_list_summaries(group.id).await.expect("rows")).last_test,
        None,
        "a replaced strategy has not been probed"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn zapret_exactly_one_strategy_is_active_at_a_time() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-active-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("Active".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");

    let first = test_zapret_spec("first");
    let second = test_zapret_spec("second");
    db.zapret_insert(group.id, first.clone(), first.provenance.clone(), vec![])
        .await
        .expect("insert first");
    db.zapret_insert(group.id, second.clone(), second.provenance.clone(), vec![])
        .await
        .expect("insert second");

    db.zapret_set_active(Some(first.id))
        .await
        .expect("activate first");
    let active_ids = |rows: &[ZapretStrategySummary]| -> Vec<ZapretStrategyId> {
        rows.iter()
            .filter(|row| row.active)
            .map(|row| row.id)
            .collect()
    };
    let rows = db
        .zapret_list_summaries(group.id)
        .await
        .expect("list summaries");
    assert_eq!(active_ids(&rows), vec![first.id]);

    // Activating the second must implicitly deactivate the first, never trip the partial
    // unique index.
    db.zapret_set_active(Some(second.id))
        .await
        .expect("activate second");
    let rows = db
        .zapret_list_summaries(group.id)
        .await
        .expect("list summaries");
    assert_eq!(active_ids(&rows), vec![second.id]);

    // `None` clears the machine-wide slot.
    db.zapret_set_active(None).await.expect("clear active");
    let rows = db
        .zapret_list_summaries(group.id)
        .await
        .expect("list summaries");
    assert!(active_ids(&rows).is_empty());

    // Activating a strategy that does not exist is a `NotFound`, not a silent no-op.
    assert_eq!(
        db.zapret_set_active(Some(ZapretStrategyId::new()))
            .await
            .expect_err("unknown id")
            .code,
        ErrorCode::NotFound
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn zapret_delete_deactivates_the_active_strategy() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-delete-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("Delete".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");
    let spec = test_zapret_spec("only");
    let id = spec.id;
    db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
        .await
        .expect("insert");
    db.zapret_set_active(Some(id)).await.expect("activate");
    db.zapret_save_engine_state(ZapretEngineSnapshot {
        active_strategy_id: Some(id),
        engine: Some(neko_domain::RawEngineKind::Winws),
        generation: 4,
        pid: Some(4242),
        status: neko_domain::ZapretEngineStatus::Running,
        last_error: None,
        updated_at_ms: 1_700_000_000_000,
        last_strategy_id: Some(id),
    })
    .await
    .expect("save engine state");

    db.zapret_delete(id).await.expect("delete active strategy");

    // Deleting the active strategy implies a disable first (handbook §9.7): the engine slot
    // must not keep pointing at a row that no longer exists.
    let snapshot = db.zapret_engine_state().await.expect("engine state");
    assert_eq!(snapshot.active_strategy_id, None);
    assert_eq!(snapshot.engine, None);
    assert_eq!(snapshot.pid, None);
    assert_eq!(snapshot.status, neko_domain::ZapretEngineStatus::Idle);

    assert_eq!(
        db.zapret_delete(id).await.expect_err("second delete").code,
        ErrorCode::NotFound
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn deleting_a_zapret_group_is_refused_while_it_holds_strategies() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-group-delete-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("zapret".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");
    let spec = test_zapret_spec("kept");
    let id = spec.id;
    db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
        .await
        .expect("insert");
    // Inserting a strategy bumps the group's revision, so the summary `create_group` returned is
    // already stale — re-read it, because the delete is revision-checked before it looks at the
    // contents and a stale revision would answer `StaleRevision` instead of the refusal under test.
    let revision = current_group_revision(&db, group.id).await;

    // `zapret_strategies.group_id` is `ON DELETE CASCADE` and the virtual `Zapret` view in the
    // interface is a view over exactly these rows, so a group that still holds strategies must not
    // be deletable: deleting it looked like "remove a group that read as empty" and emptied the
    // whole view. The refusal is the same rule `update_group` already applies to a kind change.
    let error = db
        .delete_group(group.id, revision)
        .await
        .expect_err("a zapret group with strategies must not be deletable");
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(
        error.message.contains("1 zapret strategies"),
        "the refusal says how much would be destroyed: {}",
        error.message
    );
    assert_eq!(
        db.zapret_list_summaries(group.id)
            .await
            .expect("catalog")
            .len(),
        1,
        "nothing was cascaded"
    );
    assert!(db.zapret_get_spec(id).await.is_ok());

    // An *empty* zapret group is a group with nothing to lose, and it still deletes: the guard is
    // about the contents, not about the kind.
    db.zapret_delete(id).await.expect("empty the group");
    let revision = current_group_revision(&db, group.id).await;
    db.delete_group(group.id, revision)
        .await
        .expect("an empty zapret group deletes cleanly");

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// The group's revision as the store currently holds it.
///
/// Every write to a group's contents bumps its revision, so a test that writes and then deletes has
/// to re-read the number between the two — the delete is revision-checked first.
async fn current_group_revision(db: &DbHandle, id: GroupId) -> u64 {
    db.list_groups()
        .await
        .expect("groups")
        .into_iter()
        .find(|candidate| candidate.id == id)
        .expect("the group is listed")
        .revision
}

#[tokio::test]
async fn zapret_record_test_bumps_only_the_update_revision() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-test-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("Probe".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");
    let spec = test_zapret_spec("probe");
    let id = spec.id;
    db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
        .await
        .expect("insert");
    let revision_before = db
        .list_groups()
        .await
        .expect("groups")
        .into_iter()
        .find(|candidate| candidate.id == group.id)
        .expect("group")
        .revision;

    let next = db
        .zapret_record_test(
            id,
            TestOutcome::Reachable,
            test_degree(4, 9, &["Discord"]),
            None,
        )
        .await
        .expect("record test");
    assert_eq!(next, 2);

    let summary = db
        .zapret_list_summaries(group.id)
        .await
        .expect("summaries")
        .into_iter()
        .find(|row| row.id == id)
        .expect("summary");
    assert_eq!(summary.last_test, Some(TestOutcome::Reachable));
    assert_eq!(summary.update_rev, 2);
    // The degree is part of the same observation, so it lands in the same write: the verdict
    // alone cannot distinguish 4-of-9 from nothing-at-all (both are `unreachable`), and the
    // sweep that reads these rows back ranks strategies by exactly this pair.
    assert_eq!(
        summary.last_test_degree,
        Some(test_degree(4, 9, &["Discord"]))
    );
    assert!(summary.last_test_at_ms.is_some());

    // A probe observation is not a structural edit, so the group revision must not move.
    let revision_after = db
        .list_groups()
        .await
        .expect("groups")
        .into_iter()
        .find(|candidate| candidate.id == group.id)
        .expect("group")
        .revision;
    assert_eq!(revision_after, revision_before);

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// The reason behind a verdict with no numbers is **kept**, and a later run that explains itself
/// with numbers clears it.
///
/// Both halves are the point. `unusable` and `harmful` are the two verdicts `degree()` suppresses
/// (`ADR-0092`), so the row shows one word and nothing else; before `test_reason` the *why* lived
/// only in a `tracing::warn!` and in the text of one CLI invocation, and the daemon's log rotates
/// at 10 MB — a run from two days ago was already outside `nekotuid.log.4`
/// (`zapret-strategy-audit-2026-11-11` §4.3). A column that only ever accumulated would be the
/// other half of the defect: a strategy that was `unusable` yesterday and answers nine of nine
/// today must not still read `could not mod tls` beside today's green row, which is why the write
/// path stores `''` for a run with nothing to explain rather than skipping the column.
///
/// The column is read here through a second connection rather than through a summary, and that is
/// deliberate: it is **not** on `ZapretStrategySummary`, so no UI can show it — the row stays one
/// word. Its reader today is `sqlite3`.
#[tokio::test]
async fn the_reason_a_verdict_carries_is_recorded_and_a_later_success_clears_it() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-reason-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("Probe".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");
    let spec = test_zapret_spec("reason");
    let id = spec.id;
    db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
        .await
        .expect("insert");

    let stored_reason = || -> String {
        let conn = Connection::open(&path).expect("open a reader");
        conn.query_row(
            "SELECT test_reason FROM zapret_strategies WHERE id=?1",
            [id.to_string()],
            |row| row.get(0),
        )
        .expect("the column exists and holds a string")
    };

    db.zapret_record_test(
        id,
        TestOutcome::Unusable,
        test_degree(0, 0, &[]),
        Some("could not mod tls".to_owned()),
    )
    .await
    .expect("record the refusal");
    assert_eq!(
        stored_reason(),
        "could not mod tls",
        "the engine's own words must survive the log rotation"
    );

    db.zapret_record_test(
        id,
        TestOutcome::Reachable,
        test_degree(9, 9, &["Discord"]),
        None,
    )
    .await
    .expect("record the successful run");
    assert_eq!(
        stored_reason(),
        "",
        "a run with nothing to explain must not leave yesterday's reason beside today's row"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}
/// An `error` observation keeps its verdict and stores no degree, and an all-cut one keeps both.
///
/// `ADR-0092`: a run that reached no endpoint measured nothing about the strategy, so
/// `ZapretTestReport::degree()` returns an empty degree for it. The empty degree is not a second
/// state to persist — `row_zapret_summary` already reads `test_total == 0` as "no observation" —
/// so the row keeps its verdict and loses its numbers. That is the whole chain behind the TUI
/// printing `error` where it used to print `0/9`, and it is asserted here because the link is a
/// column convention rather than a type: nothing in the compiler would notice if `total` stopped
/// being the discriminator.
#[tokio::test]
async fn an_error_observation_keeps_its_verdict_and_drops_its_degree() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-error-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("Probe".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");
    let spec = test_zapret_spec("no-verdict");
    let id = spec.id;
    db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
        .await
        .expect("insert");

    db.zapret_record_test(id, TestOutcome::Error, test_degree(0, 0, &[]), None)
        .await
        .expect("record test");

    let row = db
        .zapret_list_summaries(group.id)
        .await
        .expect("summaries")
        .into_iter()
        .find(|row| row.id == id)
        .expect("summary");
    assert_eq!(
        row.last_test,
        Some(TestOutcome::Error),
        "the verdict is an observation and must be kept"
    );
    assert_eq!(
        row.last_test_degree, None,
        "an error has no numbers, and `test_total == 0` is how the row says so"
    );
    assert!(
        row.last_test_at_ms.is_some(),
        "and it still counts as having been observed"
    );

    // The same zero answered with nine cut is a *measurement* — nine endpoints exercised, none
    // answering — so it keeps its count. The rule is about the empty degree, not about the
    // verdict being an unhappy one.
    db.zapret_record_test(id, TestOutcome::Unreachable, test_degree(0, 9, &[]), None)
        .await
        .expect("record test");
    let row = db
        .zapret_list_summaries(group.id)
        .await
        .expect("summaries")
        .into_iter()
        .find(|row| row.id == id)
        .expect("summary");
    assert_eq!(
        row.last_test_degree.as_ref().map(ZapretTestDegree::ratio),
        Some("0/9".to_owned()),
        "an all-cut run is a measurement and keeps its count"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// Both of a degree's group lists survive the round trip, and they stay separate.
///
/// This is the end-to-end proof for the second column, and it is a separate test from the one
/// above because it is a different failure: that one pins what a *verdict* does to the degree,
/// this one pins that the two lists are two columns. A build that wrote the partial list into
/// `test_clear_groups` — the shape a single-list implementation would take — would pass every
/// in-memory test and turn every partly-answered service into a claim that it works.
#[tokio::test]
async fn a_partly_answered_service_survives_the_round_trip_in_its_own_column() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-partial-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("Probe".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");
    let spec = test_zapret_spec("partial-groups");
    let id = spec.id;
    db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
        .await
        .expect("insert");

    db.zapret_record_test(
        id,
        TestOutcome::Unreachable,
        test_degree_partial(8, 9, &["Discord", "Google"], &["YouTube"]),
        None,
    )
    .await
    .expect("record test");

    let row = db
        .zapret_list_summaries(group.id)
        .await
        .expect("summaries")
        .into_iter()
        .find(|row| row.id == id)
        .expect("summary");
    let degree = row.last_test_degree.expect("the degree was recorded");
    assert_eq!(degree.ratio(), "8/9");
    assert_eq!(
        degree.clear_groups,
        vec!["Discord".to_owned(), "Google".to_owned()],
        "the whole services keep their own column, in the order they were recorded"
    );
    assert_eq!(
        degree.partial_groups,
        vec!["YouTube".to_owned()],
        "and the partly-answered service is in neither the other column nor lost"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn zapret_insert_refuses_groups_that_are_not_zapret() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-kind-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let manual = db.list_groups().await.expect("groups").remove(0);
    assert_eq!(manual.kind, GroupKind::Manual);

    let spec = test_zapret_spec("misfiled");
    assert_eq!(
        db.zapret_insert(manual.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect_err("manual group must reject strategies")
            .code,
        ErrorCode::InvalidArgument
    );

    // And the reverse: servers cannot be imported into a zapret group.
    let zapret = db
        .create_group("Zapret".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");
    assert_eq!(
        db.apply_import(
            zapret.id,
            zapret.revision,
            vec![test_stored_server(zapret.id, 1080)],
        )
        .await
        .expect_err("zapret group must reject servers")
        .code,
        ErrorCode::InvalidArgument
    );

    // A zapret group cannot carry subscription settings.
    assert_eq!(
        db.create_group(
            "Bad Zapret".into(),
            GroupKind::Zapret,
            Some("https://example.com/sub.txt".into()),
        )
        .await
        .expect_err("zapret group must reject a subscription url")
        .code,
        ErrorCode::InvalidArgument
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn zapret_assets_and_engine_state_round_trip() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-assets-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");

    let asset = AssetRef {
        sha256: [0x5A; 32],
        name: "hostlist.txt".into(),
        size: 4096,
    };
    assert!(!db.zapret_asset_known(&asset.sha256).await.expect("known"));
    db.zapret_asset_register(asset.clone(), AssetKind::Hostlist, AssetSource::CatalogPack)
        .await
        .expect("register");
    assert!(db.zapret_asset_known(&asset.sha256).await.expect("known"));
    // Re-registering the same digest is idempotent, not an error.
    db.zapret_asset_register(asset.clone(), AssetKind::Hostlist, AssetSource::CatalogPack)
        .await
        .expect("re-register");
    assert!(db.zapret_asset_known(&asset.sha256).await.expect("known"));

    // A freshly migrated database comes up with an idle engine slot, not a missing row. The
    // seeded row carries a real `updated_at_ms`, so only the logical fields are compared.
    let initial = db.zapret_engine_state().await.expect("engine state");
    assert_eq!(initial.active_strategy_id, None);
    assert_eq!(initial.engine, None);
    assert_eq!(initial.generation, 0);
    assert_eq!(initial.pid, None);
    assert_eq!(initial.status, neko_domain::ZapretEngineStatus::Idle);
    assert_eq!(initial.last_error, None);

    // `zapret_engine_state.active_strategy_id` is a real foreign key, so the slot can only
    // point at a strategy that exists.
    let group = db
        .create_group("Engine".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");
    let spec = test_zapret_spec("engine-target");
    let strategy_id = spec.id;
    db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
        .await
        .expect("insert strategy");

    let snapshot = ZapretEngineSnapshot {
        active_strategy_id: Some(strategy_id),
        engine: Some(neko_domain::RawEngineKind::Zapretd),
        generation: 7,
        pid: Some(999),
        status: neko_domain::ZapretEngineStatus::Running,
        last_error: None,
        updated_at_ms: 1_700_000_000_123,
        // `zapret_save_engine_state` deliberately ignores the remembered choice, so this field
        // is not part of what that call round-trips — see
        // `the_remembered_strategy_survives_a_stop_and_not_a_delete` for the write that owns it.
        last_strategy_id: None,
    };
    db.zapret_save_engine_state(snapshot.clone())
        .await
        .expect("save engine state");
    assert_eq!(
        db.zapret_engine_state().await.expect("engine state"),
        snapshot
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// The remembered choice outlives a stop, and does not outlive the strategy.
///
/// This is the whole point of `zapret_engine_state.last_strategy_id` (migration `0007`), and
/// both halves of it are silent failures if they break: a `disable` that cleared the column
/// would send the next `z` back to the first row in the catalog, and a delete that left it set
/// would point the control at a strategy that no longer exists.
#[tokio::test]
async fn the_remembered_strategy_survives_a_stop_and_not_a_delete() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-zapret-remember-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db
        .create_group("Remember".into(), GroupKind::Zapret, None)
        .await
        .expect("create zapret group");
    let first = test_zapret_spec("first");
    let second = test_zapret_spec("second");
    for spec in [&first, &second] {
        db.zapret_insert(group.id, spec.clone(), spec.provenance.clone(), vec![])
            .await
            .expect("insert");
    }
    assert_eq!(
        db.zapret_engine_state()
            .await
            .expect("engine state")
            .last_strategy_id,
        None,
        "a database that never chose anything remembers nothing"
    );

    // Choosing writes both halves: the active flag the catalog lists by, and the memory.
    db.zapret_set_active(Some(second.id))
        .await
        .expect("activate");
    db.zapret_save_engine_state(ZapretEngineSnapshot {
        active_strategy_id: Some(second.id),
        status: neko_domain::ZapretEngineStatus::Running,
        updated_at_ms: 1_700_000_000_000,
        ..ZapretEngineSnapshot::default()
    })
    .await
    .expect("save running state");
    let running = db.zapret_engine_state().await.expect("engine state");
    assert_eq!(running.active_strategy_id, Some(second.id));
    assert_eq!(running.last_strategy_id, Some(second.id));

    // A stop clears what is *running* and nothing else.
    db.zapret_set_active(None).await.expect("deactivate");
    db.zapret_save_engine_state(ZapretEngineSnapshot {
        active_strategy_id: None,
        status: neko_domain::ZapretEngineStatus::Idle,
        updated_at_ms: 1_700_000_000_001,
        ..ZapretEngineSnapshot::default()
    })
    .await
    .expect("save idle state");
    let stopped = db.zapret_engine_state().await.expect("engine state");
    assert_eq!(
        stopped.active_strategy_id, None,
        "nothing is steering after a stop"
    );
    assert_eq!(
        stopped.last_strategy_id,
        Some(second.id),
        "the choice survives the stop: the next `z` must re-activate it, not the first row"
    );
    // And the strategy the choice names is not the first one, so a fallback that ignored the
    // column would be observably different rather than accidentally right.
    assert_ne!(first.id, second.id);

    // Choosing a different one replaces the memory rather than accumulating.
    db.zapret_set_active(Some(first.id))
        .await
        .expect("activate the other");
    assert_eq!(
        db.zapret_engine_state()
            .await
            .expect("engine state")
            .last_strategy_id,
        Some(first.id)
    );

    // Deleting the strategy the memory names must not leave it dangling.
    db.zapret_delete(first.id).await.expect("delete");
    assert_eq!(
        db.zapret_engine_state()
            .await
            .expect("engine state")
            .last_strategy_id,
        None,
        "`ON DELETE SET NULL` keeps the memory from outliving the row it names"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

// ───────────────────────────────────────────────────────────────────────
// The WARP group's label and the one node writer (`ADR-0117`/`ADR-0118`)
// ───────────────────────────────────────────────────────────────────────

fn warp_db(tag: &str) -> (DbHandle, std::path::PathBuf) {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-warp-{tag}-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    (db, path)
}

/// A code observed by a live session replaces the one a tester measured (`ADR-0219`,
/// `ADR-0224`).
///
/// The two callers share one writer, so this is the store half of the guarantee the supervisor
/// relies on: `persist_live_colo` decides *whether* to write, and the write it makes must
/// overwrite a different, already-persisted code rather than being ignored as "not new". The
/// revision bump is what tells the interface the row changed.
#[tokio::test]
async fn a_live_colo_replaces_the_code_a_tester_measured() {
    let (db, path) = warp_db("colo-replace");
    let default_group = db.list_groups().await.expect("groups").remove(0);
    let import = db
        .apply_source_import(
            "sub.txt".into(),
            "https://example.com/sub.txt".into(),
            "http".into(),
            vec![test_stored_server(default_group.id, 1080)],
        )
        .await
        .expect("import");
    let (_, rows) = db.list_summaries(import.group_id).await.expect("summaries");
    let server_id = rows[0].id;

    let measured_rev = db
        .patch_colo(server_id, Some("ARN".to_owned()))
        .await
        .expect("tester colo");
    let (_, rows) = db.list_summaries(import.group_id).await.expect("summaries");
    assert_eq!(rows[0].colo.as_deref(), Some("ARN"));

    let live_rev = db
        .patch_colo(server_id, Some("DME".to_owned()))
        .await
        .expect("live colo");
    assert!(
        live_rev > measured_rev,
        "a different live code bumps the revision the interface watches"
    );
    let (_, rows) = db.list_summaries(import.group_id).await.expect("summaries");
    assert_eq!(
        rows[0].colo.as_deref(),
        Some("DME"),
        "the live observation wins over the tester's code"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// The group is found by its **label**, not its name, and created exactly once — which is what
/// keeps two `a` presses, or two clients, from making two groups.
#[tokio::test]
async fn the_warp_group_is_found_by_its_label_and_created_once() {
    let (db, path) = warp_db("group");
    let first = db
        .warp_ensure_group("WARP".to_owned())
        .await
        .expect("ensure");
    let second = db
        .warp_ensure_group("WARP (renamed)".to_owned())
        .await
        .expect("ensure again");
    assert_eq!(first, second, "the label, not the name, is the identity");
    let groups = db.list_groups().await.expect("groups");
    // Counted by label rather than by total: a fresh database already holds the `Default` group
    // the schema seeds, and what this test is about is that a *second* WARP group was not made.
    let labelled: Vec<_> = groups.iter().filter(|group| group.warp_label).collect();
    assert_eq!(labelled.len(), 1, "one WARP group, whatever else is there");
    assert_eq!(labelled[0].kind, GroupKind::Manual);
    drop(db);
    let _ = std::fs::remove_file(path);
}

/// A user-created group carries no label, so the `a` key stays the ordinary add key everywhere
/// else — the property that makes the label a label and not a kind.
#[tokio::test]
async fn an_ordinary_group_is_not_labelled() {
    let (db, path) = warp_db("plain");
    db.create_group("Servers".to_owned(), GroupKind::Manual, None)
        .await
        .expect("create");
    let groups = db.list_groups().await.expect("groups");
    assert!(groups.iter().all(|group| !group.warp_label));
    drop(db);
    let _ = std::fs::remove_file(path);
}

/// The two catalogues round-trip, an endpoint is keyed by device × address × port, and a second
/// measurement updates rather than duplicates (`ADR-0217`).
#[tokio::test]
async fn a_warp_device_and_its_endpoints_round_trip() {
    let (db, path) = warp_db("catalogue");
    let device = db
        .warp_create_device(
            "2de4 (WireGuard)".to_owned(),
            neko_domain::WarpTunnelKind::WireGuard,
            "device-2de4".to_owned(),
            "{\"private_key\":\"secret\"}".to_owned(),
            "{}".to_owned(),
        )
        .await
        .expect("create device");
    assert_eq!(device.device_id, "device-2de4");
    assert_eq!(db.warp_list_devices().await.expect("list").len(), 1);

    let record = db
        .warp_read_device(device.id.clone())
        .await
        .expect("read")
        .expect("the row is there");
    assert_eq!(record.account_json, "{\"private_key\":\"secret\"}");
    assert!(
        !format!("{record:?}").contains("secret"),
        "Debug is redacted"
    );

    let first = neko_domain::WarpEndpointSummary {
        address: "188.114.96.96".to_owned(),
        port: 2408,
        colo: Some("ARN".to_owned()),
        latency_ms: Some(41),
        measured_at_ms: 1,
    };
    let second = neko_domain::WarpEndpointSummary {
        address: "8.6.112.1".to_owned(),
        port: 2408,
        colo: Some("DME".to_owned()),
        latency_ms: Some(38),
        measured_at_ms: 1,
    };
    db.warp_record_endpoints(
        "device-2de4".to_owned(),
        vec![first.clone(), second.clone()],
        Some("7".to_owned()),
    )
    .await
    .expect("record");
    let rows = db
        .warp_list_endpoints("device-2de4".to_owned())
        .await
        .expect("list endpoints");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].address, "8.6.112.1", "best ping first");

    let mut remeasured = first.clone();
    remeasured.latency_ms = Some(12);
    remeasured.colo = Some("WAW".to_owned());
    db.warp_record_endpoints("device-2de4".to_owned(), vec![remeasured], None)
        .await
        .expect("re-record");
    let rows = db
        .warp_list_endpoints("device-2de4".to_owned())
        .await
        .expect("list endpoints");
    assert_eq!(
        rows.len(),
        2,
        "the same tuple updates, it does not duplicate"
    );
    assert_eq!(rows[0].address, "188.114.96.96");
    assert_eq!(rows[0].colo.as_deref(), Some("WAW"));

    db.warp_delete_endpoints("device-2de4".to_owned())
        .await
        .expect("clear");
    assert!(
        db.warp_list_endpoints("device-2de4".to_owned())
            .await
            .expect("list")
            .is_empty()
    );

    db.warp_delete_device(device.id).await.expect("delete");
    assert!(db.warp_list_devices().await.expect("list").is_empty());
    drop(db);
    let _ = std::fs::remove_file(path);
}

/// The journal holds **several** third-level rows (`ADR-0240`): they share the `mega` slot name,
/// so the composite `(slot, plan_hash)` key is what keeps them apart. Without it the second chain
/// would overwrite the first and its process would never be reaped after a crash.
#[tokio::test]
async fn the_runtime_journal_holds_several_third_level_rows() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-journal-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let row = |slot: neko_domain::RuntimeSlot, hash: &str| RuntimeSlotPersistedState {
        slot,
        generation: 1,
        plan_hash: hash.to_owned(),
        owner_instance_id: "instance".to_owned(),
        pid: None,
        process_start_id: None,
        config_path: None,
        privileged: false,
        status: "running".to_owned(),
    };
    db.replace_runtime_journal(vec![
        row(neko_domain::RuntimeSlot::Primary, "primary"),
        row(neko_domain::RuntimeSlot::Aux, "aux"),
        row(neko_domain::RuntimeSlot::Mega, "mega-3081"),
        row(neko_domain::RuntimeSlot::Mega, "mega-3082"),
    ])
    .await
    .expect("two third-level rows are stored");
    let loaded = db.load_runtime_journal().await.expect("journal loads");
    assert_eq!(loaded.len(), 4);
    assert_eq!(
        loaded
            .iter()
            .filter(|row| row.slot == neko_domain::RuntimeSlot::Mega)
            .count(),
        2
    );
    drop(db);
    let _ = std::fs::remove_file(path);
}
/// `ADR-0247`: a router's inbound set and shuffle targets round-trip in a stable order.
///
/// A target equal to one of the router's own inbound ports is **stored**, not refused: the
/// compiler emits it on every other inbound and omits it only on its own listener
/// (`compile_route_rules_scoped`). Refusing it here would make the ordinary shuffle table
/// uneditable.
#[tokio::test]
async fn router_ports_and_shuffle_targets_round_trip() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-router-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let profile = db
        .create_profile("router".to_owned(), vec![2081, 2080, 2081])
        .await
        .expect("create the router");
    assert_eq!(profile.ports, vec![2080, 2081], "sorted and deduplicated");

    let rule = |port: u16, negate: bool| SplitRule {
        id: RuleId::new(),
        profile_id: profile.id,
        value: "yandex.ru".into(),
        negate,
        enabled: true,
        sort_order: 0,
        target_port: port,
    };
    let saved = db
        .replace_split_rules(profile.id, vec![rule(2082, false), rule(2080, true)])
        .await
        .expect("a self-target is stored as a rule, not refused");
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].target_port, 2082);
    assert!(saved[1].negate);
    assert!(
        profile.is_self_target(&saved[1]),
        "a target on an inbound port is stored as a real rule"
    );
    assert!(!profile.is_self_target(&saved[0]));

    let updated = db
        .update_profile(profile.id, "router".to_owned(), vec![2080, 2082])
        .await
        .expect("changing the inbound set is not refused either");
    assert_eq!(updated.ports, vec![2080, 2082]);
    assert_eq!(
        db.list_split_rules(profile.id).await.expect("rules").len(),
        2,
        "the rules keep their targets; the window marks the now-inert row"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// `ADR-0247`: "off is the base state" is the database's own default, not a TUI opinion.
#[tokio::test]
async fn a_fresh_database_starts_with_routing_off() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-routing-default-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    assert!(
        db.routing_off().await.expect("the switch"),
        "a fresh database is parked"
    );
    drop(db);
    let _ = std::fs::remove_file(path);
}

/// Selecting a router turns routing on; parking it turns the switch off without touching the
/// row — the same router, its ports and its remembered node survive both gestures.
#[tokio::test]
async fn parking_a_router_keeps_its_ports_and_selection() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-park-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let group = db.list_groups().await.expect("groups").remove(0);
    let stored = test_stored_server(group.id, 1080);
    let server_id = stored.summary.id;
    let imported = db
        .apply_source_import(
            "sub.txt".into(),
            "https://example.com/sub.txt".into(),
            "http".into(),
            vec![stored],
        )
        .await
        .expect("import");
    assert!(db.routing_off().await.expect("the default"));

    let router = db
        .create_profile("office".to_owned(), vec![2080, 2081])
        .await
        .expect("create a router");
    db.save_selection(router.id, imported.group_id, server_id)
        .await
        .expect("remember a node");
    db.set_active_profile(router.id)
        .await
        .expect("select the router");
    assert!(
        !db.routing_off().await.expect("the switch"),
        "selecting a router is what turns routing on"
    );

    db.set_routing_off(true).await.expect("park it");
    assert!(db.routing_off().await.expect("the switch"));
    let parked = db
        .active_profile()
        .await
        .expect("active profile")
        .expect("the row is still the active one");
    assert_eq!(parked.id, router.id);
    assert_eq!(parked.ports, vec![2080, 2081], "parking is not deleting");
    assert_eq!(
        parked.selected_server_id,
        Some(server_id),
        "the remembered node belongs to the row, not to the rules"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// The list is in creation order. It used to put the active row first, so selecting a router
/// moved it under the cursor (`ADR-0247`).
#[tokio::test]
async fn selecting_a_router_does_not_reorder_the_list() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-router-order-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let first = db
        .create_profile("first".to_owned(), Vec::new())
        .await
        .expect("first");
    let second = db
        .create_profile("second".to_owned(), Vec::new())
        .await
        .expect("second");
    db.set_active_profile(second.id)
        .await
        .expect("select second");
    let ordered: Vec<_> = db
        .list_profiles()
        .await
        .expect("profiles")
        .into_iter()
        .map(|profile| profile.id)
        .collect();
    let first_position = ordered.iter().position(|id| *id == first.id);
    let second_position = ordered.iter().position(|id| *id == second.id);
    assert!(
        first_position < second_position,
        "the selected row keeps its place: {ordered:?}"
    );
    assert_eq!(
        db.active_profile()
            .await
            .expect("active")
            .expect("a row")
            .id,
        second.id
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}

/// Deleting the active row is refused while it is routing and allowed while it is parked
/// (`ADR-0247`). Either way the database keeps exactly one active row: the successor takes the
/// flag in the same transaction, and the parked flag is not touched.
#[tokio::test]
async fn a_parked_router_can_be_deleted_and_a_successor_takes_over() {
    let path = std::env::temp_dir().join(format!(
        "nekotui-store-delete-parked-{}.sqlite3",
        uuid::Uuid::now_v7()
    ));
    let db = DbHandle::open(path.clone()).expect("open db");
    let seeded = db
        .active_profile()
        .await
        .expect("active")
        .expect("the seeded row");
    let office = db
        .create_profile("office".to_owned(), vec![2080])
        .await
        .expect("create a router");
    db.set_active_profile(office.id)
        .await
        .expect("select the new router");

    let refused = db
        .delete_profile(office.id)
        .await
        .expect_err("the routed row is the plan");
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert!(
        !db.routing_off().await.expect("the switch"),
        "a refused delete leaves routing on"
    );

    db.set_routing_off(true).await.expect("park it");
    db.delete_profile(office.id)
        .await
        .expect("a parked row is memory, not the plan");
    let active = db
        .active_profile()
        .await
        .expect("active")
        .expect("the successor");
    assert_eq!(
        active.id, seeded.id,
        "the next row takes the active flag, so no apply has to guess"
    );
    assert!(
        db.routing_off().await.expect("the switch"),
        "deleting a parked row does not turn routing on"
    );
    assert!(
        db.list_profiles()
            .await
            .expect("profiles")
            .iter()
            .all(|profile| profile.id != office.id),
        "the row is gone"
    );

    drop(db);
    let _ = std::fs::remove_file(path);
}
