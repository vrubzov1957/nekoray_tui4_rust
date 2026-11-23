//! The live three-node run, as an `#[ignore]`d test (`ADR-0244`'s neighbour, `ADR-0241`).
//!
//! # What this proves that the other files cannot
//!
//! `chain_golden.rs` proves the compiler emits the shapes; `chain_slice.rs` proves the service's
//! answers about a **plan**. Neither starts an engine. This file does: it starts the pinned
//! `sing-box`, asks the real `AppService` for a Primary, an AUX channel and a third level, and then
//! sends a **real HTTP request** through the third-level port. The hop path is
//! `client → AUXM → AUX → primary → Primary server → AUX server → AUXM server → destination`, with
//! every server a real `shadowsocks` inbound on loopback — so a wiring mistake at any hop fails the
//! request rather than passing as a valid-looking config.
//!
//! # Why it is `#[ignore]`d
//!
//! It starts processes and binds ports, which an ordinary `cargo test` must not do. Run it with:
//!
//! ```text
//! cargo test -p neko-control --test mega_live -- --ignored --nocapture
//! ```
//!
//! The engine is `NEKOTUI_SING_BOX`, else the release bundle's `dist/<platform>/bin/sing-box`. It
//! panics naming both paths when neither exists, rather than skipping silently.
//!
//! # What it deliberately does not cover
//!
//! WARP as one of the hops (that needs a Cloudflare account and the network; `ADR-0244`), and a
//! sidecar-backed third level (`ADR-0242` refuses it in the compiler). The three levels here are
//! ordinary `shadowsocks` nodes, which is the shape the feature ships for.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use neko_control::{AppService, AppServiceConfig};
use neko_domain::{
    BackendMode, Endpoint, GroupKind, ImportFormat, InstanceId, RuntimeCompatibility, RuntimeOwner,
    SecretString, ServerDraft, ServerId, ServerSpec, ShadowsocksSpec, SourceKind, SourceMeta,
};
use neko_platform::{AppConfig, AppPaths};
use neko_runtime::singbox::capabilities::SingBoxResolver;
use neko_runtime::{RuntimeManager, ZapretEngineResolver, ZapretPlacement};
use neko_store::{DbHandle, StoredServer};

/// The base port this run uses. Not the default `2080`, so a developer's live instance is not
/// touched when this test runs beside it.
const BASE: u16 = 24_080;
/// The clash controller port, moved for the same reason.
const CONTROLLER: u16 = 39_090;

// ── the engine ──────────────────────────────────────────────────────────────────────────────────

/// The `sing-box` this test drives, or a panic naming the places it looked.
fn sing_box_binary() -> PathBuf {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")));
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(named) = std::env::var_os("NEKOTUI_SING_BOX") {
        candidates.push(PathBuf::from(named));
    }
    let platform = if cfg!(target_os = "macos") {
        "darwin-arm64"
    } else if cfg!(target_os = "linux") {
        "linux-x86_64"
    } else {
        "unknown"
    };
    candidates.push(workspace_root.join(format!("dist/{platform}/bin/sing-box")));
    candidates
        .iter()
        .find(|candidate| candidate.is_file())
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "no sing-box binary: tried {candidates:?}; set NEKOTUI_SING_BOX to an absolute path"
            )
        })
}

// ── the three destination servers ──────────────────────────────────────────────────────────────

/// A free loopback port, asked of the kernel and then released.
///
/// The release window is a race in principle; in practice the three ports are bound by the farm a
/// moment later, and a collision is a clean failure rather than a wrong result.
fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .expect("a free loopback port")
}

/// A free port that the product's own plan will not try to bind.
///
/// The kernel's ephemeral range contains `BASE` and `BASE + 1`, and the first version of the farm
/// drew from it blindly: when a farm inbound landed on `BASE`, the service saw a **foreign process**
/// holding its Primary port and the run failed before the chain existed. The collision is rare but
/// real, so the farm now refuses the slots and the controller the plan owns.
fn free_port_outside(reserved: &[u16]) -> u16 {
    loop {
        let port = free_port();
        if !reserved.contains(&port) {
            return port;
        }
    }
}

