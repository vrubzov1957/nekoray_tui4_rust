// Tests extracted from `crates/neko-runtime/src/chain.rs` (lines 338-628) without changes.
// `use super::...` in this file still names the same parent module as before.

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
    let session = create_chain_session(neko_domain::DEFAULT_BASE_PORT, &[], 1).expect("a session");
    let rendered = format!("{session:?}");
    assert!(rendered.contains("<redacted>"));
    assert!(!rendered.contains(session.password.expose()));
}

// ── the third level's internal entry (`ADR-0240`) ───────────────────────────────────────────

/// The parent's `mega-in` is the same shape as the Primary's `chain-in`: loopback only, and the
/// session credentials. A listener without the password would be an open proxy for any local
/// process, one level down.
#[test]
fn a_mega_in_inbound_is_a_loopback_listener_with_the_session_credentials() {
    let tag = mega_in_tag(3083);
    let inbound = mega_in_inbound(&tag, 20_017, "s3cret");
    assert_eq!(inbound["type"], "socks");
    assert_eq!(inbound["tag"], "mega-in-3083");
    assert_eq!(inbound["listen"], "127.0.0.1");
    assert_eq!(inbound["listen_port"], 20_017);
    assert_eq!(inbound["users"][0]["username"], CHAIN_USER);
    assert_eq!(inbound["users"][0]["password"], "s3cret");
}

/// The child's rule goes into the AUX's **own** outbound, not back into the hop: the child has
/// already entered this process, and the AUX proxy is the one that carries the hop.
#[test]
fn a_mega_in_rule_names_the_auxs_own_outbound() {
    let rule = mega_in_rule("mega-in-3083", "aux-proxy-2");
    assert_eq!(rule["inbound"][0], "mega-in-3083");
    assert_eq!(rule["outbound"], "aux-proxy-2");
}

/// Two children get two distinct ports inside the `chain-in` window, and a second call with the
/// first answer as its memory returns exactly the same ports — the property that keeps the AUX
/// from restarting on every apply.
#[test]
fn third_level_entry_ports_are_chosen_once_and_reused() {
    let base = neko_domain::DEFAULT_BASE_PORT;
    let wanted = [(2081, 3081), (2081, 3082)];
    // The block and the bridge are reserved, as the coordinator reserves them.
    let reserved = [
        2080,
        2081,
        3081,
        3082,
        neko_domain::tun_bridge_port(neko_domain::DEFAULT_BASE_PORT),
    ];
    let first =
        choose_mega_in_ports(base, &reserved, &wanted, &[], &[]).expect("the window has room");
    assert_eq!(first.len(), 2);
    assert_ne!(first[&(2081, 3081)], first[&(2081, 3082)]);
    for port in first.values() {
        assert!(is_chain_port(base, *port), "{port} is not a chain-in port");
        assert!(!reserved.contains(port), "{port} was reserved");
    }
    let remembered = first
        .iter()
        .map(|(key, port)| (*key, *port))
        .collect::<Vec<_>>();
    let again = choose_mega_in_ports(base, &reserved, &wanted, &remembered, &[])
        .expect("a remembered answer is reused");
    assert_eq!(again, first);
}

/// A port a live AUX already binds is valid to reuse but not to hand to a *new* child: the probe
/// would say "busy" and the port would be skipped. This is what makes the move of one child to a
/// new parent not collide with the listener the old config still holds.
#[test]
fn an_owned_port_is_reusable_but_a_reserved_one_is_not() {
    let base = neko_domain::DEFAULT_BASE_PORT;
    let wanted = [(2081, 3081)];
    let existing = [(wanted[0], 20_010)];
    let owned = [20_010];
    let chosen = choose_mega_in_ports(base, &[], &wanted, &existing, &owned)
        .expect("the remembered port is reused");
    assert_eq!(chosen[&wanted[0]], 20_010);

    // The same remembered port becomes unusable when the plan now claims it.
    let chosen = choose_mega_in_ports(base, &[20_010], &wanted, &existing, &owned)
        .expect("another port is chosen");
    assert_ne!(chosen[&wanted[0]], 20_010);
}

/// The whole window taken is a refusal that names the window, not a silent low port.
#[test]
fn a_full_window_refuses_the_third_level_entry() {
    let base = neko_domain::DEFAULT_BASE_PORT;
    let reserved = (CHAIN_PORT_FIRST..=CHAIN_PORT_LAST).collect::<Vec<_>>();
    let error = choose_mega_in_ports(base, &reserved, &[(2081, 3081)], &[], &[])
        .expect_err("no port is left");
    assert_eq!(error.code, ErrorCode::PortBusy);
    assert!(error.message.contains("mega-in"), "{}", error.message);
}
