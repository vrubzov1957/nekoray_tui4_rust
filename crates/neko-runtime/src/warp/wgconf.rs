//! Reading a `wg-quick` / AmneziaWG `.conf` into this subsystem's vocabulary.
//!
//! # What a `.conf` is, and why it is not "a WireGuard config"
//!
//! The files this was built against (`tmp/warp_configs/*.conf`) are AmneziaWG: a `wg-quick` file
//! plus obfuscation parameters — `S1…S4` (header protection), `H1…H4` (header types), `Jc/Jmin/Jmax`
//! (junk) and `I1…I5` (the decoy chain). Six of the eight files in that corpus are WARP profiles;
//! the other two are the same shape with a different peer key.
//!
//! # The classification, and why it refuses rather than adapts
//!
//! Cloudflare's WARP peer is a **vanilla** WireGuard server: `S`/`H` must agree between the two
//! sides, so a profile with `S ≠ 0` or `H` off `1..4` cannot be a WARP profile — it is an
//! AmneziaWG *server* profile, which needs a different engine (supplement D3). Importing it and
//! "fixing" the parameters would produce a file that connects to nothing while looking correct, so
//! [`classify`] refuses it and names the field.
//!
//! The peer key test is the same idea: a `.conf` whose peer is not
//! [`WARP_PEER_PUBLIC_KEY`] is not a WARP profile, whatever else it looks like.

use neko_domain::{ErrorCode, PublicError, SecretString};
use serde::{Deserialize, Serialize};

use super::decoy::{DecoyPart, WarpDecoy};

/// Cloudflare's WARP peer public key.
///
/// Every WARP profile has it, and no non-WARP profile does. It is the one field that decides whether
/// an imported file is a WARP profile at all (supplement D3).
pub const WARP_PEER_PUBLIC_KEY: &str = "bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=";

/// The WireGuard endpoint host names that are **not** dialable and must be replaced by an address.
///
/// `engage.cloudflareclient.com` is the name Cloudflare's own client dials. Measured: on the network
/// this was built for it is blocked (an endpoint spelled with it answered 0 of 1, while the same
/// profile with the address form answered 6 of 6 — iteration 35, `warp-w0-findings.md` §12). It is
/// never used as an endpoint; it is recognised so the replacement can be *reported* rather than
/// happening silently.
pub const UNDIALLABLE_ENDPOINT_HOSTS: &[&str] = &[
    "engage.cloudflareclient.com",
    "engage.cloudflareclient.com.",
];

/// The WARP endpoint address prefixes the generator draws from (MIT,
/// `warp-config-generator-vercel/lib/endpoint-pool.ts`; attribution in `THIRD_PARTY_NOTICES`).
///
/// A `/24` prefix whose fourth octet is chosen at random, exactly as upstream does. The list is data
/// with a provenance, not a guess: every address this subsystem has been measured against came from
/// it, and the user does not edit it (supplement D6).
pub const ENDPOINT_PREFIXES: &[&str] = &[
    "162.159.192",
    "162.159.195",
    "8.6.112",
    "8.34.70",
    "8.34.146",
    "8.35.211",
    "8.39.125",
    "8.39.204",
    "8.39.214",
    "8.47.69",
    "188.114.96",
    "188.114.97",
    "188.114.98",
];

/// The ports the generator draws from, in its own order.
pub const ENDPOINT_PORTS: &[u16] = &[
    500, 854, 859, 864, 878, 880, 890, 891, 894, 903, 908, 928, 934, 939, 942, 943, 945, 946, 955,
    968, 987, 988, 1002, 1010, 1014, 1018, 1070, 1074, 1180, 1387, 1701, 1843, 2371, 2408, 2506,
    3138, 3476, 3581, 3854, 4177, 4198, 4233, 4500, 5279, 5956, 7103, 7152, 7156, 7281, 7559, 8742,
    8854, 8886,
];

