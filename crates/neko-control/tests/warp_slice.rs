//! The WARP subsystem's `w` algorithm, driven the way the interface will drive it (handbook §5 W-3,
//! §7.3; `ADR-0080`).
//!
//! # Why this file exists at all
//!
//! §5 W-3's pass criterion is a *sequence*: "Primary A → `w` → Primary WARP → `w` → Primary A". It
//! needs an engine that **succeeds**, which no environmental engine can be made to do on demand, so
//! the algorithm is written against two seams — [`TunnelEngine`] and [`PrimarySwitch`] — and this
//! file drives it with a scripted engine and a recording Primary.
//!
//! That is the same move iteration 24 made, and it does not soften anything:
//! [`a_sidecar_that_cannot_tunnel_refuses`] asserts that the **production** path still refuses, and
//! [`a_failed_up_leaves_the_node_but_moves_no_primary`] that it moves no Primary. What `ADR-0112`
//! changed is *where the row comes from*: a WARP profile is an ordinary node, so its row exists
//! whether or not it is connected, and §7.3's "engine first, row second" is replaced by §11.3's "the
//! next connect heals a row the user deleted".
//!
//! # What this never does
//!
//! It never spawns a real engine and never applies a real runtime: `PrimarySwitch` here is a
//! recorder. The actor's own process handling is W-2's, and the runtime's plan is `neko-runtime`'s —
//! both have their own tests, and a hermetic test that reached either would be reaching the one thing
//! it must not (see `zapret_slice`'s header for the same argument about the raw tier).
//!
//! No network: the scripted engine answers probes without one.
//!
//! Compiled only with the subsystem it exercises: `ADR-0084` puts `neko_control::warp` behind the
//! `warp` feature, which `ADR-0105` turned **on** by default — so an ordinary `cargo test` compiles
//! this file, and flipping the eight defaults back to `[]` `cfg`s it out again.

#![cfg(feature = "warp")]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neko_control::warp::{
    BoxFuture, PrimarySwitch, TunnelEngine, WarpEngineContext, WarpEngineHandle, WarpService,
};
use neko_domain::warp::{WarpPhase, WarpProbeReport, WarpSnapshot, WarpVerdict};
use neko_domain::{ErrorCode, PublicError, ServerId};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::XrayResolver;
use neko_runtime::warp::resolver::UsqueResolver;
use neko_store::DbHandle;

// ── the doubles ──────────────────────────────────────────────────────────────────────────────────

/// A `TunnelEngine` that succeeds (or refuses) on demand and counts what it was asked.
struct ScriptedEngine {
    snapshot: Mutex<WarpSnapshot>,
    up_result: Mutex<Option<Result<(), neko_domain::PublicError>>>,
    down_calls: AtomicUsize,
    up_calls: AtomicUsize,
    /// The §7.3 п.1 case: nothing is installed, so `up` must refuse before it is asked to try.
    unavailable: bool,
    /// How often the service asked the engine to republish before reading its snapshot.
    refresh_calls: AtomicUsize,
    /// The account file `refresh` recomposes from, so this fake answers like the real actor:
    /// `registered` tracks the file rather than a field the test set once.
    account_file: Option<std::path::PathBuf>,
}

impl ScriptedEngine {
    fn up_ok() -> Arc<Self> {
        Arc::new(Self {
            snapshot: Mutex::new(WarpSnapshot::default()),
            up_result: Mutex::new(Some(Ok(()))),
            down_calls: AtomicUsize::new(0),
            up_calls: AtomicUsize::new(0),
            refresh_calls: AtomicUsize::new(0),
            account_file: None,
            unavailable: false,
        })
    }

    fn with_snapshot(snapshot: WarpSnapshot) -> Arc<Self> {
        Arc::new(Self {
            snapshot: Mutex::new(snapshot),
            up_result: Mutex::new(Some(Ok(()))),
            down_calls: AtomicUsize::new(0),
            up_calls: AtomicUsize::new(0),
            refresh_calls: AtomicUsize::new(0),
            account_file: None,
            unavailable: false,
        })
    }

    /// An engine that reports itself **not** installed — the §7.3 п.1 precondition case.
    fn unavailable() -> Arc<Self> {
        Arc::new(Self {
            snapshot: Mutex::new(WarpSnapshot::default()),
            up_result: Mutex::new(Some(Ok(()))),
            down_calls: AtomicUsize::new(0),
            up_calls: AtomicUsize::new(0),
            refresh_calls: AtomicUsize::new(0),
            account_file: None,
            unavailable: true,
        })
    }

    fn refuses_up(error: neko_domain::PublicError) -> Arc<Self> {
        Arc::new(Self {
            snapshot: Mutex::new(WarpSnapshot::default()),
            up_result: Mutex::new(Some(Err(error))),
            down_calls: AtomicUsize::new(0),
            up_calls: AtomicUsize::new(0),
            refresh_calls: AtomicUsize::new(0),
            account_file: None,
            unavailable: false,
        })
    }

    /// An engine that answers `refresh` from a real account file, the way the actor does.
    fn composing(account_file: std::path::PathBuf) -> Arc<Self> {
        Arc::new(Self {
            snapshot: Mutex::new(WarpSnapshot::default()),
            up_result: Mutex::new(Some(Ok(()))),
            down_calls: AtomicUsize::new(0),
            up_calls: AtomicUsize::new(0),
            refresh_calls: AtomicUsize::new(0),
            account_file: Some(account_file),
            unavailable: false,
        })
    }

    fn publish(&self, snapshot: WarpSnapshot) {
        *self.snapshot.lock().expect("the snapshot lock") = snapshot;
    }
}

impl TunnelEngine for ScriptedEngine {
    fn snapshot(&self) -> WarpSnapshot {
        self.snapshot.lock().expect("the snapshot lock").clone()
    }

    fn engine_available(&self) -> bool {
        !self.unavailable
    }

