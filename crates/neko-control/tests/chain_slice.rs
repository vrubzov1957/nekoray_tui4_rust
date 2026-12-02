//! The chain slice — the `AppService` harness `neko-control/tests/` did not have (handbook §3.4).
//!
//! # What this file is, and why it did not exist before
//!
//! `warp_slice.rs` drives `WarpAcquire` and the sidecar actor directly and `zapret_slice.rs` drives
//! `ZapretService`; neither goes through `AppService`. Chain's PR A exit criterion (§3.4) and PR B's
//! API exit (§3.5) are both about the **service's** answers — is the mode a plan or a fact, does a
//! stale command change anything, does an AUX connect without an applied chain — so this file builds
//! the real service over a private application root and a real coordinator, and asks it.
//!
//! # What it never does
//!
//! It never starts an engine and never reaches the network. Both resolvers point at an empty install
//! root, so "the engine is not installed" is the answer under test rather than an accident of the
//! machine. Every plan here is a **plan**: enabling chain with no Primary applies nothing
//! (`S-A`/`CD-15`), so no sing-box process is ever spawned, and the one test that needs a catalogue
//! row inserts it through the store because the pre-flight reads each member's **spec** from the
//! database — which is the point: the refusal is decided from stored facts, not from a claim.
//!
//! # What it deliberately cannot assert
//!
//! "Enable with a Primary connected" needs a **running** Primary, and that needs an engine. The
//! handbook's §3.5 lists it; it is exercised instead at the level below — `chain_golden.rs` proves the
//! compiler, and the coordinator's own `epoch` bookkeeping is covered there too. The gap is named in
//! the iteration report rather than papered over with a fake engine.
//!
//! One test here is about the service's boot repair rather than chain (`ADR-0263`). It lives in this
//! file because this is where the real `AppService` fixture is: a persisted `running` status and a
//! second start are the whole scenario, and duplicating the fixture for one assertion would be worse
//! than the naming mismatch.

use neko_control::{AppService, AppServiceConfig};
use neko_domain::{
    BackendMode, Endpoint, ErrorCode, GroupKind, ImportFormat, InstanceId, RuntimeCompatibility,
    RuntimeOwner, SecretString, ServerDraft, ServerId, ServerSpec, SourceKind, SourceMeta,
    TestStatus, TlsMode, TlsOptions, Transport, VlessSpec,
};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::singbox::capabilities::SingBoxCapabilities;
use neko_runtime::{RuntimeManager, SingBoxInfo, ZapretEngineResolver, ZapretPlacement};
use neko_store::{DbHandle, StoredServer};

// ── the fixture ──────────────────────────────────────────────────────────────────────────────────

