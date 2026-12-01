// Tests extracted from `crates/neko-control/src/warp.rs` (lines 2631-2893) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use serde_json::json;

fn hop(port: u16, password: &str, epoch: u64) -> ChainHop {
    ChainHop {
        port,
        password: neko_domain::SecretString::new(password),
        epoch,
    }
}

/// P0.3: the digest follows the spec, and only the spec.
#[test]
fn the_spec_digest_follows_the_spec_and_nothing_else() {
    let a = spec_digest(&json!({"private_key": "k1", "decoy": "d"}), None, "");
    assert_eq!(
        a,
        spec_digest(&json!({"private_key": "k1", "decoy": "d"}), None, "")
    );
    assert_ne!(
        a,
        spec_digest(&json!({"private_key": "k2", "decoy": "d"}), None, "")
    );
    assert_ne!(
        a,
        spec_digest(&json!({"private_key": "k1", "decoy": "e"}), None, "")
    );
}

/// `CD-24`/`CD-09`: the hop joins the digest, so a changed hop or a moved `epoch` is a restart,
/// and the same spec with the same hop is a reuse. The sidecar's own port is still not part of
/// the spec half — only the **hop's** port is, and it is the hop's, which is fixed per session.
#[test]
fn the_spec_digest_follows_the_chain_hop() {
    let spec = json!({"private_key": "k1", "decoy": "d"});
    let hop_a = hop(20_417, "secret", 1);
    let base = spec_digest(&spec, Some(&hop_a), "");
    assert_eq!(
        base,
        spec_digest(&spec, Some(&hop(20_417, "secret", 1)), "")
    );
    // No hop is not the same as a hop.
    assert_ne!(base, spec_digest(&spec, None, ""));
    // A moved epoch restarts the sidecar; so does a changed port or password.
    assert_ne!(
        base,
        spec_digest(&spec, Some(&hop(20_417, "secret", 2)), "")
    );
    assert_ne!(
        base,
        spec_digest(&spec, Some(&hop(20_418, "secret", 1)), "")
    );
    assert_ne!(base, spec_digest(&spec, Some(&hop(20_417, "other", 1)), ""));
}

/// A running sidecar serves only the spec it was started from, and an empty digest matches
/// nothing, not even another empty digest.
#[test]
fn a_running_sidecar_is_reused_only_for_its_own_spec() {
    assert!(reusable("abc", "abc"));
    assert!(!reusable("abc", "abd"));
    assert!(!reusable("", ""));
}

/// The name a new node carries is the same four-level choice the start loop makes, resolved
/// **once** (`ADR-0203`). The default and `auto` are deliberately absent: the first must remain
/// changeable in a future release, and `auto` must keep walking at start rather than being pinned
/// to today's first candidate.
#[test]
fn a_new_masque_node_carries_a_named_level_but_not_the_default_or_auto() {
    let cfg = |stored: Option<&str>, env: Option<&str>, candidates: &[&str]| AppConfig {
        warp_masque_sni: stored.map(str::to_owned),
        warp_masque_sni_env: env.map(str::to_owned),
        warp_masque_sni_candidates: candidates.iter().map(|v| (*v).to_owned()).collect(),
        ..AppConfig::default()
    };

    assert_eq!(
        sni_for_new_node(&cfg(Some("yandex.ru"), None, &[]))
            .expect("a name")
            .as_deref(),
        Some("yandex.ru"),
        "the configuration file is the persistent level"
    );
    assert_eq!(
        sni_for_new_node(&cfg(None, Some("ozon.ru"), &[]))
            .expect("a name")
            .as_deref(),
        Some("ozon.ru"),
        "the environment is a one-run level and wins over the file"
    );
    assert_eq!(
        sni_for_new_node(&cfg(Some("yandex.ru"), Some("ozon.ru"), &[]))
            .expect("a name")
            .as_deref(),
        Some("ozon.ru")
    );
    assert_eq!(
        sni_for_new_node(&cfg(None, None, &[])).expect("the default"),
        None,
        "the documented default stays unwritten"
    );
    assert_eq!(
        sni_for_new_node(&cfg(Some("auto"), None, &["yandex.ru"])).expect("auto"),
        None,
        "auto stays a start-time walk"
    );
    assert_eq!(
        sni_for_new_node(&cfg(Some("162.159.198.2"), None, &[]))
            .expect_err("an address is not a name")
            .code,
        ErrorCode::InvalidArgument,
        "the acquire refuses a name the sidecar could only fail on"
    );
}

