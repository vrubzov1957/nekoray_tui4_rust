//! Rendering a MASQUE profile into an Xray launch (iteration 74, `ADR-0203`).
//!
//! # Why the engine changed and the contract did not
//!
//! The previous engine had no upstream dialler: its only hook was `HTTPS_PROXY` for the H2 transport,
//! so a MASQUE node could never stand in a chain, and its SNI was an external constant this product
//! did not pass. The pinned Xray (`26.10.31`) carries a `masque` outbound with `masqueSettings.warp`,
//! a configurable `tlsSettings.serverName` and `sockopt.dialerProxy`. Measured on 2026-11-18:
//! `warp=on` both directly (h2 and h3) and through a SOCKS hop.
//!
//! What the rest of the product sees is unchanged: the sidecar still listens on a loopback SOCKS
//! port, so `singbox::compiler`, the synthetic SOCKS spec, the AUX pool and the port allocator are
//! untouched. Only the renderer and the binary behind it are.
//!
//! # The three fields that are easy to get wrong
//!
//! * **`alpn` is mandatory.** Without it the transport picks HTTP/3 (UDP); through a TCP hop that is
//!   a guaranteed timeout rather than "slow".
//! * **`allowInsecure` is never written.** `useWarp` returns before installing its key pin when
//!   `InsecureSkipVerify` is set, so the flag silently disables the one check that distinguishes the
//!   real endpoint from a substitute.
//! * **The tunnel addresses keep their prefix lengths** (`/32`, `/128`), and an empty family is
//!   omitted rather than written as an empty string, which Xray rejects at start.
//!
//! `private_key` is passed through byte for byte: Xray accepts SEC1 as well as PKCS#8 and normalises
//! it itself, and re-encoding here would be a second place for the key to be wrong.

use neko_domain::SidecarEngineKind;
use neko_domain::{ChainHop, ErrorCode, MasqueAccount, PublicError};
use serde_json::{Value, json};

use super::profile::MASQUE_DIAL_PORT;
use super::spec::SidecarLaunch;
use super::variants::{WarpTransport, WarpVariant};
use crate::chain::{CHAIN_HOP_TAG, chain_hop_xray, ensure_dialer_proxy};

/// The `socks` inbound's tag and the `masque` outbound's; a routing rule that names a tag nobody
/// declared is a config Xray refuses at start.
const INBOUND_TAG: &str = "warp-in";
const OUTBOUND_TAG: &str = "warp";

/// The resolver list handed to the tunnel, matching what the pinned client uses.
const REMOTE_DNS: [&str; 2] = ["1.1.1.1", "1.0.0.1"];

