//! Rendering a WireGuard profile into an Xray launch (supplement v2 D7; `ADR-0102`).
//!
//! # The shape is measured, not documented
//!
//! Xray's own documentation for the `wireguard` outbound says `streamSettings` is not supported
//! there. **It is**, on the pinned 26.3.27: a config carrying
//! `streamSettings.finalmask.udp[noise]` validates with `xray run -test` and tunnels
//! (`warp=on`, 8 of 8 and 6 of 6 attempts across two endpoints). The documentation is behind the
//! release, and `ADR-0102` records the divergence rather than the guess.
//!
//! Two more measured facts are encoded here and each has a test:
//!
//! * **`noKernelTun: true` is not optional.** Without it the WireGuard outbound tries to own the
//!   kernel routing table `10230`, which is the table the product's *own* Xray outbound already uses
//!   (`ADR-0015`) — the second process loses and the first one is disturbed. With it, Xray uses its
//!   gVisor stack in userspace, needs no root, and two Xrays coexist.
//! * **The endpoint is an `IP:port`.** A host name is refused here rather than dialled: measured, the
//!   name Cloudflare's own client uses (`engage.cloudflareclient.com`) is not resolvable on the
//!   network this was built for, and a config that dialled it answered nothing while the identical
//!   profile with the address form answered 6 of 6 (iteration 35, `warp-w0-findings.md` §12).
//!
//! # Why the renderer refuses a host name instead of resolving it
//!
//! Resolving would put a DNS answer between the user and the endpoint, and the whole point of the
//! address pool is that a *literal* address is what gets dialled — a name that resolves to a blocked
//! address is exactly the failure this subsystem exists to avoid. The refusal names the pool instead.

use neko_domain::SidecarEngineKind;
use neko_domain::{ChainHop, ErrorCode, PublicError};
use serde_json::{Value, json};

use super::decoy::{WarpDecoy, noise_entries};
use super::spec::SidecarLaunch;
use super::wgconf::WgAccount;
use crate::chain::{CHAIN_HOP_TAG, chain_hop_xray, ensure_dialer_proxy};

/// The `finalmask` transport key: the noise is applied to UDP, which is what `WireGuard` rides on.
const FINALMASK_KIND: &str = "noise";

/// How often the `WireGuard` peer sends a keepalive, in **seconds**.
///
/// **Why this matters for the reported lag.** Xray's `WireGuard` handshake is lazy — the userspace
/// netstack dials and the handshake is triggered by the first packet (`proxy/wireguard/client.go`),
/// so a variant that has never carried traffic pays for a fresh handshake on its first request, which
/// is exactly our `probe`. A session kept alive does not idle out between a connect and the next
/// packet, so switching away and back does not re-handshake. `25` is the standard `WireGuard` value
/// (the same number Cloudflare's own client and `wg-quick` use); zero is the engine default and means
/// no keepalive, i.e. a cold session after any quiet period.
///
/// **It is a number, and that was measured, not remembered.** Xray's outbound peer is
/// `infra/conf/wireguard.go`'s `WireGuardPeerConfig`, whose field is `KeepAlive uint32`
/// `json:"keepAlive"`; `Build` renders it with `strconv.FormatUint` into the engine's
/// `persistent_keepalive_interval`. On the pinned `26.3.27`: `"keepAlive": "25s"` fails with
/// `cannot unmarshal string into Go struct field WireGuardPeerConfig.peers.keepAlive of type uint32`,
/// while `"keepAlive": 25` gives `Configuration OK.` A `snake_case` `keep_alive` is **silently
/// ignored** (Xray's conf loader tolerates unknown fields), so it looks like it worked and does
/// nothing — which is why the number is the only spelling that may be used here.
const WG_KEEPALIVE_SECS: u32 = 25;

