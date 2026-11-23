//! What a profile is once it is in memory, and what one attempt at it looks like.
//!
//! # Two layers, and the reason they are separate
//!
//! A **profile** is a catalogue row: a name, a source, a transport, a verdict. Its **secrets** are a
//! separate file at mode `0600` (rule §22.11) and are only ever materialised here, in the process
//! that is about to start the engine. [`WarpSecrets`] is that materialisation, and it is the only
//! type in the subsystem that holds a private key *and* is used by the launcher.
//!
//! An **attempt** is one thing to try: for MASQUE a transport (`h3`, `h2`), for WireGuard an address
//! and a port. The two differ in what a variant *means*: a MASQUE attempt names a transport, while
//! the Xray-WG renderer dials an `IP:port` and the transport is whatever the profile's recipe is.
//! [`WarpAttempt`] is the common shape the sweep, the probe and the snapshot all name, and
//! [`WarpAttempt::label`] is the string they store.
//!
//! # Why the engine is derived rather than stored
//!
//! Supplement D1 makes the transport a property of the **registration** — Cloudflare stores one key
//! type per device — and the engine a property of the transport
//! ([`WarpTunnelKind::engine`]). Deriving it here means a profile whose engine cannot speak its
//! transport is unrepresentable, rather than a row the tunnel fails on at connect time.
//!
//! # The endpoint is an address, never a name
//!
//! Measured (`warp-w0-findings.md` §12): `engage.cloudflareclient.com`, the name Cloudflare's own
//! client dials, is not resolvable on the network this was built for, and a profile spelled with it
//! answered 0 of 1 while the same profile with the address form answered 6 of 6. So
//! [`attempts_for`] refuses a name instead of resolving it, and names the pool.

use neko_domain::SidecarEngineKind;
use neko_domain::WarpTunnelKind;
use neko_domain::{ChainHop, Endpoint, ErrorCode, MasqueAccount, PublicError, WgAccount};

use super::decoy::WarpDecoy;
use super::variants::{WarpTransport, WarpVariant, variants_for};
use super::wgconf::{
    REGISTERED_ENDPOINT_PORTS, own_endpoint_port, pool_endpoint, pool_endpoint_port,
};

/// A WireGuard profile's materialised secrets: the account, the recipe, and the address it dials.
///
/// The endpoint lives here rather than on [`WgAccount`] because it is a **choice**, not a fact about
/// the device: the registration hands out a pool of ports and the sweep picks one. Keeping it out of
/// the account means a profile can be re-pointed without re-registering.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WireGuardMaterial {
    pub account: WgAccount,
    /// The decoy recipe. Part of the profile, not of the engine: measured, dropping it turns a
    /// working tunnel into a hard hang (iteration 35, `decoy.rs`'s module docs).
    pub decoy: WarpDecoy,
    /// The address the profile dials, **without** a port. Always a literal IPv4 from the pool.
    pub endpoint: String,
}

/// The secrets behind a profile, in the shape the renderers need.
///
/// Deliberately **not** `Serialize`-friendly beyond what the profile file needs: there is no `Debug`
/// that prints a field, and no accessor that hands out the private key except the renderers'.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpSecrets {
    /// A MASQUE profile — the ten-field account Cloudflare registers.
    Masque(MasqueAccount),
    /// A WireGuard profile — an Xray `wireguard` outbound plus a decoy.
    WireGuard(WireGuardMaterial),
}

impl WarpSecrets {
    /// Which engine can run these secrets. Derived, never stored (see the module docs).
    ///
    /// The mapping lives here rather than on `WarpTunnelKind` because "which program renders a
    /// transport" is this layer's fact: the domain names the transport, and the runtime is the only
    /// thing that knows `xray` speaks both `WireGuard` and — since `ADR-0203` — MASQUE.
    ///
    /// Both transports are Xray's since `ADR-0203`, and `ADR-0207` removed the one-release
    /// alternative. Written as a constant rather than a match: the transport distinction lives in
    /// the renderer the caller chooses, not in this answer.
    #[must_use]
    pub const fn engine(&self) -> SidecarEngineKind {
        SidecarEngineKind::Xray
    }

    /// The transport these secrets speak.
    #[must_use]
    pub const fn tunnel(&self) -> WarpTunnelKind {
        match self {
            Self::Masque(_) => WarpTunnelKind::Masque,
            Self::WireGuard(_) => WarpTunnelKind::WireGuard,
        }
    }