/// A private application root, the database inside it, and the two resolver roots.
struct TempRoot {
    root: std::path::PathBuf,
    paths: AppPaths,
    db: DbHandle,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "nekotui-chain-slice-{label}-{}",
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
        Self { root, paths, db }
    }

    /// The real service over this root, with **no engine installed**.
    ///
    /// `recover_runtime` is `false`: recovery replays a persisted plan, and a fixture that started
    /// processes would make every assertion below a race against them.
    async fn service(&self) -> AppService {
        let cfg = base_config();
        let runtime = RuntimeManager::spawn(
            self.paths.clone(),
            // A path that does not exist, on purpose: `SingBoxInfo` is a *fact* about an installed
            // engine, and handing the coordinator a fake one would let a plan reach a spawn that the
            // fixture then has to reason about. Nothing here applies a plan, so nothing reads it.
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
                // No container runtime: the fixture must not drive the developer's live daemon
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

    /// The store seeds a profile on a fresh database; this is the belt to that pair of braces, and it
    /// exists because `set_chain` asks for the active profile **first** — a fixture without one would
    /// fail every test below with `NotFound` and look like a chain defect.
    async fn ensure_profile(&self, service: &AppService) {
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
        // A group to hang rows from. The store seeds one, but a test that inserts a row must know the
        // id, so this asks rather than assumes.
        let _ = service;
        if self.db.list_groups().await.expect("list groups").is_empty() {
            self.db
                .create_group("servers".to_owned(), GroupKind::Manual, None)
                .await
                .expect("create a group");
        }
    }

    /// The current group's id.
    async fn group(&self) -> neko_domain::GroupId {
        self.db
            .list_groups()
            .await
            .expect("list groups")
            .first()
            .expect("a group exists")
            .id
    }

    /// Insert one VLESS row and return its id. Plain TCP VLESS needs no Xray, so the row is an
    /// ordinary chainable member.
    async fn insert_vless(&self, name: &str) -> ServerId {
        let id = ServerId::new();
        let group = self.group().await;
        let revision = self
            .db
            .list_groups()
            .await
            .expect("list groups")
            .first()
            .expect("a group exists")
            .revision;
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
                        spec: vless(),
                        compatibility: RuntimeCompatibility::Supported,
                        canonical_uri: None,
                        dedupe_key: format!("chain-slice-{name}"),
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

/// The generation the confirmation quotes, derived exactly as `chain_view::plan_generation` and the
/// daemon do: the plan's generation when there is a plan, the applied one otherwise.
fn plan_generation(snapshot: &neko_domain::RuntimeSnapshot) -> u64 {
    snapshot
        .desired
        .as_ref()
        .map_or(snapshot.applied.generation, |plan| plan.generation)
}

// ── the plan, and the fact ───────────────────────────────────────────────────────────────────────

/// `S-A`: enabling with no Primary is a **plan**. Intent on, applied off, no members, and no Primary
/// named — the three fields the UI reads, in the state the handbook's M-1 describes.
#[tokio::test]
async fn enabling_chain_without_a_primary_is_a_plan() {
    let root = TempRoot::new("plan");
    let service = root.service().await;

    let snapshot = service
        .set_chain(true, None)
        .await
        .expect("a plan is always admissible");
    assert!(snapshot.chain.intent, "intent is on");
    assert!(!snapshot.chain.applied, "nothing was applied");
    assert!(snapshot.chain.primary.is_none());
    assert!(
        snapshot.chain.members.is_empty(),
        "no AUX, no members: {:?}",
        snapshot.chain.members
    );
    assert!(
        snapshot
            .desired
            .as_ref()
            .is_some_and(|plan| plan.chain.is_some()),
        "the session is in the plan"
    );
}

/// `R11`: the session's password is in the plan and **never** in the snapshot the UI and the API
/// carry. Asserted on the serialized form, because that is what actually crosses the wire.
#[tokio::test]
async fn the_session_password_never_reaches_the_snapshot() {
    let root = TempRoot::new("secret");
    let service = root.service().await;

    let snapshot = service.set_chain(true, None).await.expect("enable");
    let secret = snapshot
        .desired
        .as_ref()
        .and_then(|plan| plan.chain.as_ref())
        .expect("the session is in the plan")
        .password
        .expose()
        .to_owned();
    assert!(!secret.is_empty(), "the session has a password");

    let wire = serde_json::to_string(&snapshot).expect("serialize the snapshot");
    assert!(
        !wire.contains(&secret),
        "the session password reached the wire form"
    );
    assert!(
        !format!("{snapshot:?}").contains(&secret),
        "the session password reached Debug"
    );
}

/// `CD-05`: the port and the password are fixed for the life of the intent. A second enable is a
/// no-op that returns the same plan rather than materialising a second session.
#[tokio::test]
async fn the_session_is_fixed_while_the_intent_holds() {
    let root = TempRoot::new("fixed");
    let service = root.service().await;

    let first = service.set_chain(true, None).await.expect("enable");
    let second = service.set_chain(true, None).await.expect("enable again");

    let session = |snapshot: &neko_domain::RuntimeSnapshot| {
        snapshot
            .desired
            .as_ref()
            .and_then(|plan| plan.chain.as_ref())
            .expect("a session")
            .port
    };
    assert_eq!(
        session(&first),
        session(&second),
        "the chain port is fixed while intent holds"
    );
    assert_eq!(
        plan_generation(&first),
        plan_generation(&second),
        "a no-op does not bump the generation"
    );
}

/// `S-D'`: turning the intent off with nothing applied is a plan reset. It touches no process, and
/// the session is gone from the plan.
#[tokio::test]
async fn disabling_chain_clears_the_intent() {
    let root = TempRoot::new("off");
    let service = root.service().await;

    service.set_chain(true, None).await.expect("enable");
    let snapshot = service.set_chain(false, None).await.expect("disable");

    assert!(!snapshot.chain.intent);
    assert!(!snapshot.chain.applied);
    assert!(
        snapshot
            .desired
            .as_ref()
            .is_none_or(|plan| plan.chain.is_none()),
        "the session is gone from the plan"
    );
}

// ── the stale-generation guard (§4.2, §8.3) ──────────────────────────────────────────────────────

/// A token that names a plan the runtime has left behind is refused with `StaleRevision`, and the
/// refusal **changes nothing** — that is the whole promise of the token, and it is why the check runs
/// before the pre-flight and before any port is chosen.
#[tokio::test]
async fn a_stale_generation_is_refused_and_changes_nothing() {
    let root = TempRoot::new("stale");
    let service = root.service().await;

    let current = service.set_chain(true, None).await.expect("enable");
    let generation = plan_generation(&current);

    let error = service
        .set_chain(false, Some(generation.saturating_add(1)))
        .await
        .expect_err("a stale token is refused");
    assert_eq!(error.code, ErrorCode::StaleRevision);
    assert_eq!(
        error.current_revision,
        Some(generation),
        "the refusal carries the generation the caller should re-read"
    );

    // Nothing moved: the intent is still on, and the session still holds its port.
    let after = service.status().await.expect("status").runtime;
    assert!(after.chain.intent, "a refused command changes nothing");
    assert_eq!(
        after
            .desired
            .as_ref()
            .and_then(|plan| plan.chain.as_ref())
            .map(|session| session.port),
        current
            .desired
            .as_ref()
            .and_then(|plan| plan.chain.as_ref())
            .map(|session| session.port),
    );
}

/// The token is checked **first**, before the no-op shortcut. A command that asks for the state
/// already in effect is still refused when its token is stale, because "nothing to do" and "you are
/// looking at an old plan" are different answers and only one of them is safe to give silently.
#[tokio::test]
async fn the_token_is_checked_before_the_no_op_shortcut() {
    let root = TempRoot::new("stale-noop");
    let service = root.service().await;

    let current = service.set_chain(true, None).await.expect("enable");
    let generation = plan_generation(&current);

    // `enabled = true` is exactly the state in effect — the shortcut would return `Ok` without
    // looking at the token.
    let error = service
        .set_chain(true, Some(generation.saturating_add(1)))
        .await
        .expect_err("the token is checked before the shortcut");
    assert_eq!(error.code, ErrorCode::StaleRevision);

    // And the current token is accepted on the same command, so the refusal is the token's and not
    // the command's.
    service
        .set_chain(true, Some(generation))
        .await
        .expect("the current generation is accepted");
}

/// `None` means "apply to whatever the plan currently is" (`CD-19`: the daemon is a trusted local
/// channel). It is not a stale token and must never be refused.
#[tokio::test]
async fn an_unqualified_command_is_never_stale() {
    let root = TempRoot::new("unqualified");
    let service = root.service().await;

    service.set_chain(true, None).await.expect("enable");
    service.set_chain(false, None).await.expect("disable");
    service.set_chain(true, None).await.expect("enable again");
}

// ── fail-closed (§5.2, `CD-12`, `R2`) ────────────────────────────────────────────────────────────

/// An AUX connect while the intent is on and nothing is applied is refused with
/// `ChainRequiresPrimary` **before any process work**: a listener started now would carry no hop and
/// its traffic would leave directly, which is the one outcome chain mode exists to prevent.
#[tokio::test]
async fn an_aux_connect_without_an_applied_chain_is_refused() {
    let root = TempRoot::new("fail-closed");
    let service = root.service().await;
    let row = root.insert_vless("member").await;

    service.set_chain(true, None).await.expect("a plan");

    let error = service
        .toggle_aux(row, None)
        .await
        .expect_err("an AUX must not start without an applied chain");
    assert_eq!(error.code, ErrorCode::ChainRequiresPrimary);
    assert!(
        service
            .status()
            .await
            .expect("status")
            .runtime
            .desired
            .is_none_or(|plan| plan.aux().count() == 0),
        "the refused connect added nothing to the plan"
    );
}

/// The refusal is the chain's and not a general one: the same row is not refused for any other
/// reason, so a connect with the intent **off** gets past this guard. It fails later — there is no
/// engine here — and that failure is a different code, which is what makes the test above specific.
#[tokio::test]
async fn the_refusal_is_the_chains_and_not_a_general_one() {
    let root = TempRoot::new("not-general");
    let service = root.service().await;
    let row = root.insert_vless("member").await;

    let error = service
        .toggle_aux(row, None)
        .await
        .expect_err("there is no engine, so the apply cannot succeed");
    assert_ne!(
        error.code,
        ErrorCode::ChainRequiresPrimary,
        "with no intent there is nothing to require a primary for"
    );
}

/// `S-A`: a plan is admissible, so enabling chain is **not** refused for the absence of a Primary —
/// the refusal belongs to the connect path, and the two must not be confused.
#[tokio::test]
async fn a_plan_is_never_refused_for_the_absence_of_a_primary() {
    let root = TempRoot::new("plan-admissible");
    let service = root.service().await;

    service
        .set_chain(true, None)
        .await
        .expect("M-1: the plan is what a missing primary produces");
}

// ── the measurement (`S-I′`) ─────────────────────────────────────────────────────────────────────

/// `S-I′`: with the intent on and nothing applied, a measurement is **refused**, not run direct.
///
/// The alternative is the leak `R2` forbids wearing the face of an ordinary result: the probe would
/// run with no hop, leave the machine directly, and write a number indistinguishable from a chained
/// one. One refusal for the whole operation rather than one per row, because the condition is a
/// property of the **plan**, not of any node — reporting it as N node failures would be a lie about
/// what failed. Both measurement paths are asked, because they are two entry points and a guard on one
/// of them is not a guard.
///
/// The `S-I` half — that a chained measurement really carries the hop and comes back marked — needs an
/// **applied** chain, and therefore a running engine; the file's header names that gap. It is covered
/// at the level below: `chain_golden.rs` proves the test config, and
/// `neko_control::chain::measurement_route`'s own tests prove which nodes are routed through the chain
/// and which are refused.
#[tokio::test]
async fn measuring_with_the_intent_on_and_nothing_applied_is_refused() {
    let root = TempRoot::new("measure-refused");
    let service = root.service().await;
    root.insert_vless("node").await;
    service.set_chain(true, None).await.expect("a plan");

    let error = service
        .start_latency_all()
        .await
        .expect_err("a measurement with no applied chain is refused");
    assert_eq!(error.code, ErrorCode::ChainRequiresPrimary);
    assert!(
        error.message.contains("primary"),
        "the message says what to do: {}",
        error.message
    );

    let error = service
        .start_speed_all()
        .await
        .expect_err("the speed path refuses it too");
    assert_eq!(error.code, ErrorCode::ChainRequiresPrimary);
}

/// The guard refuses a **state**, not an action: with no intent the same call is admitted. Without
/// this, a guard that refused every measurement would pass the test above and break the product.
///
/// The fixture holds no rows, so the operation is empty and no probe is spawned — the assertion is
/// about the guard, not about a probe.
#[tokio::test]
async fn measuring_without_a_chain_intent_is_admitted() {
    let root = TempRoot::new("measure-admitted");
    let service = root.service().await;

    service
        .start_latency_all()
        .await
        .expect("with no chain intent there is nothing to require a primary for");
}

// ── the two roles (§7.5 M-9, and the `+`-on-the-Primary defect) ───────────────────────────────────

/// The defect, end to end: `+` on a row that holds the **Primary** role must not take the Primary
/// down.
///
/// The predicate is pinned without a runtime in `neko_domain`'s own tests; this is the same fact one
/// level up, where the user meets it. A failed `connect_primary` is enough to put the row in the plan
/// as the Primary — `apply_failure` keeps the plan the caller asked for (`CD-02`) — so the fixture
/// needs no engine, and the assertion that matters is that the plan is **unchanged** afterwards: the
/// old predicate removed the member and, on a Primary-only plan, stopped the runtime.
#[tokio::test]
async fn the_aux_key_does_not_remove_the_primary() {
    let root = TempRoot::new("aux-on-primary");
    let service = root.service().await;
    let row = root.insert_vless("primary").await;

    // There is no engine, so this fails — and the plan it asked for is what the runtime now holds.
    let _ = service.connect_primary(row).await;
    let before = service.status().await.expect("status").runtime;
    assert!(
        before
            .desired
            .as_ref()
            .and_then(|plan| plan.primary())
            .is_some_and(|primary| primary.server_id == row),
        "the fixture must hold the row as the Primary, or the test proves nothing"
    );

    let error = service
        .toggle_aux(row, None)
        .await
        .expect_err("a server cannot hold both roles");
    assert_eq!(error.code, ErrorCode::AuxMatchesPrimary);
    assert!(
        error.message.contains("primary"),
        "the message says what the model is: {}",
        error.message
    );
    assert!(
        error.detail.is_some(),
        "the reason a chain of one is pointless travels in the detail"
    );

    let after = service.status().await.expect("status").runtime;
    assert!(
        after
            .desired
            .as_ref()
            .and_then(|plan| plan.primary())
            .is_some_and(|primary| primary.server_id == row),
        "the refused key must leave the Primary in the plan: {:?}",
        after.desired
    );
    assert!(
        after
            .desired
            .as_ref()
            .is_none_or(|plan| plan.aux().count() == 0),
        "and it must not have added one either"
    );
}

/// With the chain **intent** on, the same refusal carries M-9's own reason — the chain of one. The
/// refusal is checked before the missing-Primary guard, so a user who pressed `+` on the Primary row
/// while chain is a plan gets the answer about *their* mistake, not about the chain's state.
#[tokio::test]
async fn the_refusal_names_the_chain_of_one_when_the_intent_is_on() {
    let root = TempRoot::new("aux-on-primary-chain");
    let service = root.service().await;
    let row = root.insert_vless("primary").await;

    service.set_chain(true, None).await.expect("a plan");
    let _ = service.connect_primary(row).await;

    let error = service
        .toggle_aux(row, None)
        .await
        .expect_err("a server cannot hold both roles");
    assert_eq!(error.code, ErrorCode::AuxMatchesPrimary);
    assert!(
        error
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("chain of one")),
        "M-9's own reason is the one shown: {:?}",
        error.detail
    );
}

/// A row the plan does not hold is still an ordinary AUX connect: the refusal above must not have
/// turned the key into a refusal for everyone.
#[tokio::test]
async fn the_aux_key_still_adds_an_ordinary_member() {
    let root = TempRoot::new("aux-ordinary");
    let service = root.service().await;
    let primary = root.insert_vless("primary").await;
    let other = root.insert_vless("other").await;

    let _ = service.connect_primary(primary).await;
    let error = service
        .toggle_aux(other, None)
        .await
        .expect_err("there is no engine, so the apply cannot succeed");
    assert_ne!(
        error.code,
        ErrorCode::AuxMatchesPrimary,
        "a different row is not refused for the Primary's role"
    );
}

/// `disconnect_primary` on a machine that has no Primary is not a failure: it answers with the
/// current snapshot, which is what makes it safe to bind to a key.
#[tokio::test]
async fn disconnecting_without_a_primary_is_a_no_op() {
    let root = TempRoot::new("disconnect-empty");
    let service = root.service().await;

    let snapshot = service
        .disconnect_primary()
        .await
        .expect("nothing to disconnect is not an error");
    assert!(!snapshot.chain.intent);
    assert!(
        snapshot
            .desired
            .as_ref()
            .is_none_or(|plan| plan.primary().is_none())
    );
}

// ── the third level (`ADR-0242`) ────────────────────────────────────────────────────────────────

/// Without an applied chain there is no `mega-in` for a child to enter through, so the mega key
/// refuses **before any process work** and names the key that turns the mode on. A child started now
/// would be a direct listener on its public port (`R2`).
#[tokio::test]
async fn a_mega_key_without_an_applied_chain_is_refused() {
    let root = TempRoot::new("mega-no-chain");
    let service = root.service().await;
    let row = root.insert_vless("exit").await;

    let error = service
        .toggle_mega(row, 2081, 3081)
        .await
        .expect_err("a third level must not start without a chain");
    assert_eq!(error.code, ErrorCode::ChainRequiresPrimary);
    assert!(
        error
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("shift+c")),
        "the refusal names the key that fixes it: {error:?}"
    );
    assert!(
        service
            .status()
            .await
            .expect("status")
            .runtime
            .desired
            .is_none_or(|plan| plan.mega().count() == 0),
        "the refused gesture added nothing to the plan"
    );
}

/// Intent on with nothing applied is the same refusal: the plan is admissible (`S-A`), but a child
/// still has no entry to dial.
#[tokio::test]
async fn a_plan_without_an_applied_chain_still_refuses_a_mega_key() {
    let root = TempRoot::new("mega-plan-no-chain");
    let service = root.service().await;
    let row = root.insert_vless("exit").await;
    service.set_chain(true, None).await.expect("a plan");

    let error = service
        .toggle_mega(row, 2081, 3081)
        .await
        .expect_err("a plan is not an applied chain");
    assert_eq!(error.code, ErrorCode::ChainRequiresPrimary);
}

/// A `running` status belongs to the process that wrote it, so the next boot must retire it
/// (`ADR-0263`).
///
/// `AppService::new` clears the whole column before the catalogue is loaded; this test starts the
/// real service over a database that already contains a stale badge, which is the shape a
/// force-quit leaves behind. Reading through the store keeps the assertion about persistence, not
/// about the catalogue's cache.
#[tokio::test]
async fn a_restart_clears_a_running_status_left_by_the_previous_process() {
    let root = TempRoot::new("tester-startup-reset");
    let id = root.insert_vless("stale-badge").await;
    root.db
        .patch_latency(id, TestStatus::Running, None, None)
        .await
        .expect("a crashed probe leaves its row running");

    let service = root.service().await;
    let (_, rows) = root
        .db
        .list_summaries(root.group().await)
        .await
        .expect("read the repaired row");
    let status = rows
        .iter()
        .find(|row| row.id == id)
        .expect("the row survives the restart")
        .test_status;
    assert_eq!(
        status,
        TestStatus::Unknown,
        "no operation exists for a status written by the previous process"
    );

    // A second start is idempotent: there is nothing left to repair.
    drop(service);
    let _restarted = root.service().await;
    let (_, rows) = root
        .db
        .list_summaries(root.group().await)
        .await
        .expect("read the row after a clean restart");
    assert_eq!(
        rows.iter()
            .find(|row| row.id == id)
            .expect("the row still exists")
            .test_status,
        TestStatus::Unknown
    );
}