/// Render `account` with `decoy` against `endpoint` on `port`.
///
/// `endpoint` is an `IP:port` — the caller has already chosen it, because choosing is the sweep's job
/// (`ADR-0088`'s rule that an exit is identified by what it runs, applied to endpoints).
///
/// `hop` is chain mode's (`CD-04`): with one, the `WireGuard` outbound dials the Primary's loopback
/// `chain-in` through `streamSettings.sockopt.dialerProxy`, and the hop outbound is appended to the
/// sidecar's own list. The `finalmask` the decoy produced is kept — the hop is merged **beside** it,
/// not instead of it (`P0.4`). With no hop the config is byte-for-byte what it is without chain mode
/// (`R3`).
///
/// # Errors
///
/// [`ErrorCode::WarpNotRegistered`] when the account cannot carry a tunnel at all (no key, no peer,
/// no address), and [`ErrorCode::WarpProfileImportRejected`] when the endpoint is not a literal
/// address — both are states in which rendering would produce a config the engine starts and the
/// tunnel never carries, which is worse than a refusal.
pub fn render(
    account: &WgAccount,
    decoy: &WarpDecoy,
    endpoint: &str,
    port: u16,
    config_path: &std::path::Path,
    hop: Option<&ChainHop>,
) -> Result<SidecarLaunch, PublicError> {
    if let Some(reason) = account.unusable_because() {
        return Err(PublicError::new(
            ErrorCode::WarpNotRegistered,
            "the WireGuard profile cannot be launched",
        )
        .detail(format!(
            "{reason}; a generated profile always has one — an imported one may not, and \
             `nekotui warp profile list` says which"
        )));
    }
    let (host, peer_port) = parse_endpoint(endpoint)?;
    let socket = format!("{host}:{peer_port}");
    let addresses = tunnel_addresses(account);
    if addresses.is_empty() {
        return Err(PublicError::new(
            ErrorCode::WarpNotRegistered,
            "the WireGuard profile has no tunnel address",
        )
        .detail("the engine needs at least one of an IPv4 or an IPv6 address inside the tunnel"));
    }

    let mut wireguard = wireguard_outbound(account, decoy, &socket, &addresses);
    let mut outbounds = Vec::new();
    if let Some(hop) = hop {
        // `CD-04`: the hop lives **inside the sidecar's own config**, not as a `detour` on the AUX.
        // The `WireGuard` outbound's endpoint dial (which is UDP) would bypass an AUX-side `detour`,
        // so `dialerProxy` — which Xray applies to the outbound's own dial — is the only place that
        // catches it. The merge keeps the `finalmask` the decoy wrote (`P0.4`).
        ensure_dialer_proxy(&mut wireguard, CHAIN_HOP_TAG).map_err(|reason| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "cannot attach the chain hop to the WARP sidecar",
            )
            .detail(reason)
        })?;
        outbounds.push(wireguard);
        // The hop is a tag in this config's own outbound list; `dialerProxy` resolves it here.
        outbounds.push(chain_hop_xray(hop.port, hop.password.expose()));
    } else {
        outbounds.push(wireguard);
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
        // Xray's own command line: `run` with a config file. `-c` rather than `-config` because that
        // is the form every measurement in this iteration used.
        argv: vec![
            String::from("run"),
            String::from("-c"),
            config_path.display().to_string(),
        ],
        // `wg:<address>:<peer port>`, never the SOCKS port. The two ports are on different ends of
        // the sidecar — one is what this process listens on, the other is what it dials — and a label
        // that named the listener would make a sweep report four endpoints it never tried.
        label: format!("wg:{host}:{peer_port}"),
        env: Vec::new(),
        capture_stdout: false,
        engine: SidecarEngineKind::Xray,
    })
}

/// The `socks` inbound's tag, and the `wireguard` outbound's.
///
/// Constants because the routing rule names both, and a rule that names a tag nobody declared is a
/// config Xray rejects at start — the failure mode `ADR-0094` is about, one layer down.
const INBOUND_TAG: &str = "warp-in";
const OUTBOUND_TAG: &str = "warp";

