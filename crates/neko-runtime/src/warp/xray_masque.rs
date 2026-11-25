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
mod tests;
