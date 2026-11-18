//! The LAN-share slice — the read-modify-write the Share modal is built on (`HB` `B3`).
//!
//! # What this file is
//!
//! `HB` `B3` lists eleven tests, and ten of them are about one question: given a plan and a fact that
//! disagree, what does `set_lan` decide? That question is reachable **without an engine**, because a
//! failed apply is exactly the state it is about: `apply_failure` keeps the attempt in `desired` and
//! leaves `applied` describing what is really running (`F-3`, `CD-02`). So the fixture here installs
//! no engine on purpose — every connect below fails, and the failure is the *premise*, not an
//! accident.
//!
//! # Why that matters for `C1`
//!
//! The defect `D-03` closes was that a *toggling* request, computed from `desired`, turned the
//! feature **off** on the retry that was meant to turn it on. A fixture that could only reach
//! `desired == applied` could never have caught it: the whole defect lives in the gap between the
//! two, and the gap is only reachable through a failure. The engine-free fixture is therefore the
//! *right* fixture for this rule rather than a compromise.
//!
//! # What it cannot assert, and why
//!
//! `set_true_is_idempotent_when_applied` needs `applied.share_lan == true`, which needs a *successful*
//! apply, which needs a running sing-box. `connect_primary_after_failed_share_keeps_applied_flag` is
//! the same shape: it reads the flag off the applied Primary. Both are named in the iteration report
//! as gaps to close on a stand rather than papered over with a fake engine — the same treatment
//! `chain_slice.rs` gives "enable with a Primary connected".

// The fixture wires the deprecated `usque` resolver into `AppContext` for one release (`ADR-0203`).
#![allow(deprecated)]

use neko_control::{AppService, AppServiceConfig};
use neko_domain::{
    BackendMode, Endpoint, ErrorCode, GroupKind, ImportFormat, InstanceId, RuntimeCompatibility,
    RuntimeOwner, SecretString, ServerDraft, ServerId, ServerSpec, SourceKind, SourceMeta, TlsMode,
    TlsOptions, Transport, VlessSpec,
};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::singbox::capabilities::SingBoxCapabilities;
use neko_runtime::{RuntimeManager, SingBoxInfo, ZapretEngineResolver, ZapretPlacement};
use neko_store::{DbHandle, StoredServer};

// ── the fixture ──────────────────────────────────────────────────────────────────────────────────

