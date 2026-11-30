// Tests extracted from `crates/neko-runtime/src/sidecar/process.rs` (lines 794-1447) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::warp::decoy::WarpDecoy;
#[cfg(unix)]
use crate::warp::fake_engine;
use crate::warp::profile::{WarpAttempt, WarpSecrets, WireGuardMaterial};
use crate::warp::secret;
use crate::warp::spec::{SidecarLaunch, render_for};
use crate::warp::variants::{WarpTransport, WarpVariant};
use crate::warp::wgconf::{WARP_PEER_PUBLIC_KEY, WgAccount};
use neko_domain::MasqueAccount;
use neko_domain::SidecarEngineKind;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
#[cfg(unix)]
use std::time::Instant as StdInstant;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nekotui-warp-engine-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    dir
}

fn account() -> MasqueAccount {
    MasqueAccount {
        private_key: secret("cHJpdmF0ZS1rZXktYnl0ZXM"),
        device_id: "8f3d0b12-0000-4000-8000-000000000001".to_owned(),
        access_token: secret("dG9rZW4tdmFsdWUtdGhhdC1pcy1zZWNyZXQ"),
        endpoint_pub_key: "-----BEGIN PUBLIC KEY-----\nMIIB...\n-----END PUBLIC KEY-----\n"
            .to_owned(),
        endpoint_v4: "162.159.192.1".to_owned(),
        endpoint_v6: String::new(),
        endpoint_h2_v4: "162.159.198.2".to_owned(),
        endpoint_h2_v6: String::new(),
        ipv4: "172.16.0.2".to_owned(),
        ipv6: String::new(),
        created_at_ms: 1_700_000_000_000,
    }
}

fn h3() -> WarpVariant {
    WarpVariant {
        id: "h3",
        transport: WarpTransport::H3,
        note: "QUIC",
    }
}

/// A launch for `variant`, rendered the way the caller renders it.
///
/// `RunningSidecar` no longer renders (supplement D7), so a test that wants a sidecar has to build
/// its launch first — through `render_for`, with the secrets and the attempt, exactly as
/// `WarpService` does. A test that constructed a `SidecarLaunch` by hand would be testing a launch
/// no renderer ever produces.
fn launch(config: &Path, port: u16, variant: &WarpVariant) -> SidecarLaunch {
    let secrets = WarpSecrets::Masque(account());
    render_for(
        &secrets,
        &WarpAttempt::Transport(*variant),
        port,
        config,
        None,
        crate::warp::sni::DEFAULT_MASQUE_SNI,
    )
    .expect("render")
}

/// A free loopback port, released before use. The engine binds it in between, which is the same
/// race `RunningSidecar::start` handles; a collision shows up as a clear `PortBusy` failure.
#[cfg(unix)]
fn free_port() -> u16 {
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port()
}

/// A busy profile port cannot erase the existing owner's config or identity.
///
/// A second app/service actor can ask for a profile whose sidecar already owns its stable port.
/// That is a refusal, not permission to clean that profile's runtime directory: the live process
/// may still need both files, and its owning actor is the only one that can stop it safely.
#[tokio::test]
async fn a_busy_port_does_not_sweep_the_existing_sidecar_files() {
    let dir = scratch("busy-preserves-owner");
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    std::fs::create_dir_all(&paths.dir).expect("sidecar directory");
    std::fs::write(&paths.config, "live config sentinel").expect("seed config");
    std::fs::write(&paths.run_pid, "live pid sentinel").expect("seed pid record");
    std::fs::write(&paths.log, "live log sentinel").expect("seed log");
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("busy port");
    let port = listener.local_addr().expect("listener address").port();
    let launch = launch(&paths.config, port, &h3());

    let error = RunningSidecar::start(
        Path::new("unused-engine"),
        &launch,
        port,
        paths.clone(),
        CancellationToken::new(),
    )
    .await
    .expect_err("a second owner must be refused before files are touched");

    assert_eq!(error.code, ErrorCode::PortBusy);
    assert_eq!(
        std::fs::read_to_string(&paths.config).expect("config remains"),
        "live config sentinel"
    );
    assert_eq!(
        std::fs::read_to_string(&paths.run_pid).expect("pid remains"),
        "live pid sentinel"
    );
    assert_eq!(
        std::fs::read_to_string(&paths.log).expect("log remains"),
        "live log sentinel"
    );
    drop(listener);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stand-in for the engine that listens, so `wait_ready` has something to find.
///
/// The port is read out of the **config the launch names on `-c`**, exactly as the real engine
/// reads it: since `ADR-0203` the MASQUE sidecar is Xray, whose argv carries no `-p`, and a fake
/// that demanded one would be asserting a contract no renderer has. A wrong renderer (a config
/// without an inbound port, or no `-c` at all) fails the fake the way it would fail the real
/// thing.
///
/// `exec` is load-bearing. Without it the shell is the process `RunningSidecar` owns and `nc` is its
/// child, so stopping the sidecar kills the shell and **orphans the listener** — measured on this
/// machine: after `/bin/kill -TERM` on the script, `lsof` still showed `nc` holding the port. A
/// fake that leaks a port would make every later test in the file fail for a reason that has
/// nothing to do with what they assert.
///
/// `nc -l` accepts one connection and exits, which is enough: `wait_ready` connects once, and the
/// death-detection test kills the process rather than waiting for it to drain.
#[cfg(unix)]
fn listener_script() -> &'static str {
    "config=\"\"\n\
     while [ $# -gt 0 ]; do\n\
     \x20 if [ \"$1\" = \"-c\" ]; then config=\"$2\"; shift; fi\n\
     \x20 shift\n\
     done\n\
     [ -n \"$config\" ] || { echo 'no -c in argv' >&2; exit 1; }\n\
     port=$(sed -n 's/.*\"port\": *\\([0-9][0-9]*\\).*/\\1/p' \"$config\" | head -n 1)\n\
     [ -n \"$port\" ] || { echo 'no inbound port in the config' >&2; exit 1; }\n\
     exec nc -l 127.0.0.1 \"$port\"\n"
}

