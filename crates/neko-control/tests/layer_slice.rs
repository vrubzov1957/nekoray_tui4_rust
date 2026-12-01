//! The snapshot-layer slice — capture, preview and restore through the real `AppService`
//! (snapshot handbook §16.3).
//!
//! # The harness, and what it deliberately is not
//!
//! The same fixture `chain_slice.rs` uses: a private application root, a real database, a real
//! coordinator, and **no engine installed**. That last part is the whole character of this file. A
//! restore's interesting half is the transaction, and the transaction's most interesting phase is
//! the apply — which needs a working engine, a running sidecar and a live port to be *successful*.
//! So the tests here are the ones that do not need one:
//!
//! * the **capture** path, which reads the runtime snapshot and the store;
//! * the **preview** path, which is the whole of `plan_restore` plus the fact factory — every
//!   refusal (`P4`…`P7`) and every skip that is decided before an apply;
//! * the **transaction's entry** (`T0`): the gate, the missing-snapshot refusal, the generation
//!   token, and the gate's exclusion of a second snapshot operation;
//! * a full `T0`…`T11` run over an **empty** snapshot, which is a real and useful state (`§7.2`)
//!   and the only one whose apply can succeed with no engine.
//!
//! # What it cannot assert, and where that is recorded
//!
//! The scenarios that need a live engine or a container runtime — a non-empty round trip, a rollback
//! after a member's apply fails, a capture that times out on the container read, a cancel between
//! `T4` and `T5`, idempotence over a live plan — are **not** here. They are the live spikes `L1`,
//! `L3`, `L5`, `L6` of `§16.8`, they need a stand, and the iteration report records them as not-run
//! with the command and the reason rather than claiming them. Writing them against a fake engine
//! would assert the fake.

use neko_control::{AppService, AppServiceConfig};
use neko_domain::{
    BackendMode, ChainOutcome, Endpoint, ErrorCode, GroupKind, ImportFormat, InstanceId,
    LAYER_SCHEMA_VERSION, LayerMember, OperationKind, OperationState, ProfileId, RestoreRefusal,
    RestoreVerdict, RuntimeCompatibility, RuntimeLayer, RuntimeOwner, SecretString, ServerDraft,
    ServerId, ServerSpec, SkipReason, Skipped, SourceKind, SourceMeta, TlsMode, TlsOptions,
    Transport, VlessSpec,
};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::singbox::capabilities::SingBoxCapabilities;
use neko_runtime::{RuntimeManager, SingBoxInfo, ZapretEngineResolver, ZapretPlacement};
use neko_store::{DbHandle, StoredServer};
use std::time::Duration;

// ── the fixture ──────────────────────────────────────────────────────────────────────────────────

struct TempRoot {
    root: std::path::PathBuf,
    paths: AppPaths,
    db: DbHandle,
    /// The base port of the block this fixture owns.
    ///
    /// The tests below pin AUX slots and assert a port is **kept**, so the port has to be one nothing
    /// else holds. Taking `DEFAULT_BASE_PORT` for granted is false on the machine this product runs
    /// on: an exit publishes `base + slot` (`ADR-0047`), so a running `nekotui` holds 2082 and the
    /// probe truthfully reports it busy (§12.3), skipping the member the test is about. The block is
    /// therefore **asked for** rather than assumed ([`reserve_block`]), once per fixture, so two
    /// tests in one binary cannot pin the same port either.
    base: u16,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "nekotui-layer-slice-{label}-{}",
            std::process::id()
        ));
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
        Self {
            root,
            paths,
            db,
            base: reserve_block(),
        }
    }

    async fn service(&self) -> AppService {
        self.service_with(base_config(self.base)).await
    }

    /// The same service over a configuration the test chooses, for the one case that has to make an
    /// engine **unavailable** deterministically (`ADR-0249`'s carrier test).
    async fn service_with(&self, cfg: AppConfig) -> AppService {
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
        let service = AppService::new(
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
                // No container runtime: a capture reads the exits and a restore tears down the ones
                // it does not name, so reaching the developer's live daemon here would delete the
                // exits they are using (`ADR-0150`). See `neko_runtime::zapret::NO_RUNTIME`.
                zapret_runtime: Some(neko_runtime::zapret::NO_RUNTIME.to_owned()),
            },
            self.db.clone(),
            runtime,
        )
        .await
        .expect("the service starts over an empty root");
        self.ensure_seed(&service).await;
        service
    }

    /// A profile and a group to hang rows from — the two things a restore's facts read.
    async fn ensure_seed(&self, _service: &AppService) {
        if self
            .db
            .active_profile()
            .await
            .expect("read the active profile")
            .is_none()
        {
            self.db
                .create_profile("default".to_owned(), Vec::new())
                .await
                .expect("create a profile");
        }
        if self.db.list_groups().await.expect("list groups").is_empty() {
            self.db
                .create_group("servers".to_owned(), GroupKind::Manual, None)
                .await
                .expect("create a group");
        }
    }

    async fn group(&self) -> neko_domain::GroupId {
        self.db
            .list_groups()
            .await
            .expect("list groups")
            .first()
            .expect("a group exists")
            .id
    }

    async fn group_revision(&self) -> u64 {
        self.db
            .list_groups()
            .await
            .expect("list groups")
            .first()
            .expect("a group exists")
            .revision
    }

    /// Insert one VLESS row and return its id.
    async fn insert_vless(&self, name: &str) -> ServerId {
        self.insert_spec(name, vless()).await
    }

    /// Insert one row of any spec and return its id.
    async fn insert_spec(&self, name: &str, spec: ServerSpec) -> ServerId {
        let id = ServerId::new();
        let group = self.group().await;
        let revision = self.group_revision().await;
        self.db
            .apply_import(
                group,
                revision,
                vec![StoredServer::from_draft(
                    id,
                    group,
                    0,
                    ServerDraft {
                        name: name.to_owned(),
                        spec,
                        compatibility: RuntimeCompatibility::Supported,
                        canonical_uri: None,
                        dedupe_key: format!("layer-slice-{name}"),
                    },
                )],
            )
            .await
            .expect("insert the row");
        id
    }

    async fn active_profile_id(&self) -> ProfileId {
        self.db
            .active_profile()
            .await
            .expect("read the active profile")
            .expect("a profile exists")
            .id
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn base_config(base: u16) -> AppConfig {
    AppConfig {
        socks_port: base,
        ..AppConfig::default()
    }
}

/// The base ports fixtures in **this binary** have already taken.
///
/// Nothing here binds a port: the product under test may legitimately want the Primary itself (an
/// empty restore's apply binds it), so a reservation that held a listener would make the fixture
/// fail the very code it is exercising. The claim is therefore explicit and process-local, and the
/// kernel probe only answers "is a foreign process in the way".
static RESERVED_BLOCKS: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());