/// Render `account` for `variant` on `port`, with `sni` as the TLS server name.
///
/// `hop` is chain mode's (`CD-04`): with one, the `masque` outbound dials the Primary's loopback
/// `chain-in` through `streamSettings.sockopt.dialerProxy`, and the hop outbound is appended to the
/// sidecar's own list. With no hop the config carries no `sockopt` at all.
///
/// # Errors
///
/// [`ErrorCode::WarpNotRegistered`] when the account cannot carry a tunnel (no key, no address, no
/// pinned endpoint key) and [`ErrorCode::InvalidArgument`] when the chain hop cannot be attached —
/// both are states in which rendering would produce a config the engine starts and the tunnel never
/// carries.
pub fn render(
    account: &MasqueAccount,
    variant: &WarpVariant,
    port: u16,
    sni: &str,
    config_path: &std::path::Path,
    hop: Option<&ChainHop>,
) -> Result<SidecarLaunch, PublicError> {
    if let Some(reason) = account.unusable_because() {
        return Err(PublicError::new(
            ErrorCode::WarpNotRegistered,
            "the MASQUE profile cannot be launched",
        )
        .detail(format!(
            "{reason}; re-register or import the profile — `nekotui warp profile list` says which"
        )));
    }
    let Some(address) = variant.endpoint_of(account) else {
        return Err(PublicError::new(
            ErrorCode::WarpNotRegistered,
            "the WARP account cannot supply this variant's endpoint",
        )
        .detail(format!(
            "the {} transport reads `{}` from the account, and it is empty",
            variant.transport.as_str(),
            variant.transport.endpoint_field()
        )));
    };
    let addresses = tunnel_addresses(account);
    if addresses.is_empty() {
        return Err(PublicError::new(
            ErrorCode::WarpNotRegistered,
            "the MASQUE profile has no tunnel address",
        )
        .detail("the engine needs at least one of an IPv4 or an IPv6 address inside the tunnel"));
    }

    let mut outbound = masque_outbound(account, variant, address, sni, &addresses);
    let mut outbounds = Vec::new();
    if let Some(hop) = hop {
        // The hop lives inside the sidecar's own config, not as a `detour` on the AUX: `dialerProxy`
        // is what catches the outbound's own dial to the MASQUE endpoint (`CD-04`, `ADR-0203`).
        ensure_dialer_proxy(&mut outbound, CHAIN_HOP_TAG).map_err(|reason| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "cannot attach the chain hop to the WARP sidecar",
            )
            .detail(reason)
        })?;
        outbounds.push(outbound);
        outbounds.push(chain_hop_xray(hop.port, hop.password.expose()));
    } else {
        outbounds.push(outbound);
    }
    let config = json!({
        "log": { "loglevel": "warning" },
        "inbounds": [{
            "tag": INBOUND_TAG,
            "listen": "127.0.0.1",
            "port": port,
            "protocol": "socks",
            "settings": { "auth": "noauth", "udp": true },
        }],
        "outbounds": outbounds,
        "routing": {
            "rules": [{
                "type": "field",
                "inboundTag": [INBOUND_TAG],
                "outboundTag": OUTBOUND_TAG,
            }],
        },
    });

    let mut text = serde_json::to_string_pretty(&config).map_err(|error| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "cannot serialise the WARP sidecar config",
        )
        .detail(error.to_string())
    })?;
    text.push('\n');

    Ok(SidecarLaunch {
        config_json: text,
        // Xray's own command line, the same form every measurement used: `run` with a config file.
        argv: vec![
            String::from("run"),
            String::from("-c"),
            config_path.display().to_string(),
        ],
        // The variant id — `h2`/`h3` — exactly as the previous engine wrote it, so a remembered
        // `last_ok_variant` keeps meaning what it meant.
        label: variant.id.to_owned(),
        env: Vec::new(),
        capture_stdout: false,
        engine: SidecarEngineKind::Xray,
    })
}

/// The `masque` outbound with the WARP credentials attached.
fn masque_outbound(
    account: &MasqueAccount,
    variant: &WarpVariant,
    address: &str,
    sni: &str,
    addresses: &[String],
) -> Value {
    json!({
        "tag": OUTBOUND_TAG,
        "protocol": "masque",
        "settings": {
            // An address, never a name: the endpoint pool exists so a literal address is what gets
            // dialled (`xray_wg.rs`'s module docs give the measurement).
            "address": address,
            "port": MASQUE_DIAL_PORT,
            "remoteDNS": REMOTE_DNS,
        },
        "streamSettings": {
            "network": "masque",
            "security": "tls",
            "tlsSettings": {
                "serverName": sni,
                // Exactly one, and it is what selects the transport. Measured: without it the
                // transport goes to HTTP/3 even when the variant is `h2`.
                "alpn": [alpn_of(variant)],
            },
            "masqueSettings": {
                "warp": {
                    // SEC1 from the account, unchanged: Xray normalises it itself.
                    "privateKey": account.private_key.expose(),
                    // The endpoint's pinned public key; the same value stays the pin.
                    "publicKey": account.endpoint_pub_key,
                    "address": addresses,
                },
            },
        },
    })
}

/// The single ALPN the variant asks for.
fn alpn_of(variant: &WarpVariant) -> &'static str {
    match variant.transport {
        WarpTransport::H2 => "h2",
        WarpTransport::H3 => "h3",
    }
}

/// The tunnel addresses, with the prefix lengths the engine expects and no empty family.
fn tunnel_addresses(account: &MasqueAccount) -> Vec<String> {
    let mut addresses = Vec::new();
    if account.ipv4.parse::<std::net::Ipv4Addr>().is_ok() {
        addresses.push(format!("{}/32", account.ipv4));
    }
    if account.ipv6.parse::<std::net::Ipv6Addr>().is_ok() {
        addresses.push(format!("{}/128", account.ipv6));
    }
    addresses
}

#[cfg(test)]
mod tests {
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
}
