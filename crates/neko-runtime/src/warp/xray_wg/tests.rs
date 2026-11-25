// Tests extracted from `crates/neko-runtime/src/warp/xray_wg.rs` (lines 282-646) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::warp::decoy::WarpDecoy;
use crate::warp::wgconf;
use neko_domain::{SecretString, WgAccount};
use std::path::Path;

fn account() -> WgAccount {
    WgAccount {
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
    }
}

fn decoy() -> WarpDecoy {
    let parts = WarpDecoy::parse_chain("<b 0xc7000000010100>").expect("chain");
    WarpDecoy::from_parts(parts, 4, 40, 70)
}

fn render_default(account: &WgAccount, decoy: &WarpDecoy) -> SidecarLaunch {
    render(
        account,
        decoy,
        "162.159.195.1:500",
        2096,
        Path::new("/run/warp/config.json"),
        None,
    )
    .expect("render")
}

/// The label names the **peer**, not the listener: the same `port` argument is the SOCKS port,
/// and a label built from it would credit the sweep with dialling an endpoint it never dialled.
#[test]
fn the_launch_label_names_the_peer_port_and_not_the_socks_port() {
    let launch = render_default(&account(), &decoy()); // peer 162.159.195.1:500, SOCKS 2096
    assert_eq!(launch.label, "wg:162.159.195.1:500");
    assert_eq!(launch.engine, SidecarEngineKind::Xray);
    assert!(!launch.label.contains("2096"));
}

/// The argv is Xray's own command line, pinned token by token: `run` is the subcommand, and `-c`
/// is the flag every measurement in this iteration used.
#[test]
fn the_launch_is_xray_run_with_the_config_file() {
    let launch = render_default(&account(), &decoy());
    assert_eq!(
        launch.argv,
        vec!["run", "-c", "/run/warp/config.json"],
        "the caller passes the binary; `run` is the subcommand"
    );
}

/// `noKernelTun` is the difference between two Xrays coexisting and one of them losing the
/// routing table (`ADR-0015`). It is not a tunable.
#[test]
fn the_kernel_tun_is_always_disabled() {
    let launch = render_default(&account(), &decoy());
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    assert_eq!(
        value["outbounds"][0]["settings"]["noKernelTun"], true,
        "the product's own Xray owns table 10230"
    );
}

/// The peer carries a keepalive, so a warm tunnel does not idle out between uses. The handshake
/// is lazy (triggered by the first packet), so without this a switch away and back pays for a
/// fresh one — the visible part of the reported connect lag.
#[test]
fn the_peer_is_kept_alive() {
    let launch = render_default(&account(), &decoy());
    let value: Value = serde_json::from_str(&launch.config_json).expect("json"); // A **number** of seconds: a string is `uint32` unmarshal error on the pinned Xray
    // (`WireGuardPeerConfig.KeepAlive uint32 json:"keepAlive"`), and `keep_alive` is silently
    // ignored. Both measured with `xray run -test`.
    assert_eq!(
        value["outbounds"][0]["settings"]["peers"][0]["keepAlive"], 25,
        "a zero keepalive is the engine default and lets the session go cold"
    );
}

/// A plain `WireGuard` link can carry a pre-shared key and its own keepalive. Both are Xray peer
/// fields (`preSharedKey`, `keepAlive`) and must survive the import into `WGx`.
#[test]
fn an_imported_peer_carries_its_preshared_key_and_keepalive() {
    let mut account = account();
    account.pre_shared_key = Some(SecretString::new("cHNr"));
    account.keepalive = Some(5);
    let launch = render_default(&account, &WarpDecoy::none());
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    assert_eq!(
        value["outbounds"][0]["settings"]["peers"][0]["preSharedKey"],
        "cHNr"
    );
    assert_eq!(
        value["outbounds"][0]["settings"]["peers"][0]["keepAlive"],
        5
    );
}

/// The decoy reaches the config as `finalmask.udp[noise]`, base64 packets, chain first.
#[test]
fn the_decoy_becomes_the_finalmask_noise_array() {
    let launch = render_default(&account(), &decoy());
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    let noise = value["outbounds"][0]["streamSettings"]["finalmask"]["udp"][0]["settings"]["noise"]
        .as_array()
        .expect("an array")
        .clone();
    assert_eq!(noise.len(), 5, "one chain packet and four junk");
    // Base64 — not hex. Measured: a hex `packet` is refused by the engine with
    // `illegal base64 data at input byte 184` (`warp-w0-findings.md` §10.5 R4).
    assert_eq!(noise[0]["packet"], "xwAAAAEBAA=="); // base64 of c7000000010100
    assert_eq!(noise[0]["delay"], "1-2");
    assert_eq!(noise[1]["rand"], "40-70");
    assert_eq!(noise[1]["delay"], "1-3");
    assert_eq!(
        value["outbounds"][0]["streamSettings"]["finalmask"]["udp"][0]["type"],
        "noise"
    );
}

