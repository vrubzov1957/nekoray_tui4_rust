// Tests extracted from `crates/neko-control/src/layer.rs` (lines 2780-3019) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

fn tun(reason: neko_domain::SkipReason) -> Skipped {
    Skipped::Tun { reason }
}

fn exit(reason: neko_domain::SkipReason) -> Skipped {
    Skipped::Exit {
        strategy: "general ALT9 [flowseal]".into(),
        reason,
    }
}

/// Iteration 66: a partial restore names the command that fixes it, and names nothing when the
/// skip has no command (a lost server is not a missing daemon).
#[test]
fn a_partial_restore_names_the_command_that_fixes_it() {
    let unauthorised = remedy(&[tun(neko_domain::SkipReason::NotAuthorized)])
        .expect("TUN without the helper has a command");
    assert!(unauthorised.contains("nekotui helper install"));

    // The carrier is named for the platform the test is built for: `colima start` on macOS,
    // the native WSL2 carrier on Windows, the distribution's daemon elsewhere. Asserting one
    // platform's command here would fail the gate on the other two.
    let carrier_command = if cfg!(target_os = "macos") {
        "colima start"
    } else if cfg!(target_os = "windows") {
        "just zapret-ctr-carrier"
    } else {
        "systemctl start docker"
    };
    let no_runtime = remedy(&[exit(neko_domain::SkipReason::ContainerMissing)])
        .expect("a missing carrier has a command");
    assert!(
        no_runtime.contains(carrier_command),
        "the remedy names this platform's carrier, not another one: {no_runtime}"
    );
    assert!(no_runtime.contains("zapret-ctr-doctor"));
    if cfg!(target_os = "macos") {
        assert!(no_runtime.contains("docker context ls"));
    }

    let both = remedy(&[
        tun(neko_domain::SkipReason::NotAuthorized),
        exit(neko_domain::SkipReason::ContainerMissing),
    ])
    .expect("both are actionable");
    assert!(both.contains("nekotui helper install"));
    assert!(both.contains(carrier_command));

    assert_eq!(remedy(&[exit(neko_domain::SkipReason::ServerGone)]), None);
    assert_eq!(remedy(&[]), None);
}

/// The clause rides the same line as the loss, after the skipped list, so the remedy is read
/// with the fact it belongs to.
#[test]
fn the_outcome_line_carries_the_remedy_after_the_skipped_list() {
    let outcome = restore_outcome(
        1,
        0,
        &[exit(neko_domain::SkipReason::ContainerMissing)],
        &[],
    );
    assert!(!outcome.complete);
    assert!(
        outcome
            .message
            .contains("skipped: zapret general ALT9 [flowseal]")
    );
    let fix_at = outcome
        .message
        .find("; fix: ")
        .expect("the remedy is on the line");
    let skipped_at = outcome
        .message
        .find("skipped: ")
        .expect("the skipped list is on the line");
    assert!(fix_at > skipped_at);
}