/// Three `shadowsocks` inbounds in one real `sing-box`, each egressing `direct`.
struct ServerFarm {
    child: Child,
    dir: PathBuf,
    ports: [u16; 3],
}

impl ServerFarm {
    fn start(binary: &Path) -> Self {
        let mut reserved = vec![BASE, CONTROLLER];
        reserved.extend(BASE..BASE.saturating_add(16));
        reserved.extend(CONTROLLER..CONTROLLER.saturating_add(16));
        let mut ports = [0u16; 3];
        for slot in &mut ports {
            let port = free_port_outside(&reserved);
            reserved.push(port);
            *slot = port;
        }
        let dir =
            std::env::temp_dir().join(format!("nekotui-mega-live-farm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the farm directory");
        let inbounds: Vec<String> = ports
            .iter()
            .enumerate()
            .map(|(index, port)| {
                format!(
                    r#"{{"type":"shadowsocks","tag":"ss-{index}","listen":"127.0.0.1","listen_port":{port},"method":"aes-128-gcm","password":"farm-password"}}"#
                )
            })
            .collect();
        let config = format!(
            r#"{{"log":{{"level":"warn"}},"inbounds":[{}],"outbounds":[{{"type":"direct","tag":"direct"}}]}}"#,
            inbounds.join(",")
        );
        let config_path = dir.join("farm.json");
        std::fs::write(&config_path, config).expect("write the farm config");
        let child = Command::new(binary)
            .arg("run")
            .arg("-c")
            .arg(&config_path)
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start the farm");
        for port in ports {
            wait_for_listener(port);
        }
        Self { child, dir, ports }
    }
}

impl Drop for ServerFarm {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait_for_listener(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if TcpStream::connect_timeout(
            &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            Duration::from_millis(200),
        )
        .is_ok()
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("nothing listened on 127.0.0.1:{port} within 10 s");
}

/// A one-request HTTP server that answers `ok`.
///
/// The destination is deliberately local: the chain then needs no internet, so a failure is a
/// failure of **our** wiring rather than of the network, and the test can run on any machine.
fn start_destination() -> (u16, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind the destination");
    let port = listener
        .local_addr()
        .expect("the destination address")
        .port();
    let handle = std::thread::spawn(move || {
        if let Ok((mut socket, _)) = listener.accept() {
            let mut request = [0_u8; 1024];
            let _ = socket.read(&mut request);
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        }
    });
    (port, handle)
}

/// One HTTP request through a SOCKS5 listener, with no authentication.
fn http_via_socks(socks_port: u16, destination_port: u16) -> std::io::Result<String> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, socks_port))?;
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.write_all(&[0x05, 0x01, 0x00])?;
    let mut greeting = [0_u8; 2];
    stream.read_exact(&mut greeting)?;
    assert_eq!(
        greeting,
        [0x05, 0x00],
        "the SOCKS5 greeting was not accepted"
    );
    let mut request = vec![0x05, 0x01, 0x00, 0x01];
    request.extend_from_slice(&Ipv4Addr::LOCALHOST.octets());
    request.extend_from_slice(&destination_port.to_be_bytes());
    stream.write_all(&request)?;
    let mut reply = [0_u8; 10];
    stream.read_exact(&mut reply)?;
    assert_eq!(reply[0], 0x05, "not a SOCKS5 reply");
    assert_eq!(reply[1], 0x00, "the chain refused the CONNECT: {reply:?}");
    stream.write_all(b"GET / HTTP/1.1\r\nHost: chain.local\r\nConnection: close\r\n\r\n")?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    Ok(response)
}

// ── the service over a private root ────────────────────────────────────────────────────────────

struct TempRoot {
    root: PathBuf,
    paths: AppPaths,
    db: DbHandle,
}

