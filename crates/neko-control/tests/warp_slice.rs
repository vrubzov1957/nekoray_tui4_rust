//! The WARP slice after `ADR-0117`: acquire, fold, forget, and the sidecar registry's refusals.
//!
//! # What this file is, and what it deliberately is not any more
//!
//! The subsystem used to have an algorithm — a `w` key that moved the Primary role onto a WARP
//! tunnel and back — and this file drove it with a scripted engine and a recording Primary. That
//! algorithm is gone: `w` now reveals the labelled group, and connecting a node is the ordinary
//! `connect_primary` every other server uses. What remains that is genuinely WARP's is **acquire**
//! (register or import, and write one self-contained node row), the **fold** that retires the old
//! catalogue, and the **sidecar registry** that starts and stops a node's loopback process.
//!
//! Those three are what this file asserts.
//!
//! # What it never does
//!
//! It never spawns a real engine, never reaches the network and never applies a runtime. The two
//! engine-facing tests point their resolvers at an empty install root, so "the engine is not
//! installed" is the answer under test rather than an accident of the machine. The `wg-quick`
//! fixtures are placeholder keys — the parser checks a key's *presence*, not its curve — so no real
//! secret is committed.
//!
//! Compiled only with the subsystem it exercises: `ADR-0084` puts `neko_control::warp` behind the
//! `warp` feature, which `ADR-0105` turned **on** by default — so an ordinary `cargo test` compiles
//! this file, and flipping the eight defaults back to `[]` `cfg`s it out again.

#![cfg(feature = "warp")]

use neko_control::warp::{WarpAcquire, WarpEngineContext, WarpEngineHandle};
use neko_domain::{ErrorCode, GroupId, MasqueAccount};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::XrayResolver;
use neko_store::DbHandle;

// ── the fixture ──────────────────────────────────────────────────────────────────────────────────