/// No decoy means no `streamSettings`, not an empty `noise` array — the two tunnel identically
/// badly, and the config should say which one it is.
#[test]
fn a_profile_without_a_decoy_omits_the_stream_settings_entirely() {
    let launch = render_default(&account(), &WarpDecoy::none());
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    assert!(
        value["outbounds"][0].get("streamSettings").is_none(),
        "an empty noise array would claim masking that is not there"
    );
}

/// Both families are written with their prefix lengths; one family alone is still launchable.
#[test]
fn the_addresses_carry_their_prefix_lengths_and_one_family_is_enough() {
    let launch = render_default(&account(), &decoy());
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    assert_eq!(
        value["outbounds"][0]["settings"]["address"],
        json!(["172.16.0.2/32", "2606:4700:110:1:2:3:4:5/128"])
    );

    let mut v4_only = account();
    v4_only.address_v6 = String::new();
    let launch = render_default(&v4_only, &decoy());
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    assert_eq!(
        value["outbounds"][0]["settings"]["address"],
        json!(["172.16.0.2/32"])
    );

    let mut v6_only = account();
    v6_only.address_v4 = String::new();
    let launch = render_default(&v6_only, &decoy());
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    assert_eq!(
        value["outbounds"][0]["settings"]["address"],
        json!(["2606:4700:110:1:2:3:4:5/128"])
    );
}

/// A `client_id` becomes Xray's `reserved`; its absence omits the field rather than writing an
/// empty list, which Xray would read as "reserved is the empty string".
#[test]
fn a_client_id_becomes_reserved_and_its_absence_omits_the_field() {
    let launch = render_default(&account(), &decoy());
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    assert_eq!(
        value["outbounds"][0]["settings"]["reserved"],
        json!([117, 59, 252])
    );

    let mut no_client_id = account();
    no_client_id.reserved = None;
    let launch = render_default(&no_client_id, &decoy());
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    assert!(value["outbounds"][0]["settings"].get("reserved").is_none());
}

/// The measured trap: a host name is refused by name, with the pool as the alternative.
#[test]
fn a_host_name_endpoint_is_refused_and_the_alternative_is_named() {
    let error = render(
        &account(),
        &decoy(),
        "engage.cloudflareclient.com:2408",
        2096,
        Path::new("/c.json"),
        None,
    )
    .expect_err("a name is not an endpoint");
    assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
    let text = format!("{} {}", error.message, error.detail.unwrap_or_default());
    assert!(text.contains("host name"), "{text}");
    assert!(text.contains("sweep"), "the alternative is named: {text}");

    for bad in ["162.159.195.1", "162.159.195.1:not-a-port", ":500"] {
        assert!(
            render(&account(), &decoy(), bad, 2096, Path::new("/c.json"), None).is_err(),
            "{bad} is not an endpoint"
        );
    }
}

/// An account the engine would reject is refused before the process is spawned.
///
/// The message says *what* failed and the detail says *why*, so the test reads both — a refusal
/// whose reason is not in the text is the class-1 defect `ADR-0094` is about.
#[test]
fn an_account_the_engine_would_reject_is_refused_before_it_is_launched() {
    let mut no_key = account();
    no_key.private_key = SecretString::new("");
    let (code, text) = refusal(&no_key);
    assert_eq!(code, ErrorCode::WarpNotRegistered);
    assert!(text.contains("no private key"), "{text}");

    let mut no_peer = account();
    no_peer.peer_public_key = String::new();
    let (code, text) = refusal(&no_peer);
    assert_eq!(code, ErrorCode::WarpNotRegistered);
    assert!(text.contains("no peer public key"), "{text}");

    let mut no_address = account();
    no_address.address_v4 = String::new();
    no_address.address_v6 = String::new();
    let (code, text) = refusal(&no_address);
    assert_eq!(code, ErrorCode::WarpNotRegistered);
    assert!(text.contains("no tunnel address"), "{text}");

    // A *non-empty* field that is not an address passes `unusable_because`, which checks presence
    // rather than form, and is caught by the renderer's own check. Without this case that second
    // check would be untested — and it is the one that keeps `address` from being written into
    // the config as a string Xray rejects at start.
    let mut nonsense = account();
    nonsense.address_v4 = String::from("not-an-address");
    nonsense.address_v6 = String::new();
    let (code, text) = refusal(&nonsense);
    assert_eq!(code, ErrorCode::WarpNotRegistered);
    assert!(text.contains("no tunnel address"), "{text}");
}