    /// A one-line description for `doctor`, with no secret in it.
    ///
    /// Written here rather than reusing `MasqueAccount`'s own `Debug`, which is a struct dump: this is
    /// the sentence a status line shows, and it has to read like one.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Masque(account) => format!(
                "masque device {} ({}{})",
                if account.device_id.is_empty() {
                    "imported"
                } else {
                    &account.device_id
                },
                account.ipv4,
                if account.ipv6.is_empty() {
                    String::new()
                } else {
                    format!(", {}", account.ipv6)
                }
            ),
            Self::WireGuard(material) => format!(
                "{} · {} · decoy {}",
                material.account.describe(),
                material.endpoint,
                material.decoy.label()
            ),
        }
    }

    /// Whether the renderer has everything it needs.
    #[must_use]
    pub fn is_usable(&self) -> bool {
        self.unusable_because().is_none()
    }

    /// Whether a liveness probe must require Cloudflare's `warp=on|plus` answer.
    ///
    /// A plain `wireguard://` link is a `WireGuard` server, not a Cloudflare WARP device: it carries
    /// exactly one pinned endpoint port and no `cdn-cgi/trace` claim to make. Asking it for
    /// `warp=on` would condemn a working tunnel and restart it forever. Everything else — MASQUE,
    /// a generated WARP registration, and an imported WARP `.conf` (whose port list is empty and
    /// therefore swept) — keeps the WARP-specific question.
    #[must_use]
    pub fn requires_warp_probe(&self) -> bool {
        match self {
            Self::Masque(_) => true,
            Self::WireGuard(material) => material.account.endpoint_ports.len() != 1,
        }
    }

    /// Whether these secrets are a Cloudflare WARP registration, as opposed to a plain WireGuard
    /// link to a server the user named.
    ///
    /// This is **not** the liveness question: a registration pinned to one endpoint may answer
    /// `warp=off` (measured on port 854, `ADR-0108`), so asking it `warp=on` would break a working
    /// tunnel. It is the **colo** question. A registered account carries Cloudflare's device id and
    /// access token; the `wireguard://` importer leaves both empty. A one-port registration is
    /// therefore still observed for its edge even while it is kept alive by the generic probe
    /// (`ADR-0224`).
    #[must_use]
    pub fn is_warp_registration(&self) -> bool {
        match self {
            Self::Masque(_) => true,
            Self::WireGuard(material) => {
                !material.account.device_id.is_empty()
                    || !material.account.access_token.expose().is_empty()
            }
        }
    }

    /// Why these secrets cannot be launched, in a sentence, or `None`.
    ///
    /// The checks are the ones each renderer performs anyway, lifted to where a caller can ask
    /// before choosing a profile. A refusal here is the difference between "the sweep tried four
    /// endpoints" and "the sweep tried four endpoints it could never have used".
    #[must_use]
    pub fn unusable_because(&self) -> Option<String> {
        match self {
            Self::Masque(account) => {
                if account.private_key.expose().is_empty() {
                    return Some("the profile has no private key".to_owned());
                }
                if account.access_token.expose().is_empty() {
                    return Some("the profile has no access token".to_owned());
                }
                None
            }
            Self::WireGuard(material) => material.account.unusable_because().map(str::to_owned),
        }
    }

    /// The WireGuard half, when this is one. `None` for a MASQUE profile.
    ///
    /// An accessor rather than a `match` at every call site because exactly one caller needs it —
    /// the renderer dispatch — and a public field would let a second one start reading a key.
    #[must_use]
    pub const fn wireguard(&self) -> Option<&WireGuardMaterial> {
        match self {
            Self::Masque(_) => None,
            Self::WireGuard(material) => Some(material),
        }
    }
}

/// One thing to try for a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WarpAttempt {
    /// A MASQUE transport, from the engine's own variant table.
    Transport(WarpVariant),
    /// A WireGuard endpoint: the address the profile dials and one port from its pool.
    Endpoint { address: String, port: u16 },
}

impl WarpAttempt {
    /// The string the snapshot, `warp_state` and the incident table all store.
    ///
    /// `h3` / `h2` for MASQUE — the value the previous implementation already wrote, so an existing
    /// `warp_state.last_ok_variant` keeps meaning what it meant. `wg:<address>:<port>` for WireGuard,
    /// which is new and therefore cannot collide with either.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Transport(variant) => variant.id.to_owned(),
            Self::Endpoint { address, port } => format!("wg:{address}:{port}"),
        }
    }

    /// Which engine runs this attempt.
    ///
    /// Xray for both: a MASQUE attempt is an Xray `masque` outbound since `ADR-0203`, and there is no
    /// other engine in the product since `ADR-0207`.
    #[must_use]
    pub const fn engine(&self) -> SidecarEngineKind {
        SidecarEngineKind::Xray
    }

    /// The transport this attempt uses, when it is a MASQUE one.
    ///
    /// `None` for a `WireGuard` endpoint, which has no transport of the two HTTP versions. A caller
    /// that has to reason about QUIC (chain mode's TCP hop) needs this and would otherwise match on
    /// the private shape of the enum.
    #[must_use]
    pub const fn transport(&self) -> Option<WarpTransport> {
        match self {
            Self::Transport(variant) => Some(variant.transport),
            Self::Endpoint { .. } => None,
        }
    }

    /// The `IP:port` this attempt dials, for a WireGuard one. `None` for MASQUE, whose endpoint comes
    /// from the account rather than from the attempt.
    #[must_use]
    pub fn endpoint_text(&self) -> Option<String> {
        match self {
            Self::Transport(_) => None,
            Self::Endpoint { address, port } => Some(format!("{address}:{port}")),
        }
    }
}