/// A private application root, the database inside it, and the two resolver roots.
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

    /// The acquire surface over this root, with **no engine installed**.
    ///
    /// The resolver points at an empty install root on purpose: nothing in this file starts a
    /// sidecar, and a resolver that *could* find a binary would make "the engine is not installed"
    /// untestable.
    fn acquire(&self) -> WarpAcquire {
        let cfg = base_config();
        WarpAcquire::new(
            self.paths.clone(),
            self.db.clone(),
            XrayResolver {
                install_root: self.root.join("install"),
                release_mode: false,
            },
            cfg,
        )
    }

    /// The real sidecar actor, with no engine installed on disk.
    fn actor(&self) -> WarpEngineHandle {
        WarpEngineHandle::spawn(WarpEngineContext {
            paths: self.paths.clone(),
            xray: XrayResolver {
                install_root: self.root.join("install"),
                release_mode: false,
            },
            cfg: base_config(),
        })
    }

    /// The labelled group, if one exists.
    async fn warp_group(&self) -> Option<neko_domain::GroupSummary> {
        self.db
            .list_groups()
            .await
            .expect("list groups")
            .into_iter()
            .find(|group| group.warp_label)
    }

    /// The rows of a group.
    async fn rows(&self, group: GroupId) -> Vec<neko_domain::ServerSummary> {
        self.db
            .list_summaries(group)
            .await
            .expect("list summaries")
            .1
    }

    fn write(&self, name: &str, body: &str) -> std::path::PathBuf {
        let path = self.root.join(name);
        std::fs::write(&path, body).expect("write the fixture");
        path
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The configuration every service in this file is built with: the product's own defaults.
fn base_config() -> AppConfig {
    AppConfig {
        socks_port: neko_domain::ports::DEFAULT_BASE_PORT,
        ..AppConfig::default()
    }
}

/// A WARP `wg-quick` file: the WARP peer key, the WARP tunnel address, an endpoint, no obfuscation
/// parameters (the defaults `S=0`, `H=1..4` are what a WARP server accepts).
const WARP_CONF: &str = "[Interface]\nPrivateKey = <placeholder>\nAddress = 172.16.0.2/32\nMTU = 1280\n\n[Peer]\nPublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 162.159.195.1:2408\n";

/// The same WARP peer and endpoint, but a **different interface key** — a second device.
///
/// Every WARP `wg-quick` file carries the same peer key, so the peer is not what tells two devices
/// apart; the interface's private key is. This fixture exists to assert exactly that.
const WARP_CONF_SECOND_DEVICE: &str = "[Interface]\nPrivateKey = <placeholder-two>\nAddress = 172.16.0.3/32\nMTU = 1280\n\n[Peer]\nPublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 162.159.195.1:2408\n";

/// A file whose peer is **not** WARP's: it must be refused by name, not imported as a node that can
/// never connect.
const NOT_WARP_CONF: &str = "[Interface]\nPrivateKey = <placeholder>\nAddress = 172.16.0.2/32\n\n[Peer]\nPublicKey = aGVsbG8td29ybGQtcGxhY2Vob2xkZXItbm90LWtleQ=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 1.2.3.4:51820\n";

/// A MASQUE account with the measured wire shape (`ADR-0078`), with no live device.
///
/// The secrets are syntactically valid base64 and nothing else: this file never registers anything
/// and never reaches the network. It exists so the fold has a real account file to read (rule §22.11
/// is about where secrets may live, not about whether a test may write one).
fn fixture_account() -> MasqueAccount {
    MasqueAccount {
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

// ── acquire ──────────────────────────────────────────────────────────────────────────────────────

/// An imported `.conf` becomes a **self-contained node row** in the labelled group (`ADR-0117`): the
/// credentials ride in the spec, two different devices are two nodes, and no catalogue row is written.
#[tokio::test]
async fn an_imported_file_becomes_a_self_contained_node_row() {
    let root = TempRoot::new("import");
    let acquire = root.acquire();
    let first_file = root.write("first.conf", WARP_CONF);
    let second_file = root.write("second.conf", WARP_CONF_SECOND_DEVICE);

    let first = acquire.add_import(&first_file).await.expect("import 1");
    let second = acquire.add_import(&second_file).await.expect("import 2");

    let group = root.warp_group().await.expect("the labelled group exists");
    let rows = root.rows(group.id).await;
    assert_eq!(rows.len(), 2, "two imports, two node rows");
    assert!(
        rows.iter().any(|row| row.id.to_string() == first.id),
        "the added id is the node row's id"
    );
    assert!(rows.iter().any(|row| row.id.to_string() == second.id));

    // The row is self-contained: its spec reads back as a `WgWarpSpec` with a usable account, and the
    // tunnel is the file's own endpoint — the node **is** the tunnel, not the sidecar (`ADR-0113`).
    let stored = root
        .db
        .get_server(
            rows.iter()
                .find(|row| row.id.to_string() == first.id)
                .expect("first")
                .id,
        )
        .await
        .expect("read")
        .expect("exists");
    match &stored.spec {
        neko_domain::ServerSpec::Wg(node) => {
            assert!(node.account.is_usable(), "the credentials are in the spec");
            assert_eq!(&*node.tunnel.host, "162.159.195.1");
            assert_eq!(node.tunnel.port, 2408);
        }
        other => panic!("an import is a WGx node, got {other:?}"),
    }
}

/// Importing the **same** file twice updates one row instead of creating a second.
///
/// The dedupe key is a digest of the device's own private key, so the identity that decides "this is
/// the same node" is the device's — not the file's name, not the moment of import, and not the peer
/// key every WARP file shares. Without it, a user who re-imports after editing a comment in the file
/// would accumulate rows they never asked for.
#[tokio::test]
async fn importing_the_same_file_twice_updates_one_row() {
    let root = TempRoot::new("import-idempotent");
    let acquire = root.acquire();
    let file = root.write("warp.conf", WARP_CONF);

    let first = acquire.add_import(&file).await.expect("import 1");
    let second = acquire.add_import(&file).await.expect("import 2");
    assert_eq!(first.id, second.id, "the same node, the same row");

    let group = root.warp_group().await.expect("the labelled group exists");
    assert_eq!(root.rows(group.id).await.len(), 1);
}

/// A non-WARP file is refused with the classification error, and nothing is written.
#[tokio::test]
async fn an_import_that_is_not_warp_creates_nothing() {
    let root = TempRoot::new("import-reject");
    let acquire = root.acquire();
    let file = root.write("other.conf", NOT_WARP_CONF);

    let error = acquire.add_import(&file).await.expect_err("refused");
    assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
    assert!(
        root.warp_group().await.is_none(),
        "a refused import must not even create the group"
    );
}

/// The status reports what the machine can do, and an engine that is not installed is **not** an
/// error — it is the answer.
#[tokio::test]
async fn the_status_names_the_engines_and_counts_the_nodes() {
    let root = TempRoot::new("status");
    let acquire = root.acquire();

    let empty = acquire.status().await.expect("status");
    assert_eq!(empty.group_id, None, "nothing has been acquired yet");
    assert_eq!(empty.nodes, 0);
    assert!(
        !empty.wireguard_engine && !empty.masque_engine,
        "no binary is installed beside this test root"
    );

    let file = root.write("warp.conf", WARP_CONF);
    acquire.add_import(&file).await.expect("import");

    let after = acquire.status().await.expect("status");
    assert!(after.group_id.is_some());
    assert_eq!(after.nodes, 1);
}

/// `forget` takes the whole labelled group, its nodes, and the previous model's secret files.
#[tokio::test]
async fn forget_removes_the_group_and_the_legacy_files() {
    let root = TempRoot::new("forget");
    let acquire = root.acquire();
    let file = root.write("warp.conf", WARP_CONF);
    acquire.add_import(&file).await.expect("import");

    // A machine that carried the old model: an account file and a per-profile secrets directory.
    let accounts = neko_runtime::warp::account::AccountStore::new(root.paths.warp_account_file());
    accounts.store(&fixture_account()).expect("write account");
    let profiles = neko_runtime::warp::ProfileStore::new(root.paths.warp_profiles_dir());
    std::fs::create_dir_all(profiles.dir()).expect("create the profiles dir");
    std::fs::write(profiles.dir().join("old.json"), "{}").expect("write a leftover secret file");

    let removed = acquire.forget().await.expect("forget");
    assert_eq!(removed, 1, "one node went with the group");
    assert!(root.warp_group().await.is_none(), "the group is gone");
    assert!(
        !root.paths.warp_account_file().exists(),
        "the account file is gone"
    );
    assert!(!profiles.dir().exists(), "the profile directory is gone");
}

// ── the fold ─────────────────────────────────────────────────────────────────────────────────────

/// The fold is idempotent, and it creates the labelled group even when there is nothing to fold.
///
/// The group is created **first**, before any profile is read, because every folded row has to land
/// somewhere: a fold that read the catalogue and then discovered it had no group would have to hold
/// every spec in memory or write half of them.
#[tokio::test]
async fn the_fold_creates_the_labelled_group_and_is_idempotent() {
    let root = TempRoot::new("fold-empty");
    let acquire = root.acquire();

    assert_eq!(acquire.fold().await.expect("fold"), 0);
    let group = root.warp_group().await.expect("the group is created");
    assert_eq!(group.kind, neko_domain::GroupKind::Manual);

    // A second run: the catalogue table is gone, so there is nothing to read and nothing to write.
    assert_eq!(acquire.fold().await.expect("fold again"), 0);
    let again = root.warp_group().await.expect("still exactly one group");
    assert_eq!(again.id, group.id, "the fold never creates a second group");
}

/// A machine whose only WARP state is the legacy `account.json` gets one ordinary node out of the
/// fold, and the file is consumed.
#[tokio::test]
async fn the_fold_turns_the_legacy_account_into_a_node() {
    let root = TempRoot::new("fold-account");
    let acquire = root.acquire();
    let accounts = neko_runtime::warp::account::AccountStore::new(root.paths.warp_account_file());
    accounts.store(&fixture_account()).expect("write account");

    assert_eq!(acquire.fold().await.expect("fold"), 1);

    let group = root.warp_group().await.expect("the group exists");
    let rows = root.rows(group.id).await;
    assert_eq!(rows.len(), 1, "the account became one node");
    let stored = root
        .db
        .get_server(rows[0].id)
        .await
        .expect("read")
        .expect("exists");
    match &stored.spec {
        // New rows are `Masque` (`ADR-0203`, `ADR-0236`): the badge composes `MASQUEx` from the
        // protocol and the Xray engine. `mx`/`mu` stay readable for older rows; the fold is what
        // upgrades the old form.
        neko_domain::ServerSpec::Masque(node) => {
            assert!(node.account.is_usable(), "the credentials are in the spec");
            assert_eq!(&*node.tunnel.host, "192.0.2.10");
        }
        other => panic!("a MASQUE registration is a `Masque` node, got {other:?}"),
    }
    assert!(
        !root.paths.warp_account_file().exists(),
        "the file was consumed by the fold, not copied"
    );
}

// ── the sidecar registry ─────────────────────────────────────────────────────────────────────────

/// A node whose engine is not installed is refused **by name**, before any process is started.
///
/// The error code is the contract: [`ErrorCode::WarpEngineUnavailable`] is what a connect to a `WGx`
/// or `MASQUEx` node on a machine without `xray` has to report, and it has to be distinguishable
/// from "the tunnel did not come up" — the first is a missing file the user can fix, the second is a
/// network the user cannot.
#[tokio::test]
async fn a_node_whose_engine_is_missing_is_refused_by_name() {
    let root = TempRoot::new("actor-no-engine");
    let actor = root.actor();
    let error = actor
        .up_spec(
            "node-1",
            neko_runtime::sidecar::SidecarJob::Warp(Box::new(
                neko_runtime::warp::WarpSecrets::Masque(fixture_account()),
            )),
            None,
            None,
        )
        .await
        .expect_err("no xray, no sidecar");
    assert_eq!(error.code, ErrorCode::WarpEngineUnavailable);
    assert!(
        error.message.contains("xray"),
        "the refusal names the engine that is missing: {}",
        error.message
    );
}

/// Releasing a registry that holds nothing is a success, not an error.
///
/// The sweep runs on every plan apply and after every test operation, so "there was nothing to stop"
/// is its **ordinary** answer rather than an edge case — an error there would put a failure on
/// screen every time a user connected an ordinary server.
#[tokio::test]
async fn retaining_nothing_is_a_success() {
    let root = TempRoot::new("actor-retain-empty");
    let actor = root.actor();
    actor.retain(Vec::new()).await.expect("an empty sweep");
    actor
        .retain(vec!["node-1".to_owned()])
        .await
        .expect("a sweep that names a node nothing is running for");
}

/// A sweep larger than the actor's queue **queues**, and is never refused `RuntimeBusy`.
///
/// The defect this pins (iteration 78): a latency sweep over a group asked for one sidecar per row
/// at once, the actor's queue held eight, and every surplus row was answered `RuntimeBusy` — a red
/// `error` on a node whose process was never even attempted. The row is evidence about the node, so
/// contention must be a wait, not a verdict.
///
/// `retain` stands in for `up_spec` here because the property under test is the *door into the
/// actor*, not a renderer: sixty-four callers, one queue, every one answered `Ok`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sweep_larger_than_the_actor_queue_is_queued_not_refused() {
    let root = TempRoot::new("actor-queue");
    let actor = root.actor();
    let mut handles = Vec::new();
    for _ in 0..64 {
        let actor = actor.clone();
        handles.push(tokio::spawn(async move { actor.retain(Vec::new()).await }));
    }
    for handle in handles {
        let answer = handle.await.expect("the task runs");
        assert!(
            answer.is_ok(),
            "a full queue is a wait: {:?}",
            answer.err().map(|error| error.code)
        );
    }
}

// ── the device and endpoint catalogue (`ADR-0217`) ──────────────────────────────────────────────

/// A device is not a node: importing one stores an account and nothing else. A measured endpoint
/// accepted against it writes exactly one self-contained node whose tunnel is the measured pair, and
/// the same pair a second time is `WarpEndpointDuplicate` rather than a second node.
#[tokio::test]
async fn a_device_and_an_endpoint_become_one_node_and_a_duplicate_is_refused() {
    use neko_domain::{ServerSpec, WarpEndpointSummary};

    let root = TempRoot::new("device-endpoint");
    let acquire = root.acquire();
    let file = root.write("device.conf", WARP_CONF);

    let device = acquire
        .import_device(&file)
        .await
        .expect("import the device");
    assert_eq!(acquire.list_devices().await.expect("list devices").len(), 1);
    assert!(
        root.warp_group().await.is_none(),
        "a device must not create the WARP group or a node"
    );

    let endpoint = WarpEndpointSummary {
        address: "188.114.96.96".to_owned(),
        port: 2408,
        colo: Some("ARN".to_owned()),
        latency_ms: Some(41),
        measured_at_ms: 1,
    };
    root.db
        .warp_record_endpoints(
            device.device_id.clone(),
            vec![endpoint.clone()],
            Some("1".to_owned()),
        )
        .await
        .expect("record the measurement");
    let stored = acquire.endpoints(&device.id).await.expect("endpoints");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].colo.as_deref(), Some("ARN"));

    let added = acquire
        .accept_endpoint(&device.id, &endpoint)
        .await
        .expect("accept the endpoint");
    let group = root.warp_group().await.expect("the WARP group exists now");
    let rows = root.rows(group.id).await;
    assert_eq!(rows.len(), 1, "one device × endpoint, one node");
    assert_eq!(added.id, rows[0].id.to_string());
    assert_eq!(
        rows[0].colo.as_deref(),
        Some("ARN"),
        "the colo the scan measured is written with the node, not left for the tester"
    );
    assert!(
        added.name.starts_with("WARP ") && added.name.ends_with(" (WireGuard)"),
        "the node is named for its account and protocol, not for the endpoint: {}",
        added.name
    );
    assert!(
        !added.name.contains("188.114.96.96") && !added.name.contains("ARN"),
        "neither the address nor the colo belongs in the name: {}",
        added.name
    );
    let stored_node = root
        .db
        .get_server(rows[0].id)
        .await
        .expect("read the node")
        .expect("the node is there");
    let ServerSpec::Wg(spec) = stored_node.spec else {
        panic!("a WireGuard WARP node stores a Wg spec");
    };
    assert_eq!(
        spec.tunnel.host, "188.114.96.96",
        "the node's tunnel is the measured address, not a random pool draw"
    );
    assert_eq!(spec.tunnel.port, 2408);
    assert_eq!(
        spec.account.endpoint_ports,
        vec![2408],
        "the port is pinned"
    );

    let refusal = acquire
        .accept_endpoint(&device.id, &endpoint)
        .await
        .expect_err("the same pair is a duplicate");
    assert_eq!(refusal.code, ErrorCode::WarpEndpointDuplicate);
    assert_eq!(root.rows(group.id).await.len(), 1, "nothing was written");

    // A different endpoint of the same device is a different node, which is the whole point of
    // separating the two catalogues.
    let other = WarpEndpointSummary {
        address: "8.6.112.1".to_owned(),
        port: 2408,
        colo: Some("DME".to_owned()),
        latency_ms: Some(38),
        measured_at_ms: 2,
    };
    let second = acquire
        .accept_endpoint(&device.id, &other)
        .await
        .expect("a second endpoint is not a duplicate");
    let rows = root.rows(group.id).await;
    assert_eq!(rows.len(), 2);
    let stored = rows
        .iter()
        .find(|row| row.id.to_string() == second.id)
        .expect("the second node is listed");
    assert_eq!(
        stored.colo.as_deref(),
        Some("DME"),
        "each node carries the colo of the endpoint it was made from"
    );
}
