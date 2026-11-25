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

/// The tag of a third level's entry into its parent AUX (`ADR-0240`).
///
/// One inbound per child, so the tag carries the child's **public** port — the chain's identity
/// (`ADR-0239`) and the only number that is unique inside one AUX process. Keying on the index
/// instead would rename a working child's entry whenever another child was added above it.
#[must_use]
pub fn mega_in_tag(child_port: u16) -> String {
    format!("mega-in-{child_port}")
}

/// The parent AUX's `mega-in` inbound: a loopback SOCKS listener for one third-level child.
///
/// The same shape as [`chain_in_inbound`], one level down: loopback only, never the LAN address even
/// when the AUX itself shares the LAN, and the session credentials. `port` is the **internal** port
/// the coordinator allocated, not the child's public `308n` — a user types the latter into an
/// application and never sees this one.
#[must_use]
pub fn mega_in_inbound(tag: &str, port: u16, password: &str) -> Value {
    json!({
        "type": "socks",
        "tag": tag,
        "listen": "127.0.0.1",
        "listen_port": port,
        "users": [{ "username": CHAIN_USER, "password": password }],
    })
}

/// The AUX rule that sends one child's `mega-in` traffic into the AUX's **own** server outbound.
///
/// It is deliberately not a rule into `chain-hop`: the child has already entered the AUX, and the
/// AUX's proxy outbound already carries the hop into the Primary's `chain-in` (`CD-03`). Routing into
/// the hop again would send the child round the AUX a second time.
#[must_use]
pub fn mega_in_rule(tag: &str, outbound_tag: &str) -> Value {
    json!({ "inbound": [tag], "outbound": outbound_tag })
}

/// Choose the internal loopback ports the parent AUX's `mega-in` listeners bind (`ADR-0240`).
///
/// # Why the coordinator chooses, and why it remembers
///
/// The port is an implementation detail of the parent process, not part of the model: the model
/// names the child's **public** `308n`, and the AUX's listener is where that child enters. It cannot
/// be derived from the model without inventing a fourth public run, so it is chosen here, from the
/// same `chain-in` window the Primary's entry uses — admissible means [`is_chain_port`], so it is
/// never a Primary, AUX or third-level public port.
///
/// `existing` is the previous apply's answer, as `((parent port, child port), port)` pairs, and is
/// reused whenever it is still usable. That is not an optimisation: the port is part of the AUX's
/// compiled config, so a different number changes its semantic hash and restarts the parent — and
/// with it every child — on every apply.
///
/// `wanted` is `(parent public port, child public port)` in plan order; `owned` is the set of ports
/// the current AUX already binds, which are unavailable to a probe but perfectly valid to reuse.
///
/// Slices rather than `HashMap`/`HashSet` because the caller's containers are two different types
/// here (one grows during the apply, one is rebuilt from the runtime), and a function that only
/// reads them should not constrain their hasher.
///
/// # Errors
///
/// [`ErrorCode::PortBusy`] when the window has no admissible, unplanned and free port left.
pub fn choose_mega_in_ports(
    base: u16,
    reserved: &[u16],
    wanted: &[(u16, u16)],
    existing: &[((u16, u16), u16)],
    owned: &[u16],
) -> Result<std::collections::HashMap<(u16, u16), u16>, PublicError> {
    use std::collections::{HashMap, HashSet};
    let owned: HashSet<u16> = owned.iter().copied().collect();
    let mut chosen: HashMap<(u16, u16), u16> = HashMap::with_capacity(wanted.len());
    let mut taken: HashSet<u16> = HashSet::with_capacity(wanted.len());
    // Reuse first, so a stable chain keeps the exact config it had and the AUX is not restarted for
    // a reason the user cannot see.
    for key in wanted {
        let Some((_, port)) = existing.iter().find(|(known, _)| known == key) else {
            continue;
        };
        if taken.contains(port) || reserved.contains(port) {
            continue;
        }
        chosen.insert(*key, *port);
        taken.insert(*port);
    }
    for key in wanted {
        if chosen.contains_key(key) {
            continue;
        }
        let mut found = None;
        for port in CHAIN_PORT_FIRST..=CHAIN_PORT_LAST {
            if !is_chain_port(base, port) || reserved.contains(&port) || taken.contains(&port) {
                continue;
            }
            if !owned.contains(&port) && !crate::ports::is_free(port) {
                continue;
            }
            found = Some(port);
            break;
        }
        let port = found.ok_or_else(|| {
            PublicError::new(
                ErrorCode::PortBusy,
                format!("no free mega-in port in {CHAIN_PORT_FIRST}..={CHAIN_PORT_LAST}"),
            )
        })?;
        chosen.insert(*key, port);
        taken.insert(port);
    }
    Ok(chosen)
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
mod tests;
