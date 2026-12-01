// Tests extracted from `crates/neko-runtime/src/warp/profile.rs` (lines 539-980) without changes.
// `use super::...` in this file still names the same parent module as before.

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

/// Cloudflare is the **service** the profile talks to, not the transport it runs on. A Proton or
/// plain-server profile is an ordinary `Wg` sidecar with its own peer key and no identity, so it is
/// not asked for a colo, and its failures are not reported as a WARP failure.
#[test]
fn an_ordinary_wireguard_server_is_not_cloudflare() {
    let mut proton = plain_wg(vec![51820]);
    let WarpSecrets::WireGuard(material) = &mut proton else {
        unreachable!("the helper builds a WireGuard profile")
    };
    material.account.peer_public_key = "weCSxoXSpUf0pBwokYIRqxzHNc60zcEthqkNpuCCsWY=".to_owned();

    assert!(!proton.is_cloudflare());
    assert!(!proton.is_warp_registration());
    assert!(
        wg(vec![2408], "162.159.195.1").is_cloudflare(),
        "a registration is Cloudflare"
    );
    assert!(
        plain_wg(vec![51820]).is_cloudflare(),
        "an imported WARP .conf keeps Cloudflare's peer key even without a device id"
    );
    assert!(
        WarpSecrets::Masque(masque_account()).is_cloudflare(),
        "MASQUE is Cloudflare's own transport"
    );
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
    let attempts = attempts_for(&WarpSecrets::Masque(account), None, None).expect("two transports");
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
    let attempts =
        attempts_for(&WarpSecrets::Masque(masque_account()), None, None).expect("two transports");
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
    let attempts = attempts_for(&wg(Vec::new(), "162.159.192.6"), None, None).expect("defaults");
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
