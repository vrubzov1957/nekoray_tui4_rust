// Tests extracted from `crates/neko-tui/src/app.rs` (lines 11008-11259) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::{UiInvalidation, apply_backend_event};
use crate::state::{UiState, test_state};
use neko_api::Client;
use neko_control::{AppService, AppServiceConfig};
use neko_domain::{
    BackendMode, Event, EventEnvelope, InstanceId, RuntimeOwner, ZapretEngineSnapshot,
    ZapretEngineStatus,
};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::singbox::capabilities::SingBoxCapabilities;
use neko_runtime::{RuntimeManager, SingBoxInfo, ZapretEngineResolver, ZapretPlacement};
use neko_store::DbHandle;
use std::path::PathBuf;

/// A private application root with a real database and a real coordinator, and **no engine
/// installed** — the shape `neko-control`'s own slice tests use, for the same reason: a raw tier
/// whose *report* is the thing under test does not need one.
struct Fixture {
    root: PathBuf,
    paths: AppPaths,
    db: DbHandle,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("nekotui-resync-{label}-{}", std::process::id()));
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
        Self { root, paths, db }
    }

    /// The service over the private root. Built inside the test's runtime, because
    /// `RuntimeManager` spawns its actor and that needs a reactor to spawn onto.
    #[allow(deprecated)]
    async fn service(&self) -> AppService {
        let cfg = AppConfig {
            socks_port: neko_domain::ports::DEFAULT_BASE_PORT,
            ..AppConfig::default()
        };
        let runtime = RuntimeManager::spawn(
            self.paths.clone(),
            SingBoxInfo {
                path: self.root.join("install/bin/sing-box"),
                version: "1.14.3".to_owned(),
                capabilities: SingBoxCapabilities::default(),
            },
            None,
            None,
            None,
            ZapretEngineResolver::new(self.root.join("install"), false),
            ZapretPlacement::Embed,
            RuntimeOwner::EmbeddedTui,
            InstanceId::new(),
            cfg.socks_port,
            cfg.controller_port,
            false,
        );
        AppService::new(
            AppServiceConfig {
                mode: BackendMode::Embedded,
                app_version: "0.1.2".to_owned(),
                sing_box_version: Some("1.14.3".to_owned()),
                xray_version: None,
                instance_id: InstanceId::new(),
                paths: self.paths.clone(),
                app_config: cfg,
                warp_xray_resolver: neko_runtime::XrayResolver {
                    install_root: self.root.join("install"),
                    release_mode: false,
                },
                recover_runtime: false,
                // No container runtime: the fixture must not reach the developer's live daemon
                // (`ADR-0150`). See `neko_runtime::zapret::NO_RUNTIME`.
                zapret_runtime: Some(neko_runtime::zapret::NO_RUNTIME.to_owned()),
            },
            self.db.clone(),
            runtime,
        )
        .await
        .expect("the service starts over an empty root")
    }

    /// Leave the row behind exactly as a container exit that is **still up** would have:
    /// `status` `running`, a generation, and no engine process of this process's own.
    async fn record_a_running_exit(&self) {
        self.db
            .zapret_save_engine_state(ZapretEngineSnapshot {
                status: ZapretEngineStatus::Running,
                generation: 2,
                ..ZapretEngineSnapshot::default()
            })
            .await
            .expect("persist the running tier");
    }
}

/// The envelope a fresh daemon client actually receives — `neko-api`'s `events` answers a replay
/// gap with exactly this, and `cursor = 0` against a ring whose front is far ahead is a gap.
fn resync() -> EventEnvelope {
    EventEnvelope {
        instance_id: InstanceId::new(),
        seq: 0,
        at_ms: 0,
        event: Event::ResyncRequired {
            reason: "event replay gap".to_owned(),
        },
    }
}

/// The trap itself: a bootstrap cannot describe the raw tier, and the snapshot it leaves behind
/// says `Idle` — which the interface reports as "the tier is off" rather than as "not looked".
///
/// Cheap, and it is what makes the read-back load-bearing: if this were `true`, the resync's
/// rebuild would already be honest and no seeding would be needed.
#[test]
fn a_bootstrap_alone_reports_the_raw_tier_off() {
    assert!(
        !test_state().zapret_enabled(),
        "`from_bootstrap` must leave the tier unclaimed, so that a caller which forgets to read \
         it back is caught by the test below instead of passing silently"
    );
}