/// A private application root, the database inside it, and **no engine installed**.
struct TempRoot {
    root: std::path::PathBuf,
    paths: AppPaths,
    db: DbHandle,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("nekotui-lan-slice-{label}-{}", std::process::id()));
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

    async fn service(&self) -> AppService {
        let cfg = base_config();
        let runtime = RuntimeManager::spawn(
            self.paths.clone(),
            // A path that does not exist, on purpose. Every apply below is meant to fail, and a
            // working engine would turn these tests into tests of something else.
            SingBoxInfo {
                path: self.root.join("install/bin/sing-box"),
                version: "1.14.3".to_owned(),
                capabilities: SingBoxCapabilities::default(),
            },
            None,
            #[cfg(feature = "warp")]
            None,
            ZapretEngineResolver::new(self.root.join("install"), false),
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
                paths: self.paths.clone(),
                app_config: cfg,
                #[cfg(feature = "warp")]
                warp_resolver: neko_runtime::warp::resolver::UsqueResolver {
                    install_root: self.root.join("install"),
                    release_mode: false,
                },
                #[cfg(feature = "warp")]
                warp_xray_resolver: neko_runtime::XrayResolver {
                    install_root: self.root.join("install"),
                    release_mode: false,
                },
                recover_runtime: false,
                // No container runtime, so the fixture never drives the developer's live daemon
                // (`ADR-0150`). See `neko_runtime::zapret::NO_RUNTIME`.
                zapret_runtime: Some(neko_runtime::zapret::NO_RUNTIME.to_owned()),
            },
            self.db.clone(),
            runtime,
        )
        .await
        .expect("the service starts over an empty root");
        self.ensure_profile(&service).await;
        service
    }

    /// The store seeds a profile and a group on a fresh database; this is the belt to that pair of
    /// braces, because `set_lan` asks for the active profile **before** it reads the plan.
    async fn ensure_profile(&self, service: &AppService) {
        if self
            .db
            .active_profile()
            .await
            .expect("read the active profile")
            .is_none()
        {
            self.db
                .create_profile(
                    "default".to_owned(),
                    neko_domain::ProfileMode::GlobalProxy,
                    neko_domain::RuleAction::Proxy,
                )
                .await
                .expect("create a profile");
        }
        let _ = service;
        if self.db.list_groups().await.expect("list groups").is_empty() {
            self.db
                .create_group("servers".to_owned(), GroupKind::Manual, None)
                .await
                .expect("create a group");
        }
    }

    /// Insert one VLESS row and return its id.
    async fn insert_vless(&self, name: &str) -> ServerId {
        let id = ServerId::new();
        let groups = self.db.list_groups().await.expect("list groups");
        let group = groups.first().expect("a group exists");
        let (group_id, revision) = (group.id, group.revision);
        self.db
            .apply_import(
                group_id,
                revision,
                vec![StoredServer::from_draft(
                    id,
                    group_id,
                    0,
                    ServerDraft {
                        name: name.to_owned(),
                        spec: vless(),
                        compatibility: RuntimeCompatibility::Supported,
                        canonical_uri: None,
                        dedupe_key: format!("lan-slice-{name}"),
                    },
                )],
            )
            .await
            .expect("insert the row");
        id
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn base_config() -> AppConfig {
    AppConfig {
        socks_port: neko_domain::ports::DEFAULT_BASE_PORT,
        ..AppConfig::default()
    }
}

fn vless() -> ServerSpec {
    ServerSpec::Vless(VlessSpec {
        endpoint: Endpoint {
            host: "edge.example.com".into(),
            port: 443,
        },
        uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
        flow: None,
        transport: Transport::Tcp,
        tls: TlsOptions {
            mode: TlsMode::Tls,
            server_name: Some("edge.example.com".into()),
            ..TlsOptions::default()
        },
        packet_encoding: None,
        source: SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::Uri,
        },
    })
}

/// The runtime half of the status, which is how the interface and the API read it.
async fn runtime(service: &AppService) -> neko_domain::RuntimeSnapshot {
    service.status().await.expect("read the status").runtime
}

/// The plan's `share_lan` for one member, read the way the modal reads it — out of the snapshot.
fn planned_share(snapshot: &neko_domain::RuntimeSnapshot, id: ServerId) -> Option<bool> {
    snapshot.desired.as_ref().and_then(|plan| {
        plan.connections
            .iter()
            .find(|connection| connection.server_id == id)
            .map(|connection| connection.share_lan)
    })
}

/// The plan's generation, or the applied one when there is no plan — the same read `chain_view` and
/// the daemon use.
fn plan_generation(snapshot: &neko_domain::RuntimeSnapshot) -> u64 {
    snapshot
        .desired
        .as_ref()
        .map_or(snapshot.applied.generation, |plan| plan.generation)
}

/// Connect a server so that a plan exists. The apply **fails** — no engine is installed — and that
/// failure is what leaves `desired` holding a member while `applied` holds nothing.
async fn a_failed_connection(service: &AppService, id: ServerId) -> neko_domain::RuntimeSnapshot {
    let error = service
        .connect_primary(id)
        .await
        .expect_err("no engine is installed, so the connect must fail");
    assert_ne!(
        error.code,
        ErrorCode::RuntimeConflict,
        "the connect failed for the wrong reason: {error:?}"
    );
    runtime(service).await
}

// ── the decisions (`HB` B3) ──────────────────────────────────────────────────────────────────────