/// The `wireguard` outbound, with the decoy attached when there is one.
fn wireguard_outbound(
    account: &WgAccount,
    decoy: &WarpDecoy,
    endpoint: &str,
    addresses: &[String],
) -> Value {
    let mut peer = json!({
        "publicKey": account.peer_public_key,
        "allowedIPs": ["0.0.0.0/0", "::/0"],
        "endpoint": endpoint,
        // Keeps the session warm so a switch away and back does not pay a fresh handshake; see
        // [`WG_KEEPALIVE_SECS`]. Seconds as a number, not a duration string — the type is checked.
        "keepAlive": account.keepalive.map_or(WG_KEEPALIVE_SECS, u32::from),
    });
    if let Some(pre_shared_key) = &account.pre_shared_key
        && !pre_shared_key.expose().is_empty()
    {
        // Xray's `WireGuardPeerConfig.PreSharedKey` (`infra/conf/wireguard.go`). It is a secret and
        // is never logged; the field is omitted when the profile does not carry one.
        peer["preSharedKey"] = json!(pre_shared_key.expose());
    }
    let mut settings = json!({
        "secretKey": account.private_key.expose(),
        "address": addresses,
        "mtu": account.mtu,
        // Mandatory: see the module docs. Without it this process and the product's own Xray fight
        // over routing table 10230.
        "noKernelTun": true,
        "peers": [peer],
    });
    if let Some(reserved) = &account.reserved
        && !reserved.is_empty()
    {
        // Xray's `reserved` is a list of byte values, which is what WireGuard's `client_id` is.
        settings["reserved"] = json!(reserved);
    }

    let mut outbound = json!({
        "tag": OUTBOUND_TAG,
        "protocol": "wireguard",
        "settings": settings,
    });
    // An empty `noise` array is *not* the same as no masking in the config — measured, both tunnel
    // no better than a plain WireGuard handshake (0 of 8 each). So an empty decoy omits
    // `streamSettings` entirely, which makes the rendered config say what it means: no masking.
    let entries: Vec<Value> = noise_entries(decoy).iter().map(|e| e.to_xray()).collect();
    if !entries.is_empty() {
        outbound["streamSettings"] = json!({
            "finalmask": { "udp": [{ "type": FINALMASK_KIND, "settings": { "noise": entries } }] },
        });
    }
    outbound
}

/// The tunnel addresses, with the prefix lengths the engine expects.
fn tunnel_addresses(account: &WgAccount) -> Vec<String> {
    let mut addresses = Vec::new();
    if account.address_v4.parse::<std::net::Ipv4Addr>().is_ok() {
        addresses.push(format!("{}/32", account.address_v4));
    }
    if account.address_v6.parse::<std::net::Ipv6Addr>().is_ok() {
        addresses.push(format!("{}/128", account.address_v6));
    }
    addresses
}

/// Refuse anything that is not a literal `IP:port`, and say what is expected instead.
///
/// The port is returned separately because the caller needs both halves: the socket address goes into
/// the config, and the port goes into the launch's label. Deriving the label from the *listener* port
/// instead would name an endpoint the sweep never dialled.
fn parse_endpoint(endpoint: &str) -> Result<(String, u16), PublicError> {
    let (host, port) = endpoint.rsplit_once(':').ok_or_else(|| {
        PublicError::new(
            ErrorCode::WarpProfileImportRejected,
            "the WARP endpoint is not an address and a port",
        )
        .detail(format!("{endpoint:?} has no `:`"))
    })?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.parse::<std::net::IpAddr>().is_err() {
        return Err(PublicError::new(
            ErrorCode::WarpProfileImportRejected,
            "the WARP endpoint is a host name, not an address",
        )
        .detail(format!(
            "{host:?} would have to be resolved, and a name is exactly what the endpoint pool \
             exists to avoid: pick an address, or leave the endpoint unset and the sweep will \
             choose one"
        )));
    }
    let port: u16 = port.parse().map_err(|_| {
        PublicError::new(
            ErrorCode::WarpProfileImportRejected,
            "the WARP endpoint's port is not a number",
        )
        .detail(format!("{port:?} in {endpoint:?}"))
    })?;
    Ok((host.to_owned(), port))
}

#[cfg(test)]
mod tests;