/// `ADR-0182`: an auto restore re-plans from the **auto** row, not from the manual snapshot.
///
/// The two rows here are deliberately different compositions: what was live had SOCKS off, and
/// the user's own snapshot has it on. That is the shape a reboot produces — the observation loop
/// wrote the first at shutdown, and the second was taken at whatever moment the user pressed the
/// key — and it is enough to make the two plans differ. Re-planning from the manual row is the
/// bug the ADR records: `T1` compares the plan of the auto row with the plan of the manual one
/// and refuses with "the composition changed; try again" although nothing changed. Re-planning
/// from the row `T0` was given succeeds, and it succeeds on the **empty** plan, so no engine has
/// to be installed to watch it happen.
#[tokio::test]
#[allow(deprecated)]
async fn auto_restore_re_plans_from_the_auto_snapshot() {
    use crate::app::AppServiceConfig;
    use neko_domain::{BackendMode, InstanceId, OperationState, RuntimeOwner};
    use neko_platform::{AppConfig, AppPaths};
    use neko_runtime::{RuntimeManager, SingBoxInfo, ZapretEngineResolver, ZapretPlacement};
    use neko_store::DbHandle;

    let root = std::env::temp_dir().join(format!("nekotui-auto-restore-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = AppPaths {
        config_dir: root.join("config"),
        data_dir: root.join("data"),
        state_dir: root.join("state"),
        runtime_dir: root.join("runtime"),
        log_dir: root.join("logs"),
    };
    paths.ensure().expect("create the temporary root");

    let db = DbHandle::open(paths.db_file()).expect("open the catalog database");
    db.create_profile("default".to_owned(), vec![2080])
        .await
        .expect("create a profile");
    let profile = db
        .active_profile()
        .await
        .expect("read the active profile")
        .expect("a profile exists")
        .id;

    let cfg = AppConfig {
        // A block nothing on this machine is using. The empty restore binds no port; the port is
        // only here because the service insists on one.
        socks_port: 30_000 + (std::process::id() % 20_000) as u16,
        ..AppConfig::default()
    };
    let runtime = RuntimeManager::spawn(
        paths.clone(),
        SingBoxInfo {
            path: root.join("install/bin/sing-box"),
            version: "1.14.3".to_owned(),
            capabilities: Default::default(),
        },
        None,
        None,
        None,
        ZapretEngineResolver::new(root.join("install"), false),
        ZapretPlacement::Embed,
        RuntimeOwner::EmbeddedTui,
        InstanceId::new(),
        cfg.socks_port,
        cfg.controller_port,
        false,
    );
    let service = AppService::new(
        AppServiceConfig {
            mode: BackendMode::Embedded,
            app_version: "0.1.2".to_owned(),
            sing_box_version: Some("1.14.3".to_owned()),
            xray_version: None,
            instance_id: InstanceId::new(),
            paths: paths.clone(),
            app_config: cfg,
            warp_xray_resolver: neko_runtime::XrayResolver {
                install_root: root.join("install"),
                release_mode: false,
            },
            recover_runtime: false,
            // No container runtime, for the reason the slice fixture gives: a restore tears
            // down the exits it does not name, and reaching a live daemon here would delete
            // exits this test has nothing to do with (`ADR-0150`).
            zapret_runtime: Some(neko_runtime::zapret::NO_RUNTIME.to_owned()),
        },
        db.clone(),
        runtime,
    )
    .await
    .expect("the service starts over an empty root");

    let layer = |socks: bool| RuntimeLayer {
        schema_version: LAYER_SCHEMA_VERSION,
        saved_at_ms: 1_700_000_000_000,
        profile_id: profile,
        profile_name_hint: "default".into(),
        routing_off: false,
        socks,
        tun: false,
        tun_slot: None,
        tun_mega_slot: None,
        system_proxy: false,
        chain: false,
        tier_armed: false,
        primary: None,
        aux: Vec::new(),
        mega: Vec::new(),
        zapret: Vec::new(),
        saved_base_port: neko_domain::ports::DEFAULT_BASE_PORT,
        saved_running: 0,
        saved_planned: 0,
    };
    // What was live at shutdown, and the user's snapshot taken at another moment.
    db.save_auto_layer(layer(false))
        .await
        .expect("save the auto snapshot");
    db.save_runtime_layer(layer(true))
        .await
        .expect("save the manual snapshot");

    let operation = service
        .restore_auto_layer()
        .await
        .expect("the auto restore starts");
    let mut state = operation.state;
    for _ in 0..200 {
        let snapshot = service
            .operation(operation.id)
            .await
            .expect("read the operation");
        state = snapshot.state;
        if matches!(
            state,
            OperationState::Finished | OperationState::Failed | OperationState::Cancelled
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let finished = service
        .operation(operation.id)
        .await
        .expect("read the operation");
    assert_eq!(
        state,
        OperationState::Finished,
        "the auto row must be re-planned from, not the manual one: {:?}",
        finished.error
    );
    assert!(
        finished.error.is_none(),
        "an empty auto snapshot has nothing to skip: {:?}",
        finished.error
    );
    let _ = std::fs::remove_dir_all(&root);
}