    fn up<'a>(
        &'a self,
        _profile: &'a str,
        _port: u16,
        _wanted: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), neko_domain::PublicError>> {
        Box::pin(async move {
            self.up_calls.fetch_add(1, Ordering::SeqCst);
            let outcome = self
                .up_result
                .lock()
                .expect("the result lock")
                .clone()
                .unwrap_or(Ok(()));
            if outcome.is_ok() {
                let mut next = self.snapshot.lock().expect("the snapshot lock").clone();
                next.phase = WarpPhase::Up;
                next.variant = Some("h3".to_owned());
                next.last_probe = Some(WarpProbeReport {
                    variant: "h3".to_owned(),
                    at_ms: 1,
                    verdict: WarpVerdict::On,
                    latency_ms: Some(12),
                    detail: None,
                });
                *self.snapshot.lock().expect("the snapshot lock") = next;
            }
            outcome
        })
    }

    fn down(&self, _profile: Option<&str>) -> BoxFuture<'_, Result<(), neko_domain::PublicError>> {
        Box::pin(async move {
            self.down_calls.fetch_add(1, Ordering::SeqCst);
            let mut next = self.snapshot.lock().expect("the snapshot lock").clone();
            next.phase = WarpPhase::Idle;
            next.variant = None;
            *self.snapshot.lock().expect("the snapshot lock") = next;
            Ok(())
        })
    }

    fn test<'a>(
        &'a self,
        _profile: &'a str,
        _port: u16,
    ) -> BoxFuture<'a, Result<Vec<WarpProbeReport>, neko_domain::PublicError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Recompose the way `WarpActor::compose` does: `registered` is the **file**, and the phase
    /// follows it. A fake that kept a fixed snapshot would have passed while the product printed
    /// `registered: true` beside an `account.json` it had just deleted.
    fn refresh(&self) -> BoxFuture<'_, Result<(), neko_domain::PublicError>> {
        Box::pin(async move {
            self.refresh_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(path) = self.account_file.as_ref() {
                let mut next = self.snapshot.lock().expect("the snapshot lock").clone();
                next.registered = path.is_file();
                if !next.registered {
                    next.phase = WarpPhase::Absent;
                    next.variant = None;
                    next.last_probe = None;
                }
                *self.snapshot.lock().expect("the snapshot lock") = next;
            }
            Ok(())
        })
    }
}

/// A `PrimarySwitch` that records every move instead of applying one.
#[derive(Default)]
struct RecordingPrimary {
    current: Mutex<Option<ServerId>>,
    connects: Mutex<Vec<ServerId>>,
    disconnects: AtomicUsize,
    /// When set, `connect_primary` fails with this — the "the user changed something at the same
    /// moment" case that rule §22.16 is written for.
    fail_with: Mutex<Option<neko_domain::PublicError>>,
}

impl RecordingPrimary {
    fn with_primary(id: ServerId) -> Arc<Self> {
        Arc::new(Self {
            current: Mutex::new(Some(id)),
            connects: Mutex::new(Vec::new()),
            disconnects: AtomicUsize::new(0),
            fail_with: Mutex::new(None),
        })
    }

    fn empty() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn refuses(&self, error: neko_domain::PublicError) {
        *self.fail_with.lock().expect("the failure lock") = Some(error);
    }

    fn order(&self) -> String {
        let mut events: Vec<String> = self
            .connects
            .lock()
            .expect("the connect log")
            .iter()
            .map(ToString::to_string)
            .collect();
        if self.disconnects.load(Ordering::SeqCst) > 0 {
            events.push(format!(
                "disconnect x{}",
                self.disconnects.load(Ordering::SeqCst)
            ));
        }
        events.join(",")
    }
}

impl PrimarySwitch for RecordingPrimary {
    fn current_primary(&self) -> Option<ServerId> {
        *self.current.lock().expect("the current lock")
    }

    fn connect_primary(
        &self,
        server_id: ServerId,
    ) -> BoxFuture<'_, Result<(), neko_domain::PublicError>> {
        Box::pin(async move {
            if let Some(error) = self.fail_with.lock().expect("the failure lock").clone() {
                return Err(error);
            }
            self.connects
                .lock()
                .expect("the connect log")
                .push(server_id);
            *self.current.lock().expect("the current lock") = Some(server_id);
            Ok(())
        })
    }

    fn disconnect_primary(&self) -> BoxFuture<'_, Result<(), neko_domain::PublicError>> {
        Box::pin(async move {
            if let Some(error) = self.fail_with.lock().expect("the failure lock").clone() {
                return Err(error);
            }
            self.disconnects.fetch_add(1, Ordering::SeqCst);
            *self.current.lock().expect("the current lock") = None;
            Ok(())
        })
    }
}

// ── the fixture ──────────────────────────────────────────────────────────────────────────────────

/// A private application root plus the two services the slice drives.
struct TempRoot {
    root: std::path::PathBuf,
    paths: AppPaths,
    db: DbHandle,
}

impl TempRoot {
    fn new(label: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("nekotui-warp-slice-{label}-{}", std::process::id()));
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

    /// A service over this root, with the engine and the snapshot the caller wants it to see.
    fn service(&self, engine: Arc<dyn TunnelEngine>) -> WarpService {
        WarpService::new(
            self.paths.clone(),
            self.db.clone(),
            engine,
            None,
            &base_config(),
        )
    }

    /// A service whose engine **is** the real actor, with no engine installed on disk.
    ///
    /// Used only where the actor itself is the thing under test: its snapshot composition, and its
    /// refusal when nothing is installed. The sidecar is never started, because there is nothing to
    /// start it with.
    fn service_with_actor(&self) -> (WarpService, WarpEngineHandle) {
        let cfg = base_config();
        let handle = WarpEngineHandle::spawn(WarpEngineContext {
            accounts: neko_runtime::warp::account::AccountStore::new(
                self.paths.warp_account_file(),
            ),
            profiles: neko_runtime::warp::ProfileStore::new(self.paths.warp_profiles_dir()),
            paths: self.paths.clone(),
            port: neko_domain::ports::warp_port(cfg.socks_port),
            db: self.db.clone(),
            runtime: None,
            resolver: UsqueResolver {
                install_root: self.root.join("install"),
                release_mode: false,
            },
            // Pointed at the same empty install root as the MASQUE one: this test never starts a
            // sidecar, and a resolver that *could* find a binary would make "the engine is not
            // installed" untestable.
            xray: XrayResolver {
                install_root: self.root.join("install"),
                release_mode: false,
            },
            cfg,
        });
        let service = WarpService::new(
            self.paths.clone(),
            self.db.clone(),
            Arc::new(handle.clone()),
            Some(handle.clone()),
            &base_config(),
        );
        (service, handle)
    }