fn source() -> neko_domain::SourceMeta {
    neko_domain::SourceMeta {
        source_kind: neko_domain::SourceKind::Manual,
        source_name: None,
        imported_at_ms: 0,
        original_format: neko_domain::ImportFormat::Mixed,
    }
}

fn vless_with(transport: neko_domain::Transport) -> neko_domain::ServerSpec {
    neko_domain::ServerSpec::Vless(neko_domain::VlessSpec {
        endpoint: neko_domain::Endpoint {
            host: "example.com".into(),
            port: 443,
        },
        uuid: neko_domain::SecretString::new("00000000-0000-4000-8000-000000000001"),
        flow: None,
        encryption: None,
        transport,
        tls: neko_domain::TlsOptions::default(),
        packet_encoding: None,
        source: source(),
    })
}

/// The stored engine is the one the job names, and the caller does not choose it. AWG needs lx
/// even as a Primary; an Xray-only **AUX** is a sidecar while a Primary on Xray keeps the
/// coordinator-managed engine; an XHTTP row whose stored engine is the fork is an lx sidecar even
/// as a Primary; and a stock node is compiled into the plan instead of starting a process
/// (`ADR-0209`, `ADR-0210`, `ADR-0212`, `ADR-0213`).
#[test]
fn a_sidecar_job_names_the_stored_engine_and_the_primary_keeps_its_xray() {
    use neko_domain::RequiredBackend;
    let conf = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.8.1.7/32
S1 = 105
S2 = 23
S3 = 40
S4 = 12

[Peer]
PublicKey = AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=
Endpoint = 198.51.100.9:37330
";
    let neko_domain::wgconf::WgConf::Amnezia(import) =
        neko_domain::wgconf::parse_wireguard(conf).expect("an AWG profile")
    else {
        panic!("S1 is set, so this is not vanilla WireGuard");
    };
    let awg = neko_domain::ServerSpec::Awg(Box::new(import.into_spec(source())));
    let job = sidecar_job_for(&awg, RequiredBackend::SingBoxLx, true).expect("AWG needs a sidecar");
    assert!(matches!(job, neko_runtime::sidecar::SidecarJob::Awg(_)));
    assert_eq!(job.engine(), neko_domain::SidecarEngineKind::SingBoxLx);

    let xhttp = vless_with(neko_domain::Transport::Xhttp {
        path: "/".into(),
        host: None,
        mode: neko_domain::XhttpMode::Auto,
        extra: None,
    });
    // New imports classify as lx, and a Primary on lx is a sidecar like AWG.
    let job = sidecar_job_for(&xhttp, xhttp.required_backend(), false)
        .expect("an XHTTP node needs the fork");
    assert!(matches!(job, neko_runtime::sidecar::SidecarJob::Lx(_)));
    assert_eq!(job.engine(), neko_domain::SidecarEngineKind::SingBoxLx);
    let job = sidecar_job_for(&xhttp, RequiredBackend::SingBoxLx, true)
        .expect("a Primary on lx is a sidecar too");
    assert!(matches!(job, neko_runtime::sidecar::SidecarJob::Lx(_)));

    // A compatibility row stored on Xray stays there: it is an AUX sidecar, and the Primary
    // keeps the coordinator-managed Xray.
    let job =
        sidecar_job_for(&xhttp, RequiredBackend::Xray, false).expect("an Xray AUX is a sidecar");
    assert!(matches!(job, neko_runtime::sidecar::SidecarJob::Xray(_)));
    assert_eq!(job.engine(), neko_domain::SidecarEngineKind::Xray);
    assert!(
        sidecar_job_for(&xhttp, RequiredBackend::Xray, true).is_none(),
        "the Primary keeps the coordinator-managed Xray"
    );

    let stock = vless_with(neko_domain::Transport::Tcp);
    assert!(
        sidecar_job_for(&stock, stock.required_backend(), false).is_none(),
        "a stock node is compiled into the plan"
    );
}