/// Remove the QUIC attempts when a chain hop is present.
///
/// The hop is an ordinary SOCKS listener over TCP. A `h3` attempt rides QUIC (UDP/443) and cannot
/// cross a TCP hop: through one it is a guaranteed timeout, not a slow path. The rule the chain
/// already applies to "QUIC in a chain" therefore applies to a MASQUE node too, and it is expressed
/// once here rather than as an `if` in the start loop (`ADR-0203`).
///
/// A table that ends up empty is returned empty; the caller's "nothing tunnelled" answer is the
/// honest one, and inventing a variant would be the state `ADR-0083` forbids.
#[must_use]
pub fn without_quic_over_hop(
    attempts: Vec<WarpAttempt>,
    hop: Option<&ChainHop>,
) -> Vec<WarpAttempt> {
    if hop.is_none() {
        return attempts;
    }
    attempts
        .into_iter()
        .filter(|attempt| attempt.transport() != Some(WarpTransport::H3))
        .collect()
}

/// The attempts to make for a profile, in the order to make them.
///
/// `preferred` and `last_ok` are `warp_state`'s two columns, and both are honoured the way
/// [`variants_for`] honours them: a name this build cannot produce is ignored rather than fatal, so
/// a state row written by another version cannot block a profile.
///
/// # The `WireGuard` table is bounded, and that is the point
///
/// It used to be the profile's own address × **every port the registration advertised**, which is 50
/// attempts for the account that advertised [`ENDPOINT_PORTS`] — a sweep that cannot finish inside
/// `UP_BUDGET` and therefore spends the whole budget on one address. The measurement behind
/// [`MAX_ATTEMPTS`] is that the **address** is what varies and the port much less so, and that the
/// registration's address is one draw from the same pool rather than a privileged one (`ADR-0108`).
/// So the table is the profile's own address once, then pool draws — the reference implementation's
/// own rule, which ignores the registered address entirely.
///
/// # Errors
///
/// [`ErrorCode::WarpUnreachable`] when a MASQUE account has no dialable endpoint.
/// [`ErrorCode::WarpProfileImportRejected`] when a `WireGuard` profile's endpoint is a host name rather
/// than an address — refused here, before any process is started, because the alternative is a tunnel
/// that hangs for the whole probe budget and reads like a network fault.
pub fn attempts_for(
    secrets: &WarpSecrets,
    preferred: Option<&str>,
    last_ok: Option<&str>,
) -> Result<Vec<WarpAttempt>, PublicError> {
    match secrets {
        WarpSecrets::Masque(account) => {
            let table = variants_for(account, preferred, last_ok)?;
            Ok(table.into_iter().map(WarpAttempt::Transport).collect())
        }
        WarpSecrets::WireGuard(material) => {
            if material.endpoint.parse::<std::net::IpAddr>().is_err() {
                return Err(PublicError::new(
                    ErrorCode::WarpProfileImportRejected,
                    "the WireGuard profile's endpoint is not an address",
                )
                .detail(format!(
                    "{:?} would have to be resolved, and a name is exactly what the endpoint pool \
                     exists to avoid: measured, the name Cloudflare's own client dials answered 0 of \
                     1 where the address form answered 6 of 6 (warp-w0-findings.md §12)",
                    material.endpoint
                )));
            }
            // The registration's own ports when the profile has them, the generator's pool otherwise.
            // Either way this is now a **preference**, not the table's length: it decides which port
            // the own address is tried on, and nothing else (`ADR-0108`).
            let registered: Vec<u16> = if material.account.endpoint_ports.is_empty() {
                REGISTERED_ENDPOINT_PORTS.to_vec()
            } else {
                material.account.endpoint_ports.clone()
            };
            // A one-entry list is not a WARP registration's pool: it is the single endpoint a plain
            // `wireguard://` link named. Sweeping Cloudflare's addresses from there would dial
            // unrelated servers, so the table is exactly that endpoint and nothing else.
            if registered.len() == 1 {
                return Ok(vec![WarpAttempt::Endpoint {
                    address: material.endpoint.clone(),
                    port: registered[0],
                }]);
            }
            let mut attempts = Vec::with_capacity(MAX_ATTEMPTS);
            // The own address first: it is the one address with a per-device provenance, and when it
            // is a good draw it succeeds on the first probe. One attempt, because the measurement is
            // that this address is sometimes a bad draw (1 of 5) and three more attempts spent on it
            // would be the defect this bound exists to remove.
            attempts.push(WarpAttempt::Endpoint {
                address: material.endpoint.clone(),
                port: own_endpoint_port(&registered),
            });
            // Then the generator's own rule: a prefix, a random octet, a random port — drawn
            // independently, which is what the reference implementation does instead of trusting the
            // registration's address at all.
            //
            // The draw budget is not a target: a repeat is a ~1-in-1000 event over a 13 × 254 pool, and
            // the budget exists only so a pathological RNG cannot make this loop unbounded. A table
            // shorter than `MAX_ATTEMPTS` is honest — every entry in it is a distinct thing to try —
            // and the sweep already treats "nothing tunnelled" as an answer rather than an error.
            for _ in 0..MAX_ATTEMPTS.saturating_mul(4) {
                if attempts.len() >= MAX_ATTEMPTS {
                    break;
                }
                let candidate = WarpAttempt::Endpoint {
                    address: pool_endpoint(),
                    port: pool_endpoint_port(),
                };
                if !attempts.contains(&candidate) {
                    attempts.push(candidate);
                }
            }
            order_attempts(&mut attempts, preferred, last_ok);
            // And the remembered endpoints are **added** rather than only reordered, which `ADR-0108`
            // makes necessary: the table is mostly random draws now, so the endpoint that worked last
            // time is almost never one of them, and reordering alone would quietly forget it. `last_ok`
            // goes in first so that `preferred` ends up ahead of it.
            if let Some(label) = last_ok {
                promote_remembered(&mut attempts, label);
            }
            if let Some(label) = preferred {
                promote_remembered(&mut attempts, label);
            }
            order_attempts(&mut attempts, preferred, last_ok);
            Ok(attempts)
        }
    }
}