/// Render an account that must be refused, and return its code with message and detail joined.
fn refusal(account: &WgAccount) -> (ErrorCode, String) {
    let error = render(
        account,
        &decoy(),
        "1.1.1.1:500",
        2096,
        Path::new("/c.json"),
        None,
    )
    .expect_err("this account cannot be launched");
    let text = format!("{} {}", error.message, error.detail.unwrap_or_default());
    (error.code, text)
}

/// `CD-04`: with a hop the sidecar's own config carries the `chain-hop` outbound and points the
/// `wireguard` outbound at it through `sockopt.dialerProxy` — **beside** the `finalmask`, not
/// instead of it.
#[test]
fn a_hop_goes_into_the_sidecar_beside_the_finalmask() {
    let hop = ChainHop {
        port: 20_417,
        password: SecretString::new("session-secret"),
        epoch: 1,
    };
    let launch = render(
        &account(),
        &decoy(),
        "162.159.195.1:500",
        2096,
        Path::new("/c.json"),
        Some(&hop),
    )
    .expect("render");
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    // The wireguard outbound keeps the decoy it had and gains the hop.
    assert_eq!(value["outbounds"][0]["tag"], "warp");
    assert_eq!(
        value["outbounds"][0]["streamSettings"]["sockopt"]["dialerProxy"],
        "chain-hop"
    );
    assert_eq!(
        value["outbounds"][0]["streamSettings"]["finalmask"]["udp"][0]["type"],
        "noise"
    );
    // The hop is a SOCKS outbound in this config's own list, under the tag `dialerProxy` names.
    let hop_out = &value["outbounds"][1];
    assert_eq!(hop_out["tag"], "chain-hop");
    assert_eq!(hop_out["protocol"], "socks");
    assert_eq!(hop_out["settings"]["servers"][0]["address"], "127.0.0.1");
    assert_eq!(hop_out["settings"]["servers"][0]["port"], 20_417);
    // The routing rule still points the inbound at the wireguard outbound, not the hop.
    assert_eq!(value["routing"]["rules"][0]["outboundTag"], "warp");
}

/// `R3`: with no hop the sidecar's config gains nothing — one outbound, no `chain-hop`, and no
/// `sockopt` beyond what the decoy itself wrote.
#[test]
fn no_hop_adds_nothing_to_the_sidecar_config() {
    let launch = render(
        &account(),
        &decoy(),
        "162.159.195.1:500",
        2096,
        Path::new("/c.json"),
        None,
    )
    .expect("render");
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    assert_eq!(
        value["outbounds"].as_array().expect("outbounds").len(),
        1,
        "the hop is the only reason a second outbound exists"
    );
    assert!(
        value["outbounds"][0]["streamSettings"]
            .get("sockopt")
            .is_none(),
        "no `dialerProxy` without a hop"
    );
    assert!(!launch.config_json.contains("chain-hop"));
    assert!(!launch.config_json.contains("session-secret"));
}

/// Rendering is a pure function of its arguments: same inputs, same bytes.
#[test]
fn rendering_is_pure() {
    let first = render_default(&account(), &decoy());
    let second = render_default(&account(), &decoy());
    assert_eq!(first, second);
    assert!(
        !Path::new("/run/warp").exists(),
        "render touched the filesystem"
    );
}

/// The config names its own tags consistently — a routing rule that names a tag nobody declared
/// is a config Xray refuses at start.
#[test]
fn the_routing_rule_names_the_tags_the_config_declares() {
    let launch = render_default(&account(), &decoy());
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    let inbound = value["inbounds"][0]["tag"].as_str().expect("a tag");
    let outbound = value["outbounds"][0]["tag"].as_str().expect("a tag");
    assert_eq!(value["routing"]["rules"][0]["inboundTag"], json!([inbound]));
    assert_eq!(value["routing"]["rules"][0]["outboundTag"], outbound);
    assert_eq!(value["inbounds"][0]["port"], 2096);
    assert_eq!(value["inbounds"][0]["listen"], "127.0.0.1");
    assert_eq!(value["inbounds"][0]["settings"]["udp"], true);
}