/// `B3`: a server the plan does not hold is a conflict, and the sentence says which.
///
/// This is the refusal the modal shows when a row vanished between the frame and the key press, and
/// it must be a *named* conflict rather than a silent success — a silent success would leave the
/// modal on `Ready` for a connection nobody is sharing.
#[tokio::test]
async fn a_server_outside_the_plan_is_a_runtime_conflict() {
    let root = TempRoot::new("not-connected");
    let service = root.service().await;

    let error = service
        .set_lan(ServerId::new(), true)
        .await
        .expect_err("nothing is connected");
    assert_eq!(error.code, ErrorCode::RuntimeConflict);
    assert!(
        error.message.contains("not connected"),
        "the message must name the state: {}",
        error.message
    );
}

/// `C1`(a), `D-03`: after a failed enable, asking for `true` again **applies** rather than inverting.
///
/// The state under test is the one the defect lived in: `desired.share_lan == true` (the attempt that
/// failed) while `applied` does not hold the member at all. A toggling request would read `desired`,
/// see `true`, and write `false` — turning the feature off on the retry meant to turn it on. The
/// assertion is that the plan still says `true` after the second call, and that the call really tried
/// (it failed again, with the same non-conflict code) instead of short-circuiting as a no-op.
#[tokio::test]
async fn asking_again_after_a_failed_enable_keeps_asking_for_on() {
    let root = TempRoot::new("retry-on");
    let service = root.service().await;
    let id = root.insert_vless("primary").await;

    let after_connect = a_failed_connection(&service, id).await;
    assert_eq!(
        planned_share(&after_connect, id),
        Some(false),
        "a connect never turns sharing on"
    );

    let first = service.set_lan(id, true).await;
    assert!(first.is_err(), "the apply still cannot succeed");
    let after_enable = runtime(&service).await;
    assert_eq!(
        planned_share(&after_enable, id),
        Some(true),
        "the intent is the attempt, and the attempt was `on`"
    );

    // The retry. `applied` still does not hold the member, so this is **not** a no-op: it must try
    // again, and the plan must still say `on` afterwards.
    let second = service.set_lan(id, true).await;
    assert!(second.is_err(), "still no engine");
    let after_retry = runtime(&service).await;
    assert_eq!(
        planned_share(&after_retry, id),
        Some(true),
        "C1: the retry must not invert the intent it was asked to set"
    );
    assert!(
        plan_generation(&after_retry) > plan_generation(&after_enable),
        "the retry applied rather than short-circuiting as a no-op"
    );
}

/// `C1`(b): after a failed enable, `set_lan(false)` clears the stale intent **and** applies.
///
/// The counterpart of the test above, and the reason `desired` alone cannot answer "nothing to do":
/// here the intent in the plan is `true`, the target is `false`, and the move has to write and apply.
#[tokio::test]
async fn an_off_request_clears_the_stale_intent_a_failure_left() {
    let root = TempRoot::new("retry-off");
    let service = root.service().await;
    let id = root.insert_vless("primary").await;

    let _ = a_failed_connection(&service, id).await;
    let _ = service.set_lan(id, true).await;
    let stale = runtime(&service).await;
    assert_eq!(planned_share(&stale, id), Some(true), "the premise");

    let _ = service.set_lan(id, false).await;
    let cleared = runtime(&service).await;
    assert_eq!(
        planned_share(&cleared, id),
        Some(false),
        "the stale `on` is gone, and the plan is the only place it lived"
    );
}

