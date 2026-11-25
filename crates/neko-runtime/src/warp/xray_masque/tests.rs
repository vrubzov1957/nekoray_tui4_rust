// Tests extracted from `crates/neko-runtime/src/warp/xray_masque.rs` (lines 216-437) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::warp::account::{DEFAULT_ENDPOINT_H2_V4, DEFAULT_ENDPOINT_H2_V6};
use crate::warp::secret;
use neko_domain::SecretString;
use serde_json::Value;
use std::path::Path;

fn account() -> MasqueAccount {
    MasqueAccount {
        private_key: secret("MHcCAQEEIGfKblN7t6C4qefkqp95GPs3eCnOEUK/0BAisbp6/ltfoAoGCCqGSM49AwEHoUQDQgAE"),
        device_id: "8f3d0b12-0000-4000-8000-000000000001".to_owned(),
        access_token: secret("dG9rZW4tdmFsdWUtdGhhdC1pcy1zZWNyZXQ"),
        endpoint_pub_key: "-----BEGIN PUBLIC KEY-----\nMHYwEAYHKoZIzj0CAQYFK4EEAAIDFAAOCAg8A\n-----END PUBLIC KEY-----\n".to_owned(),
        endpoint_v4: "162.159.192.1".to_owned(),
        endpoint_v6: String::new(),
        endpoint_h2_v4: DEFAULT_ENDPOINT_H2_V4.to_owned(),
        endpoint_h2_v6: DEFAULT_ENDPOINT_H2_V6.to_owned(),
        ipv4: "172.16.0.2".to_owned(),
        ipv6: "2606:4700:110:8a1b:c0f8:1c2d:3e4f:5a6b".to_owned(),
        created_at_ms: 1_700_000_000_000,
    }
}

fn variant(id: &'static str, transport: WarpTransport) -> WarpVariant {
    WarpVariant {
        id,
        transport,
        note: "test",
    }
}

fn rendered(variant: &WarpVariant, hop: Option<&ChainHop>) -> Value {
    let launch = render(
        &account(),
        variant,
        2096,
        "yandex.ru",
        Path::new("/run/warp/config.json"),
        hop,
    )
    .expect("render");
    serde_json::from_str(&launch.config_json).expect("json")
}

#[test]
fn the_launch_is_xray_run_with_the_config_and_the_variant_id() {
    let launch = render(
        &account(),
        &variant("h2", WarpTransport::H2),
        2096,
        "yandex.ru",
        Path::new("/run/warp/config.json"),
        None,
    )
    .expect("render");
    assert_eq!(launch.argv, vec!["run", "-c", "/run/warp/config.json"]);
    assert_eq!(launch.label, "h2", "the warm-up label is still the variant");
    assert_eq!(launch.engine, SidecarEngineKind::Xray);
}

#[test]
fn each_variant_carries_exactly_one_alpn_and_its_own_endpoint() {
    let h2 = rendered(&variant("h2", WarpTransport::H2), None);
    assert_eq!(
        h2["outbounds"][0]["streamSettings"]["tlsSettings"]["alpn"],
        json!(["h2"])
    );
    assert_eq!(
        h2["outbounds"][0]["settings"]["address"],
        DEFAULT_ENDPOINT_H2_V4
    );

    let h3 = rendered(&variant("h3", WarpTransport::H3), None);
    assert_eq!(
        h3["outbounds"][0]["streamSettings"]["tlsSettings"]["alpn"],
        json!(["h3"])
    );
    assert_eq!(h3["outbounds"][0]["settings"]["address"], "162.159.192.1");
}

#[test]
fn the_config_is_the_masque_warp_outbound_with_the_pinned_key() {
    let v = rendered(&variant("h3", WarpTransport::H3), None);
    let out = &v["outbounds"][0];
    assert_eq!(out["protocol"], "masque");
    assert_eq!(out["settings"]["port"], MASQUE_DIAL_PORT);
    assert_eq!(out["settings"]["remoteDNS"], json!(["1.1.1.1", "1.0.0.1"]));
    assert_eq!(out["streamSettings"]["network"], "masque");
    assert_eq!(out["streamSettings"]["security"], "tls");
    assert_eq!(
        out["streamSettings"]["tlsSettings"]["serverName"],
        "yandex.ru"
    );
    assert_eq!(
        out["streamSettings"]["masqueSettings"]["warp"]["privateKey"],
        account().private_key.expose(),
        "the key is passed through, not re-encoded"
    );
    assert_eq!(
        out["streamSettings"]["masqueSettings"]["warp"]["publicKey"],
        account().endpoint_pub_key
    );
}