/// A random address from the generator's pool: a prefix and a random fourth octet.
///
/// Used when an imported profile named an endpoint that is a host name rather than an address, and
/// for every pool draw in a `WireGuard` attempt table (`ADR-0108`). The fourth octet is randomised the
/// way the generator does it (its own pool has one address per prefix), and the first and last octets
/// are excluded because they are network and broadcast addresses.
#[must_use]
pub fn pool_endpoint() -> String {
    use rand::Rng as _;
    let mut rng = rand::rng();
    let prefix = ENDPOINT_PREFIXES[rng.random_range(0..ENDPOINT_PREFIXES.len())];
    let octet: u8 = rng.random_range(1..=254);
    format!("{prefix}.{octet}")
}

/// A random port from the generator's pool, the way the generator picks one.
///
/// The sibling of [`pool_endpoint`] and drawn from the same upstream list, because the reference
/// implementation randomises **both** halves of the endpoint and draws them independently
/// (`warp-config-generator-vercel/lib/endpoint-pool.ts`, `generateRandomWireGuardEndpoint`). Ours
/// followed it for the address only, which is why a sweep could end up with fifty attempts on one
/// address and one port (`ADR-0108`).
#[must_use]
pub fn pool_endpoint_port() -> u16 {
    use rand::Rng as _;
    ENDPOINT_PORTS[rand::rng().random_range(0..ENDPOINT_PORTS.len())]
}

/// The port a `WireGuard` sweep tries **first** on the profile's own address.
///
/// `2408` when the registration advertises it, and the registration's own first port otherwise. Not a
/// constant, and not the registration's first port either: the registration's ports have a per-device
/// provenance that [`ENDPOINT_PORTS`] does not, so discarding them for a fixed number would be the
/// same mistake in the other direction. What `2408` has is a *measurement* — every `WireGuard` attempt
/// that produced `warp=on` on this network used it, while the two other ports tried on a profile's own
/// address (`500`, `854`) produced 0 of 1 each (`ADR-0108`, measurement M2).
#[must_use]
pub fn own_endpoint_port(registered: &[u16]) -> u16 {
    if registered.contains(&OWN_ENDPOINT_PORT) {
        OWN_ENDPOINT_PORT
    } else {
        registered.first().copied().unwrap_or(OWN_ENDPOINT_PORT)
    }
}

/// The port [`own_endpoint_port`] prefers: the one the measurements came from.
pub const OWN_ENDPOINT_PORT: u16 = 2408;

/// The ports Cloudflare's registration advertises for a WireGuard device.
///
/// A subset of [`ENDPOINT_PORTS`] and *the* list to prefer for a generated profile: it is what the
/// API answered for this specific device, so it is the only port set with a per-device provenance.
pub const REGISTERED_ENDPOINT_PORTS: &[u16] = &[2408, 500, 1701, 4500];

/// A WireGuard account: everything the Xray renderer needs and nothing it does not.
///
/// Field names follow the *WireGuard* vocabulary rather than Xray's, because this type is written by
/// the parser and the registrar and only read by the renderer — one translation, in one place.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WgAccount {
    /// The device's private key, standard base64 of 32 raw bytes. A secret.
    pub private_key: SecretString,
    /// The IPv4 address assigned inside the tunnel, without a prefix length.
    #[serde(default)]
    pub address_v4: String,
    /// The IPv6 address inside the tunnel, without a prefix length. May be empty.
    #[serde(default)]
    pub address_v6: String,
    /// The peer's public key. Public by definition; equals [`WARP_PEER_PUBLIC_KEY`] for WARP.
    pub peer_public_key: String,
    /// The tunnel MTU. 1280 in every profile in the corpus.
    #[serde(default = "default_mtu")]
    pub mtu: u16,
    /// The WireGuard `client_id` — Xray's `reserved`. Three bytes when present.
    ///
    /// Present only on a profile this product registered (`config.client_id` in the API answer) or on
    /// one whose `.conf` carries a `Reserved` line. Its absence is ordinary, and Xray's own
    /// documentation says the field is needed for only some of Cloudflare's addresses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved: Option<Vec<u8>>,
    /// The Cloudflare device id. Empty for an imported profile — an import has no device here.
    #[serde(default)]
    pub device_id: String,
    /// The device token. A secret. Empty for an imported profile.
    #[serde(default = "empty_secret")]
    pub access_token: SecretString,
    /// The ports the registration advertised, in its order. Empty for an imported profile.
    #[serde(default)]
    pub endpoint_ports: Vec<u16>,
    /// When this product wrote the record, in Unix milliseconds.
    #[serde(default)]
    pub created_at_ms: i64,
}

