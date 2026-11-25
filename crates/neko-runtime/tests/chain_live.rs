//! The chain gates of the implementation handbook, §3.1 — the executable half of `just chain-spikes`.
//!
//! # What this file is for
//!
//! Every claim the chain design makes about **what the pinned engines accept** is a hypothesis until
//! it is run against the pinned engines. The handbook puts those hypotheses in a table (S-CFG, S1,
//! S3, S5, …) and requires each one's result to be recorded in
//! `docs/architecture/chain-spike-results-v1.md` before PR A starts. This file is where the ones
//! that need a *binary* rather than a *network* live.
//!
//! # Why it is `#[ignore]`d
//!
//! Two of the gates below start a real engine and open a real socket. That is exactly what an
//! ordinary `cargo test` must not do, so nothing here runs by default; `just chain-spikes` is how a
//! human asks for it, and the handbook says that recipe must fail loudly rather than skip silently
//! when the pinned binaries are absent. [`engine`] is that rule: it panics naming every path it
//! tried and the variable that overrides them.
//!
//! # What each gate does and does not prove
//!
//! * **S-CFG** — the field names in the chain builders. `sing-box check` decodes strictly, so a
//!   pass is evidence about the names; the misspelled-key control below is what keeps that from
//!   being an assumption.
//! * **S1** — that an AUX config with a `detour` and **without** `domain_resolver` is valid. The
//!   second half of S1 (zero DNS queries on `udp/53`) is a live measurement and is not claimed here.
//! * **S3** — that Xray 26.3.27 accepts `finalmask` and `sockopt.dialerProxy` in the same
//!   `streamSettings`. Xray tolerates unknown fields, so this is **weaker** evidence than S-CFG:
//!   it rules out a parse error and nothing more. The live half (a curl through the tunnel) is not
//!   claimed here.
//! * **S5** — that a `chain-in` whose own proxy is dead does **not** fall back to `direct`. This is
//!   the fail-closed property the handbook calls a release blocker, and it is measured here against
//!   a real engine with a real request, with a control that proves the request path works at all.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use neko_runtime::chain::{
    chain_hop_socks, chain_in_inbound, chain_in_rule, set_detour, strip_domain_resolver,
};
use serde_json::{Value, json};

/// The session credentials the spikes use. A real one is 32 CSPRNG bytes, base64 (`CD-05`); the
/// length is what matters here, because the redactor's own rule keys off it.
const SESSION_PASSWORD: &str = "c2Vzc2lvbi1wYXNzd29yZC0zMi1ieXRlcy1sb25nISE";

/// The loopback port `chain-in` listens on in these fixtures.
const CHAIN_IN_PORT: u16 = 20417;
/// The Primary's ordinary SOCKS port in these fixtures.
const PRIMARY_SOCKS_PORT: u16 = 2080;
/// The AUX's own SOCKS port in these fixtures.
const AUX_SOCKS_PORT: u16 = 2096;
/// A second listener, used only by S5's control leg.
const DIRECT_SOCKS_PORT: u16 = 2097;

/// A UUID that is valid but belongs to nobody.
const PLACEHOLDER_UUID: &str = "00000000-0000-0000-0000-000000000001";

/// The workspace root: `crates/neko-runtime/tests/chain_live.rs` -> three levels up.
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .map_or_else(
            || PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            Path::to_path_buf,
        )
}