#[test]
fn the_addresses_carry_prefixes_and_an_empty_family_is_omitted() {
    let both = rendered(&variant("h3", WarpTransport::H3), None);
    assert_eq!(
        both["outbounds"][0]["streamSettings"]["masqueSettings"]["warp"]["address"],
        json!([
            "172.16.0.2/32",
            "2606:4700:110:8a1b:c0f8:1c2d:3e4f:5a6b/128"
        ])
    );

    let mut v4_only = account();
    v4_only.ipv6 = String::new();
    let launch = render(
        &v4_only,
        &variant("h3", WarpTransport::H3),
        2096,
        "yandex.ru",
        Path::new("/c.json"),
        None,
    )
    .expect("render");
    let value: Value = serde_json::from_str(&launch.config_json).expect("json");
    assert_eq!(
        value["outbounds"][0]["streamSettings"]["masqueSettings"]["warp"]["address"],
        json!(["172.16.0.2/32"])
    );
}

/// The pin is the one protection this renderer must not weaken. `allowInsecure` silently turns it
/// off in the engine, so its absence is asserted rather than assumed.
#[test]
fn the_config_never_disables_the_key_pin() {
    let launch = render(
        &account(),
        &variant("h2", WarpTransport::H2),
        2096,
        "yandex.ru",
        Path::new("/c.json"),
        None,
    )
    .expect("render");
    assert!(!launch.config_json.contains("allowInsecure"));
    assert!(!launch.config_json.contains("insecure"));
}

#[test]
fn no_hop_means_no_sockopt_and_no_second_outbound() {
    let v = rendered(&variant("h2", WarpTransport::H2), None);
    assert_eq!(v["outbounds"].as_array().expect("outbounds").len(), 1);
    assert!(
        v["outbounds"][0]["streamSettings"].get("sockopt").is_none(),
        "no dialerProxy without a hop"
    );
}

#[test]
fn a_hop_becomes_a_dialer_proxy_and_its_own_outbound() {
    let hop = ChainHop {
        port: 20_417,
        password: SecretString::new("session-secret"),
        epoch: 1,
    };
    let v = rendered(&variant("h2", WarpTransport::H2), Some(&hop));
    assert_eq!(
        v["outbounds"][0]["streamSettings"]["sockopt"]["dialerProxy"],
        "chain-hop"
    );
    let hop_out = &v["outbounds"][1];
    assert_eq!(hop_out["tag"], "chain-hop");
    assert_eq!(hop_out["protocol"], "socks");
    assert_eq!(hop_out["settings"]["servers"][0]["port"], 20_417);
    assert_eq!(v["routing"]["rules"][0]["outboundTag"], "warp");
}

#[test]
fn an_account_without_a_key_or_an_address_is_refused_before_it_starts() {
    let mut no_key = account();
    no_key.private_key = SecretString::new("");
    assert_eq!(
        render(
            &no_key,
            &variant("h3", WarpTransport::H3),
            2096,
            "yandex.ru",
            Path::new("/c.json"),
            None
        )
        .expect_err("no key")
        .code,
        ErrorCode::WarpNotRegistered
    );

    let mut nothing_inside = account();
    nothing_inside.ipv4 = String::new();
    nothing_inside.ipv6 = String::new();
    let error = render(
        &nothing_inside,
        &variant("h3", WarpTransport::H3),
        2096,
        "yandex.ru",
        Path::new("/c.json"),
        None,
    )
    .expect_err("no tunnel address");
    assert_eq!(error.code, ErrorCode::WarpNotRegistered);
    assert!(
        format!(
            "{} {}",
            error.message,
            error.detail.as_deref().unwrap_or_default()
        )
        .contains("tunnel address")
    );
}