/// The MTU every profile in the corpus uses; also Xray's own default for the WireGuard outbound.
fn default_mtu() -> u16 {
    1280
}

/// An absent secret, for a field an imported profile legitimately does not carry.
///
/// A named function rather than `SecretString::default()` because `SecretString` deliberately has no
/// `Default`: an empty secret should be written out where it is meant, not conjured by a derive that
/// somebody added to the type for an unrelated reason.
fn empty_secret() -> SecretString {
    SecretString::new("")
}

impl WgAccount {
    /// A redacted `Debug`: the private key and the token never print.
    ///
    /// Written by hand for the reason `ADR-0078` decision 5 gives for [`super::account::WarpAccount`]:
    /// a derived impl is safe until somebody adds a field to it.
    #[must_use]
    pub fn describe(&self) -> String {
        format!(
            "wireguard device {} ({}{})",
            if self.device_id.is_empty() {
                "imported"
            } else {
                &self.device_id
            },
            self.address_v4,
            if self.address_v6.is_empty() {
                String::new()
            } else {
                format!(", {}", self.address_v6)
            }
        )
    }

    /// Whether the renderer has what it needs: a key, a peer key, and at least one address family.
    ///
    /// The same shape as `WarpAccount::is_usable` and for the same reason — a half-written record
    /// must not become a started sidecar — but the fields are different, because a WireGuard profile
    /// has no endpoints in its file (the endpoint is chosen per attempt).
    #[must_use]
    pub fn is_usable(&self) -> bool {
        self.unusable_because().is_none()
    }

    /// Why this account cannot be launched, in a sentence, or `None`.
    #[must_use]
    pub fn unusable_because(&self) -> Option<&'static str> {
        if self.private_key.expose().is_empty() {
            return Some("the profile has no private key");
        }
        if self.peer_public_key.trim().is_empty() {
            return Some("the profile has no peer public key");
        }
        if self.address_v4.trim().is_empty() && self.address_v6.trim().is_empty() {
            return Some("the profile has no tunnel address");
        }
        None
    }
}

impl std::fmt::Debug for WgAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WgAccount")
            .field("private_key", &"<redacted>")
            .field("address_v4", &self.address_v4)
            .field("address_v6", &self.address_v6)
            .field("peer_public_key", &self.peer_public_key)
            .field("mtu", &self.mtu)
            .field("reserved", &self.reserved.as_ref().map(Vec::len))
            .field("device_id", &self.device_id)
            .field("access_token", &"<redacted>")
            .field("endpoint_ports", &self.endpoint_ports)
            .field("created_at_ms", &self.created_at_ms)
            .finish()
    }
}

/// What a registration produced: the account, plus the endpoint address to dial (`ADR-0101`).
///
/// The address is beside the account rather than on it because it is not a fact the API stores: the
/// answer advertises an address and a port pool, and the *choice* of port (and the pinning of the
/// address into a profile) happens later. The address here is taken from the answer's `endpoint.v4`,
/// never from `endpoint.host` — the name Cloudflare's own client dials is the one measured blocked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgRegistration {
    pub account: WgAccount,
    /// The literal IPv4 address to dial, without a port. Never a host name.
    pub endpoint: String,
    /// Observations that are not failures. Empty for an answer that needed no comment.
    pub notes: Vec<String>,
}

/// What an imported `.conf` produced, plus what a human should be told about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgImport {
    pub account: WgAccount,
    pub decoy: WarpDecoy,
    /// The endpoint the file named, as written. `None` when the file named none.
    pub endpoint: Option<String>,
    /// Observations that are not failures: a replaced host name, a mask that could not be carried.
    /// Empty for a file that needed no comment.
    pub notes: Vec<String>,
}