impl TempRoot {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "nekotui-mega-live-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |value| value.as_nanos())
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

    async fn service(&self) -> AppService {
        let binary = sing_box_binary();
        let cfg = AppConfig {
            socks_port: BASE,
            controller_port: CONTROLLER,
            sing_box_path: Some(binary.to_string_lossy().into_owned()),
            ..AppConfig::default()
        };
        let info = SingBoxResolver {
            install_root: self.root.join("install"),
            release_mode: false,
        }
        .resolve(&cfg)
        .expect("the pinned sing-box resolves");
        let runtime = RuntimeManager::spawn(
            self.paths.clone(),
            info,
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
                app_version: "0.1.92-live".to_owned(),
                sing_box_version: Some("pinned".to_owned()),
                xray_version: None,
                instance_id: InstanceId::new(),
                paths: self.paths.clone(),
                app_config: cfg,
                #[cfg(feature = "warp")]
                warp_xray_resolver: neko_runtime::XrayResolver {
                    install_root: self.root.join("install"),
                    release_mode: false,
                },
                recover_runtime: false,
                zapret_runtime: Some(neko_runtime::zapret::NO_RUNTIME.to_owned()),
            },
            self.db.clone(),
            runtime,
        )
        .await
        .expect("the service starts over a private root");
        self.ensure_profile(&service).await;
        service
    }

    async fn ensure_profile(&self, _service: &AppService) {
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
        if self.db.list_groups().await.expect("list groups").is_empty() {
            self.db
                .create_group("servers".to_owned(), GroupKind::Manual, None)
                .await
                .expect("create a group");
        }
    }

    /// Insert one `shadowsocks` row pointing at `port` and return its id.
    async fn insert_shadowsocks(&self, name: &str, port: u16) -> ServerId {
        let id = ServerId::new();
        let group = self
            .db
            .list_groups()
            .await
            .expect("list groups")
            .first()
            .expect("a group exists")
            .clone();
        self.db
            .apply_import(
                group.id,
                group.revision,
                vec![StoredServer::from_draft(
                    id,
                    group.id,
                    0,
                    ServerDraft {
                        name: name.to_owned(),
                        spec: ServerSpec::Shadowsocks(ShadowsocksSpec {
                            endpoint: Endpoint {
                                host: "127.0.0.1".to_owned(),
                                port,
                            },
                            method: "aes-128-gcm".to_owned(),
                            password: SecretString::new("farm-password"),
                            plugin: None,
                            plugin_opts: None,
                            source: SourceMeta {
                                source_kind: SourceKind::Manual,
                                source_name: None,
                                imported_at_ms: 0,
                                original_format: ImportFormat::Uri,
                            },
                        }),
                        compatibility: RuntimeCompatibility::Supported,
                        canonical_uri: None,
                        dedupe_key: format!("mega-live-{name}"),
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

// ── the run ────────────────────────────────────────────────────────────────────────────────────

/// The whole feature, end to end, against real engines and a real request.
///
/// The assertions are the user-visible facts: the third level appears in `ChainSnapshot.mega`, the
/// footer's `M` is one, port `25081` carries the request, and removing the chain closes the port and
/// leaves the two-level chain working.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts real sing-box processes and binds ports; run with --ignored"]
async fn the_third_level_carries_a_real_request() {
    let farm = ServerFarm::start(&sing_box_binary());
    let (destination_port, destination) = start_destination();
    let root = TempRoot::new();
    let service = root.service().await;

    let primary = root.insert_shadowsocks("primary", farm.ports[0]).await;
    let aux = root.insert_shadowsocks("aux", farm.ports[1]).await;
    let exit = root.insert_shadowsocks("exit", farm.ports[2]).await;

    let snapshot = service
        .connect_primary(primary)
        .await
        .expect("the primary starts");
    assert!(
        snapshot
            .applied
            .connections
            .iter()
            .any(|connection| connection.primary),
        "the primary is applied"
    );

    service.set_chain(true, None).await.expect("chain intent");
    let snapshot = service
        .toggle_aux(aux, None)
        .await
        .expect("the AUX channel starts");
    let parent_port = snapshot
        .applied
        .connections
        .iter()
        .find(|connection| !connection.primary && connection.server_id == aux)
        .map(|connection| connection.socks_addr.port())
        .expect("the AUX channel has a port");
    assert_eq!(parent_port, BASE + 1, "the AUX took slot 1");

    let target = neko_domain::ports::mega_port(BASE, 1).expect("third-level slot 1");
    let snapshot = service
        .toggle_mega(exit, parent_port, target)
        .await
        .expect("the third level starts");

    assert_eq!(
        snapshot.applied.slots.mega,
        neko_domain::RuntimeStatus::Running,
        "every planned chain is up: {:?}",
        snapshot.applied.last_error
    );
    assert_eq!(
        snapshot.chain.mega.len(),
        1,
        "the snapshot names the applied chain: {:?}",
        snapshot.chain.mega
    );
    let chain = &snapshot.chain.mega[0];
    assert_eq!(chain.server, exit);
    assert_eq!(chain.parent, aux);
    assert_eq!(chain.parent_port, parent_port);
    assert_eq!(chain.port, target);

    // The request. The destination is local, so this needs no internet — and it still crosses every
    // hop, because each server dials the next one by address.
    let response =
        http_via_socks(target, destination_port).expect("a request through the third level");
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "the destination answered: {response:?}"
    );
    destination.join().expect("the destination thread finishes");

    // LAN sharing is a property of the **connection**, not of a level (`ADR-0246`): the same `_`
    // move that opens an AUX channel opens a third-level exit, the process restarts with the
    // listener on `0.0.0.0`, and the chain still carries a request afterwards.
    let snapshot = service
        .toggle_lan(exit)
        .await
        .expect("the third-level exit can be shared with the LAN");
    let shared = snapshot
        .applied
        .connections
        .iter()
        .find(|connection| connection.server_id == exit)
        .expect("the exit is applied");
    assert!(shared.share_lan, "the exit is flagged as shared");
    assert!(
        shared.socks_addr.ip().is_unspecified(),
        "the listener moved off loopback: {}",
        shared.socks_addr
    );
    // A destination serves one request, so the LAN leg gets its own.
    let (lan_destination_port, lan_destination) = start_destination();
    let response = http_via_socks(target, lan_destination_port)
        .expect("a request through the LAN-shared third level");
    assert!(response.starts_with("HTTP/1.1 200"), "{response:?}");
    lan_destination
        .join()
        .expect("the LAN destination finishes");

    let snapshot = service
        .toggle_lan(exit)
        .await
        .expect("LAN sharing can be turned off");
    let unshared = snapshot
        .applied
        .connections
        .iter()
        .find(|connection| connection.server_id == exit)
        .expect("the exit is applied");
    assert!(!unshared.share_lan, "the exit is loopback-only again");

    // The two-level chain is untouched by the third level coming down.
    let snapshot = service
        .toggle_mega(exit, parent_port, target)
        .await
        .expect("the third level is removed");
    assert!(snapshot.chain.mega.is_empty(), "{:?}", snapshot.chain.mega);
    assert!(
        snapshot
            .applied
            .connections
            .iter()
            .any(|connection| !connection.primary && connection.server_id == aux),
        "the AUX channel keeps running"
    );
    assert!(
        TcpStream::connect_timeout(
            &SocketAddr::from((Ipv4Addr::LOCALHOST, target)),
            Duration::from_millis(300)
        )
        .is_err(),
        "the third-level port is closed"
    );

    // The temporary root has no daemon to own the children, so the test that started them stops
    // them: without this a rerun finds `24080` held by the previous run's Primary and fails at the
    // first `PortBusy`, which is a defect of the harness rather than of the chain.
    service
        .stop_runtime()
        .await
        .expect("the live runtime stops");
}