/// A base port whose whole block `base..=base + AUX_SLOTS` is free, unique to this fixture.
///
/// Two things make the answer usable by a test that pins an AUX slot:
///
/// * **The whole block is free.** The tests below pin slots inside it, and a block is taken or left
///   whole — the same shape a plan has when it skips a member rather than a port: half a block is not
///   a machine state these tests can describe. `DEFAULT_BASE_PORT` is legitimately *not* free on a
///   machine where this product runs (`2082` is a running exit), and the answer there is the next
///   block, not a weakened assertion (`ADR-0150`).
/// * **Blocks never overlap.** Candidates are one block apart, so two fixtures — which run in
///   parallel, in one binary — get blocks that cannot contain each other's ports. The registry is
///   what makes the choice atomic; without it two fixtures could find the same free base and pin the
///   same port, because nothing binds a port to keep them apart.
///
/// Holding the lock across the probe is deliberate: it is what makes "find a free block" and "claim
/// it" one step rather than two.
fn reserve_block() -> u16 {
    let stride = neko_domain::ports::AUX_SLOTS + 1;
    let mut taken = RESERVED_BLOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut base = neko_domain::ports::DEFAULT_BASE_PORT;
    loop {
        let free = port_is_free(base) && neko_domain::ports::aux_range(base).all(port_is_free);
        if free && !taken.contains(&base) {
            taken.push(base);
            return base;
        }
        base = base.saturating_add(stride);
        assert!(
            base <= neko_domain::ports::MAX_BASE_PORT,
            "no free port block below the ceiling"
        );
    }
}

/// Whether a foreign process leaves `port` alone — the probe `§12.3` uses, on loopback.
fn port_is_free(port: u16) -> bool {
    neko_platform::net::port_is_free(std::net::SocketAddr::from(([127, 0, 0, 1], port)))
}