/// Parse a `wg-quick`/AmneziaWG file.
///
/// # Errors
///
/// [`ErrorCode::ParseFailed`] when the file is not a `wg-quick` file at all (no `PrivateKey`, no
/// `[Peer]`), and [`ErrorCode::WarpProfileImportRejected`] when it *is* one but is not a WARP
/// profile — a different peer key, or obfuscation parameters only an AmneziaWG server would use.
/// The two are different answers to the user: "this is not a config file" and "this is a config for
/// something this product cannot run".
pub fn parse(text: &str) -> Result<WgImport, PublicError> {
    let fields = parse_fields(text);
    let private_key = fields.get("PrivateKey").cloned().unwrap_or_default();
    if private_key.trim().is_empty() {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "the file is not a WireGuard configuration",
        )
        .detail("no `PrivateKey` line; a wg-quick file starts with an [Interface] section"));
    }
    let peer_public_key = fields.get("PublicKey").cloned().unwrap_or_default();
    if peer_public_key.trim().is_empty() {
        return Err(PublicError::new(
            ErrorCode::ParseFailed,
            "the file has no `[Peer]` public key",
        )
        .detail("a wg-quick file needs a [Peer] section with a PublicKey"));
    }
    classify(&fields, &peer_public_key)?;

    let mut notes = Vec::new();
    let (address_v4, address_v6) = split_addresses(fields.get("Address").map(String::as_str));
    if address_v4.is_empty() && address_v6.is_empty() {
        return Err(PublicError::new(
            ErrorCode::WarpProfileImportRejected,
            "the profile has no tunnel address",
        )
        .detail("the `Address` line carries neither an IPv4 nor an IPv6 address"));
    }

    let mtu = match fields.get("MTU") {
        Some(text) => text.trim().parse::<u16>().map_err(|_| {
            PublicError::new(
                ErrorCode::WarpProfileImportRejected,
                "the profile's `MTU` is not a number",
            )
            .detail(format!("MTU = {text}"))
        })?,
        None => default_mtu(),
    };

    let mut chain: Vec<DecoyPart> = Vec::new();
    for index in 1..=5u8 {
        let key = format!("I{index}");
        let Some(line) = fields.get(&key) else {
            continue;
        };
        let parts = WarpDecoy::parse_chain(line)?;
        chain.extend(parts);
    }
    let jc = parse_optional_u16(&fields, "Jc")?;
    let jmin = parse_optional_u16(&fields, "Jmin")?;
    let jmax = parse_optional_u16(&fields, "Jmax")?;
    let decoy = WarpDecoy::from_parts(chain, jc, jmin, jmax);

    // WireSock's masking (`Id`/`Ip`/`Ib`) is a third-party scheme with no equivalent here. Measured:
    // the two corpus files that carry it (and no `I` chain) render as "junk only", which is a decoy —
    // a weak one. Saying so is the honest half of "import succeeded".
    if fields.contains_key("Id") || fields.contains_key("Ip") || fields.contains_key("Ib") {
        notes.push(
            "WireSock-маскирование (Id/Ip/Ib) не перенесено: у этого движка нет его эквивалента"
                .to_owned(),
        );
    }

    let endpoint = fields.get("Endpoint").map(|value| value.trim().to_owned());
    let mut endpoint = endpoint.filter(|value| !value.is_empty());
    if let Some(named) = &endpoint
        && let Some(host) = named.rsplit_once(':').map(|(host, _)| host)
        && UNDIALLABLE_ENDPOINT_HOSTS
            .iter()
            .any(|bad| host.eq_ignore_ascii_case(bad))
    {
        notes.push(format!(
            "endpoint `{named}` назван именем, которое на этой сети не разрешается; \
             адрес будет выбран из пула WARP"
        ));
        endpoint = None;
    }
    if decoy.is_effectively_empty() {
        notes.push(
            "у профиля нет ни decoy-цепочки, ни junk-пакетов: туннель с таким профилем, скорее \
             всего, не поднимется"
                .to_owned(),
        );
    }

    Ok(WgImport {
        account: WgAccount {
            private_key: SecretString::new(private_key.trim()),
            address_v4,
            address_v6,
            peer_public_key: peer_public_key.trim().to_owned(),
            mtu,
            reserved: parse_reserved(&fields),
            device_id: String::new(),
            access_token: SecretString::new(""),
            endpoint_ports: Vec::new(),
            created_at_ms: now_ms(),
        },
        decoy,
        endpoint,
        notes,
    })
}