/// An imported non-WARP `Wg` row whose stored port list is empty (written before the parser kept
/// the file's port) still dials the port its `tunnel` names; a WARP row keeps the empty list so its
/// registration sweep and Cloudflare probe stay intact.
#[test]
fn an_old_plain_wg_row_recovers_its_stored_port_but_a_warp_row_does_not() {
    let account = |peer: &str, ports: Vec<u16>| neko_domain::WgAccount {
        private_key: neko_domain::SecretString::new("placeholder"),
        address_v4: "10.2.0.2".into(),
        address_v6: String::new(),
        peer_public_key: peer.into(),
        mtu: 1420,
        reserved: None,
        pre_shared_key: None,
        keepalive: Some(25),
        device_id: String::new(),
        access_token: neko_domain::SecretString::new(""),
        endpoint_ports: ports,
        created_at_ms: 0,
    };
    let spec = |peer: &str| {
        neko_domain::ServerSpec::Wg(neko_domain::WgWarpSpec {
            tunnel: neko_domain::Endpoint {
                host: "198.51.100.9".into(),
                port: 51820,
            },
            account: account(peer, Vec::new()),
            decoy: neko_domain::WarpDecoy::none(),
            source: source(),
        })
    };

    let plain = secrets_from_spec(&spec("AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA="))
        .expect("a WireGuard profile");
    let WarpSecrets::WireGuard(plain) = plain else {
        panic!("a Wg spec is WireGuard");
    };
    assert_eq!(plain.account.endpoint_ports, vec![51820]);

    let warp = secrets_from_spec(&spec(neko_domain::WARP_PEER_PUBLIC_KEY)).expect("a WARP profile");
    let WarpSecrets::WireGuard(warp) = warp else {
        panic!("a Wg spec is WireGuard");
    };
    assert!(
        warp.account.endpoint_ports.is_empty(),
        "a WARP registration must keep sweeping its advertised ports"
    );
}
#[test]
fn only_a_lost_port_is_retried_and_only_while_attempts_remain() {
    let busy = PublicError::new(ErrorCode::PortBusy, "the port is taken");
    for attempt in 0..SIDECAR_PORT_ATTEMPTS - 1 {
        assert!(
            is_retryable_port_collision(&busy, attempt),
            "attempt {attempt} still has a fresh port to try"
        );
    }
    assert!(
        !is_retryable_port_collision(&busy, SIDECAR_PORT_ATTEMPTS - 1),
        "the last attempt reports the collision instead of looping"
    );
    // The child lost the race after the reservation was released, so the engine's own line is
    // the evidence when it reached the file log. Under a 32-wide sweep this is the shape the
    // failure usually takes.
    let bind_failure = PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "the sidecar exited during startup",
    )
    .detail("2026-11-22T21:39:55Z listen tcp 127.0.0.1:55217: bind: address already in use");
    assert!(is_retryable_port_collision(&bind_failure, 0));
    assert!(!is_retryable_port_collision(
        &bind_failure,
        SIDECAR_PORT_ATTEMPTS - 1
    ));
    // The engine usually writes the bind failure to stderr, which is streamed rather than kept
    // in the file `tail` reads. The shape alone must still be retried, or the common case is
    // missed.
    let exited_without_detail = PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "the WARP sidecar exited during startup: exit status: 1",
    );
    assert!(is_retryable_port_collision(&exited_without_detail, 0));
    for code in [
        ErrorCode::SidecarEngineUnavailable,
        ErrorCode::SidecarUnreachable,
        ErrorCode::Internal,
    ] {
        assert!(
            !is_retryable_port_collision(&PublicError::new(code, "no"), 0),
            "{code:?} is not a port collision"
        );
    }
    // An engine rejection is not a collision even though it is the same code.
    assert!(!is_retryable_port_collision(
        &PublicError::new(ErrorCode::ExternalProcessFailed, "invalid config")
            .detail("decode config: unknown field \"mode\""),
        0
    ));
}
