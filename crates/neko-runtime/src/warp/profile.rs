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

    /// Whether these secrets are Cloudflare's WARP service, as opposed to an ordinary WireGuard
    /// server the user pointed at.
    ///
    /// This is the question the **wording** and the Cloudflare-only observations ask: a Proton or
    /// plain-server node is a `Wg` sidecar, but it is not a WARP node, and calling it one turned a
    /// dead peer into "the WARP node did not reach the tunnel". The peer key is the one fact that
    /// survives every import path: Cloudflare's registrations and WARP `.conf` exports carry
    /// `WARP_PEER_PUBLIC_KEY`, while a server profile carries its own.
    #[must_use]
    pub fn is_cloudflare(&self) -> bool {
        match self {
            Self::Masque(_) => true,
            Self::WireGuard(material) => {
                material.account.peer_public_key == super::wgconf::WARP_PEER_PUBLIC_KEY
                    || self.is_warp_registration()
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
mod tests;