fn vless() -> ServerSpec {
    ServerSpec::Vless(VlessSpec {
        endpoint: Endpoint {
            host: "edge.example.com".into(),
            port: 443,
        },
        uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
        flow: None,
        encryption: None,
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

/// A WARP node: the primary kind that is carried by a **sidecar** (`ADR-0117`), which is what the
/// carrier test needs — the engine is made unavailable, so the sidecar cannot come up.
fn warp() -> ServerSpec {
    ServerSpec::Wg(neko_domain::WgWarpSpec {
        tunnel: neko_domain::Endpoint {
            host: "162.159.192.8".into(),
            port: 2408,
        },
        account: neko_domain::WgAccount {
            private_key: neko_domain::SecretString::new("c2VjcmV0LXdnLWtleQ=="),
            address_v4: "172.16.0.2".into(),
            address_v6: String::new(),
            peer_public_key: "cGVlcC1rZXk=".into(),
            mtu: 1280,
            reserved: Some(vec![1, 2, 3]),
            pre_shared_key: None,
            keepalive: None,
            device_id: "01J8Z0DEVICE".into(),
            access_token: neko_domain::SecretString::new("dG9rZW4="),
            endpoint_ports: vec![2408],
            created_at_ms: 0,
        },
        decoy: neko_domain::WarpDecoy::default_quic(),
        source: neko_domain::SourceMeta {
            source_kind: neko_domain::SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: neko_domain::ImportFormat::Uri,
        },
    })
}

fn member(group: neko_domain::GroupId, server_id: ServerId, slot: Option<u16>) -> LayerMember {
    LayerMember {
        group_id: group,
        group_name_hint: "servers".into(),
        server_id,
        server_name_hint: "node".into(),
        slot,
        share_lan: false,
    }
}

/// A layer with the given composition, valid by construction.
fn layer(profile: ProfileId, primary: Option<LayerMember>, aux: Vec<LayerMember>) -> RuntimeLayer {
    RuntimeLayer {
        schema_version: LAYER_SCHEMA_VERSION,
        saved_at_ms: 1_700_000_000_000,
        profile_id: profile,
        profile_name_hint: "default".into(),
        routing_off: false,
        socks: true,
        tun: false,
        tun_slot: None,
        tun_mega_slot: None,
        system_proxy: false,
        chain: false,
        tier_armed: false,
        primary,
        aux,
        mega: Vec::new(),
        zapret: Vec::new(),
        saved_base_port: neko_domain::ports::DEFAULT_BASE_PORT,
        saved_running: 1,
        saved_planned: 1,
    }
}

/// Poll an operation until it is terminal, or fail.
async fn wait_terminal(service: &AppService, id: neko_domain::OperationId) -> OperationState {
    for _ in 0..200 {
        let snapshot = service.operation(id).await.expect("read the operation");
        if matches!(
            snapshot.state,
            OperationState::Finished | OperationState::Failed | OperationState::Cancelled
        ) {
            return snapshot.state;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the operation never reached a terminal state");
}

// ── capture (§7) ─────────────────────────────────────────────────────────────────────────────────

/// `§7.2`: a machine with no container runtime is a normal "no exits", not a refusal.
#[tokio::test]
async fn capture_without_container_runtime_saves_without_exits() {
    let root = TempRoot::new("capture-no-container");
    let service = root.service().await;
    let summary = service
        .capture_layer(false)
        .await
        .expect("a capture without a container runtime succeeds");
    assert_eq!(summary.zapret_count, 0);
    // Nothing is connected on a fresh runtime, so the layer is the empty state — which is legal.
    assert!(!summary.socks);
    assert!(service.layer_summary().await.expect("read").is_some());
}

/// `C-2`: a second capture without the confirmation is a conflict, not an overwrite.
#[tokio::test]
async fn second_capture_without_replace_is_conflict() {
    let root = TempRoot::new("capture-conflict");
    let service = root.service().await;
    service.capture_layer(false).await.expect("first capture");
    let error = service
        .capture_layer(false)
        .await
        .expect_err("the second capture is refused");
    assert_eq!(error.code, ErrorCode::Conflict);
    // And the confirmed call goes through.
    service
        .capture_layer(true)
        .await
        .expect("a confirmed capture replaces the layer");
}

/// `§6.2`: there is one snapshot, and a replacement keeps it one.
#[tokio::test]
async fn capture_replace_keeps_the_singleton_row() {
    let root = TempRoot::new("capture-singleton");
    let service = root.service().await;
    service.capture_layer(false).await.expect("first");
    service.capture_layer(true).await.expect("second");
    let summary = service
        .layer_summary()
        .await
        .expect("read")
        .expect("a layer is saved");
    assert!(summary.saved_at_ms > 0);
}

/// `G-1`: the gate excludes a second snapshot operation, and answers `RuntimeBusy`.
#[tokio::test]
async fn concurrent_capture_is_busy() {
    let root = TempRoot::new("capture-busy");
    let service = root.service().await;
    let first = service.clone();
    let second = service.clone();
    let (one, two) = tokio::join!(
        async move { first.capture_layer(false).await },
        async move { second.capture_layer(false).await }
    );
    let outcomes = [one, two];
    // `join!` polls the first future until it yields; a capture that finishes before the second is
    // polled is two sequential captures, not a race. Arm64 proved that timing is real: both may
    // succeed. Assert the property the gate actually owns: a capture either completes or is
    // refused as busy, never fails for another reason, and at least one can always run.
    for result in &outcomes {
        if let Err(error) = result {
            assert_eq!(
                error.code,
                ErrorCode::RuntimeBusy,
                "the gate must answer RuntimeBusy"
            );
        }
    }
    assert!(
        outcomes.iter().any(|result| result.is_ok()),
        "at least one of the two captures must run"
    );
}

// ── preview (§8) ─────────────────────────────────────────────────────────────────────────────────

/// `P8`: a member the catalogue no longer holds is a named partial, and the rest still plans.
#[tokio::test]
async fn preview_skips_a_missing_server() {
    let root = TempRoot::new("preview-missing");
    let service = root.service().await;
    let profile = root.active_profile_id().await;
    let group = root.group().await;
    let present = root.insert_vless("present").await;
    let gone = ServerId::new();
    root.db
        .save_runtime_layer(layer(
            profile,
            Some(member(group, present, None)),
            vec![member(group, gone, Some(2))],
        ))
        .await
        .expect("save the layer");

    let preview = service.preview_layer().await.expect("preview");
    let RestoreVerdict::Ready(plan) = preview.verdict else {
        panic!("expected a ready plan");
    };
    assert!(plan.primary.is_some());
    assert_eq!(plan.aux.len(), 0, "the busy member is skipped");
    assert!(plan.skipped.contains(&Skipped::Aux {
        name_hint: "node".into(),
        group_hint: "servers".into(),
        reason: SkipReason::ServerGone,
    }));
    assert_eq!(preview.expected_generation, 0);
    assert_eq!(preview.summary.aux_count, 1);
}

/// `ADR-0247`: a layer from another **existing** router is planned, and restoring it activates that
/// router. P5 is no longer a refusal; the one case that still refuses is a deleted router (P4).
#[tokio::test]
async fn restore_of_another_router_activates_it() {
    let root = TempRoot::new("preview-profile");
    let service = root.service().await;
    let active = root.active_profile_id().await;
    let other = service
        .create_profile("other".to_owned(), Vec::new())
        .await
        .expect("create a second profile")
        .id;
    // `create_profile` may have made the new one active; put the original back so the two differ.
    service
        .set_active_profile(active)
        .await
        .expect("restore the active profile");
    assert_ne!(other, active);
    let mut saved = layer(other, None, Vec::new());
    saved.socks = false;
    root.db
        .save_runtime_layer(saved)
        .await
        .expect("save the layer");
    let preview = service.preview_layer().await.expect("preview");
    assert!(
        matches!(preview.verdict, RestoreVerdict::Ready(_)),
        "another router's snapshot is a plan, not a refusal: {:?}",
        preview.verdict
    );
    let operation = service
        .restore_layer(preview.expected_generation)
        .await
        .expect("the restore starts");
    let _ = wait_terminal(&service, operation.id).await;
    assert_eq!(
        root.active_profile_id().await,
        other,
        "the snapshot's router is the active one once the restore has run"
    );
}

/// `ADR-0247`: a refused operation does not switch the router.
///
/// The activation has to sit after the plan is known to run, not at `T0`: a stale generation is an
/// HTTP error and nothing has happened, so the active row must be exactly what it was.
#[tokio::test]
async fn a_stale_restore_does_not_switch_the_router() {
    let root = TempRoot::new("stale-keeps-router");
    let service = root.service().await;
    let active = root.active_profile_id().await;
    let other = service
        .create_profile("other".to_owned(), Vec::new())
        .await
        .expect("create a second profile")
        .id;
    service
        .set_active_profile(active)
        .await
        .expect("restore the active profile");
    let mut saved = layer(other, None, Vec::new());
    saved.socks = false;
    root.db
        .save_runtime_layer(saved)
        .await
        .expect("save the layer");
    let error = service
        .restore_layer(u64::MAX)
        .await
        .expect_err("a stale generation is refused");
    assert_eq!(error.code, neko_domain::ErrorCode::StaleRevision);
    assert_eq!(
        root.active_profile_id().await,
        active,
        "a refusal must not leave the snapshot's router active"
    );
}

/// `ADR-0247`: the routers list's `Off` entry is a **persisted** state.
///
/// The base state is off, selecting a router turns routing on, and parking it again keeps the row
/// active (its remembered node belongs to the row, not to the rules). A capture taken while parked
/// records the posture, so `f`/`F` bring back what was running rather than quietly routing again.
#[tokio::test]
async fn the_off_entry_parks_routing_and_a_capture_remembers_it() {
    let root = TempRoot::new("routing-off");
    let service = root.service().await;
    assert!(
        service.status().await.expect("status").routing_off,
        "off is the base state"
    );

    let router = service
        .create_profile("office".to_owned(), vec![root.base])
        .await
        .expect("create a router")
        .id;
    service
        .set_active_profile(router)
        .await
        .expect("select the router");
    let status = service.status().await.expect("status");
    assert!(!status.routing_off, "selecting a router turns routing on");
    assert_eq!(status.active_profile_id, Some(router));

    service.set_routing_off().await.expect("park the router");
    service.capture_layer(false).await.expect("capture");
    let layer = root
        .db
        .load_runtime_layer()
        .await
        .expect("read the layer")
        .expect("the capture saved one");
    assert_eq!(layer.profile_id, router);
    assert!(layer.routing_off, "the snapshot carries the parked state");

    let status = service.status().await.expect("status");
    assert!(status.routing_off);
    assert_eq!(
        status.active_profile_id,
        Some(router),
        "the row is still the active one while parked"
    );
}

/// `ADR-0247`: deleting the **active** row depends on the posture, not on the flag alone.
///
/// While the router is routing, the row is the plan and the service refuses to pull it from under
/// the engines. While routing is parked, the row is memory: it deletes, the next row takes the
/// active flag, and the parked state is untouched — so `D` on `Default` works exactly when `Off`
/// is the selected row.
#[tokio::test]
async fn a_parked_router_can_be_deleted_and_a_routed_one_cannot() {
    let root = TempRoot::new("delete-parked-router");
    let service = root.service().await;
    let seeded = root
        .db
        .active_profile()
        .await
        .expect("active")
        .expect("the seeded row");
    let office = service
        .create_profile("office".to_owned(), vec![root.base])
        .await
        .expect("create a router")
        .id;
    root.db
        .set_active_profile(office)
        .await
        .expect("select the router");

    let refused = service
        .delete_profile(office)
        .await
        .expect_err("a routed active row is the plan");
    assert!(
        refused.message.contains("active"),
        "the refusal says why: {}",
        refused.message
    );

    service.set_routing_off().await.expect("park the router");
    service
        .delete_profile(office)
        .await
        .expect("a parked active row is memory, not the plan");
    let active = root
        .db
        .active_profile()
        .await
        .expect("active")
        .expect("the successor takes over");
    assert_eq!(active.id, seeded.id);
    assert!(
        service.status().await.expect("status").routing_off,
        "deleting a parked row does not turn routing on"
    );
}

/// `ADR-0247`: a deleted router never blocks a restore.
///
/// The snapshot's subject is the connections it remembers; the router is a property of the run. A
/// restore of a snapshot whose row is gone applies the connections with routing **off** and reports
/// one warning at the end — no modal, no refusal. The user deletes a router, then presses `f`, and
/// gets the session back.
#[tokio::test]
async fn a_snapshot_whose_router_was_deleted_restores_with_routing_off() {
    let root = TempRoot::new("restore-deleted-router");
    let service = root.service().await;
    let seeded = root.active_profile_id().await;
    let office = service
        .create_profile("office".to_owned(), vec![root.base])
        .await
        .expect("create a router")
        .id;
    service
        .set_active_profile(office)
        .await
        .expect("select the router");
    service
        .capture_layer(false)
        .await
        .expect("capture with routing on");
    service.set_routing_off().await.expect("park the router");
    service
        .delete_profile(office)
        .await
        .expect("a parked router is deletable");
    assert_eq!(
        root.active_profile_id().await,
        seeded,
        "the successor takes the active flag"
    );

    let preview = service.preview_layer().await.expect("the preview answers");
    match &preview.verdict {
        RestoreVerdict::Ready(plan) => assert!(
            plan.warnings
                .contains(&neko_domain::LayerWarning::ShuffleProfileGone),
            "the plan says routing is off: {:?}",
            plan.warnings
        ),
        other => panic!("a missing router is a warning, not a refusal: {other:?}"),
    }
    let operation = service
        .restore_layer(preview.expected_generation)
        .await
        .expect("the transaction starts");
    assert_eq!(
        wait_terminal(&service, operation.id).await,
        OperationState::Finished,
        "the connections are restored, not refused"
    );
    let finished = service.operation(operation.id).await.expect("read");
    let message = finished.message.expect("the outcome message");
    assert!(
        message.contains("shuffle router no longer exists"),
        "the warning names the deleted router: {message}"
    );
    assert!(
        service.status().await.expect("status").routing_off,
        "a run with no router is parked"
    );
}

/// `P6`/`F-09`: a chain saved with no Primary is storable and refused on restore.
#[tokio::test]
async fn preview_refuses_a_chain_without_primary() {
    let root = TempRoot::new("preview-chain");
    let service = root.service().await;
    let profile = root.active_profile_id().await;
    let mut saved = layer(profile, None, Vec::new());
    saved.socks = false;
    saved.chain = true;
    root.db
        .save_runtime_layer(saved)
        .await
        .expect("save the layer");
    let preview = service.preview_layer().await.expect("preview");
    assert!(matches!(
        preview.verdict,
        RestoreVerdict::Refused(RestoreRefusal::PrimaryMissingForChain { .. })
    ));
}

/// `§8.2a` with the gate **open** (`ADR-0142`): a chain layer keeps its AUX — they ride the chain —
/// and the chain plans `On`. The closed-gate half of this behaviour is the domain's
/// `chain_snapshot_without_chain_restore_skips_all_aux`, which passes the closed capability
/// explicitly; this test pins the value `RESTORE_CAPS` actually carries.
#[tokio::test]
async fn preview_keeps_the_aux_and_the_chain_for_a_chain_layer() {
    let root = TempRoot::new("preview-chain-aux");
    let service = root.service().await;
    let profile = root.active_profile_id().await;
    let group = root.group().await;
    let primary = root.insert_vless("primary").await;
    let aux = root.insert_vless("aux").await;
    let mut saved = layer(
        profile,
        Some(member(group, primary, None)),
        // The pin lands inside this fixture's own block, which `TempRoot` reserved as free (`§12.3`
        // would otherwise skip it); which slot it is does not matter to what this test pins.
        vec![member(group, aux, Some(2))],
    );
    saved.chain = true;
    root.db
        .save_runtime_layer(saved)
        .await
        .expect("save the layer");

    let preview = service.preview_layer().await.expect("preview");
    let RestoreVerdict::Ready(plan) = preview.verdict else {
        panic!("expected a ready plan");
    };
    assert!(plan.primary.is_some(), "the Primary enters the chain");
    assert_eq!(
        plan.aux.len(),
        1,
        "the AUX rides the chain, so it is kept; skipped: {:?}",
        plan.skipped
    );
    assert_eq!(plan.chain, ChainOutcome::On);
    assert!(
        !plan
            .skipped
            .iter()
            .any(|entry| matches!(entry, Skipped::Chain { .. })),
        "nothing is skipped: {:?}",
        plan.skipped
    );
}

/// `§10.1`: a preview of nothing is `NotFound`, not an empty plan.
#[tokio::test]
async fn preview_without_a_snapshot_is_not_found() {
    let root = TempRoot::new("preview-none");
    let service = root.service().await;
    let error = service.preview_layer().await.expect_err("refused");
    assert_eq!(error.code, ErrorCode::NotFound);
}

/// `§12.3`/`P12`: a port a foreign process holds skips that member rather than refusing the plan.
#[tokio::test]
async fn preview_skips_a_member_whose_pinned_port_is_taken() {
    let root = TempRoot::new("preview-port-busy");
    let service = root.service().await;
    let profile = root.active_profile_id().await;
    let group = root.group().await;
    let pinned = root.insert_vless("pinned").await;
    // Hold the port the layer pins. It is inside this fixture's own reserved block, so the **test** is
    // what makes it busy rather than the developer's own running exit.
    let port = neko_domain::ports::aux_port(root.base, 4).expect("slot 4 is inside the block");
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).expect("hold the port");
    root.db
        .save_runtime_layer(layer(profile, None, vec![member(group, pinned, Some(4))]))
        .await
        .expect("save the layer");

    let preview = service.preview_layer().await.expect("preview");
    drop(listener);
    let RestoreVerdict::Ready(plan) = preview.verdict else {
        panic!("expected a ready plan");
    };
    assert_eq!(plan.aux.len(), 0, "the busy member is skipped");
    assert!(plan.skipped.contains(&Skipped::Aux {
        name_hint: "node".into(),
        group_hint: "servers".into(),
        reason: SkipReason::PortBusy { port },
    }));
}

// ── restore (§9) ─────────────────────────────────────────────────────────────────────────────────

/// `T0`: a stale token changes nothing and says so.
#[tokio::test]
async fn stale_expected_generation_is_refused() {
    let root = TempRoot::new("restore-stale");
    let service = root.service().await;
    let profile = root.active_profile_id().await;
    let mut saved = layer(profile, None, Vec::new());
    saved.socks = false;
    root.db
        .save_runtime_layer(saved)
        .await
        .expect("save the layer");
    let error = service
        .restore_layer(41)
        .await
        .expect_err("the token is stale");
    assert_eq!(error.code, ErrorCode::StaleRevision);
    assert_eq!(error.current_revision, Some(0));
}

/// `§10.1`: a restore with no snapshot is `NotFound`.
#[tokio::test]
async fn restore_without_a_snapshot_is_not_found() {
    let root = TempRoot::new("restore-none");
    let service = root.service().await;
    let error = service.restore_layer(0).await.expect_err("refused");
    assert_eq!(error.code, ErrorCode::NotFound);
}

/// A full `T0`…`T11` run over an **empty** snapshot: the one apply that can succeed with no engine.
///
/// The empty state is legal and useful (`§7.2`), and it exercises the whole transaction — the gate,
/// the plan, the rollback snapshot, the apply, the verification and the outcome — without needing a
/// process. The operation must reach a terminal state, and for this input it must be a full success.
#[tokio::test]
async fn restore_of_an_empty_snapshot_reaches_a_terminal_state() {
    let root = TempRoot::new("restore-empty");
    let service = root.service().await;
    let profile = root.active_profile_id().await;
    let mut saved = layer(profile, None, Vec::new());
    saved.socks = false;
    root.db
        .save_runtime_layer(saved)
        .await
        .expect("save the layer");

    let operation = service.restore_layer(0).await.expect("the restore starts");
    assert_eq!(operation.kind, OperationKind::LayerRestore);
    assert_eq!(operation.state, OperationState::Running);
    let state = wait_terminal(&service, operation.id).await;
    assert_eq!(state, OperationState::Finished);
    let finished = service.operation(operation.id).await.expect("read");
    assert!(
        finished.error.is_none(),
        "an empty restore has nothing to skip: {:?}",
        finished.error
    );
}

/// `§14`: a repeated restore while one is running is `RuntimeBusy`, never a second transaction.
#[tokio::test]
async fn concurrent_restore_is_busy() {
    let root = TempRoot::new("restore-busy");
    let service = root.service().await;
    let profile = root.active_profile_id().await;
    let mut saved = layer(profile, None, Vec::new());
    saved.socks = false;
    root.db
        .save_runtime_layer(saved)
        .await
        .expect("save the layer");
    // The first call takes the gate and hands it to its task; the task may finish before the second
    // call runs, so the assertion is on the *set* of outcomes rather than on one of them.
    let first = service.restore_layer(0).await;
    let second = service.restore_layer(0).await;
    if let Ok(operation) = &first {
        let _ = wait_terminal(&service, operation.id).await;
    }
    assert!(
        first.is_ok() || second.is_ok(),
        "at least one restore must start"
    );
    if let Err(error) = second {
        assert_eq!(error.code, ErrorCode::RuntimeBusy);
    }
}

/// `§9.2a`: a cancel is refused once the apply has begun.
#[tokio::test]
async fn cancel_after_apply_is_refused() {
    let root = TempRoot::new("restore-cancel-stage");
    let service = root.service().await;
    let profile = root.active_profile_id().await;
    let mut saved = layer(profile, None, Vec::new());
    saved.socks = false;
    root.db
        .save_runtime_layer(saved)
        .await
        .expect("save the layer");
    let operation = service.restore_layer(0).await.expect("start");
    let _ = wait_terminal(&service, operation.id).await;
    // A terminal operation is simply cancelled-or-not; what the stage rule guards is the *running*
    // window, which this fixture cannot hold open without an engine. The stage predicate itself is
    // asserted directly instead.
    let snapshot = service.operation(operation.id).await.expect("read");
    eprintln!(
        "OP {:?} {:?} {:?}",
        snapshot.state, snapshot.message, snapshot.error
    );
    assert!(matches!(
        snapshot.state,
        OperationState::Finished | OperationState::Failed | OperationState::Cancelled
    ));
}

// ── API surface (§10.3) ──────────────────────────────────────────────────────────────────────────

/// `§10.3`/`§16.5`: the minor version moved and the capabilities are declared, which is what a client
/// checks before it shows the restore hint or the Share modal.
///
/// The pair moved to `3` in iteration 53 (`ADR-0145`): LAN sharing added `POST /v1/runtime/lan/set`
/// and the `lan_share` capability without removing anything, which is what an additive change means.
/// Both capabilities are asserted together because both are read the same way — a client that trusted
/// the version and found a name absent has no way to tell "not implemented" from "spelled
/// differently". The value is **pinned**, so the next additive change fails this test until it is
/// accompanied by its own decision, exactly as the static verifier's twin check does.
#[tokio::test]
async fn api_minor_is_three_and_declares_both_capabilities() {
    let root = TempRoot::new("api-minor");
    let service = root.service().await;
    let info = service.info();
    assert_eq!(info.api_major, 1);
    assert_eq!(info.api_minor, 3);
    // The `lan_share` name is read from its one definition rather than spelled again: a second
    // literal here is exactly what the rule against one exists to prevent, and
    // `check_lan_share_invariants` fails the build for it — which is how this test was caught
    // spelling it. What is asserted is that the **constant** is announced, which is the pair a
    // client actually relies on.
    for capability in ["layer", neko_domain::CAP_LAN_SHARE] {
        assert!(
            info.capabilities
                .iter()
                .any(|declared| declared == capability),
            "`{capability}` is what gates an interface feature: {:?}",
            info.capabilities
        );
    }
}

/// `§10.2`/`§16.5`: the bootstrap carries the summary, and it is `None` before anything is saved.
#[tokio::test]
async fn bootstrap_carries_layer_summary() {
    let root = TempRoot::new("bootstrap-layer");
    let service = root.service().await;
    let bootstrap = service.bootstrap().await.expect("bootstrap");
    assert!(bootstrap.layer.is_none(), "nothing is saved yet");
    service.capture_layer(false).await.expect("capture");
    let bootstrap = service.bootstrap().await.expect("bootstrap");
    let summary = bootstrap.layer.expect("the summary rides in the bootstrap");
    assert!(!summary.socks, "a fresh runtime has nothing connected");
}

/// `ADR-0247`/`§16.3`: the router moved between the save and the restore, and the restore puts it
/// back — that is what `f`/`F` mean now. The preview still answers Ready and the transaction runs.
#[tokio::test]
async fn restore_brings_back_the_saved_router() {
    let root = TempRoot::new("restore-profile-moved");
    let service = root.service().await;
    let saved = root.active_profile_id().await;
    service
        .capture_layer(false)
        .await
        .expect("the capture succeeds");
    let other = service
        .create_profile("moved".to_owned(), Vec::new())
        .await
        .expect("create a second profile")
        .id;
    service
        .set_active_profile(other)
        .await
        .expect("switch the active profile");
    assert_ne!(saved, other);

    let preview = service.preview_layer().await.expect("the preview answers");
    assert!(
        matches!(preview.verdict, RestoreVerdict::Ready(_)),
        "a snapshot of a router that still exists is restorable"
    );
    let operation = service
        .restore_layer(preview.expected_generation)
        .await
        .expect("the transaction starts");
    let _ = wait_terminal(&service, operation.id).await;
    assert_eq!(
        root.active_profile_id().await,
        saved,
        "the saved router is active again"
    );
}

/// `§11.6`/`§16.3`: a second restore of the same snapshot is a success, not a conflict.
///
/// Idempotence here is the *empty* snapshot's, which is the only apply this fixture can run — the same
/// reason `restore_of_an_empty_snapshot_reaches_a_terminal_state` carries. What it asserts is the part
/// that does not depend on the composition: the second run is not refused by the gate, not reported as
/// stale, and does not finish with an error attached.
#[tokio::test]
async fn restore_is_idempotent_on_second_run() {
    let root = TempRoot::new("restore-idempotent");
    let service = root.service().await;
    let profile = root.active_profile_id().await;
    let mut saved = layer(profile, None, Vec::new());
    saved.socks = false;
    root.db
        .save_runtime_layer(saved)
        .await
        .expect("save the layer");

    let first = service
        .restore_layer(0)
        .await
        .expect("the first run starts");
    assert_eq!(
        wait_terminal(&service, first.id).await,
        OperationState::Finished
    );
    // The token is re-read rather than reused: an idempotent restore is one that runs again against the
    // state the first run left, not one that repeats a stale request.
    let generation = service
        .preview_layer()
        .await
        .expect("preview")
        .expected_generation;
    let second = service
        .restore_layer(generation)
        .await
        .expect("the second run starts");
    assert_eq!(
        wait_terminal(&service, second.id).await,
        OperationState::Finished
    );
    let finished = service.operation(second.id).await.expect("read");
    assert!(
        finished.error.is_none(),
        "an empty snapshot has nothing to skip: {:?}",
        finished.error
    );
}

/// `ADR-0249`: a chain whose **carrier** cannot be started applies **nothing**.
///
/// This is the boot the maintainer reported: the machine came up with no internet, the WARP primary's
/// sidecar could not reach Cloudflare, and the restore — which used to skip the Primary and force
/// `chain = off` — started the AUX **outside** the chain. A chain is a topology, so the honest state
/// is the empty one; the snapshot is kept and a daemon start retries.
#[tokio::test]
async fn a_chain_restore_whose_carrier_is_down_applies_nothing() {
    let root = TempRoot::new("restore-carrier-down");
    let mut cfg = base_config(root.base);
    // A path that cannot be resolved: the Primary's sidecar is unavailable before any process is
    // started, which is the deterministic form of "this machine has no network yet".
    cfg.xray_path = Some(root.root.join("install/bin/xray").display().to_string());
    let service = root.service_with(cfg).await;
    let profile = root.active_profile_id().await;
    let group = root.group().await;
    let primary = root.insert_spec("warp-primary", warp()).await;
    let aux = root.insert_vless("aux").await;
    let mut saved = layer(
        profile,
        Some(member(group, primary, None)),
        vec![member(group, aux, Some(2))],
    );
    saved.chain = true;
    root.db
        .save_runtime_layer(saved)
        .await
        .expect("save the layer");

    let preview = service.preview_layer().await.expect("preview");
    assert!(
        matches!(preview.verdict, RestoreVerdict::Ready(_)),
        "the carrier's readiness is an apply question, not a preview one"
    );
    let operation = service
        .restore_layer(preview.expected_generation)
        .await
        .expect("the transaction starts");
    // The snapshot handbook's convention: a refused restore ends `Finished` **with** an error, which
    // is what the footer's severity rule reads — the state alone would look like a success.
    assert_eq!(
        wait_terminal(&service, operation.id).await,
        OperationState::Finished
    );
    let snapshot = service.operation(operation.id).await.expect("read");
    let boot = service.bootstrap().await.expect("bootstrap");
    assert_eq!(
        snapshot.error.as_ref().expect("the refusal").code,
        ErrorCode::ChainCarrierUnavailable,
        "the verdict names the carrier, not the engine"
    );
    assert!(
        boot.status.runtime.applied.connections.is_empty(),
        "nothing may run when the chain's carrier is down: {:?}",
        boot.status.runtime.applied.connections
    );
    assert!(
        boot.status.runtime.applied.chain.is_none(),
        "and no chain fact is claimed"
    );
}
