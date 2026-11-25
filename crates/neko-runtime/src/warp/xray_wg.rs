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
mod tests {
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
        let noise =
            value["outbounds"][0]["streamSettings"]["finalmask"]["udp"][0]["settings"]["noise"]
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
}
