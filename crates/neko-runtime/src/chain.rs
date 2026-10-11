//! Chain mode's configuration builders (handbook §4.4, `CD-03`, `CD-04`, `CD-08`, `P0.4`).
//!
//! # Pure JSON, and nothing else
//!
//! These functions build values. They start no process, write no file and read no clock, so the
//! field names and the merge rules live in one place and are tested without a sing-box or Xray
//! binary. Whether the pinned binary accepts those field names is a different question, and it is
//! answered by the live spike `S-CFG` (`docs/architecture/chain-spike-results-v1.md`), never by the
//! tests here.
//!
//! # Why the merge is careful
//!
//! The `WireGuard` sidecar's outbound already carries `streamSettings.finalmask`, the decoy that makes
//! the tunnel survive the network (`ADR-0102`). Adding the chain hop must not replace that object,
//! and must not drop a `sockopt` key that is already there. [`ensure_dialer_proxy`] is the only
//! place the hop is attached to an Xray outbound, so that rule is stated once (`P0.4`).

use base64::Engine as _;
use neko_domain::{
    CHAIN_PORT_FIRST, CHAIN_PORT_LAST, CHAIN_USER, ChainSession, ErrorCode, PublicError,
    SecretString, is_chain_port,
};
use rand::RngCore as _;
use serde_json::{Value, json};

/// The tag of the Primary's loopback entry for chain traffic (`CD-05`).
pub const CHAIN_IN_TAG: &str = "chain-in";

/// The tag of an AUX's hop: a SOCKS dial on the Primary's `chain-in` (`CD-03`).
pub const CHAIN_HOP_TAG: &str = "chain-hop";

/// The Primary's `chain-in` inbound: a SOCKS listener on loopback that requires the session
/// password (`CD-05`). It is never bound to a LAN address, even when the Primary shares the LAN.
#[must_use]
pub fn chain_in_inbound(port: u16, password: &str) -> Value {
    json!({
        "type": "socks",
        "tag": CHAIN_IN_TAG,
        "listen": "127.0.0.1",
        "listen_port": port,
        "users": [{ "username": CHAIN_USER, "password": password }],
    })
}

/// The route rule that sends `chain-in` traffic to the Primary's own proxy. The caller places it
/// first in `route.rules` (`CD-06`); this function does not decide the position.
#[must_use]
pub fn chain_in_rule() -> Value {
    json!({ "inbound": [CHAIN_IN_TAG], "outbound": "proxy" })
}

/// An AUX's hop outbound: a SOCKS5 dial on the Primary's `chain-in`, with the session credentials.
#[must_use]
pub fn chain_hop_socks(port: u16, password: &str) -> Value {
    json!({
        "type": "socks",
        "tag": CHAIN_HOP_TAG,
        "server": "127.0.0.1",
        "server_port": port,
        "version": "5",
        "username": CHAIN_USER,
        "password": password,
    })
}

/// The same hop for the **Xray** sidecar (`CD-04`, handbook §4.4).
///
/// A different shape, not a different idea: Xray names the same three things `servers[].address`,
/// `servers[].port` and `servers[].users[].user`/`pass`, and it has no `version` — a SOCKS client
/// there is SOCKS5 or it is not a SOCKS client. The credentials are the same session pair the
/// sing-box hop carries, so one `chain-in` serves both kinds of AUX.
///
/// The tag is [`CHAIN_HOP_TAG`] as well, because [`ensure_dialer_proxy`] writes that name into
/// `sockopt.dialerProxy` and Xray resolves it inside the sidecar's own outbound list.
#[must_use]
pub fn chain_hop_xray(port: u16, password: &str) -> Value {
    json!({
        "tag": CHAIN_HOP_TAG,
        "protocol": "socks",
        "settings": {
            "servers": [{
                "address": "127.0.0.1",
                "port": port,
                "users": [{ "user": CHAIN_USER, "pass": password }],
            }],
        },
    })
}

/// Point a sing-box proxy outbound at the hop (`CD-03`, the `detour` form).
///
/// # Errors
///
/// When `outbound` is not a JSON object. Nothing is changed in that case.
pub fn set_detour(outbound: &mut Value) -> Result<(), &'static str> {
    let object = outbound
        .as_object_mut()
        .ok_or("the outbound is not a JSON object")?;
    object.insert("detour".to_owned(), Value::String(CHAIN_HOP_TAG.to_owned()));
    Ok(())
}

/// Remove `domain_resolver` from a chain proxy outbound (`CD-08`).
///
/// Without the removal, sing-box resolves the proxy's own server name before the dial, and that
/// lookup leaves the machine on its local resolver even though the traffic is chained. The value
/// is not changed, only the key is taken out. Non-chain configurations are not passed through here.
pub fn strip_domain_resolver(outbound: &mut Value) {
    if let Some(object) = outbound.as_object_mut() {
        object.remove("domain_resolver");
    }
}