/// The pinned engine `name`, or a panic that names every path tried.
///
/// The default is the release bundle's own `bin/` directory for this machine's platform, which is
/// where `just upstreams` puts a verified pin. `NEKOTUI_SING_BOX` / `NEKOTUI_XRAY` override it with
/// an absolute path.
fn engine(name: &str) -> PathBuf {
    let env_key = format!("NEKOTUI_{}", name.to_uppercase().replace('-', "_"));
    let root = workspace_root();
    let candidates: Vec<PathBuf> = match std::env::var_os(&env_key) {
        Some(named) => vec![PathBuf::from(named)],
        None => ["darwin-arm64", "darwin-amd64", "linux-amd64", "linux-arm64"]
            .iter()
            .map(|platform| root.join("dist").join(platform).join("bin").join(name))
            .collect(),
    };
    candidates
        .iter()
        .find(|path| path.is_file())
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "no pinned `{name}`: tried {}. Run `just upstreams`, or set {env_key} to an \
                 absolute path. A spike that silently skipped here would report a pass it never \
                 measured (handbook §10).",
                candidates
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

/// A directory that deletes itself, so a failing spike leaves nothing behind.
struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let dir = std::env::temp_dir().join(format!("nekotui-chain-{tag}-{stamp}"));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        Self { dir }
    }

    /// Write `value` as a config file and return its path.
    fn write(&self, name: &str, value: &Value) -> PathBuf {
        let path = self.dir.join(name);
        let mut text = serde_json::to_string_pretty(value).expect("serialise a config");
        text.push('\n');
        std::fs::write(&path, text).expect("write a config");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// An engine process that is killed when the test ends, however it ends.
struct Running {
    child: Child,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The output of a config check, as one string, with the exit status kept apart.
fn run(binary: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|error| panic!("cannot run {}: {error}", binary.display()));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

/// `sing-box check -c <config>`.
fn sing_box_check(binary: &Path, config: &Path) -> (bool, String) {
    run(binary, &["check", "-c", &config.display().to_string()])
}

/// `xray run -test -c <config>`: parse the config and exit without listening.
fn xray_check(binary: &Path, config: &Path) -> (bool, String) {
    run(
        binary,
        &["run", "-test", "-c", &config.display().to_string()],
    )
}

/// The Primary's sing-box config with `chain-in` in it (handbook §4.4), built from the product's own
/// builders rather than from a hand-written literal — the point is to validate what the compiler
/// will emit, not what this file can type.
fn primary_with_chain() -> Value {
    json!({
        "log": { "level": "warn" },
        "inbounds": [
            {
                "type": "socks",
                "tag": "socks-in",
                "listen": "127.0.0.1",
                "listen_port": PRIMARY_SOCKS_PORT,
            },
            chain_in_inbound(CHAIN_IN_PORT, SESSION_PASSWORD),
        ],
        "outbounds": [
            {
                "type": "vless",
                "tag": "proxy",
                "server": "example.net",
                "server_port": 443,
                "uuid": PLACEHOLDER_UUID,
            },
            { "type": "direct", "tag": "direct" },
            { "type": "block", "tag": "block" },
        ],
        "route": { "rules": [
            chain_in_rule(),
            { "inbound": ["socks-in"], "outbound": "proxy" },
        ]},
    })
}

/// An AUX's sing-box config with the hop attached and `domain_resolver` removed (handbook §4.4).
fn aux_with_chain() -> Value {
    let mut proxy = json!({
        "type": "vless",
        "tag": "aux-proxy-1",
        "server": "example.net",
        "server_port": 443,
        "uuid": PLACEHOLDER_UUID,
        "domain_resolver": "local",
    });
    set_detour(&mut proxy).expect("the fixture is an object");
    strip_domain_resolver(&mut proxy);
    json!({
        "log": { "level": "warn" },
        "dns": {
            "servers": [{ "type": "udp", "tag": "local", "server": "223.5.5.5", "detour": "direct" }],
        },
        "inbounds": [{
            "type": "socks",
            "tag": "aux-in",
            "listen": "127.0.0.1",
            "listen_port": AUX_SOCKS_PORT,
        }],
        "outbounds": [
            proxy,
            chain_hop_socks(CHAIN_IN_PORT, SESSION_PASSWORD),
            { "type": "direct", "tag": "direct" },
        ],
        "route": { "rules": [{ "inbound": ["aux-in"], "outbound": "aux-proxy-1" }] },
    })
}

/// S-CFG. The pinned sing-box accepts the chain field names.
///
/// The control at the end is the load-bearing half: `sing-box check` decodes with unknown fields
/// rejected (`json: unknown field "userz"`), so a pass on a correct config is evidence about the
/// names rather than about a lenient decoder.
#[test]
#[ignore = "gate: needs the pinned sing-box; run `just chain-spikes`"]
fn s_cfg_the_pinned_sing_box_accepts_the_chain_field_names() {
    let binary = engine("sing-box");
    let scratch = Scratch::new("s-cfg");

    let config = scratch.write("primary.json", &primary_with_chain());
    let (accepted, log) = sing_box_check(&binary, &config);
    assert!(
        accepted,
        "the Primary config with `chain-in` was refused:\n{log}"
    );

    let config = scratch.write("aux.json", &aux_with_chain());
    let (accepted, log) = sing_box_check(&binary, &config);
    assert!(accepted, "the AUX config with the hop was refused:\n{log}");

    let mut broken = primary_with_chain();
    let inbound = &mut broken["inbounds"][1];
    inbound["userz"] = inbound["users"].take();
    let config = scratch.write("primary-misspelled.json", &broken);
    let (accepted, log) = sing_box_check(&binary, &config);
    assert!(
        !accepted,
        "a misspelled `users` was accepted, so this gate proves nothing about the names:\n{log}"
    );
    assert!(
        log.contains("unknown field"),
        "the refusal did not name the unknown field, so it failed for another reason:\n{log}"
    );
}

/// S1, the config half. An AUX with a `detour` and no `domain_resolver` is valid, and the key being
/// present is *also* valid — which is what makes `CD-08` a policy decision rather than a schema
/// requirement.
///
/// The DNS half of S1 (zero queries on `udp/53`) needs a live run and is not claimed here.
#[test]
#[ignore = "gate: needs the pinned sing-box; run `just chain-spikes`"]
fn s1_the_aux_config_validates_without_a_domain_resolver() {
    let binary = engine("sing-box");
    let scratch = Scratch::new("s1");

    let mut with_resolver = aux_with_chain();
    with_resolver["outbounds"][0]["domain_resolver"] = json!("local");
    let config = scratch.write("aux-with-resolver.json", &with_resolver);
    let (accepted, log) = sing_box_check(&binary, &config);
    assert!(
        accepted,
        "the control config — `domain_resolver` present — was refused, so the removal below \
         would prove nothing:\n{log}"
    );

    let config = scratch.write("aux-without-resolver.json", &aux_with_chain());
    let (accepted, log) = sing_box_check(&binary, &config);
    assert!(
        accepted,
        "the AUX config without `domain_resolver` was refused:\n{log}"
    );
    assert!(
        aux_with_chain()["outbounds"][0]
            .get("domain_resolver")
            .is_none(),
        "the fixture still carries `domain_resolver`, so this gate is not testing the removal"
    );

    eprintln!(
        "S1 config half: passed. The `udp/53` half is a live measurement and is recorded as \
         not-run in docs/architecture/chain-spike-results-v1.md."
    );
}

/// S3, the config half. Xray 26.3.27 accepts `finalmask` and `sockopt.dialerProxy` together.
///
/// Weaker than S-CFG on purpose, and the doc comment on this file says why: Xray's loader tolerates
/// unknown fields, so a pass rules out a parse error and nothing more. What it *does* prove is that
/// the merge in `ensure_dialer_proxy` leaves a config Xray still accepts — which is the one way a
/// careless merge could break the `WireGuard` sidecar.
#[cfg(feature = "warp")]
#[test]
#[ignore = "gate: needs the pinned Xray; run `just chain-spikes`"]
fn s3_xray_accepts_the_finalmask_beside_the_dialer_proxy() {
    use neko_domain::{ChainHop, SecretString, WarpDecoy, WgAccount};
    use neko_runtime::chain::CHAIN_HOP_TAG;
    use neko_runtime::warp::{wgconf, xray_wg};

    let binary = engine("xray");
    let scratch = Scratch::new("s3");

    let account = WgAccount {
        private_key: SecretString::new("cHJpdmF0ZS1rZXktcGxhY2Vob2xkZXI="),
        address_v4: "172.16.0.2".to_owned(),
        address_v6: "2606:4700:110:1:2:3:4:5".to_owned(),
        peer_public_key: wgconf::WARP_PEER_PUBLIC_KEY.to_owned(),
        mtu: 1280,
        reserved: Some(vec![117, 59, 252]),
        pre_shared_key: None,
        keepalive: None,
        device_id: "70d4d0b5".to_owned(),
        access_token: SecretString::new("token"),
        endpoint_ports: vec![2408, 500, 1701, 4500],
        created_at_ms: 1_700_000_000_000,
    };
    let chain = WarpDecoy::parse_chain("<b 0xc7000000010100>").expect("a decoy chain");
    let decoy = WarpDecoy::from_parts(chain, 4, 40, 70);
    let hop = ChainHop {
        port: CHAIN_IN_PORT,
        password: SecretString::new(SESSION_PASSWORD),
        epoch: 1,
    };

    // Control: the sidecar exactly as the product ships it with chain off.
    let plain = xray_wg::render(
        &account,
        &decoy,
        "162.159.195.1:500",
        AUX_SOCKS_PORT,
        Path::new("/run/warp/config.json"),
        None,
    )
    .expect("render the plain sidecar config");
    let plain: Value = serde_json::from_str(&plain.config_json).expect("parse the plain render");
    let path = scratch.write("sidecar-plain.json", &plain);
    let (accepted, log) = xray_check(&binary, &path);
    assert!(accepted, "the plain WGx sidecar config was refused:\n{log}");
    assert!(
        plain["outbounds"][0]["streamSettings"]
            .get("finalmask")
            .is_some(),
        "the fixture carries no `finalmask`, so this gate cannot show that the merge keeps it"
    );

    // Subject: the renderer's own chain config, not a hand-merged one — so the gate covers the code
    // the product actually runs (`CD-04`).
    let chained = xray_wg::render(
        &account,
        &decoy,
        "162.159.195.1:500",
        AUX_SOCKS_PORT,
        Path::new("/run/warp/config.json"),
        Some(&hop),
    )
    .expect("render the chained sidecar config");
    let config: Value =
        serde_json::from_str(&chained.config_json).expect("parse the chained render");

    let path = scratch.write("sidecar-chain.json", &config);
    let (accepted, log) = xray_check(&binary, &path);
    assert!(
        accepted,
        "Xray refused `finalmask` together with `sockopt.dialerProxy`:\n{log}"
    );
    assert_eq!(
        config["outbounds"][0]["streamSettings"]["finalmask"]["udp"][0]["type"], "noise",
        "the merge dropped or replaced the finalmask"
    );
    assert_eq!(
        config["outbounds"][0]["streamSettings"]["sockopt"]["dialerProxy"], CHAIN_HOP_TAG,
        "the merge did not attach the hop"
    );
    assert_eq!(
        config["outbounds"][1]["tag"], CHAIN_HOP_TAG,
        "the hop outbound is not in the sidecar's own list"
    );
    assert_eq!(
        config["outbounds"][1]["settings"]["servers"][0]["port"], CHAIN_IN_PORT,
        "the hop dials the Primary's chain-in port"
    );

    eprintln!(
        "S3 config half: passed through the renderer. The live half (a curl through the tunnel, UDP \
         visible at the Primary) is recorded as not-run in docs/architecture/chain-spike-results-v1.md."
    );
}

/// S5. A `chain-in` whose own proxy is dead fails the request instead of falling back to `direct`.
///
/// The handbook calls this a release blocker: if sing-box quietly sent chained traffic out of the
/// local interface when the chain broke, the product would be leaking the user's address at exactly
/// the moment the user asked it not to. The measurement is two runs of one config shape, differing
/// only in what the `proxy` outbound *is*:
///
/// * **leg A** — `proxy` is a working `direct` outbound. A request through `chain-in` must succeed.
///   This is the control that makes leg B mean something: it proves the session credentials are
///   accepted and the route rule really does send `chain-in` traffic to the tag it names. Without
///   it, leg B's failure could be a rejected password.
/// * **leg B** — `proxy` points at a closed port. The same request must fail, while `direct` is
///   still a declared outbound — so a fallback would have succeeded.
///
/// Each leg also checks a plain SOCKS inbound routed to `direct`, so a broken harness cannot read
/// as a pass.
#[test]
#[ignore = "gate: starts a real engine and needs the network; run `just chain-spikes`"]
fn s5_a_dead_primary_does_not_fall_back_to_direct() {
    let binary = engine("sing-box");
    let scratch = Scratch::new("s5");
    let credentials = format!("chain:{SESSION_PASSWORD}");

    // Leg A: the route rule and the credentials, with a `proxy` that works.
    let alive = scratch.write(
        "alive.json",
        &s5_config(&json!({ "type": "direct", "tag": "proxy" })),
    );
    let (accepted, log) = sing_box_check(&binary, &alive);
    assert!(accepted, "the S5 control fixture was refused:\n{log}");
    let through_chain = {
        let _engine = start(&binary, &alive);
        wait_for_listener(DIRECT_SOCKS_PORT);
        wait_for_listener(CHAIN_IN_PORT);
        let direct = curl_through_socks(DIRECT_SOCKS_PORT, None, S5_TARGET);
        assert!(
            direct.0,
            "the plain SOCKS leg failed, so this run measures the harness rather than the chain: {}",
            direct.1
        );
        curl_through_socks(CHAIN_IN_PORT, Some(&credentials), S5_TARGET)
    };
    assert!(
        through_chain.0,
        "a request through `chain-in` failed even with a working proxy, so leg B would prove \
         nothing about fail-closed: {}",
        through_chain.1
    );

    // Leg B: the same rule, with the Primary's own proxy unreachable while the process is alive.
    let dead = scratch.write(
        "dead.json",
        &s5_config(&json!({
            "type": "vless",
            "tag": "proxy",
            "server": "127.0.0.1",
            "server_port": 1,
            "uuid": PLACEHOLDER_UUID,
        })),
    );
    let (accepted, log) = sing_box_check(&binary, &dead);
    assert!(accepted, "the S5 subject fixture was refused:\n{log}");
    let subject = {
        let mut engine = start(&binary, &dead);
        wait_for_listener(DIRECT_SOCKS_PORT);
        wait_for_listener(CHAIN_IN_PORT);
        let result = curl_through_socks(CHAIN_IN_PORT, Some(&credentials), S5_TARGET);
        assert!(
            engine.child.try_wait().expect("poll the engine").is_none(),
            "the engine exited during the measurement, so its failure proves nothing"
        );
        result
    };
    assert!(
        !subject.0,
        "a request through `chain-in` SUCCEEDED while its proxy was dead — that is a direct \
         fallback, and it is the fail-closed violation S5 exists to catch: {}",
        subject.1
    );
}

/// The target both S5 legs ask for. A plain, widely reachable page: the question is whether the
/// request leaves the machine at all, not what the page says.
const S5_TARGET: &str = "https://example.com/";

/// The S5 fixture: `chain-in` routed to the `proxy` outbound, plus a plain SOCKS inbound routed to
/// `direct` so each leg carries its own harness control.
fn s5_config(subject: &Value) -> Value {
    json!({
        "log": { "level": "warn" },
        "inbounds": [
            chain_in_inbound(CHAIN_IN_PORT, SESSION_PASSWORD),
            {
                "type": "socks",
                "tag": "direct-in",
                "listen": "127.0.0.1",
                "listen_port": DIRECT_SOCKS_PORT,
            },
        ],
        "outbounds": [subject, { "type": "direct", "tag": "direct" }],
        "route": { "rules": [
            chain_in_rule(),
            { "inbound": ["direct-in"], "outbound": "direct" },
        ]},
    })
}

/// Start the engine on `config`. The returned guard kills it, however the test ends.
fn start(binary: &Path, config: &Path) -> Running {
    let child = Command::new(binary)
        .args(["run", "-c", &config.display().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the engine");
    Running { child }
}

/// Wait until `port` accepts a TCP connection, or fail after [`LISTENER_BUDGET`].
const LISTENER_BUDGET: Duration = Duration::from_secs(10);

fn wait_for_listener(port: u16) {
    let address = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    let deadline = Instant::now() + LISTENER_BUDGET;
    while Instant::now() < deadline {
        if TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("nothing listened on 127.0.0.1:{port} within {LISTENER_BUDGET:?}");
}

/// One request through a SOCKS5 proxy, as `(succeeded, curl's own report)`.
///
/// `curl` rather than a hand-rolled SOCKS client because the question is what a real client sees,
/// and because a hand-rolled one would be one more thing that could be wrong in a way that reads as
/// a pass. It is required to be present; a missing `curl` is a loud failure, not a skip.
fn curl_through_socks(port: u16, credentials: Option<&str>, target: &str) -> (bool, String) {
    let proxy = match credentials {
        Some(pair) => format!("socks5h://{pair}@127.0.0.1:{port}"),
        None => format!("socks5h://127.0.0.1:{port}"),
    };
    let output = Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--output",
            "/dev/null",
            "--write-out",
            "%{http_code}",
            "--max-time",
            "20",
            "--proxy",
            &proxy,
            target,
        ])
        .stdin(Stdio::null())
        .output()
        .expect("run curl: this gate needs it on PATH");
    let text = format!(
        "exit={:?} out={}{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

/// S6, the config half: the shapes **the product emits** for a third level are accepted by the pinned
/// engine, and a misspelling in the parent's entry is refused — so a pass here is evidence about the
/// field names and not about tolerance.
///
/// The shape under test comes from [`compile_plan`], not from a hand-written document: an AUX with a
/// `mega-in` per child and a child process with its own listener and hop. The network half (a real
/// three-node path) stays in the iteration report's live check.
#[test]
#[ignore = "gate: needs the pinned sing-box; run `just chain-spikes`"]
fn s6_the_pinned_sing_box_accepts_the_third_level_shapes() {
    use neko_domain::{
        ChainRoute, ChainSession, DesiredRuntime, Endpoint, GroupId, ImportFormat, Profile,
        ProfileId, RuntimeConnection, SecretString, ServerId, ServerSpec, SocksSpec, SocksVersion,
        SourceKind, SourceMeta,
    };
    use neko_runtime::singbox::{CompileInput, compile_plan};
    use std::collections::HashMap;

    fn socks(host: &str, port: u16) -> ServerSpec {
        ServerSpec::Socks(SocksSpec {
            endpoint: Endpoint {
                host: host.into(),
                port,
            },
            version: SocksVersion::V5,
            username: None,
            password: None,
            source: SourceMeta {
                source_kind: SourceKind::Manual,
                source_name: None,
                imported_at_ms: 0,
                original_format: ImportFormat::Uri,
            },
        })
    }

    fn connection(server_id: ServerId, port: u16, primary: bool) -> RuntimeConnection {
        RuntimeConnection {
            group_id: GroupId::new(),
            server_id,
            profile_id: ProfileId::new(),
            socks_port: Some(port),
            primary,
            share_lan: false,
            parent_port: None,
        }
    }

    let primary = ServerId::new();
    let aux = ServerId::new();
    let exit = ServerId::new();
    let mut specs = HashMap::new();
    specs.insert(primary, socks("primary.example", 1080));
    specs.insert(aux, socks("aux.example", 1080));
    specs.insert(exit, socks("exit.example", 1080));
    let mut child = connection(exit, 3081, false);
    child.parent_port = Some(2081);
    let input = CompileInput {
        desired: DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![
                connection(primary, 2080, true),
                connection(aux, 2081, false),
                child,
            ],
            chain: Some(ChainSession {
                port: CHAIN_IN_PORT,
                password: SecretString::new(SESSION_PASSWORD),
                generation: 1,
            }),
        },
        specs,
        profile: Profile {
            id: ProfileId::new(),
            name: "p".into(),
            selected_group_id: None,
            selected_server_id: None,
            ports: vec![PRIMARY_SOCKS_PORT],
            active: true,
        },
        split_rules: Vec::new(),
        primary_preferred_port: PRIMARY_SOCKS_PORT,
        controller_port: 9090,
        linux_auto_redirect: false,
        runtime_process_paths: Vec::new(),
        tun_exclude_interfaces: Vec::new(),
        tun_route_exclude_endpoints: Vec::new(),
        chain: Some(ChainRoute {
            port: CHAIN_IN_PORT,
            password: SecretString::new(SESSION_PASSWORD),
        }),
        sidecar_nodes: Vec::new(),
        name_forwarding_sidecars: Vec::new(),
        mega_in_ports: HashMap::from([(3081, 20_017)]),
        shuffle_in_ports: HashMap::new(),
    };
    let plan = compile_plan(&input).expect("the third-level plan compiles");
    let binary = engine("sing-box");
    let scratch = Scratch::new("s6");

    let aux_config = plan.aux.as_ref().expect("the parent AUX").config.clone();
    let path = scratch.write("aux.json", &aux_config);
    let (accepted, log) = sing_box_check(&binary, &path);
    assert!(
        accepted,
        "the AUX config with `mega-in` was refused:\n{log}"
    );

    let mega_config = plan.mega.first().expect("the child process").config.clone();
    let path = scratch.write("mega.json", &mega_config);
    let (accepted, log) = sing_box_check(&binary, &path);
    assert!(
        accepted,
        "the third-level process config was refused:\n{log}"
    );

    let mut broken = aux_config;
    let inbound = broken["inbounds"]
        .as_array_mut()
        .expect("inbounds")
        .iter_mut()
        .find(|inbound| inbound["tag"] == "mega-in-3081")
        .expect("the parent's entry");
    inbound["userz"] = inbound["users"].take();
    let path = scratch.write("aux-misspelled.json", &broken);
    let (accepted, log) = sing_box_check(&binary, &path);
    assert!(
        !accepted,
        "a misspelled `users` in `mega-in` was accepted, so this gate proves nothing:\n{log}"
    );
}