/// The port a MASQUE tunnel dials when neither the profile nor the account names one.
///
/// The account's endpoint fields are bare addresses — `endpoint_v4` is what the registration answered
/// and `endpoint_h2_v4` is the client's own constant — so the port is the engine's default rather
/// than a stored value. Both transports use it: the H2 path exists for networks that drop UDP/443,
/// not for a different port.
pub const MASQUE_DIAL_PORT: u16 = 443;

/// The endpoint a profile's tunnel is built to — the address a `WGx`/`MASQUEx` node is *about*.
///
/// This is the function behind `ServerSpec::endpoint()` for a WARP node (`ADR-0113`): the `address`
/// column, the `search_key`, the geo lookup and the `WarpNodeSpec::tunnel` all read its answer. The
/// sidecar's loopback address is a different thing and is computed by the caller from the profile's
/// slot (§22.19) — the two must never be confused, because confusing them is what made the latency
/// test measure loopback.
///
/// `pinned` is the catalogue's `warp_profiles.endpoint`, i.e. the address the user's profile was
/// registered or imported with. It wins over the account's because it is the more specific statement:
/// a profile re-pointed at another pool address must show that address.
///
/// # It is deterministic, and that is a requirement rather than a nicety
///
/// The store compares a row's tunnel against this answer on **every** connect (`matches_contract`), so
/// a resolver that drew a fresh pool address per call would turn "ensure" into "repair the row and bump
/// the group revision, every time". Nothing here draws: the profile's pinned address, the account's
/// address and `own_endpoint_port` are all stored values.
#[must_use]
pub fn dial_endpoint(secrets: &WarpSecrets, pinned: Option<&str>) -> Endpoint {
    let pinned = pinned.map(str::trim).filter(|value| !value.is_empty());
    match secrets {
        WarpSecrets::WireGuard(material) => {
            // The same preference `attempts_for` uses for the first attempt, so the address shown in
            // the list is the address the sweep tries first.
            let registered: Vec<u16> = if material.account.endpoint_ports.is_empty() {
                REGISTERED_ENDPOINT_PORTS.to_vec()
            } else {
                material.account.endpoint_ports.clone()
            };
            let default_port = own_endpoint_port(&registered);
            match split_host_port(pinned)
                .or_else(|| split_host_port(Some(material.endpoint.as_str())))
            {
                Some((host, port)) => Endpoint {
                    host,
                    port: port.unwrap_or(default_port),
                },
                None => Endpoint {
                    host: "127.0.0.1".to_owned(),
                    port: default_port,
                },
            }
        }
        WarpSecrets::Masque(account) => {
            let fallback = [
                account.endpoint_v4.as_str(),
                account.endpoint_h2_v4.as_str(),
            ]
            .into_iter()
            .find(|value| value.parse::<std::net::IpAddr>().is_ok());
            let (host, port) = split_host_port(pinned)
                .or_else(|| fallback.map(|value| (value.to_owned(), None)))
                .unwrap_or_else(|| ("127.0.0.1".to_owned(), None));
            Endpoint {
                host,
                port: port.unwrap_or(MASQUE_DIAL_PORT),
            }
        }
    }
}

/// Split `"1.2.3.4:2408"` / `"1.2.3.4"` / `"[2606:4700::1]:2408"` into its halves.
///
/// `None` for anything that is not a literal address, and for a host name on purpose: the subsystem
/// refuses a name at every other layer (`attempts_for`), because the name Cloudflare's own client dials
/// does not resolve on the network this was built for (`warp-w0-findings.md` §12). A caller that got a
/// name here would put it in the `address` column and then fail to dial it.
fn split_host_port(raw: Option<&str>) -> Option<(String, Option<u16>)> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(address) = raw.parse::<std::net::IpAddr>() {
        return Some((address.to_string(), None));
    }
    let socket = raw.parse::<std::net::SocketAddr>().ok()?;
    Some((socket.ip().to_string(), Some(socket.port())))
}

/// Put a remembered attempt at the front of the table, adding it when it is not already there.
/// [`order_attempts`] can only reorder, and since `ADR-0108` the `WireGuard` table is mostly random
/// draws — so a remembered `wg:addr:port` the pool did not happen to draw would be *dropped*, and the
/// whole purpose of `warp_state`'s two columns is that the endpoint that worked last time is tried
/// first this time. Remembering something is a reason to make room for it, not a reason to widen the
/// sweep, so the table is truncated back to [`MAX_ATTEMPTS`] after the insert.
///
/// Two refusals, both deliberate. A label that is not a `WireGuard` endpoint (`h3`, or another
/// subsystem's spelling) is ignored, because a state row written by another version must not block a
/// profile. A label whose address is not an address is ignored too, for the reason
/// [`attempts_for`] refuses a host name: this build cannot dial it, and inserting it would spend an
/// attempt — and its full `PROBE_TIMEOUT` — on a name that has to be resolved.
///
/// Returns whether the table changed.
fn promote_remembered(attempts: &mut Vec<WarpAttempt>, label: &str) -> bool {
    let Some(rest) = label.strip_prefix("wg:") else {
        return false;
    };
    let Some((address, port)) = rest.rsplit_once(':') else {
        return false;
    };
    let Ok(port) = port.parse::<u16>() else {
        return false;
    };
    if address.parse::<std::net::IpAddr>().is_err() {
        return false;
    }
    let remembered = WarpAttempt::Endpoint {
        address: address.to_owned(),
        port,
    };
    if attempts.contains(&remembered) {
        return false;
    }
    attempts.insert(0, remembered);
    attempts.truncate(MAX_ATTEMPTS);
    true
}