/// **The regression.** A tier the backend reports as steering must still be reported as steering
/// after the rebuild a `ResyncRequired` performs.
///
/// Before the fix the arm rebuilt the state and re-read only the bootstrap and the service
/// status, so the tier went back to `Idle` — the reported symptom, exactly. After it, the arm
/// goes through `seed_after_bootstrap` and the row is read back.
#[test]
fn a_resync_keeps_the_tier_the_backend_reports() {
    let fixture = Fixture::new("resync");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a test runtime");
    let client = Client::Embedded(rt.block_on(fixture.service()));
    rt.block_on(fixture.record_a_running_exit());

    let bootstrap = rt.block_on(client.bootstrap()).expect("a bootstrap");
    let mut state = UiState::from_bootstrap(bootstrap);
    assert!(
        !state.zapret_enabled(),
        "the premise: a bootstrap over a steering container exit still says the tier is off"
    );

    let invalidation = apply_backend_event(&mut state, resync(), &client, rt.handle());

    assert_eq!(
        invalidation,
        UiInvalidation::Full,
        "a resync repaints, whatever it finds"
    );
    assert_eq!(
        state.zapret.status,
        ZapretEngineStatus::Running,
        "the resync rebuilt the state from a source that cannot describe the raw tier and did \
         not read it back"
    );
    assert!(
        state.zapret_enabled(),
        "this is the report: the virtual group is absent and `z` is white over a container exit \
         that is steering, so the next `z` stops a tier the user meant to start"
    );
}

/// **The restore's half of the same rule.** A finished restore moved the raw tier through the
/// container placement — which writes the store row and emits nothing — so the one
/// `ZapretEngineChanged` the restore *does* produce (its preparation's `disable` reaches the
/// coordinator) says `Idle` over a tier it has already raised again. The row is the record; read
/// it back.
///
/// The state here is assembled to the *post-stop* reading on purpose: that is the only thing the
/// interface was told, and it is the lie the read-back exists to correct.
#[test]
fn a_finished_restore_reads_the_raw_tier_back() {
    let fixture = Fixture::new("restore");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a test runtime");
    let client = Client::Embedded(rt.block_on(fixture.service()));
    rt.block_on(fixture.record_a_running_exit());

    let bootstrap = rt.block_on(client.bootstrap()).expect("a bootstrap");
    let mut state = UiState::from_bootstrap(bootstrap);
    // What the restore's preparation reported: the stop, and nothing since.
    state.zapret = ZapretEngineSnapshot {
        status: ZapretEngineStatus::Idle,
        ..ZapretEngineSnapshot::default()
    };
    assert!(
        !state.zapret_enabled(),
        "the premise: the interface was told `Idle` and believes it"
    );

    let finished = EventEnvelope {
        instance_id: InstanceId::new(),
        seq: 1,
        at_ms: 0,
        event: Event::OperationFinished {
            snapshot: neko_domain::OperationSnapshot {
                id: neko_domain::OperationId::new(),
                kind: neko_domain::OperationKind::LayerRestore,
                state: neko_domain::OperationState::Finished,
                scope: None,
                completed: 4,
                total: Some(4),
                // The message a whole restore carries once `ADR-0149` is in force: with the
                // warning no longer deciding the outcome, this is a success (`error: None`
                // above) that mentions what it has to say.
                message: Some(
                    "snapshot restored with a warning: 3 of 3 connections, zapret 1 of 1; \
                     zapret multidisorder runs directly, not through the chain"
                        .to_owned(),
                ),
                error: None,
                test_progress: None,
            },
        },
    };

    let invalidation = apply_backend_event(&mut state, finished, &client, rt.handle());

    assert_eq!(
        invalidation,
        UiInvalidation::Full,
        "a finished restore repaints, whatever it finds"
    );
    assert_eq!(
        state.zapret.status,
        ZapretEngineStatus::Running,
        "the restore raised the exit through the container placement, which writes the store \
         row and emits no event — so the interface kept the `Idle` its preparation reported"
    );
    assert!(
        state.zapret_enabled(),
        "this is the report: the control is dark and the footer says the zapret was raised"
    );
}