/// Generate a fresh session password: 32 bytes of the OS-seeded CSPRNG, standard base64 (`CD-05`).
///
/// The length is the point. A shorter value could be guessed by another local process, and the whole
/// reason `chain-in` takes a password is that without one any local process could use the Primary as
/// an open proxy (`R6`). The redactor catches this string by value, not by shape, so a real session
/// key is not mistaken for a run-length or a licence key.
#[must_use]
fn new_chain_password() -> SecretString {
    let mut bytes = [0u8; 32];
    // `rand::rng()` is the OS-seeded thread RNG: a ChaCha CSPRNG, not a predictability matter.
    rand::rng().fill_bytes(&mut bytes);
    SecretString::new(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Choose `chain-in`'s port: the lowest admissible free port in `20000…32767` (`CD-05`, `R14`).
///
/// Admissible means [`is_chain_port`]: inside the window **and** outside the installation's own
/// Primary-and-AUX block, so a base inside the window does not hand `chain-in` a port the block
/// already owns. `reserved` carries the ports the caller has already planned (the connection ports
/// and the TUN bridge) so two writers cannot take one number.
///
/// The probe is a bind on loopback, which is the [`crate::ports::is_free`] definition the rest of the
/// runtime uses. Between the probe and the Primary's own bind the port can be lost to a racing
/// process; the handbook accepts that (`§4.6`), because the alternative — reserving the port by
/// holding the listener — would make the runtime the port's owner rather than `sing-box`.
///
/// # Errors
///
/// [`ErrorCode::PortBusy`] when no port in the window is both admissible and free.
pub fn choose_chain_port(base: u16, reserved: &[u16]) -> Result<u16, PublicError> {
    for port in CHAIN_PORT_FIRST..=CHAIN_PORT_LAST {
        if !is_chain_port(base, port) {
            continue;
        }
        if reserved.contains(&port) {
            continue;
        }
        if crate::ports::is_free(port) {
            return Ok(port);
        }
        // §9's `chain.port_retry`: admissible and unplanned, but the probe says something else holds
        // it. Worth a record, because it is the shape a "the chain stopped working" report takes — a
        // desktop application sitting on a port in this window — and the port that was finally chosen
        // is the first thing anyone reading the log needs.
        tracing::debug!(
            target: neko_domain::CHAIN_LOG_TARGET,
            event = neko_domain::CHAIN_LOG_PORT_RETRY,
            port,
            "a chain-in port was busy; trying the next"
        );
    }
    Err(PublicError::new(
        ErrorCode::PortBusy,
        format!("no free chain-in port in {CHAIN_PORT_FIRST}..={CHAIN_PORT_LAST}"),
    ))
}

/// Materialise a [`ChainSession`]: pick the port, then generate the password (`CD-05`).
///
/// Called by the control layer when intent turns on, so the session is fixed for the whole time it
/// holds (`§4.1`): every later apply reuses the same `ChainSession` rather than rebuilding one.
///
/// # Errors
///
/// [`ErrorCode::PortBusy`], from [`choose_chain_port`].
pub fn create_chain_session(
    base: u16,
    reserved: &[u16],
    generation: u64,
) -> Result<ChainSession, PublicError> {
    let port = choose_chain_port(base, reserved)?;
    Ok(ChainSession {
        port,
        password: new_chain_password(),
        generation,
    })
}

/// Attach the chain hop to an Xray outbound through `streamSettings.sockopt.dialerProxy` (`CD-04`).
///
/// The merge keeps everything that is already present:
///
/// * `streamSettings` is created when it is absent and kept as it is when it is present;
/// * `finalmask` and any other stream key is never touched;
/// * `sockopt` is created when absent, and its other keys are kept; only `dialerProxy` is written.
///
/// `domainStrategy` is not set here. The hop is always a literal loopback address, so there is no
/// name for the outbound to resolve.
///
/// # Errors
///
/// When `outbound`, `streamSettings` or `sockopt` exists but is not a JSON object. The outbound
/// may have been partly visited at that point, so the caller must discard it on error rather than
/// emit it.
pub fn ensure_dialer_proxy(outbound: &mut Value, hop_tag: &str) -> Result<(), &'static str> {
    let object = outbound
        .as_object_mut()
        .ok_or("the outbound is not a JSON object")?;
    let stream = object
        .entry("streamSettings")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("streamSettings is not a JSON object")?;
    let sockopt = stream
        .entry("sockopt")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("sockopt is not a JSON object")?;
    sockopt.insert("dialerProxy".to_owned(), Value::String(hop_tag.to_owned()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The field names are the ones `S-CFG` must confirm on the pinned sing-box: `users` on the
    /// inbound and `username`/`password` on the outbound (`handbook §4.4`).
    #[test]
    fn chain_in_listens_on_loopback_and_requires_the_session_credentials() {
        let inbound = chain_in_inbound(20417, "s3cret");
        assert_eq!(inbound["type"], "socks");
        assert_eq!(inbound["tag"], CHAIN_IN_TAG);
        assert_eq!(inbound["listen"], "127.0.0.1");
        assert_eq!(inbound["listen_port"], 20417);
        assert_eq!(inbound["users"][0]["username"], CHAIN_USER);
        assert_eq!(inbound["users"][0]["password"], "s3cret");
    }

    #[test]
    fn the_chain_in_rule_sends_chain_traffic_to_the_primary_proxy() {
        let rule = chain_in_rule();
        assert_eq!(rule["inbound"][0], CHAIN_IN_TAG);
        assert_eq!(rule["outbound"], "proxy");
    }

    #[test]
    fn the_hop_is_a_socks5_outbound_on_the_primary_entry() {
        let hop = chain_hop_socks(20417, "s3cret");
        assert_eq!(hop["type"], "socks");
        assert_eq!(hop["tag"], CHAIN_HOP_TAG);
        assert_eq!(hop["server"], "127.0.0.1");
        assert_eq!(hop["server_port"], 20417);
        assert_eq!(hop["version"], "5");
        assert_eq!(hop["username"], CHAIN_USER);
        assert_eq!(hop["password"], "s3cret");
    }

    /// The Xray hop carries the same three facts under Xray's own names, and it carries the same tag:
    /// `sockopt.dialerProxy` names a tag in the sidecar's own outbound list, so a second spelling
    /// would leave the `WireGuard` outbound dialling a proxy that does not exist.
    #[test]
    fn the_xray_hop_is_the_same_dial_under_xrays_own_names() {
        let hop = chain_hop_xray(20417, "s3cret");
        assert_eq!(hop["tag"], CHAIN_HOP_TAG);
        assert_eq!(hop["protocol"], "socks");
        assert_eq!(hop["settings"]["servers"][0]["address"], "127.0.0.1");
        assert_eq!(hop["settings"]["servers"][0]["port"], 20417);
        assert_eq!(
            hop["settings"]["servers"][0]["users"][0]["user"],
            CHAIN_USER
        );
        assert_eq!(hop["settings"]["servers"][0]["users"][0]["pass"], "s3cret");
        // Xray has no `version` on a SOCKS client, and a key it does not know is not an error there
        // (`xray_wg`'s own note) — so an invented one would fail silently rather than loudly.
        assert!(hop.get("version").is_none());
        assert!(hop["settings"]["servers"][0].get("version").is_none());
    }

    #[test]
    fn set_detour_points_the_proxy_at_the_hop_and_keeps_its_fields() {
        let mut proxy = json!({ "type": "vless", "tag": "aux-proxy-1", "server": "example.net" });
        set_detour(&mut proxy).expect("object");
        assert_eq!(proxy["detour"], CHAIN_HOP_TAG);
        assert_eq!(proxy["server"], "example.net");
        assert!(set_detour(&mut json!("not an object")).is_err());
    }

    /// `CD-08`: the key goes, its neighbours stay. The removal is what the chain-only rule needs.
    #[test]
    fn strip_domain_resolver_removes_only_that_key() {
        let mut proxy = json!({
            "type": "vless",
            "server": "example.net",
            "domain_resolver": "local",
        });
        strip_domain_resolver(&mut proxy);
        assert!(proxy.get("domain_resolver").is_none());
        assert_eq!(proxy["server"], "example.net");
        // Removing from an outbound without the key, or from a non-object, is a no-op.
        strip_domain_resolver(&mut proxy);
        strip_domain_resolver(&mut json!("x"));
    }

    /// `P0.4`: the `WireGuard` outbound keeps its `finalmask` when the hop is attached.
    #[test]
    fn the_dialer_proxy_merge_keeps_the_finalmask() {
        let mut outbound = json!({
            "tag": "proxy",
            "protocol": "wireguard",
            "streamSettings": {
                "finalmask": { "udp": [{ "type": "noise" }] }
            }
        });
        ensure_dialer_proxy(&mut outbound, CHAIN_HOP_TAG).expect("merge");
        assert_eq!(
            outbound["streamSettings"]["sockopt"]["dialerProxy"],
            CHAIN_HOP_TAG
        );
        assert_eq!(
            outbound["streamSettings"]["finalmask"]["udp"][0]["type"],
            "noise"
        );
    }

    /// The merge adds to an existing `sockopt` rather than replacing it.
    #[test]
    fn the_dialer_proxy_merge_keeps_other_sockopt_keys() {
        let mut outbound = json!({
            "streamSettings": { "sockopt": { "mark": 255 } }
        });
        ensure_dialer_proxy(&mut outbound, CHAIN_HOP_TAG).expect("merge");
        assert_eq!(outbound["streamSettings"]["sockopt"]["mark"], 255);
        assert_eq!(
            outbound["streamSettings"]["sockopt"]["dialerProxy"],
            CHAIN_HOP_TAG
        );
    }

    #[test]
    fn the_dialer_proxy_merge_creates_the_stream_settings_when_absent() {
        let mut outbound = json!({ "tag": "proxy", "protocol": "wireguard" });
        ensure_dialer_proxy(&mut outbound, CHAIN_HOP_TAG).expect("merge");
        assert_eq!(
            outbound["streamSettings"]["sockopt"]["dialerProxy"],
            CHAIN_HOP_TAG
        );
        assert!(outbound["streamSettings"].get("finalmask").is_none());
    }

    /// Anything that is not an object is refused, not coerced: a silent overwrite would replace a
    /// value the sidecar needs.
    #[test]
    fn the_dialer_proxy_merge_refuses_a_non_object_at_any_level() {
        assert!(ensure_dialer_proxy(&mut json!("x"), CHAIN_HOP_TAG).is_err());
        let mut stream_not_object = json!({ "streamSettings": "x" });
        assert!(ensure_dialer_proxy(&mut stream_not_object, CHAIN_HOP_TAG).is_err());
        let mut sockopt_not_object = json!({ "streamSettings": { "sockopt": 1 } });
        assert!(ensure_dialer_proxy(&mut sockopt_not_object, CHAIN_HOP_TAG).is_err());
    }

    /// The chooser never answers outside the window, and every answer is admissible.
    #[test]
    fn a_chosen_port_is_always_in_the_window() {
        let base = neko_domain::DEFAULT_BASE_PORT;
        let port = choose_chain_port(base, &[]).expect("a free chain port");
        assert!((CHAIN_PORT_FIRST..=CHAIN_PORT_LAST).contains(&port));
        assert!(is_chain_port(base, port));
    }

    /// A port the caller has already planned is skipped, which is the reservation the runtime's own
    /// pool needs: without it two writers would take one number.
    #[test]
    fn the_chooser_skips_a_reserved_port() {
        let base = neko_domain::DEFAULT_BASE_PORT;
        let first = choose_chain_port(base, &[]).expect("a free chain port");
        let next = choose_chain_port(base, &[first]).expect("a free chain port");
        // Not `> first`: an unrelated listener that held a lower window port when `first` was chosen
        // can release it by the second call, and the search always answers the lowest free port. The
        // property under test is that the **reserved** port is never returned.
        assert_ne!(first, next, "a reserved port must not be handed out");
        assert!(is_chain_port(base, next));
    }

    /// A base whose own block sits inside the window does not hand `chain-in` a port the block owns;
    /// the first admissible answer is the port just above that block (`§4.6`'s example).
    #[test]
    fn the_chooser_steps_over_the_block_inside_the_window() {
        let base = CHAIN_PORT_FIRST;
        let port = choose_chain_port(base, &[]).expect("a free chain port");
        assert!(
            port > base + neko_domain::AUX_SLOTS,
            "{port} is inside the base's own block"
        );
        assert!(is_chain_port(base, port));
    }

    /// A session carries the chosen port, the requested generation, and a 32-byte CSPRNG password in
    /// standard base64 (44 characters including padding). Two sessions must not share a password.
    #[test]
    fn a_session_carries_a_long_random_password_and_its_generation() {
        let base = neko_domain::DEFAULT_BASE_PORT;
        let session = create_chain_session(base, &[], 7).expect("a session");
        assert_eq!(session.generation, 7);
        assert!(is_chain_port(base, session.port));
        assert_eq!(session.password.expose().len(), 44, "32 bytes in base64");
        let other = create_chain_session(base, &[], 7).expect("a session");
        assert_ne!(
            session.password.expose(),
            other.password.expose(),
            "the password is generated per session, not fixed"
        );
    }

    /// The session's secret must not print: `ChainSession`'s `Debug` is derived, and it is only safe
    /// because the password is a `SecretString` (`R11`).
    #[test]
    fn a_session_password_does_not_appear_in_debug() {
        let session =
            create_chain_session(neko_domain::DEFAULT_BASE_PORT, &[], 1).expect("a session");
        let rendered = format!("{session:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains(session.password.expose()));
    }
}