    /// Install a stub `usque` beside the app, so the real actor resolves an engine.
    ///
    /// The stub prints the pinned banner shape and nothing else: the two tests that use the real
    /// actor are about what happens **after** the engine is found (a silent engine refuses, the
    /// snapshot says `Absent`/`Idle`), and without a binary on disk the first failure would be
    /// `WarpEngineUnavailable`, which is a different question.
    fn install_stub_engine(&self) {
        let dir = self.root.join("install/bin");
        std::fs::create_dir_all(&dir).expect("create bin/");
        let path = dir.join(if cfg!(windows) { "usque.cmd" } else { "usque" });
        let script = if cfg!(windows) {
            "@echo off\r\nusque version: v4.2.1\r\n"
        } else {
            "#!/bin/sh\necho 'usque version: v4.2.1'\n"
        };
        std::fs::write(&path, script).expect("write the stub");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("make the stub executable");
        }
    }

    /// Write an account file **and the catalogue row that goes with it**.
    ///
    /// Both, because since `ADR-0112` a profile is what `up` starts: the file alone is a machine that
    /// is registered by one definition (`accounts.exists()`) and unregistered by the other (the
    /// catalogue is empty), and `resolve_profile` asks the second one. The real product never sees
    /// that state — the actor's first `compose` materialises the legacy row
    /// (`Actor::ensure_legacy_profile`) — but a scripted engine cannot run the actor's `refresh`, so
    /// the fixture writes what the actor would have written.
    async fn write_account(&self) {
        let store = neko_runtime::warp::account::AccountStore::new(self.paths.warp_account_file());
        store
            .store(&fixture_account())
            .expect("write the account file");
        self.db
            .warp_add_profile(legacy_profile_draft())
            .await
            .expect("materialise the legacy profile, as the actor's first compose does");
    }

    /// Insert an ordinary SOCKS row and return its id — "Primary A" in the `w` sequence.
    ///
    /// A real row rather than a bare `ServerId`, because §7.3 OFF п.1 restores `previous_primary` only
    /// if it **still exists**, and `warp_state.previous_primary` is deliberately not a foreign key
    /// (§8.2). A test that invented an id would be testing the disconnect branch.
    async fn seed_server(&self) -> ServerId {
        let group = self
            .db
            .list_groups()
            .await
            .expect("groups")
            .into_iter()
            .find(|group| group.name == "Default")
            .expect("the seeded Default group");
        let id = ServerId::new();
        let draft = neko_domain::ServerDraft {
            name: "Primary A".to_owned(),
            spec: neko_domain::ServerSpec::Socks(neko_domain::SocksSpec {
                endpoint: neko_domain::Endpoint {
                    host: "127.0.0.1".to_owned(),
                    port: 1080,
                },
                version: neko_domain::SocksVersion::V5,
                username: None,
                password: None,
                source: neko_domain::SourceMeta {
                    source_kind: neko_domain::SourceKind::Manual,
                    source_name: None,
                    imported_at_ms: 1,
                    original_format: neko_domain::ImportFormat::Uri,
                },
            }),
            compatibility: neko_domain::RuntimeCompatibility::Supported,
            canonical_uri: None,
            dedupe_key: "primary-a".to_owned(),
        };
        let stored = neko_store::StoredServer::from_draft(id, group.id, 0, draft);
        self.db
            .apply_import(group.id, group.revision, vec![stored])
            .await
            .expect("insert Primary A");
        id
    }

    /// Wait until `predicate` holds, or give up with the last snapshot in the panic.
    async fn wait_for_snapshot(
        &self,
        handle: &WarpEngineHandle,
        predicate: impl Fn(&WarpSnapshot) -> bool,
    ) -> WarpSnapshot {
        for _ in 0..40 {
            let snapshot = handle.snapshot();
            if predicate(&snapshot) {
                return snapshot;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "the actor never published the expected snapshot; last = {:?}",
            handle.snapshot()
        );
    }

    /// Accept the terms in the stored row, which is what `setup` does and what `up` checks.
    async fn accept_tos(&self) {
        let mut state = self.db.load_warp_state().await.expect("read the state row");
        state.tos_accepted_at = Some(1);
        self.db
            .save_warp_state(state)
            .await
            .expect("write the state row");
    }

    async fn state(&self) -> neko_store::WarpPersistedState {
        self.db.load_warp_state().await.expect("read the state row")
    }

    async fn group_named(&self, name: &str) -> Option<neko_domain::GroupSummary> {
        self.db
            .list_groups()
            .await
            .expect("list groups")
            .into_iter()
            .find(|group| group.name == name)
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The configuration every service in this file is built with: one base port, everything else the
/// product's own default. A function rather than a method because nothing about it is per-root, and
/// a method that reads nothing of `self` is a lie about what it depends on.
fn base_config() -> AppConfig {
    AppConfig {
        socks_port: neko_domain::ports::DEFAULT_BASE_PORT,
        ..AppConfig::default()
    }
}

/// A ten-field account shaped like `usque` v4.2.1's `config.Config`, with no live device.
///
/// The secrets are syntactically valid base64 and nothing else: this file is never used for a
/// registration and never reaches the network. It exists so the "registered" precondition has a real
/// file behind it (rule §22.11 is about where secrets may live, not about whether a test may write
/// one).
fn fixture_account() -> neko_runtime::warp::account::WarpAccount {
    neko_runtime::warp::account::WarpAccount {
        private_key: neko_domain::SecretString::new(
            "MHcCAQEEIB2x0m2qgIUlB8b3lZ1o0eJ7F2gH5kL8nP0qR3sT6uV9wXYzAgMBAAECggEBAK1l0m2q",
        ),
        device_id: "00000000-0000-4000-8000-000000000001".to_owned(),
        access_token: neko_domain::SecretString::new("dG9rZW4tdG9rZW4tdG9rZW4tdG9rZW4tdG9rZW4="),
        endpoint_pub_key: "-----BEGIN PUBLIC KEY-----\nMFkwEwYH\n-----END PUBLIC KEY-----\n"
            .to_owned(),
        endpoint_v4: "192.0.2.10".to_owned(),
        endpoint_v6: String::new(),
        endpoint_h2_v4: "192.0.2.10".to_owned(),
        endpoint_h2_v6: String::new(),
        ipv4: "172.16.0.2".to_owned(),
        ipv6: String::new(),
        created_at_ms: 1_700_000_000_000,
    }
}

fn conflict() -> neko_domain::PublicError {
    neko_domain::PublicError::new(ErrorCode::Conflict, "stale revision")
}

/// The catalogue row the actor materialises for a machine whose only WARP state is `account.json`.
///
/// Written here rather than read back from the actor, because the tests that use it drive a
/// **scripted** engine: the row is a fixture, and a fixture that asked the production code to make
/// itself would be testing the production code's materialisation inside every unrelated test.
fn legacy_profile_draft() -> neko_store::WarpProfileDraft {
    neko_store::WarpProfileDraft {
        id: neko_domain::warp::WARP_LEGACY_PROFILE_ID.to_owned(),
        name: neko_domain::warp::WARP_LEGACY_PROFILE_NAME.to_owned(),
        source: neko_domain::warp::WarpProfileSource::Generated,
        tunnel: neko_domain::warp::WarpTunnelKind::Masque,
        endpoint: Some("192.0.2.10".to_owned()),
        decoy: None,
        has_client_id: false,
        third_party_key: false,
        created_at_ms: 1_700_000_000_000,
    }
}

// ── the criteria ─────────────────────────────────────────────────────────────────────────────────

/// §5 W-3 п.1: `up` creates the `WARP` group and its **node** row, idempotently, and a row the user
/// deleted is healed by the next `up` (§11.3).
///
/// The row's shape is the pivot's own assertion (`ADR-0113`): it is an ordinary node whose address is
/// the tunnel's and whose sidecar lives in the spec, not a SOCKS row that *is* the sidecar.
#[tokio::test]
async fn up_creates_the_row_once_and_heals_a_deleted_one() {
    let root = TempRoot::new("ensure-row");
    root.write_account().await;
    root.accept_tos().await;
    let engine = ScriptedEngine::up_ok();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let first = service.up(None, None).await.expect("the first up");
    let row = first.server_id.expect("the first up creates the row");
    let group = root
        .group_named("WARP")
        .await
        .expect("the WARP group exists");
    assert_eq!(group.kind, neko_domain::GroupKind::Manual);
    assert_eq!(
        root.state().await.warp_server_id,
        Some(row),
        "the row's id is recorded so `w` OFF and `doctor` can find it"
    );

    // The row is the contract, and since `ADR-0113` that contract is a **node**: the `address` column
    // is the tunnel's Cloudflare endpoint, the badge is `Mu`, and the sidecar's loopback address is
    // inside the spec rather than in the columns. The second pass got all three wrong the same way —
    // it published the sidecar as if it were the node — which is why this is asserted in one place:
    // a relapse here shows up as `SOCKS` in the table and a latency of 1 ms.
    let (_, servers) = root
        .db
        .list_summaries(group.id)
        .await
        .expect("the group catalog");
    assert_eq!(servers.len(), 1);
    assert_eq!(
        servers[0].address.as_ref(),
        "192.0.2.10",
        "the address column is the **tunnel's** endpoint, not the sidecar's loopback address"
    );
    assert_eq!(
        servers[0].port,
        neko_runtime::warp::MASQUE_DIAL_PORT,
        "the profile names only an address, so the tunnel's port is the engine's own default"
    );
    assert_eq!(
        servers[0].protocol,
        neko_domain::ProtocolKind::Mu,
        "a MASQUE profile publishes as `Mu`, so the badge needs no special case"
    );
    let stored = root
        .db
        .get_server(row)
        .await
        .expect("read")
        .expect("the row exists");
    let sidecar = stored
        .spec
        .sidecar_endpoint()
        .expect("a WARP node carries its sidecar's address in the spec");
    assert_eq!(sidecar.host, "127.0.0.1");
    assert_eq!(
        sidecar.port,
        neko_domain::ports::warp_port(base_config().socks_port),
        "the sidecar's port is the computed WARP port (rule §22.19), never a configured one"
    );

    // Idempotent: a second `up` creates nothing and keeps the same id.
    let second = service.up(None, None).await.expect("the second up");
    assert_eq!(second.server_id, Some(row));
    assert_eq!(
        root.db
            .list_summaries(group.id)
            .await
            .expect("the group catalog")
            .1
            .len(),
        1,
        "ensure_row must not add a second row"
    );

    // §11.3: the user may delete the row. The next `up` heals it.
    root.db
        .delete_server(group.id, row, group.revision)
        .await
        .expect("delete the row");
    assert!(root.db.get_server(row).await.expect("read").is_none());
    let healed = service
        .up(None, None)
        .await
        .expect("the third up heals the row");
    assert!(healed.server_id.is_some());
    assert_ne!(
        healed.server_id,
        Some(row),
        "a deleted row is recreated with a new id, and `warp_server_id` follows it"
    );
    assert_eq!(root.state().await.warp_server_id, healed.server_id);
}

/// `ADR-0112`: one profile, one row, one port — and **two** profiles at once.
///
/// The pivot's own acceptance criterion, in one place. Before it, a WARP installation had exactly one
/// SOCKS row and exactly one sidecar port, and "connect to WARP" meant "the WARP thing", not "this
/// node". Here two catalogue profiles each get their own row in the same group, on their own port,
/// and each row reaches back to the profile it belongs to — which is the link
/// `AppService::connect_primary` walks before it dials.
#[tokio::test]
async fn two_profiles_get_two_rows_on_two_ports() {
    let root = TempRoot::new("two-nodes");
    root.write_account().await;
    root.accept_tos().await;
    let second_id = "01J0000000000000000000002";
    root.db
        .warp_add_profile(neko_store::WarpProfileDraft {
            id: second_id.to_owned(),
            name: "WARP (WireGuard)".to_owned(),
            source: neko_domain::warp::WarpProfileSource::Generated,
            tunnel: neko_domain::warp::WarpTunnelKind::WireGuard,
            endpoint: Some("162.159.192.8:2408".to_owned()),
            decoy: Some("quic".to_owned()),
            has_client_id: true,
            third_party_key: false,
            created_at_ms: 2,
        })
        .await
        .expect("add a second profile");

    let engine = ScriptedEngine::up_ok();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let base = base_config().socks_port;
    let first = service
        .ensure(Some(neko_domain::warp::WARP_LEGACY_PROFILE_ID))
        .await
        .expect("the legacy profile gets a row");
    let second = service
        .ensure(Some(second_id))
        .await
        .expect("the second profile gets a row");

    // One row each, and they are different rows.
    assert_ne!(first.server_id, second.server_id);
    assert_ne!(
        first.slot, second.slot,
        "the slot is allocated per profile, not per installation"
    );
    // The port is **derived** from the slot and the base, never stored (rule §22.19).
    assert_eq!(
        first.port,
        neko_domain::ports::warp_port_at(base, first.slot).unwrap()
    );
    assert_eq!(
        second.port,
        neko_domain::ports::warp_port_at(base, second.slot).unwrap()
    );
    assert_ne!(first.port, second.port);
    // Slot 0 is the address the single-sidecar version published, so a machine whose one row was at
    // 2096 keeps that address after the pivot.
    assert_eq!(
        first.port,
        neko_domain::ports::warp_port(base),
        "the first profile keeps the port the block's slot zero has always been"
    );

    // Both rows live in the one `WARP` group, which is an ordinary manual group.
    let group = root
        .group_named("WARP")
        .await
        .expect("the WARP group exists");
    assert_eq!(group.kind, neko_domain::GroupKind::Manual);
    let (_, servers) = root
        .db
        .list_summaries(group.id)
        .await
        .expect("the group catalog");
    assert_eq!(servers.len(), 2, "two nodes, two rows");

    // And each row reaches back to its profile: the question the connect path asks before it dials.
    assert_eq!(
        root.db
            .warp_profile_by_server(first.server_id)
            .await
            .unwrap(),
        Some(neko_domain::warp::WARP_LEGACY_PROFILE_ID.to_owned())
    );
    assert_eq!(
        root.db
            .warp_profile_by_server(second.server_id)
            .await
            .unwrap(),
        Some(second_id.to_owned())
    );

    // `ensure` is idempotent per profile: a second call writes nothing and answers the same row.
    let again = service
        .ensure(Some(second_id))
        .await
        .expect("the second ensure");
    assert_eq!(again, second);
    let (_, servers) = root
        .db
        .list_summaries(group.id)
        .await
        .expect("the group catalog");
    assert_eq!(servers.len(), 2, "a second ensure adds no row");

    // `ensure_rows` covers the whole catalogue, which is what the add modal asks for.
    assert_eq!(service.ensure_rows().await.expect("ensure every row"), 2);
}

/// §5 W-3 п.2: the whole `w` sequence — Primary A → WARP → A — with `previous_primary` never holding
/// the WARP row.
#[tokio::test]
async fn the_w_key_walks_primary_a_to_warp_and_back() {
    let root = TempRoot::new("w-sequence");
    root.write_account().await;
    root.accept_tos().await;
    let engine = ScriptedEngine::up_ok();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let server_a = root.seed_server().await;
    let primary = RecordingPrimary::with_primary(server_a);

    // ON.
    let up = service.toggle(&*primary).await.expect("`w` on");
    let warp_row = up.server_id.expect("`w` on creates the row");
    assert_eq!(primary.current_primary(), Some(warp_row));
    assert_eq!(
        root.state().await.previous_primary,
        Some(server_a),
        "§7.3 п.4 is write-ahead: the previous Primary is recorded before the switch"
    );

    // OFF. The phase — not the last press — is what made it an OFF.
    let down = service.toggle(&*primary).await.expect("`w` off");
    assert_eq!(down.phase, WarpPhase::Idle);
    assert_eq!(
        primary.current_primary(),
        Some(server_a),
        "the previous Primary is put back"
    );
    assert_eq!(
        primary.order(),
        format!("{warp_row},{server_a}"),
        "exactly two moves: into WARP, and back out of it"
    );
    assert_eq!(
        root.state().await.previous_primary,
        None,
        "the record is cleared after the restore, or the next `w` would restore it twice"
    );
    assert_eq!(engine.down_calls.load(Ordering::SeqCst), 1);
    // The row survives `w` off — §11.2 says `forget` leaves it, and nothing says `down` should not.
    assert!(root.db.get_server(warp_row).await.expect("read").is_some());
}

/// Rule §22.16 / §7.3 OFF п.3: when the Primary cannot be restored, the sidecar **keeps running**.
#[tokio::test]
async fn a_failed_restore_leaves_the_sidecar_running() {
    let root = TempRoot::new("restore-fails");
    root.write_account().await;
    root.accept_tos().await;
    let engine = ScriptedEngine::up_ok();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let server_a = root.seed_server().await;
    let primary = RecordingPrimary::with_primary(server_a);
    service.toggle(&*primary).await.expect("`w` on");

    // Something else changed the catalog at the same moment.
    primary.refuses(conflict());
    let error = service
        .toggle(&*primary)
        .await
        .expect_err("the restore fails");
    assert_eq!(
        error.code,
        ErrorCode::Conflict,
        "the user must be told the switch failed, not that WARP stopped"
    );
    assert_eq!(
        engine.down_calls.load(Ordering::SeqCst),
        0,
        "the emergency channel is never removed from under the only path to the internet"
    );
    assert_eq!(
        engine.snapshot().phase,
        WarpPhase::Up,
        "and the sidecar is still up, because the user is still pointed at it"
    );
    assert_eq!(
        root.state().await.previous_primary,
        Some(server_a),
        "the record is kept too: the next `w` still knows where to go back to"
    );
}

/// §7.3's last paragraph: if the user moved Primary by hand, `w` OFF must **not** drag them back.
#[tokio::test]
async fn w_off_does_not_restore_a_primary_the_user_has_moved_away_from() {
    let root = TempRoot::new("manual-move");
    root.write_account().await;
    root.accept_tos().await;
    let engine = ScriptedEngine::up_ok();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let server_a = ServerId::new();
    let server_b = ServerId::new();
    let primary = RecordingPrimary::with_primary(server_a);
    service.toggle(&*primary).await.expect("`w` on");

    // The user picks another server by hand.
    primary.connects.lock().expect("log").push(server_b);
    *primary.current.lock().expect("current") = Some(server_b);
    let connects_before = primary.connects.lock().expect("log").len();

    service.toggle(&*primary).await.expect("`w` off");

    assert_eq!(
        primary.current_primary(),
        Some(server_b),
        "the user's choice wins over the remembered one"
    );
    assert_eq!(
        primary.connects.lock().expect("log").len(),
        connects_before,
        "and nothing was switched behind their back"
    );
    assert_eq!(engine.down_calls.load(Ordering::SeqCst), 1);
    assert_eq!(root.state().await.previous_primary, None);
}

/// The gate that must survive everything else: a sidecar that starts and does not tunnel makes `up`
/// **refuse**, and nothing is recorded as connected (handbook §7.2, rule §22.18, gate G-8).
///
/// Since `ADR-0083` the variant table is no longer empty, so the refusal comes from the engine rather
/// than from the table. The property `up` must keep is identical either way: a `w` that cannot tunnel
/// must not leave the machine believing it has a working channel.
///
/// The node's row exists before the engine is asked (see
/// [`a_failed_up_leaves_the_node_but_moves_no_primary`]), and that is the only difference from the
/// pre-`ADR-0112` shape of this test.
#[tokio::test]
async fn a_sidecar_that_cannot_tunnel_refuses() {
    let root = TempRoot::new("stub-engine");
    root.install_stub_engine();
    root.write_account().await;
    root.accept_tos().await;
    let (service, _handle) = root.service_with_actor();

    let error = service
        .up(None, None)
        .await
        .expect_err("the stub engine prints its banner and exits, so it cannot tunnel");
    assert_eq!(
        error.code,
        ErrorCode::ExternalProcessFailed,
        "the stub exits during startup, which is `ExternalProcessFailed`, not a silent success"
    );
    assert!(
        error.message.contains("exited during startup"),
        "the refusal has to say WHY the engine did not come up (message = {:?})",
        error.message
    );
    assert_eq!(
        root.state().await.warp_server_id,
        None,
        "a refused `up` must not record a row as the one this machine is on"
    );
    assert_eq!(
        root.db.list_groups().await.expect("groups").len(),
        2,
        "the seeded Default group plus the WARP group the node lives in"
    );
}

/// The actor composes its own snapshot, and the phase comes from the **file** (handbook §8.3).
#[tokio::test]
async fn the_actor_reports_absent_from_the_file_and_idle_once_the_account_is_there() {
    let root = TempRoot::new("actor-snapshot");
    root.install_stub_engine();
    let (service, handle) = root.service_with_actor();

    let absent = handle.snapshot();
    assert_eq!(absent.phase, WarpPhase::Absent);
    assert!(!absent.registered);
    assert_eq!(
        absent.port,
        neko_domain::ports::warp_port(base_config().socks_port)
    );
    assert_eq!(
        service.status().phase,
        WarpPhase::Absent,
        "the service reports the actor's snapshot, not a second opinion"
    );

    root.write_account().await;
    // The account file now exists and parses. The actor learns this from its own periodic compose —
    // a `forget` or a `setup` in another process must reach the snapshot too — so the test waits for
    // the publish rather than assuming a duration.
    let idle = root
        .wait_for_snapshot(&handle, |snapshot| snapshot.registered)
        .await;
    assert!(idle.registered);
    assert_eq!(
        idle.phase,
        WarpPhase::Idle,
        "`Idle` is registered-and-stopped; it is not `Up` and it is not `Absent`"
    );
}

/// `forget` deletes nothing when the Primary could not be restored (§11.2).
#[tokio::test]
async fn forget_keeps_the_account_when_the_primary_could_not_be_restored() {
    let root = TempRoot::new("forget-conflict");
    root.write_account().await;
    root.accept_tos().await;
    let engine = ScriptedEngine::up_ok();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let server_a = ServerId::new();
    let primary = RecordingPrimary::with_primary(server_a);
    service.toggle(&*primary).await.expect("`w` on");
    primary.refuses(conflict());

    let error = service
        .forget(&*primary)
        .await
        .expect_err("the restore fails");
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(
        root.paths.warp_account_file().is_file(),
        "§11.2: a `forget` that could not put the Primary back deletes nothing"
    );
    assert!(root.state().await.registered_at.is_none() && root.state().await.device_id.is_none());
    assert_eq!(engine.down_calls.load(Ordering::SeqCst), 0);
}

/// `forget` on the happy path: restore, stop, delete the account, clear the row's record — and leave
/// the SOCKS row itself in place (§11.2's last clause).
#[tokio::test]
async fn forget_clears_the_account_and_keeps_the_socks_row() {
    let root = TempRoot::new("forget-ok");
    root.write_account().await;
    root.accept_tos().await;
    let engine = ScriptedEngine::up_ok();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let server_a = root.seed_server().await;
    let primary = RecordingPrimary::with_primary(server_a);
    let up = service.toggle(&*primary).await.expect("`w` on");
    let row = up.server_id.expect("the row");

    service.forget(&*primary).await.expect("forget");

    assert!(!root.paths.warp_account_file().exists());
    assert!(root.db.get_server(row).await.expect("read").is_some());
    assert_eq!(root.state().await.warp_server_id, None);
    assert_eq!(root.state().await.previous_primary, None);
    assert_eq!(root.state().await.tos_accepted_at, None);
    assert_eq!(primary.current_primary(), Some(server_a));
    assert_eq!(engine.down_calls.load(Ordering::SeqCst), 1);
}

/// The snapshot `forget` hands back must describe the machine **after** the deletion.
///
/// The defect this pins: `forget` deleted `account.json`, then read the snapshot the engine actor
/// had published earlier and returned it — so `nekotui warp forget --yes` printed `registered:
/// true` and `phase: Idle` for a machine that had just lost its account, and a header drawing the
/// same snapshot would have shown a WARP that no longer existed. The engine composes that snapshot
/// from the file, so the fix is to ask it to republish before reading (`TunnelEngine::refresh`), not
/// to wait for the health tick.
#[tokio::test]
async fn forget_publishes_the_deletion_before_reading_its_own_snapshot() {
    let root = TempRoot::new("forget-fresh");
    root.write_account().await;
    root.accept_tos().await;
    let engine = ScriptedEngine::composing(root.paths.warp_account_file());
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    // Published while the account is still there, exactly as the actor would have it.
    engine.publish(WarpSnapshot {
        registered: true,
        phase: WarpPhase::Idle,
        ..WarpSnapshot::default()
    });

    let snapshot = service
        .forget(&*RecordingPrimary::empty())
        .await
        .expect("forget");

    assert!(!root.paths.warp_account_file().exists(), "the file is gone");
    assert!(
        engine.refresh_calls.load(Ordering::SeqCst) >= 1,
        "the service must ask the engine to republish before it reads the snapshot it invalidated"
    );
    assert!(
        !snapshot.registered,
        "and the snapshot it returns must agree with the disk, not with the stale published one"
    );
    assert_eq!(snapshot.phase, WarpPhase::Absent, "§8.3: the file decides");
}

/// A machine with no engine reports `WarpEngineUnavailable` **before** anything is created (§7.3 п.1).
#[tokio::test]
async fn a_missing_engine_is_named_before_anything_is_written() {
    let root = TempRoot::new("no-engine");
    root.write_account().await;
    root.accept_tos().await;
    let engine = ScriptedEngine::unavailable();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let error = service.up(None, None).await.expect_err("no engine, no up");
    assert_eq!(error.code, ErrorCode::WarpEngineUnavailable);
    assert_eq!(
        engine.up_calls.load(Ordering::SeqCst),
        0,
        "the precondition is checked before the engine is asked to do anything"
    );
    assert!(root.group_named("WARP").await.is_none());
}

/// The doctor line is the one the handbook asks for (§15.3): available, or unavailable and why.
#[tokio::test]
async fn doctor_names_the_first_missing_thing() {
    // No stub engine here on purpose: the line under test is the "no binary" one, and installing a
    // stub would make the honest next reason "no successful probe" instead.
    let root = TempRoot::new("doctor");
    let (service, _handle) = root.service_with_actor();
    assert_eq!(
        service.doctor().await.summary,
        "аварийный канал недоступен: нет аккаунта (warp setup)"
    );
    assert_eq!(
        service.doctor().await.variants_known,
        2,
        "ADR-0083: the two transports the engine documents are always known"
    );

    root.write_account().await;
    root.accept_tos().await;
    let doctor = service.doctor().await;
    assert!(
        doctor.registered && doctor.tos_accepted,
        "both facts are read from the file and the row"
    );
    assert!(
        doctor.summary.contains("нет бинарника usque"),
        "with no engine installed, that is the next thing to fix: {}",
        doctor.summary
    );
    assert!(
        !doctor.row_present && !doctor.row_port_matches,
        "no `w` has run, so there is no row to point at a port"
    );
    assert!(
        doctor.secret_file_mode.contains("0600") || doctor.secret_file_mode.contains("ACL"),
        "§13.4: the mode is reported for the platform, never assumed"
    );
}

/// §7.3 ON п.2: when the engine cannot tunnel, `up` refuses and the Primary is not touched.
///
/// # What `ADR-0112` changed here, and what it did not
///
/// The node's row **is** created before the engine is asked to start — a WARP profile is an ordinary
/// node, and a node exists whether or not it is connected. §7.3's "engine first, row second" was a
/// rule about a model where the row existed *only* to represent a live tunnel; the rule that replaces
/// it is §11.3 ("the next connect heals a row the user deleted"). What must not happen is unchanged
/// and is what this test asserts: **nothing connects**, and the Primary the user chose stays theirs.
#[tokio::test]
async fn a_failed_up_leaves_the_node_but_moves_no_primary() {
    let root = TempRoot::new("up-fails");
    root.write_account().await;
    root.accept_tos().await;
    let engine = ScriptedEngine::refuses_up(PublicError::new(
        ErrorCode::IoError,
        "the sidecar refused to start",
    ));
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let server_a = root.seed_server().await;
    let primary = RecordingPrimary::with_primary(server_a);

    let error = service
        .up(None, None)
        .await
        .expect_err("no tunnel, no `up`");
    assert_eq!(
        error.code,
        ErrorCode::IoError,
        "the engine's own answer is passed through, not flattened into a WARP-flavoured one"
    );
    // The node is in the group, with the row a connect would dial — and nothing recorded it as the
    // one this installation is on, because nothing connected.
    let group = root
        .group_named("WARP")
        .await
        .expect("the node's group exists");
    assert_eq!(
        root.db
            .list_summaries(group.id)
            .await
            .expect("the group catalog")
            .1
            .len(),
        1,
        "the node has its row: a node that is down is an ordinary thing"
    );
    assert_eq!(root.state().await.warp_server_id, None);
    assert_eq!(root.state().await.previous_primary, None);
    assert_eq!(
        primary.current_primary(),
        Some(server_a),
        "Primary A is where the user left it"
    );
    assert!(
        primary.order().is_empty(),
        "nothing was connected and nothing was disconnected"
    );
}

/// §7.3 OFF п.1 with nothing to go back to: a first `w` on a machine that had no Primary at all.
///
/// The plan WARP-only is legal (ADR-0064), so OFF disconnects rather than inventing a previous
/// server. Asserted because the alternative — restoring some remembered id — is the failure a user
/// would notice immediately, by being moved onto a server they never chose.
#[tokio::test]
async fn a_first_w_with_no_primary_disconnects_instead_of_inventing_one() {
    let root = TempRoot::new("no-previous");
    root.write_account().await;
    root.accept_tos().await;
    let engine = ScriptedEngine::up_ok();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let primary = RecordingPrimary::empty();
    let on = service.toggle(&*primary).await.expect("`w` on");
    let row = on.server_id.expect("`w` on creates the row");
    assert_eq!(primary.current_primary(), Some(row));
    assert_eq!(root.state().await.previous_primary, None);

    service.toggle(&*primary).await.expect("`w` off");

    assert_eq!(
        primary.current_primary(),
        None,
        "there was no Primary before, so there is none after"
    );
    assert_eq!(
        primary.order(),
        format!("{row},disconnect x1"),
        "into WARP, then out of it with no server behind"
    );
    assert_eq!(engine.down_calls.load(Ordering::SeqCst), 1);
}

/// Rule §22.17 (`Failed` never moves Primary) and §7.3 п.4 on a restart: the failure is visible, the
/// Primary stays where it was, and pressing `w` afterwards still knows where to put the user back.
#[tokio::test]
async fn failed_does_not_move_the_primary_and_a_restart_still_remembers_a() {
    let root = TempRoot::new("failed-restart");
    root.write_account().await;
    root.accept_tos().await;
    let engine = ScriptedEngine::up_ok();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let server_a = root.seed_server().await;
    let primary = RecordingPrimary::with_primary(server_a);
    let on = service.toggle(&*primary).await.expect("`w` on");
    let row = on.server_id.expect("`w` on creates the row");

    // The sidecar dies: the actor publishes `Failed` and an incident, and nothing else happens.
    let mut dead = engine.snapshot();
    dead.phase = WarpPhase::Failed;
    dead.variant = None;
    dead.last_probe = Some(WarpProbeReport {
        variant: "h3".to_owned(),
        at_ms: 2,
        verdict: WarpVerdict::Unreachable,
        latency_ms: None,
        detail: Some("the endpoint did not answer".to_owned()),
    });
    dead.incident = Some(neko_domain::warp::WarpIncident {
        code: ErrorCode::WarpUnreachable,
        message: "ни один вариант не ответил".to_owned(),
        per_variant: Vec::new(),
    });
    engine.publish(dead);

    assert_eq!(
        service.status().phase,
        WarpPhase::Failed,
        "a broken channel reads as broken"
    );
    assert_eq!(
        primary.current_primary(),
        Some(row),
        "§22.17: the fallback is not moved off the dead channel by itself"
    );
    assert_eq!(
        primary.order(),
        format!("{row}"),
        "and nothing was connected or disconnected behind the user's back"
    );
    assert_eq!(
        root.state().await.previous_primary,
        Some(server_a),
        "a `w` press is still the only thing that writes `previous_primary`"
    );

    // `w` again: the phase is not `Up`, so this is ON — a restart, on top of where the user already is.
    service
        .toggle(&*primary)
        .await
        .expect("`w` restarts the tunnel");
    assert_eq!(engine.snapshot().phase, WarpPhase::Up);
    assert_eq!(
        root.state().await.previous_primary,
        Some(server_a),
        "§7.3 п.4 skips the write when the Primary is already the WARP row, and skipping is not \
         forgetting: A is still where the user came from"
    );

    service.toggle(&*primary).await.expect("`w` off");
    assert_eq!(
        primary.current_primary(),
        Some(server_a),
        "so the next `w` OFF restores A rather than disconnecting the user"
    );
}

/// Handbook §15.3: the doctor's one line for a `Failed` channel is the "no successful probe" one.
///
/// The snapshot here is built by hand rather than reached through the actor, because the question is
/// the doctor's: given a snapshot that says `Failed` with a failed probe in it, does the summary
/// still call the emergency channel available? A variant being named is not evidence, and evidence
/// that is not a successful probe must not read as one.
#[tokio::test]
async fn the_doctor_does_not_call_a_failed_channel_available() {
    let root = TempRoot::new("doctor-failed");
    root.write_account().await;
    root.accept_tos().await;
    let failed = WarpSnapshot {
        generation: 4,
        phase: WarpPhase::Failed,
        registered: true,
        tos_accepted: true,
        engine_available: true,
        variant: Some("h3".to_owned()),
        last_probe: Some(WarpProbeReport {
            variant: "h3".to_owned(),
            at_ms: 1_700_000_000_000,
            verdict: WarpVerdict::Off,
            latency_ms: Some(180),
            detail: Some("the edge answered, and it is not WARP".to_owned()),
        }),
        incident: Some(neko_domain::warp::WarpIncident {
            code: ErrorCode::WarpUnreachable,
            message: "ни один вариант не ответил".to_owned(),
            per_variant: Vec::new(),
        }),
        ..WarpSnapshot::default()
    };
    let engine = ScriptedEngine::with_snapshot(failed);
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let doctor = service.doctor().await;
    assert!(
        doctor.summary.contains("нет ни одной успешной пробы"),
        "an `Off` verdict is a reachable Cloudflare edge that is not us, which is not a working \
         channel ({})",
        doctor.summary
    );
    assert!(
        !doctor.summary.contains("доступен (вариант"),
        "the `Up` sentence must not be reachable from a `Failed` snapshot: {}",
        doctor.summary
    );
    assert_eq!(
        doctor.probes.len(),
        1,
        "the evidence is reported with the verdict, so the user can tell a blocked network from a \
         wrong variant"
    );
    assert_eq!(doctor.probes[0].verdict, WarpVerdict::Off);
}

// ── the catalogue (`ADR-0100`) ──────────────────────────────────────────────────────────────────

/// A WARP `wg-quick` file: the WARP peer key, the WARP tunnel address, an endpoint, no obfuscation
/// parameters (the defaults `S=0`, `H=1..4` are what a WARP server accepts). The private key is a
/// placeholder — the parser checks its *presence*, not its curve — so no real secret is committed.
const WARP_CONF: &str = "[Interface]\nPrivateKey = <placeholder>\nAddress = 172.16.0.2/32\nMTU = 1280\n\n[Peer]\nPublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 162.159.195.1:2408\n";

/// A file whose peer is **not** WARP's: it must be refused by name, not imported as a profile that
/// can never connect.
const NOT_WARP_CONF: &str = "[Interface]\nPrivateKey = <placeholder>\nAddress = 172.16.0.2/32\n\n[Peer]\nPublicKey = aGVsbG8td29ybGQtcGxhY2Vob2xkZXItbm90LWtleQ=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 1.2.3.4:51820\n";

/// An imported profile is listed, selectable, and removable with its secrets file.
#[tokio::test]
async fn an_imported_profile_is_listed_selectable_and_removable() {
    let root = TempRoot::new("profile-crud");
    let engine = ScriptedEngine::up_ok();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);

    let first_file = root.root.join("first.conf");
    std::fs::write(&first_file, WARP_CONF).expect("write");
    let second_file = root.root.join("second.conf");
    std::fs::write(&second_file, WARP_CONF).expect("write");

    let first = service
        .profile_add_import(&first_file)
        .await
        .expect("import 1");
    let second = service
        .profile_add_import(&second_file)
        .await
        .expect("import 2");
    let listed = service.profile_list().await.expect("list");
    assert_eq!(listed.len(), 2, "both rows are in the catalogue");
    assert!(listed.iter().any(|p| p.id == first.id));
    assert!(listed.iter().any(|p| p.id == second.id));
    let row = listed.iter().find(|p| p.id == first.id).expect("first");
    assert_eq!(row.endpoint.as_deref(), Some("162.159.195.1"));
    assert_eq!(row.label(), "wireguard · xray · 162.159.195.1 · quic");

    // Selecting is a database fact, and removing the **active** profile is refused.
    service.profile_use(&first.id).await.expect("use first");
    // The active id lives in the database; the scripted engine does not compose it into a snapshot,
    // so the assertion reads the row the service wrote.
    let active = root
        .db
        .warp_active_profile()
        .await
        .expect("read active")
        .expect("one is active");
    assert_eq!(active.id, first.id);
    let refused = service
        .profile_remove(&first.id)
        .await
        .expect_err("active profile");
    assert_eq!(refused.code, ErrorCode::Conflict);

    // Switching away lets it go, secrets file included.
    service.profile_use(&second.id).await.expect("use second");
    let secrets = root.paths.warp_profile_file(&first.id);
    assert!(secrets.is_file(), "the secrets file was written");
    service
        .profile_remove(&first.id)
        .await
        .expect("remove first");
    assert!(
        !secrets.exists(),
        "the secrets file is removed with the row"
    );
    let listed = service.profile_list().await.expect("list");
    assert!(listed.iter().all(|p| p.id != first.id));
}

/// A non-WARP file is refused with the classification error, and nothing is written.
#[tokio::test]
async fn an_import_that_is_not_warp_creates_nothing() {
    let root = TempRoot::new("profile-reject");
    let engine = ScriptedEngine::up_ok();
    let service = root.service(Arc::clone(&engine) as Arc<dyn TunnelEngine>);
    let file = root.root.join("other.conf");
    std::fs::write(&file, NOT_WARP_CONF).expect("write");

    let error = service
        .profile_add_import(&file)
        .await
        .expect_err("refused");
    assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
    assert!(
        service.profile_list().await.expect("list").is_empty(),
        "a refused import leaves the catalogue untouched"
    );
}

/// A machine carrying the legacy `account.json` sees it as a catalogue row, so `up` and `profile`
/// agree about what can run (`ADR-0100`).
#[tokio::test]
async fn the_legacy_account_is_materialised_into_the_catalogue() {
    let root = TempRoot::new("profile-legacy");
    root.write_account().await;
    let (service, _handle) = root.service_with_actor();
    let listed = service.profile_list().await.expect("list");
    assert!(
        listed
            .iter()
            .any(|profile| profile.id == neko_domain::warp::WARP_LEGACY_PROFILE_ID),
        "account.json becomes a profile: {listed:?}"
    );
    assert_eq!(
        listed[0].tunnel,
        neko_domain::warp::WarpTunnelKind::Masque,
        "the legacy registration was MASQUE"
    );
}