/// Refuse a file that is a WireGuard config but not a WARP profile (supplement D3).
fn classify(
    fields: &std::collections::BTreeMap<String, String>,
    peer_public_key: &str,
) -> Result<(), PublicError> {
    if peer_public_key.trim() != WARP_PEER_PUBLIC_KEY {
        return Err(PublicError::new(
            ErrorCode::WarpProfileImportRejected,
            "это не WARP-профиль: peer-ключ не совпадает с ключом Cloudflare WARP",
        )
        .detail(format!(
            "the file's [Peer] PublicKey is not the WARP peer key; it is a profile for a WireGuard \
             or AmneziaWG server, which this product does not run (peer key ends {:?})",
            peer_public_key
                .trim()
                .chars()
                .rev()
                .take(4)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        )));
    }
    for index in 1..=4u8 {
        let key = format!("S{index}");
        let value = parse_optional_u16(fields, &key)?;
        if value != 0 {
            return Err(PublicError::new(
                ErrorCode::WarpProfileImportRejected,
                format!("это профиль AWG-сервера: `{key} = {value}`"),
            )
            .detail(
                "Cloudflare's WARP peer is vanilla WireGuard, so header protection (S1…S4) must be \
                 zero; a profile that sets it can only talk to an AmneziaWG server, and running it \
                 here would produce a tunnel that never comes up",
            ));
        }
    }
    for (key, expected) in [("H1", 1u16), ("H2", 2), ("H3", 3), ("H4", 4)] {
        let value = match parse_optional_u16(fields, key)? {
            0 => expected,
            value => value,
        };
        if value != expected {
            return Err(PublicError::new(
                ErrorCode::WarpProfileImportRejected,
                format!("это профиль AWG-сервера: `{key} = {value}`, а WARP требует {expected}"),
            )
            .detail(
                "the header types must be Cloudflare's own (1, 2, 3, 4); a profile that changes \
                 them is an AmneziaWG server profile",
            ));
        }
    }
    Ok(())
}

/// Split a wg-quick `Address` line into its IPv4 and IPv6 halves, without prefix lengths.
///
/// A `wg-quick` `Address` may repeat, may carry `/32` and `/128`, and may hold either family or
/// both — in either order. The renderer wants bare addresses, because it writes the prefix itself.
fn split_addresses(text: Option<&str>) -> (String, String) {
    let mut v4 = String::new();
    let mut v6 = String::new();
    for item in text.unwrap_or_default().split(',') {
        let bare = item.trim().split('/').next().unwrap_or_default().trim();
        if bare.is_empty() {
            continue;
        }
        if bare.parse::<std::net::Ipv4Addr>().is_ok() && v4.is_empty() {
            v4 = bare.to_owned();
        } else if bare.parse::<std::net::Ipv6Addr>().is_ok() && v6.is_empty() {
            v6 = bare.to_owned();
        }
    }
    (v4, v6)
}

/// A `Reserved = a,b,c` line, if present.
fn parse_reserved(fields: &std::collections::BTreeMap<String, String>) -> Option<Vec<u8>> {
    let text = fields.get("Reserved")?;
    let bytes: Vec<u8> = text
        .split(',')
        .filter_map(|part| part.trim().parse::<u8>().ok())
        .collect();
    (!bytes.is_empty()).then_some(bytes)
}