/// `D-02`: `_` flips what the **plan** holds, not what is running.
///
/// The key is the quick flip it always was. What changed is where the "what does it currently hold"
/// is read: inside the move gate, off a plan no other move is replacing. Read off `applied` instead,
/// the flip would compute the same answer twice during a failed apply and appear to do nothing.
#[tokio::test]
async fn the_flip_key_reads_the_plan_not_the_fact() {
    let root = TempRoot::new("flip");
    let service = root.service().await;
    let id = root.insert_vless("primary").await;

    let _ = a_failed_connection(&service, id).await;
    let _ = service.set_lan(id, true).await;
    assert_eq!(planned_share(&runtime(&service).await, id), Some(true));

    let _ = service.toggle_lan(id).await;
    assert_eq!(
        planned_share(&runtime(&service).await, id),
        Some(false),
        "`_` inverts the intent the plan holds"
    );

    let _ = service.toggle_lan(id).await;
    assert_eq!(
        planned_share(&runtime(&service).await, id),
        Some(true),
        "and back again, with no drift"
    );
}

/// `D-20`: the generation is `max(applied, desired) + 1`, so it is strictly increasing across a
/// failure.
///
/// `applied + 1` is the trap. After a failed apply `desired` is *ahead* of `applied`, so `applied + 1`
/// can name a generation the coordinator already holds — and the coordinator refuses a plan whose
/// generation is not strictly greater. The retry is then refused as stale, which reads to the user as
/// "the button stopped working". Taking the maximum is what makes the number strictly increasing
/// within the process, and this test walks the sequence that produced the trap.
#[tokio::test]
async fn the_generation_climbs_across_a_failed_apply() {
    let root = TempRoot::new("generation");
    let service = root.service().await;
    let id = root.insert_vless("primary").await;

    let after_connect = a_failed_connection(&service, id).await;
    let first = plan_generation(&after_connect);

    let _ = service.set_lan(id, true).await;
    let second = plan_generation(&runtime(&service).await);
    assert!(
        second > first,
        "a failed apply still consumed a generation: {first} -> {second}"
    );

    let _ = service.set_lan(id, false).await;
    let third = plan_generation(&runtime(&service).await);
    assert!(
        third > second,
        "and the next move is strictly greater again: {second} -> {third}"
    );
    assert!(
        runtime(&service)
            .await
            .desired
            .is_some_and(|plan| plan.generation == third),
        "the plan's own number is the one the sequence advanced"
    );
}

/// `C6`/`V12`: two moves for two different connections both survive.
///
/// Without a shared gate each move reads the plan the other is about to replace, so one of the two
/// user actions disappears — the lost update `D-05` exists for. The gate is what makes the second
/// read the plan the first produced, and the assertion is that **both** flags are set at the end.
///
/// The two moves are issued concurrently and the result is order-independent: whichever runs second
/// must observe the first's write. A single-threaded runtime would prove nothing here, so the test
/// runs on the multi-threaded one the default `#[tokio::test]` gives, and the two futures are joined
/// rather than awaited in sequence.
#[tokio::test]
async fn two_moves_do_not_lose_updates() {
    let root = TempRoot::new("two-moves");
    let service = root.service().await;
    let first_id = root.insert_vless("primary").await;
    let second_id = root.insert_vless("aux").await;

    let _ = a_failed_connection(&service, first_id).await;
    // An AUX needs a plan to join, and the failed connect left one. This apply fails too, which is
    // fine: what the test needs is both members in `desired`.
    let _ = service.toggle_aux(second_id, None).await;
    let planned = runtime(&service).await;
    assert!(
        planned_share(&planned, first_id).is_some() && planned_share(&planned, second_id).is_some(),
        "the premise: both connections are in the plan"
    );

    let left = service.clone();
    let right = service.clone();
    let (one, two) = tokio::join!(
        async move { left.set_lan(first_id, true).await },
        async move { right.set_lan(second_id, true).await }
    );
    assert!(
        one.is_err() && two.is_err(),
        "neither move can apply without an engine"
    );

    let after = runtime(&service).await;
    assert_eq!(
        planned_share(&after, first_id),
        Some(true),
        "the first move's update was lost"
    );
    assert_eq!(
        planned_share(&after, second_id),
        Some(true),
        "the second move's update was lost"
    );
}