/// Gate G-4: a fake engine that binds the port reaches `Ready`, and every file it owns exists
/// with the right mode.
#[cfg(unix)]
#[tokio::test]
async fn a_fake_engine_that_binds_the_port_reaches_ready() {
    let dir = scratch("ready");
    let port = free_port();
    let binary = fake_engine(&dir, listener_script());
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    let launch = launch(&paths.config, port, &h3());
    let running = RunningSidecar::start(
        &binary,
        &launch,
        port,
        paths.clone(),
        CancellationToken::new(),
    )
    .await
    .expect("the fake engine binds");

    assert_eq!(running.port(), port);
    assert_eq!(running.variant(), "h3");
    assert!(
        running.paths().config.is_file(),
        "the config exists while alive"
    );
    assert!(running.paths().run_pid.is_file(), "the pid is recorded");
    let child_pid = running.child.id().expect("the fake sidecar has a pid");
    let recorded = decode_identity(
        &std::fs::read_to_string(&running.paths().run_pid).expect("read child identity"),
    )
    .expect("identity record parses");
    assert_eq!(
        recorded.pid, child_pid,
        "the pid file names xray, not nekotui"
    );
    for path in [&paths.config, &paths.run_pid, &paths.log] {
        let mode = std::fs::metadata(path).expect("stat").permissions().mode() & 0o777;
        assert_eq!(
            mode,
            0o600,
            "{} must not be readable by others",
            path.display()
        );
    }

    running.stop().await.expect("stop");
    assert!(
        !paths.config.exists() && !paths.run_pid.exists(),
        "the secret and the pid record go when the sidecar does"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `mieru` launch is driven by **environment**, and its stdout belongs in `engine.log`
/// (`ADR-0251`).
///
/// The renderer names the file through `MIERU_CONFIG_JSON_FILE` rather than `-c`, so this proves
/// the process owner applies the launch's variables. The protobuf variable is cleared first
/// because `mieru` checks it **before** the JSON one: an inherited value would silently win over
/// the file this run wrote. `mieru` also logs to stdout, so a launch that did not capture it
/// would put its `FATAL` lines somewhere the interface cannot read.
#[cfg(unix)]
#[tokio::test]
async fn a_mieru_launch_applies_its_env_and_captures_stdout() {
    let dir = scratch("mieru-env");
    let port = free_port();
    let body = format!(
        "echo \"json=$MIERU_CONFIG_JSON_FILE\"\n\
         echo \"proto=${{MIERU_CONFIG_FILE-unset}}\"\n\
         exec nc -l 127.0.0.1 {port}"
    );
    let binary = fake_engine(&dir, &body);
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    let launch = SidecarLaunch {
        config_json: "{\"rpcPort\":0}\n".to_owned(),
        argv: Vec::new(),
        label: "mieru".to_owned(),
        env: vec![(
            "MIERU_CONFIG_JSON_FILE".to_owned(),
            paths.config.display().to_string(),
        )],
        capture_stdout: true,
        engine: crate::sidecar::SidecarEngineKind::Mieru,
    };
    let running = RunningSidecar::start(
        &binary,
        &launch,
        port,
        paths.clone(),
        CancellationToken::new(),
    )
    .await
    .expect("the fake engine binds");

    // The drain task runs beside the readiness wait, so the file may take a tick to fill.
    let deadline = StdInstant::now() + Duration::from_secs(5);
    let mut log = String::new();
    while StdInstant::now() < deadline {
        log = std::fs::read_to_string(&paths.log).unwrap_or_default();
        if log.contains("proto=") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        log.contains(&format!("json={}", paths.config.display())),
        "the launch's variable reached the engine: {log:?}"
    );
    assert!(
        log.contains("proto=unset"),
        "the inherited protobuf variable was cleared first: {log:?}"
    );

    running.stop().await.expect("stop");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Gate G-6: an engine that exits during startup sweeps the config on the way out.
#[cfg(unix)]
#[tokio::test]
async fn an_engine_that_exits_during_startup_leaves_nothing_behind() {
    let dir = scratch("exits");
    let port = free_port();
    let binary = fake_engine(&dir, "echo 'boom: no such key' >&2\nexit 1");
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    let launch = launch(&paths.config, port, &h3());
    let error = RunningSidecar::start(
        &binary,
        &launch,
        port,
        paths.clone(),
        CancellationToken::new(),
    )
    .await
    .expect_err("the engine exits");
    assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
    assert!(
        !paths.config.exists() && !paths.run_pid.exists(),
        "a failed start must not leave the private key on disk"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Gate G-4, second half: a process that dies while running is observable within the poll
/// interval, and the sweep happens with it.
#[cfg(unix)]
#[tokio::test]
async fn a_sidecar_that_dies_is_observed_and_swept() {
    let dir = scratch("dies");
    let binary = fake_engine(&dir, listener_script());
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    // `free_port` closes its probe listener before the fake engine binds, so two tests running in
    // parallel can pick the same port and the loser exits before this test can terminate it. That is
    // a property of the test's port choice, not of the sweep, so a fresh port is tried until the
    // engine is actually alive; the assertion that matters is below.
    let mut started = None;
    for _ in 0..5 {
        let port = free_port();
        let launch = launch(&paths.config, port, &h3());
        let mut candidate = RunningSidecar::start(
            &binary,
            &launch,
            port,
            paths.clone(),
            CancellationToken::new(),
        )
        .await
        .expect("starts");
        if candidate.poll_exit().expect("poll").is_none() {
            started = Some(candidate);
            break;
        }
    }
    let mut running = started.expect("the fake sidecar kept exiting before it was terminated");
    assert!(running.poll_exit().expect("poll").is_none(), "alive");

    let pid = running.child.id().expect("a pid");
    terminate(pid);
    let deadline = StdInstant::now() + Duration::from_secs(5);
    let mut seen = false;
    while StdInstant::now() < deadline {
        if running.poll_exit().expect("poll").is_some() {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(seen, "the death must be visible, and quickly");
    assert!(!paths.config.exists(), "and the secret goes with it");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Gate G-5: a pid whose recorded identity does not match the live process is **not** killed.
/// This is the test that keeps a recycled pid from costing an unrelated program its life.
#[cfg(unix)]
#[test]
fn a_pid_file_whose_identity_does_not_match_is_left_alone() {
    let dir = scratch("foreign");
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    std::fs::create_dir_all(&paths.dir).expect("dir");
    std::fs::write(&paths.config, "{\"private_key\":\"secret\"}").expect("config");

    // A live process we did not start — this very test binary.
    let me = neko_platform::ProcessIdentity::current().expect("identity");
    // The same pid, an identity that cannot be the live process's.
    let impostor = neko_platform::ProcessInstance {
        pid: me.pid,
        start_id: format!("not-{}-{}", me.start_id, std::process::id()),
    };
    std::fs::write(&paths.run_pid, encode_identity(&impostor)).expect("pid file");

    let outcome = sweep_orphans(&paths).expect("sweep");
    assert!(
        !outcome.killed_own,
        "a mismatched identity must not be killed"
    );
    assert!(
        outcome.left_foreign,
        "and the refusal is reported, not silent"
    );
    assert!(outcome.removed_config, "the stale secret still goes");
    assert!(
        !paths.config.exists() && !paths.run_pid.exists(),
        "both files are replaced so the next start is clean"
    );
    assert_eq!(
        neko_platform::ProcessIdentity::inspect(me.pid)
            .expect("inspect")
            .expect("still here"),
        me,
        "this process must still be running; it is the test"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The positive half of gate G-5: a matching identity **is** reaped, so a crash does not leave a
/// sidecar holding the port forever.
#[cfg(unix)]
#[test]
fn an_orphan_with_our_own_identity_is_terminated() {
    let dir = scratch("orphan");
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    std::fs::create_dir_all(&paths.dir).expect("dir");
    std::fs::write(&paths.config, "{\"private_key\":\"secret\"}").expect("config");

    // A real child of ours, so its identity is one we can also observe.
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "sleep 30"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn");
    let pid = child.id();
    let identity = neko_platform::ProcessIdentity::inspect(pid)
        .expect("inspect")
        .expect("the child is running");
    std::fs::write(&paths.run_pid, encode_identity(&identity)).expect("pid file");

    let outcome = sweep_orphans(&paths).expect("sweep");
    assert!(outcome.killed_own, "our own orphan is reaped");
    assert!(!outcome.left_foreign);
    // Reap, then assert. On unix a child that has exited but has not been waited for stays in the
    // process table as a **zombie**, and `ps` — which is how `ProcessIdentity` answers on macOS —
    // reports a zombie exactly as it reports a live process. Measured on this machine:
    // `ps -p <pid> -o lstart=` succeeds and prints `Z` for a killed, unreaped child, so
    // "the pid disappeared" is not observable until the parent waits.
    //
    // This is not a quirk of the test harness, and it is the reason the assertion is shaped the
    // way it is: in the product, the orphan being swept was parented by a *previous* run of this
    // binary, so the operating system has already reparented and reaped it and `ps` does not see
    // it. Here the only thing that can reap it is this test.
    let _ = child.wait();
    assert!(
        neko_platform::ProcessIdentity::inspect(pid)
            .expect("inspect")
            .is_none(),
        "a reaped child leaves nothing behind for the next start-up to reconcile"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_stale_pid_file_for_a_dead_process_is_swept_without_killing_anything() {
    let dir = scratch("stale");
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    std::fs::create_dir_all(&paths.dir).expect("dir");
    std::fs::write(&paths.run_pid, "4294967295\tpid:4294967295").expect("pid file");
    let outcome = sweep_orphans(&paths).expect("sweep");
    assert!(!outcome.killed_own && !outcome.left_foreign);
    assert!(!paths.run_pid.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_malformed_pid_file_is_an_error_rather_than_a_silent_overwrite() {
    let dir = scratch("malformed");
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    std::fs::create_dir_all(&paths.dir).expect("dir");
    std::fs::write(&paths.run_pid, "not a pid file at all").expect("pid file");
    let error = sweep_orphans(&paths).expect_err("malformed");
    assert_eq!(error.code, ErrorCode::IoError);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn a_busy_port_is_reported_as_port_busy_not_as_a_crash() {
    let dir = scratch("busy");
    let holder = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
    let port = holder.local_addr().expect("addr").port();
    let binary = fake_engine(&dir, listener_script());
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    let launch = launch(&paths.config, port, &h3());
    let error = RunningSidecar::start(
        &binary,
        &launch,
        port,
        paths.clone(),
        CancellationToken::new(),
    )
    .await
    .expect_err("the port is taken");
    assert_eq!(
        error.code,
        ErrorCode::PortBusy,
        "a busy port is its own diagnosis; the WARP port is derived, so the message must say so"
    );
    // The wording is asserted because the *remedy* is in it, and the remedy changed with
    // `ADR-0118`: the old text sent the user to `NEKOTUI_BASE_PORT`, which moves a distribution
    // block the sidecar no longer has. What is true now is that the port is the operating
    // system's choice, so the holder is whatever took it in the window between the probe and the
    // bind — and a retry is what picks a different one.
    assert!(
        error
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("chosen by the operating system"),
        "{}",
        error.detail.as_deref().unwrap_or_default()
    );
    assert!(
        !error
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("NEKOTUI_BASE_PORT"),
        "the port is not in a movable block any more, so the remedy must not name one"
    );
    assert!(
        !paths.config.exists(),
        "and the config never reaches the disk"
    );
    drop(holder);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn a_cancelled_start_does_not_leave_a_config_behind() {
    let dir = scratch("cancelled");
    let port = free_port();
    let binary = fake_engine(&dir, listener_script());
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let launch = launch(&paths.config, port, &h3());
    let error = RunningSidecar::start(&binary, &launch, port, paths.clone(), cancellation)
        .await
        .expect_err("cancelled");
    assert_eq!(error.code, ErrorCode::Cancelled);
    assert!(
        !paths.config.exists(),
        "the secret goes on the cancel path too"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The tail helper must not panic on a multi-byte boundary, which is the whole reason it walks
/// back to one.
#[test]
fn the_log_tail_is_cut_on_a_character_boundary() {
    let dir = scratch("tail");
    let path = dir.join(LOG_NAME);
    let text = "ё".repeat(400);
    std::fs::write(&path, &text).expect("write");
    let last = tail(&path, 101);
    assert!(
        last.chars().all(|c| c == 'ё'),
        "got {:?}",
        &last[..last.len().min(8)]
    );
    assert!(last.len() <= 104);
    assert_eq!(
        tail(&dir.join("absent.log"), 10),
        "(the WARP sidecar log is empty or unreadable)"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The log's name is engine-neutral and is spelled in two crates. They are pinned to each other
/// because a disagreement is a diagnostic that cannot find the file it is asking the user for:
/// `doctor` reads one path, the engine writes the other.
#[test]
fn the_log_name_is_the_same_in_the_paths_and_the_engine() {
    assert_eq!(
        LOG_NAME,
        neko_platform::AppPaths::WARP_SIDECAR_LOG_NAME,
        "two crates name one file"
    );
    assert_eq!(LOG_NAME, "engine.log");
    assert!(
        !LOG_NAME.contains("xray"),
        "the sidecar's log must not name one of the two engines: {LOG_NAME}"
    );
    let dir = scratch("log-name");
    let paths = SidecarRuntimePaths::under(dir.join("run"));
    assert_eq!(
        paths.log.file_name().and_then(|v| v.to_str()),
        Some(LOG_NAME)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A launch carries its own name and engine, so the process owner can run either engine without
/// knowing what a profile is (supplement D7).
#[test]
fn the_engine_records_the_label_it_was_given_and_not_a_variant_it_guessed() {
    let secrets = WarpSecrets::Masque(account());
    let wireguard = WarpSecrets::WireGuard(WireGuardMaterial {
        account: WgAccount {
            private_key: secret("cHJpdmF0ZS1rZXktYnl0ZXM"),
            address_v4: "172.16.0.2".to_owned(),
            address_v6: String::new(),
            peer_public_key: WARP_PEER_PUBLIC_KEY.to_owned(),
            mtu: 1280,
            reserved: None,
            pre_shared_key: None,
            keepalive: None,
            device_id: String::new(),
            access_token: secret(""),
            endpoint_ports: vec![2408],
            created_at_ms: 1_700_000_000_000,
        },
        decoy: WarpDecoy::none(),
        endpoint: "162.159.195.1".to_owned(),
    });
    let masque = render_for(
        &secrets,
        &WarpAttempt::Transport(h3()),
        2096,
        Path::new("/run/warp/config.json"),
        None,
        crate::warp::sni::DEFAULT_MASQUE_SNI,
    )
    .expect("render");
    assert_eq!(masque.label, "h3");
    assert_eq!(masque.engine, SidecarEngineKind::Xray);

    let wg = render_for(
        &wireguard,
        &WarpAttempt::Endpoint {
            address: "162.159.195.1".to_owned(),
            port: 2408,
        },
        2096,
        Path::new("/run/warp/config.json"),
        None,
        crate::warp::sni::DEFAULT_MASQUE_SNI,
    )
    .expect("render");
    assert_eq!(wg.label, "wg:162.159.195.1:2408");
    assert_eq!(wg.engine, SidecarEngineKind::Xray);
    // Both transports ride the same binary since `ADR-0203`; the configs are what differ.
    assert_eq!(wg.argv[0], "run");
    assert_eq!(masque.argv[0], "run");
    assert_ne!(wg.config_json, masque.config_json);
}

/// The dispatch refuses a pair that cannot work rather than rendering something plausible: the
/// alternative is the engine's own confused error, three layers from the reason.
#[test]
fn an_attempt_and_a_profile_that_disagree_are_refused() {
    let secrets = WarpSecrets::Masque(account());
    let error = render_for(
        &secrets,
        &WarpAttempt::Endpoint {
            address: "162.159.195.1".to_owned(),
            port: 2408,
        },
        2096,
        Path::new("/run/warp/config.json"),
        None,
        crate::warp::sni::DEFAULT_MASQUE_SNI,
    )
    .expect_err("a MASQUE account has no WireGuard endpoint");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
    let text = format!("{} {}", error.message, error.detail.unwrap_or_default());
    assert!(text.contains("attempt"), "the mismatch is named: {text}");
    assert!(
        text.contains("defect"),
        "and it is identified as a dispatch defect: {text}"
    );
}