/// Read a key that may be absent, defaulting to zero, and refuse a non-number.
fn parse_optional_u16(
    fields: &std::collections::BTreeMap<String, String>,
    key: &str,
) -> Result<u16, PublicError> {
    match fields.get(key) {
        None => Ok(0),
        Some(text) => text.trim().parse::<u16>().map_err(|_| {
            PublicError::new(
                ErrorCode::WarpProfileImportRejected,
                format!("`{key}` is not a number"),
            )
            .detail(format!("{key} = {text}"))
        }),
    }
}

/// `Key = value` lines, with `#` comments and blank lines dropped.
///
/// Repeated keys keep the **first** value, except `Address`, which accumulates — the only key
/// `wg-quick` itself treats as repeatable in the corpus.
fn parse_fields(text: &str) -> std::collections::BTreeMap<String, String> {
    let mut out: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim().to_owned(), value.trim().to_owned());
        if key == "Address"
            && let Some(existing) = out.get(&key)
        {
            out.insert(key, format!("{existing}, {value}"));
            continue;
        }
        out.entry(key).or_insert(value);
    }
    out
}

/// The current time in Unix milliseconds, or zero if the clock is before the epoch.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warp::decoy::NoiseEntry;

    /// The real `WARP4501618.conf`, with the private key replaced by a placeholder.
    ///
    /// The corpus carries live keys (`warp-w0-findings.md` §1.2), so no fixture in this repository
    /// may hold one — and the placeholder is deliberately *not* a valid key, so a test that started
    /// passing because it had become real would fail instead.
    const FIXTURE: &str = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 172.16.0.2, 2606:4700:110:8252:dc92:56eb:52c4:76fc