/// How many attempts a `WireGuard` sweep may make.
///
/// Four, and the number is arithmetic rather than taste. `UP_BUDGET` is 40 s and one probe is
/// `PROBE_TIMEOUT` 8 s, so the budget is five attempts wide: a longer table cannot be swept, it is
/// spent. Measured, a single attempt succeeds about two times in three and a pool address about nine
/// times in ten, so one own-address attempt followed by three pool draws fails about 3 × 10⁻⁴ of the
/// time — 4 attempts buy 99.97 %, and the 50-attempt table the old rule produced bought nothing more
/// for 40 seconds of frozen interface (`ADR-0108`).
pub const MAX_ATTEMPTS: usize = 4;

/// Put `preferred` first, then `last_ok`, then the rest — the same rule as [`variants_for`]'s order.
///
/// A stable sort by rank rather than three `Vec`s, because the tie-break has to be the original
/// order: the registration advertises its ports in a meaningful order, and a sort that shuffled them
/// would make the sweep's first attempt vary between runs.
fn order_attempts(attempts: &mut [WarpAttempt], preferred: Option<&str>, last_ok: Option<&str>) {
    let rank = |label: &str| -> u8 {
        if Some(label) == preferred {
            0
        } else if Some(label) == last_ok {
            1
        } else {
            2
        }
    };
    attempts.sort_by_key(|attempt| rank(&attempt.label()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::SecretString;
    use neko_domain::warp::WARP_LEGACY_PROFILE_NAME;

    /// A MASQUE account. `MasqueAccount` deliberately has no `Default` — every field is something the
    /// registration answered — so the fixture is written out, which is also what makes a field added
    /// to the account a compile error here rather than a silently empty value.
    fn masque_account() -> MasqueAccount {
        MasqueAccount {
            private_key: SecretString::new("masque-private-key"),
            device_id: "device-1".to_owned(),
            access_token: SecretString::new("masque-token"),
            endpoint_pub_key: String::new(),
            endpoint_v4: "162.159.192.1".to_owned(),
            endpoint_v6: String::new(),
            endpoint_h2_v4: super::super::account::DEFAULT_ENDPOINT_H2_V4.to_owned(),
            endpoint_h2_v6: String::new(),
            ipv4: "172.16.0.2".to_owned(),
            ipv6: String::new(),
            created_at_ms: 1_700_000_000_000,
        }
    }

    fn wg_account() -> WgAccount {
        WgAccount {
            private_key: SecretString::new("cHJpdmF0ZS1rZXktcGxhY2Vob2xkZXI="),
            address_v4: "172.16.0.2".to_owned(),
            address_v6: "2606:4700:110:1:2:3:4:5".to_owned(),
            peer_public_key: super::super::wgconf::WARP_PEER_PUBLIC_KEY.to_owned(),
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

    fn wg(ports: Vec<u16>, endpoint: &str) -> WarpSecrets {
        let mut account = wg_account();
        account.endpoint_ports = ports;
        WarpSecrets::WireGuard(WireGuardMaterial {
            account,
            decoy: WarpDecoy::parse_chain("<b 0xc7000000010100>")
                .map(|parts| WarpDecoy::from_parts(parts, 4, 40, 70))
                .expect("chain"),
            endpoint: endpoint.to_owned(),
        })
    }

    /// A plain `wireguard://` link: the importer leaves the Cloudflare identity empty and pins one
    /// port (`neko-import/src/protocols/uri.rs`). This is the shape that must keep the generic
    /// liveness question.
    fn plain_wg(ports: Vec<u16>) -> WarpSecrets {
        let WarpSecrets::WireGuard(mut material) = wg(ports, "162.159.195.6") else {
            unreachable!("the helper builds a WireGuard profile")
        };
        material.account.device_id.clear();
        material.account.access_token = SecretString::new("");
        WarpSecrets::WireGuard(material)
    }

    /// The engine is derived from the transport and the two are never out of step — which is what
    /// makes "a profile whose engine cannot speak its transport" unrepresentable rather than a
    /// connect-time failure.
    #[test]
    fn the_engine_follows_the_transport_and_not_the_other_way_round() {
        let masque = WarpSecrets::Masque(masque_account());
        assert_eq!(masque.tunnel(), WarpTunnelKind::Masque);
        assert_eq!(
            masque.engine(),
            SidecarEngineKind::Xray,
            "a MASQUE node is an Xray outbound since ADR-0203"
        );

        let wireguard = wg(vec![2408], "162.159.195.1");
        assert_eq!(wireguard.tunnel(), WarpTunnelKind::WireGuard);
        assert_eq!(wireguard.engine(), SidecarEngineKind::Xray);
        assert!(wireguard.wireguard().is_some());
        assert!(
            masque.wireguard().is_none(),
            "the wrong half is not reachable"
        );
    }

    /// A plain `WireGuard` link has no `warp=on` to return. Its one pinned port is what selects the
    /// generic liveness question; a WARP profile keeps the Cloudflare one.
    ///
    /// The account identity is a **separate** question (`ADR-0224`): a registered device pinned to
    /// one endpoint keeps the generic liveness probe — port 854 measured `warp=off` — but is still
    /// observed for its colo.
    #[test]
    fn a_pinned_plain_wireguard_profile_does_not_require_a_warp_trace() {
        assert!(
            !plain_wg(vec![908]).requires_warp_probe(),
            "a plain wireguard:// link keeps the generic question"
        );
        assert!(
            plain_wg(Vec::new()).requires_warp_probe(),
            "an imported .conf sweeps the pool, which is the WARP question"
        );
        assert!(
            !wg(vec![854], "188.114.97.196").requires_warp_probe(),
            "a one-port registration keeps the generic liveness question: port 854 measured warp=off"
        );
        assert!(wg(Vec::new(), "162.159.195.6").requires_warp_probe());
        assert!(wg(vec![2408, 500, 1701, 4500], "162.159.195.6").requires_warp_probe());
        assert!(WarpSecrets::Masque(masque_account()).requires_warp_probe());
    }

    /// The colo observation is about the account, not the liveness question: a one-port registration
    /// is still a Cloudflare device, while a plain link and an imported `.conf` without an identity
    /// are not. The imported `.conf` is already covered by `requires_warp_probe`, so `observe_colo`
    /// is the union of the two.
    #[test]
    fn a_one_port_registration_is_still_observed_for_its_colo() {
        assert!(wg(vec![854], "188.114.97.196").is_warp_registration());
        assert!(wg(Vec::new(), "162.159.195.6").is_warp_registration());
        assert!(WarpSecrets::Masque(masque_account()).is_warp_registration());
        assert!(
            !plain_wg(vec![908]).is_warp_registration(),
            "the importer leaves the Cloudflare identity empty"
        );
        assert!(!plain_wg(Vec::new()).is_warp_registration());
    }

    /// A MASQUE attempt's label is the variant id, unchanged — so a `warp_state.last_ok_variant`
    /// written by the previous implementation keeps meaning what it meant.
    #[test]
    fn a_masque_attempt_is_labelled_with_the_variant_it_always_was() {
        let account = MasqueAccount {
            private_key: SecretString::new("key"),
            access_token: SecretString::new("token"),
            endpoint_v4: "162.159.192.1".to_owned(),
            endpoint_h2_v4: "162.159.198.2".to_owned(),
            ipv4: "172.16.0.2".to_owned(),
            ..masque_account()
        };
        let attempts =
            attempts_for(&WarpSecrets::Masque(account), None, None).expect("two transports");
        let labels: Vec<String> = attempts.iter().map(WarpAttempt::label).collect();
        assert_eq!(labels, vec!["h3", "h2"]);
        assert!(
            attempts
                .iter()
                .all(|a| a.engine() == SidecarEngineKind::Xray),
            "both transports are rendered by Xray since ADR-0203"
        );
        assert!(attempts.iter().all(|a| a.endpoint_text().is_none()));
    }

    /// Chain mode's hop is TCP, so the QUIC attempt cannot cross it. The rule is asserted here
    /// because the start loop's failure would otherwise be a silent `h3` timeout that reads like a
    /// dead endpoint (`ADR-0203` §5).
    #[test]
    fn a_hop_removes_the_quic_attempt_and_nothing_else() {
        let hop = ChainHop {
            port: 20_417,
            password: neko_domain::SecretString::new("session-secret"),
            epoch: 1,
        };
        let attempts = attempts_for(&WarpSecrets::Masque(masque_account()), None, None)
            .expect("two transports");
        let labels: Vec<String> = without_quic_over_hop(attempts.clone(), Some(&hop))
            .iter()
            .map(WarpAttempt::label)
            .collect();
        assert_eq!(labels, vec!["h2"], "QUIC cannot ride a TCP hop");
        assert_eq!(
            without_quic_over_hop(attempts, None).len(),
            2,
            "without a hop the table is untouched"
        );
    }

    /// The own address is tried **once**, on the port the measurements favour, and the rest of the
    /// table is pool draws — the shape `ADR-0108` fixes.
    ///
    /// The old rule was one attempt per registered port on that one address, which is fifty attempts
    /// for the account that advertised the whole pool. What is asserted here is the count and the
    /// first entry; the pool draws are random by design, so what can be asserted about them is that
    /// they are *distinct* (an attempt spent re-trying a known-bad address is an attempt wasted) and
    /// that they are not the own address.
    #[test]
    fn a_wireguard_profile_tries_its_own_address_once_and_then_the_pool() {
        let attempts =
            attempts_for(&wg(vec![2408, 500], "162.159.195.1"), None, None).expect("a table");
        assert_eq!(attempts.len(), MAX_ATTEMPTS, "the sweep is bounded");
        assert_eq!(
            attempts[0].label(),
            "wg:162.159.195.1:2408",
            "the profile's own address leads, on the port every working measurement used"
        );
        assert_eq!(
            attempts[0].endpoint_text().as_deref(),
            Some("162.159.195.1:2408")
        );
        assert!(
            attempts
                .iter()
                .all(|a| a.engine() == SidecarEngineKind::Xray)
        );

        let mut seen: Vec<String> = attempts.iter().map(WarpAttempt::label).collect();
        let drawn = seen.len();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), drawn, "no attempt is made twice: {seen:?}");
        assert!(
            attempts[1..]
                .iter()
                .all(|a| a.endpoint_text().as_deref() != Some("162.159.195.1:2408")),
            "the pool half does not repeat the own address"
        );
    }

    /// Fifty registered ports no longer produce fifty attempts, and that is the defect this rule
    /// removes: `UP_BUDGET` is five probes wide, so the extra forty-five were never reachable — they
    /// were spent, not used (`ADR-0108`, measurements M2/M3).
    #[test]
    fn a_fifty_port_registration_does_not_produce_a_fifty_attempt_sweep() {
        let many: Vec<u16> = (0..50).map(|index| 1000 + index).collect();
        let attempts = attempts_for(&wg(many, "8.6.112.0"), None, None).expect("a table");
        assert_eq!(attempts.len(), MAX_ATTEMPTS);
        assert_eq!(
            attempts[0].label(),
            "wg:8.6.112.0:1000",
            "a registration that does not advertise 2408 falls back to its own first port"
        );
    }

    /// A profile that came from a `.conf` carries no port list, so the registration's own list
    /// decides which port the own address is tried on — and the table is still bounded, because an
    /// empty list must not mean "no attempts".
    #[test]
    fn a_profile_without_ports_uses_the_registrations_own_list_for_the_first_attempt() {
        let attempts =
            attempts_for(&wg(Vec::new(), "162.159.192.6"), None, None).expect("defaults");
        assert_eq!(attempts.len(), MAX_ATTEMPTS);
        assert_eq!(attempts[0].label(), "wg:162.159.192.6:2408");
        assert!(REGISTERED_ENDPOINT_PORTS.contains(&2408));
    }

    /// A plain `wireguard://` link names one endpoint. That is not a WARP registration, so the
    /// sidecar must not append Cloudflare pool draws after it.
    #[test]
    fn one_explicit_port_pins_the_wireguard_table() {
        let attempts = attempts_for(&wg(vec![908], "162.159.195.6"), None, None).expect("a table");
        assert_eq!(attempts.len(), 1);
        assert_eq!(attempts[0].label(), "wg:162.159.195.6:908");
    }

    /// The preference still leads — that is what `warp_state`'s two columns are for, and it is the
    /// mechanism by which a working endpoint is tried first next time. What it no longer does is
    /// reorder a long table, because there is no long table any more.
    ///
    /// The pool half is random, so the assertions are about **position**, not about the whole vector:
    /// the preferred label is first, the last-known-good is second, and a preference this build
    /// cannot produce changes nothing.
    #[test]
    fn the_preferred_and_last_ok_endpoints_come_first() {
        let secrets = wg(vec![2408, 500, 1701, 4500], "162.159.195.1");
        let labels = |preferred: Option<&str>, last_ok: Option<&str>| -> Vec<String> {
            attempts_for(&secrets, preferred, last_ok)
                .expect("attempts")
                .iter()
                .map(WarpAttempt::label)
                .collect()
        };
        let with_both = labels(Some("wg:162.159.195.1:1701"), Some("wg:162.159.195.1:4500"));
        assert_eq!(
            with_both[0], "wg:162.159.195.1:1701",
            "the preference leads"
        );
        assert_eq!(with_both[1], "wg:162.159.195.1:4500", "then the last good");
        assert_eq!(with_both.len(), MAX_ATTEMPTS);

        let untouched = labels(None, None);
        assert_eq!(
            untouched[0], "wg:162.159.195.1:2408",
            "with nothing remembered the own address leads on the measured port"
        );
        assert_eq!(
            labels(Some("wg:elsewhere:1"), None)[0],
            untouched[0],
            "a preference this build cannot produce is ignored, not fatal"
        );
    }

    /// `promote_remembered` on its own, because it is the half of the memory mechanism that a
    /// reorder-only rule would silently lose once the table became random draws (`ADR-0108`).
    ///
    /// The four cases are the four shapes a `warp_state` column can have: a `WireGuard` endpoint that
    /// is not in the table (inserted, and the table stays bounded), one that is already in it (a
    /// no-op — no duplicate attempt), a MASQUE variant id (ignored), and a WireGuard-shaped label
    /// whose address is a name (ignored, for the reason `attempts_for` refuses a name).
    #[test]
    fn a_remembered_endpoint_is_added_and_the_table_stays_bounded() {
        let base = |labels: &[&str]| -> Vec<WarpAttempt> {
            labels
                .iter()
                .map(|label| {
                    let rest = label.strip_prefix("wg:").expect("a wg label");
                    let (address, port) = rest.rsplit_once(':').expect("addr:port");
                    WarpAttempt::Endpoint {
                        address: address.to_owned(),
                        port: port.parse().expect("a port"),
                    }
                })
                .collect()
        };

        let mut attempts = base(&[
            "wg:162.159.195.1:2408",
            "wg:8.34.146.1:2408",
            "wg:8.47.69.1:2408",
            "wg:188.114.98.1:2408",
        ]);
        assert!(promote_remembered(&mut attempts, "wg:162.159.192.6:4500"));
        assert_eq!(
            attempts.len(),
            MAX_ATTEMPTS,
            "remembering does not widen it"
        );
        assert_eq!(attempts[0].label(), "wg:162.159.192.6:4500");
        assert_eq!(
            attempts[MAX_ATTEMPTS - 1].label(),
            "wg:8.47.69.1:2408",
            "the last pool draw made room"
        );

        let mut attempts = base(&["wg:162.159.195.1:2408"]);
        assert!(!promote_remembered(&mut attempts, "wg:162.159.195.1:2408"));
        assert_eq!(attempts.len(), 1, "already there, so nothing was added");

        let mut attempts = base(&["wg:162.159.195.1:2408"]);
        assert!(
            !promote_remembered(&mut attempts, "h3"),
            "not a WireGuard endpoint"
        );
        assert!(
            !promote_remembered(&mut attempts, "wg:engage.cloudflareclient.com:2408"),
            "a name cannot be dialled, so it is not remembered"
        );
        assert!(!promote_remembered(
            &mut attempts,
            "wg:162.159.195.1:notaport"
        ));
        assert_eq!(attempts.len(), 1, "and none of the three changed the table");
    }

    /// The measured trap: a host name is refused by name, with the pool as the alternative, and the
    /// refusal happens before a process exists.
    #[test]
    fn a_host_name_endpoint_is_refused_rather_than_resolved() {
        let error = attempts_for(&wg(vec![2408], "engage.cloudflareclient.com"), None, None)
            .expect_err("a name is not an endpoint");
        assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
        let text = format!("{} {}", error.message, error.detail.unwrap_or_default());
        assert!(text.contains("address"), "{text}");
        assert!(text.contains("6 of 6"), "the measurement is cited: {text}");
    }

    /// The description carries no secret, for either half.
    #[test]
    fn neither_half_of_the_materialisation_prints_a_secret() {
        let masque = WarpSecrets::Masque(MasqueAccount {
            private_key: SecretString::new("SECRET-KEY-MATERIAL"),
            access_token: SecretString::new("SECRET-TOKEN-MATERIAL"),
            ..masque_account()
        });
        let wireguard = wg(vec![2408], "162.159.195.1");
        for secrets in [&masque, &wireguard] {
            let debug = format!("{secrets:?}");
            let describe = secrets.describe();
            for text in [&debug, &describe] {
                assert!(!text.contains("SECRET"), "leaked: {text}");
                assert!(!text.contains("cHJpdmF0ZS"), "leaked the key: {text}");
            }
        }
        assert!(wireguard.describe().contains("162.159.195.1"));
        assert!(masque.describe().contains("device-1"));
    }

    /// A profile missing what a renderer needs says so before the sweep starts, so a refusal is not
    /// reported as four failed endpoints.
    #[test]
    fn a_profile_missing_its_key_is_unusable_before_anything_is_tried() {
        let broken = WarpSecrets::WireGuard(WireGuardMaterial {
            account: WgAccount {
                private_key: SecretString::new(""),
                ..wg_account()
            },
            decoy: WarpDecoy::none(),
            endpoint: "162.159.195.1".to_owned(),
        });
        assert!(!broken.is_usable());
        assert!(
            broken
                .unusable_because()
                .unwrap_or_default()
                .contains("private key")
        );
        assert!(wg(vec![2408], "162.159.195.1").is_usable());
    }

    /// The secrets round-trip through serde, which is what lets a profile survive a restart with its
    /// recipe intact — the 0-of-6 case if it did not.
    #[test]
    fn the_secrets_survive_a_round_trip_with_their_recipe() {
        for secrets in [
            wg(vec![2408, 500], "162.159.195.1"),
            WarpSecrets::Masque(MasqueAccount {
                private_key: SecretString::new("key"),
                ipv4: "172.16.0.2".to_owned(),
                ..masque_account()
            }),
        ] {
            let text = serde_json::to_string(&secrets).expect("serialise");
            let back: WarpSecrets = serde_json::from_str(&text).expect("deserialise");
            assert_eq!(back, secrets, "the wire form is the type");
        }
        // And the decoy half is really carried, not defaulted away by `#[serde(default)]`.
        let text = serde_json::to_string(&wg(vec![2408], "162.159.195.1")).expect("serialise");
        let back: WarpSecrets = serde_json::from_str(&text).expect("deserialise");
        let material = back.wireguard().expect("the wireguard half");
        assert_eq!(material.decoy.jc, 4);
        assert_eq!(material.decoy.chain.len(), 1);
        assert!(!material.decoy.is_effectively_empty());
    }

    /// The legacy profile's name is spelled once, in the domain, and the materialisation does not
    /// invent a second spelling for it.
    #[test]
    fn the_legacy_profile_name_has_one_spelling() {
        assert_eq!(WARP_LEGACY_PROFILE_NAME, "WARP (MASQUE)");
    }
}