DNS = 1.1.1.1, 1.0.0.1
MTU = 1280
S1 = 0
S2 = 0
Jc = 4
Jmin = 40
Jmax = 70
H1 = 1
H2 = 2
H3 = 3
H4 = 4
I1 = <b 0xc10000000114367096>

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.195.1:500
";

    #[test]
    fn a_warp_conf_becomes_an_account_and_a_decoy() {
        let import = parse(FIXTURE).expect("a WARP profile");
        assert_eq!(import.account.address_v4, "172.16.0.2");
        assert_eq!(
            import.account.address_v6,
            "2606:4700:110:8252:dc92:56eb:52c4:76fc"
        );
        assert_eq!(import.account.mtu, 1280);
        assert_eq!(import.account.peer_public_key, WARP_PEER_PUBLIC_KEY);
        assert_eq!(import.endpoint.as_deref(), Some("162.159.195.1:500"));
        assert_eq!(import.decoy.jc, 4);
        assert_eq!(crate::warp::decoy::noise_entries(&import.decoy).len(), 5);
        assert!(matches!(
            crate::warp::decoy::noise_entries(&import.decoy)[0],
            NoiseEntry::Packet(_)
        ));
        assert!(
            import.notes.is_empty(),
            "nothing to report: {:?}",
            import.notes
        );
        assert!(import.account.is_usable());
    }

    /// The fixture's key is a placeholder, so the test that a real key is *not* required is
    /// deliberate: `is_usable` checks presence, and the engine is what rejects a malformed key.
    #[test]
    fn the_fixture_key_is_a_placeholder_and_not_a_real_key() {
        let import = parse(FIXTURE).expect("parse");
        assert!(
            import.account.private_key.expose().contains("placeholder"),
            "a fixture must not carry a live key"
        );
    }

    /// The classification is the gate supplement D3 asks for, and each refusal names its field.
    #[test]
    fn a_non_warp_profile_is_refused_by_name() {
        // A different peer key: a WireGuard server profile.
        let other_peer = FIXTURE.replace(
            WARP_PEER_PUBLIC_KEY,
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        let error = parse(&other_peer).expect_err("not a WARP peer");
        assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
        assert!(error.message.contains("peer"), "{}", error.message);

        // Header protection set: an AmneziaWG server profile.
        let awg = FIXTURE.replace("S1 = 0", "S1 = 32");
        let error = parse(&awg).expect_err("S1 is set");
        assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
        assert!(error.message.contains("S1 = 32"), "{}", error.message);

        // A non-default header type.
        let headers = FIXTURE.replace("H2 = 2", "H2 = 9");
        let error = parse(&headers).expect_err("H2 is off");
        assert!(error.message.contains("H2 = 9"), "{}", error.message);
    }

    /// The absence of `S`/`H` is Cloudflare's own default, not a missing value to complain about.
    #[test]
    fn absent_obfuscation_parameters_are_the_defaults() {
        let bare = "\
[Interface]
PrivateKey = <placeholder>
Address = 172.16.0.2/32, 2606:4700:110:1:2:3:4:5/128
MTU = 1280
Jc = 4
Jmin = 40
Jmax = 70
I1 = <b 0x00ff>

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.192.6:955
";
        let import = parse(bare).expect("defaults are fine");
        assert_eq!(
            import.account.address_v4, "172.16.0.2",
            "the /32 is dropped"
        );
        assert_eq!(import.account.address_v6, "2606:4700:110:1:2:3:4:5");
    }

    /// The measured trap: `engage.cloudflareclient.com` is not dialable, so it is dropped **and
    /// reported** — a silent substitution would hide the reason a profile suddenly uses another
    /// address.
    #[test]
    fn an_undiallable_endpoint_host_is_dropped_and_reported() {
        let named = FIXTURE.replace(
            "Endpoint = 162.159.195.1:500",
            "Endpoint = engage.cloudflareclient.com:8742",
        );
        let import = parse(&named).expect("parse");
        assert_eq!(import.endpoint, None, "the host name is not an endpoint");
        assert_eq!(
            import.notes.len(),
            1,
            "and the user is told: {:?}",
            import.notes
        );
        assert!(import.notes[0].contains("engage.cloudflareclient.com"));
    }

    /// WireSock's masking has no equivalent, and the import says so rather than pretending.
    #[test]
    fn wiresock_masking_is_reported_as_not_carried_over() {
        let wiresock = "\
[Interface]
PrivateKey = <placeholder>
Address = 172.16.0.2, 2606:4700:110:82ac:82d9:1343:5927:2b20
MTU = 1280
Jc = 4
Jmin = 40
Jmax = 70
Id = otr-online.ru
Ip = quic
Ib = curl

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.195.7:3581
";
        let import = parse(wiresock).expect("parse");
        assert!(
            import.notes.iter().any(|note| note.contains("WireSock")),
            "{:?}",
            import.notes
        );
        // This file still carries `Jc = 4`, so it *is* a decoy — a weak one. The missing-chain
        // warning is for a profile with neither half, and it is asserted separately below.
        assert_eq!(
            import.decoy.jc, 4,
            "the junk parameters survive an import that cannot carry the mask"
        );
        assert!(!import.decoy.is_effectively_empty());
        assert!(
            !import
                .notes
                .iter()
                .any(|note| note.contains("не поднимется")),
            "a junk-only decoy is weak, not absent: {:?}",
            import.notes
        );
    }

    /// A profile with neither an `I` chain nor junk gets the honest warning: this is the shape that
    /// measured 0 of 8.
    #[test]
    fn a_profile_with_no_decoy_at_all_is_reported_as_unlikely_to_connect() {
        let bare = "\
[Interface]
PrivateKey = <placeholder>
Address = 172.16.0.2
MTU = 1280

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.192.5:891
";
        let import = parse(bare).expect("parse");
        assert!(import.decoy.is_effectively_empty());
        assert!(
            import
                .notes
                .iter()
                .any(|note| note.contains("не поднимется")),
            "{:?}",
            import.notes
        );
    }

    /// A file that is not a WireGuard config at all is a different error from one that is a
    /// WireGuard config for the wrong server: the two have different next steps.
    #[test]
    fn a_non_config_file_is_a_parse_failure_and_not_an_import_rejection() {
        let error = parse("hello\nworld\n").expect_err("not a config");
        assert_eq!(error.code, ErrorCode::ParseFailed);
        assert!(
            error.message.contains("WireGuard"),
            "the message says what it expected: {}",
            error.message
        );

        let no_peer = "[Interface]\nPrivateKey = <placeholder>\nAddress = 172.16.0.2\n";
        assert_eq!(
            parse(no_peer).expect_err("no peer").code,
            ErrorCode::ParseFailed
        );
    }

    /// A profile with neither family is refused: there is nothing to carry traffic.
    #[test]
    fn a_profile_without_an_address_is_refused() {
        let no_address = FIXTURE.replace(
            "Address = 172.16.0.2, 2606:4700:110:8252:dc92:56eb:52c4:76fc",
            "Address = ",
        );
        let error = parse(&no_address).expect_err("no address");
        assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
        assert!(error.message.contains("address"), "{}", error.message);
    }

    /// Repeated `Address` lines accumulate, and a `#` comment is not a field.
    #[test]
    fn repeated_address_lines_accumulate_and_comments_are_dropped() {
        let text = FIXTURE
            .replace(
                "Address = 172.16.0.2, 2606:4700:110:8252:dc92:56eb:52c4:76fc",
                "Address = 172.16.0.2\n# Address = 2606:4700:110:8252:dc92:56eb:52c4:76fc\nAddress = 2606:4700:110:8252:dc92:56eb:52c4:76fc",
            );
        let import = parse(&text).expect("parse");
        assert_eq!(import.account.address_v4, "172.16.0.2");
        assert_eq!(
            import.account.address_v6,
            "2606:4700:110:8252:dc92:56eb:52c4:76fc"
        );
    }

    /// Two `I` lines become two chain packets (`WARPm3_49` is the corpus's example).
    #[test]
    fn two_i_lines_are_both_carried_into_the_decoy() {
        let two = FIXTURE.replace(
            "I1 = <b 0xc10000000114367096>",
            "I1 = <b 0x494e5649544520>\nI2 = <b 0x5349502f322e30>",
        );
        let import = parse(&two).expect("parse");
        assert_eq!(import.decoy.chain.len(), 2);
        assert_eq!(import.decoy.label(), "sip");
    }

    /// A `Reserved` line is carried into `reserved`, because it is the same field Xray reads.
    #[test]
    fn a_reserved_line_becomes_the_client_id() {
        let reserved = FIXTURE.replace("MTU = 1280", "MTU = 1280\nReserved = 1,2,3");
        let import = parse(&reserved).expect("parse");
        assert_eq!(import.account.reserved, Some(vec![1, 2, 3]));
    }

    /// The pool is data with a provenance: the prefixes are `/24`s and the ports are numbers, and the
    /// registration's own port list is a subset of the generator's.
    #[test]
    fn the_endpoint_pool_is_well_formed_and_the_registered_ports_are_a_subset() {
        for prefix in ENDPOINT_PREFIXES {
            assert_eq!(
                prefix.split('.').count(),
                3,
                "{prefix} is a /24 prefix, not an address"
            );
            assert!(
                format!("{prefix}.1").parse::<std::net::Ipv4Addr>().is_ok(),
                "{prefix} does not form an address"
            );
        }
        assert!(ENDPOINT_PORTS.windows(2).all(|pair| pair[0] < pair[1]));
        for port in REGISTERED_ENDPOINT_PORTS {
            assert!(
                ENDPOINT_PORTS.contains(port),
                "{port} is not in the generator's pool"
            );
        }
        assert!(UNDIALLABLE_ENDPOINT_HOSTS.contains(&"engage.cloudflareclient.com"));
    }

    /// The two redaction surfaces: `describe` and `Debug` must not print either secret.
    #[test]
    fn neither_debug_nor_describe_prints_a_secret() {
        let import = parse(FIXTURE).expect("parse");
        let debug = format!("{:?}", import.account);
        let describe = import.account.describe();
        for text in [&debug, &describe] {
            assert!(!text.contains("placeholder"), "leaked the key: {text}");
            assert!(text.contains("redacted") || !text.contains("private_key"));
        }
        assert!(describe.contains("172.16.0.2"));
    }
}
