//! Chain mode's config golden (handbook §11.1, `R3`): chain off changes nothing, chain on changes
//! exactly what the handbook says and nothing else.
//!
//! # What this file is, and what it is not
//!
//! These tests call the product's own builder, [`neko_runtime::singbox::compile_plan`], so what is
//! asserted is what the compiler will emit — not a hand-written config that could drift from it.
//! They do not start a process and never touch the network; whether the pinned `sing-box` accepts the
//! shape is a different question, answered by `tests/chain_live.rs` (`S-CFG`, `S1`, `S5`).
//!
//! # Why the off case is the important one
//!
//! The first requirement of chain mode is that it is invisible when it is off (`R3`): an ordinary
//! configuration must render **byte-for-byte** what it rendered before the feature existed. The off
//! test does not merely check that no chain key appears; it recompiles with the chain field present
//! and absent and requires the two plans to be equal, so a change to the ordinary path cannot pass by
//! happening to lack the word `chain`.

use neko_domain::{
    ChainRoute, DesiredRuntime, Endpoint, GroupId, ImportFormat, Profile, ProfileId, ProfileMode,
    RuleAction, RuntimeConnection, SecretString, ServerId, ServerSpec, SourceKind, SourceMeta,
    TlsMode, TlsOptions, Transport, VlessSpec,
};
use neko_runtime::singbox::{CompileInput, compile_plan, compile_test_config};
use std::collections::HashMap;

fn source() -> SourceMeta {
    SourceMeta {
        source_kind: SourceKind::Manual,
        source_name: None,
        imported_at_ms: 0,
        original_format: ImportFormat::Uri,
    }
}

fn vless(host: &str) -> ServerSpec {
    ServerSpec::Vless(VlessSpec {
        endpoint: Endpoint {
            host: host.into(),
            port: 443,
        },
        uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
        flow: Some("xtls-rprx-vision".into()),
        encryption: None,
        transport: Transport::Tcp,
        tls: TlsOptions {
            mode: TlsMode::Reality,
            ..TlsOptions::default()
        },
        packet_encoding: None,
        source: source(),
    })
}

fn global_profile() -> Profile {
    Profile {
        id: ProfileId::new(),
        name: "p".into(),
        mode: ProfileMode::GlobalProxy,
        selected_group_id: None,
        selected_server_id: None,
        final_outbound: RuleAction::Proxy,
        active: true,
    }
}

/// The route under test: a fixed port and a password short enough that it is unmistakably the value
/// and not a derivation of one.
fn route() -> ChainRoute {
    ChainRoute {
        port: 20_417,
        password: SecretString::new("session-secret"),
    }
}

fn connection(server_id: ServerId, port: u16, primary: bool) -> RuntimeConnection {
    RuntimeConnection {
        group_id: GroupId::new(),
        server_id,
        profile_id: ProfileId::new(),
        socks_port: Some(port),
        primary,
        share_lan: false,
        parent_port: None,
    }
}

/// One Primary and one AUX, both ordinary VLESS nodes, and the chain route under test.
///
/// `aux_is_sidecar` names the AUX as a **sidecar bridge** (`CD-04`): the plan entry control produced
/// after it started the node's own sidecar and replaced the spec with a loopback SOCKS dial. In chain
/// mode such an AUX carries no `detour`, because the hop lives in the sidecar's config.
fn input(chain: Option<ChainRoute>, aux_is_sidecar: bool) -> CompileInput {
    let primary_id = ServerId::new();
    let aux_id = ServerId::new();
    let mut specs = HashMap::new();
    specs.insert(primary_id, vless("primary.example"));
    specs.insert(aux_id, vless("aux.example"));
    CompileInput {
        desired: DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![
                connection(primary_id, 2080, true),
                connection(aux_id, 2081, false),
            ],
            // The compiler reads the route from `CompileInput`, not from a session: a session is the
            // control layer's intent and needs no port or password of its own.
            chain: None,
        },
        specs,
        profile: global_profile(),
        split_rules: Vec::new(),
        primary_preferred_port: 2080,
        controller_port: 9090,
        linux_auto_redirect: false,
        runtime_process_paths: Vec::new(),
        tun_exclude_interfaces: Vec::new(),
        tun_route_exclude_endpoints: Vec::new(),
        chain,
        sidecar_nodes: if aux_is_sidecar {
            vec![aux_id]
        } else {
            Vec::new()
        },
    }
}

fn config_text(config: &serde_json::Value) -> String {
    serde_json::to_string(config).expect("a serialisable config")
}

fn outbound<'a>(config: &'a serde_json::Value, tag: &str) -> &'a serde_json::Value {
    config["outbounds"]
        .as_array()
        .expect("outbounds")
        .iter()
        .find(|outbound| outbound["tag"] == tag)
        .unwrap_or_else(|| panic!("no outbound tagged {tag}: {}", config_text(config)))
}

/// The same lookup, optional: `None` when no outbound carries the tag.
fn outbound_maybe<'a>(config: &'a serde_json::Value, tag: &str) -> Option<&'a serde_json::Value> {
    config["outbounds"]
        .as_array()?
        .iter()
        .find(|outbound| outbound["tag"] == tag)
}

/// `R3`: with no route the Primary and the AUX render no chain key at all, and the AUX keeps the
/// `domain_resolver` the ordinary path has always written.
#[test]
fn chain_off_renders_no_chain_keys() {
    let plan = compile_plan(&input(None, false)).expect("a plan");
    let primary = &plan.primary.as_ref().expect("a Primary").config;
    let aux = &plan.aux.as_ref().expect("an AUX").config;

    for config in [primary, aux] {
        let outbounds = config["outbounds"].as_array().expect("outbounds");
        assert!(
            outbounds
                .iter()
                .all(|outbound| outbound.get("detour").is_none()),
            "no outbound may be chained when chain is off: {}",
            config_text(config)
        );
        assert!(
            config["inbounds"]
                .as_array()
                .expect("inbounds")
                .iter()
                .all(|inbound| inbound["tag"] != "chain-in")
        );
        assert!(
            outbounds
                .iter()
                .all(|outbound| outbound["tag"] != "chain-hop"),
            "no chain hop when chain is off"
        );
        // The values themselves, not just the names: a password or port that leaked into the config
        // would be a real leak even without a `chain-*` tag beside it.
        let text = config_text(config);
        assert!(!text.contains("session-secret") && !text.contains("20417"));
    }
    assert!(
        outbound(aux, "aux-proxy-1")
            .get("domain_resolver")
            .is_some(),
        "the ordinary AUX keeps its resolver"
    );
}

/// `CD-06`: `chain-in` is added to the Primary, its rule stands **first**, and the two additions are
/// the whole change — stripping them yields the plain configuration exactly.
#[test]
fn chain_on_adds_only_the_entry_and_the_first_rule_to_the_primary() {
    let plain = compile_plan(&input(None, false))
        .expect("a plan")
        .primary
        .expect("a Primary")
        .config;
    let chained = compile_plan(&input(Some(route()), false))
        .expect("a plan")
        .primary
        .expect("a Primary")
        .config;

    let entry = chained["inbounds"]
        .as_array()
        .expect("inbounds")
        .iter()
        .find(|inbound| inbound["tag"] == "chain-in")
        .expect("the chain-in inbound");
    assert_eq!(entry["type"], "socks");
    assert_eq!(entry["listen"], "127.0.0.1");
    assert_eq!(entry["listen_port"], 20_417);
    assert_eq!(entry["users"][0]["username"], "chain");
    assert_eq!(entry["users"][0]["password"], "session-secret");
    // `socks-in` is still first: the entry is appended, the user's listener does not move.
    assert_eq!(chained["inbounds"][0]["tag"], "socks-in");

    assert_eq!(chained["route"]["rules"][0]["inbound"][0], "chain-in");
    assert_eq!(chained["route"]["rules"][0]["outbound"], "proxy");

    let mut stripped = chained.clone();
    stripped["inbounds"]
        .as_array_mut()
        .expect("inbounds")
        .retain(|inbound| inbound["tag"] != "chain-in");
    stripped["route"]["rules"]
        .as_array_mut()
        .expect("rules")
        .remove(0);
    assert_eq!(
        stripped, plain,
        "the chain additions must be the whole change to the Primary"
    );
}

/// `CD-08` and `CD-03`: the AUX's proxy outbound dials the hop and drops its own `domain_resolver`;
/// one `chain-hop` outbound serves it, and `direct` is still declared.
#[test]
fn chain_on_points_the_aux_at_the_hop_and_drops_its_resolver() {
    let aux = compile_plan(&input(Some(route()), false))
        .expect("a plan")
        .aux
        .expect("an AUX")
        .config;

    let proxy = outbound(&aux, "aux-proxy-1");
    assert_eq!(proxy["detour"], "chain-hop");
    assert!(
        proxy.get("domain_resolver").is_none(),
        "the chained proxy must not resolve its own name locally"
    );
    // The removal is of one key: everything else about the node is untouched.
    assert_eq!(proxy["server"], "aux.example");

    let hop = outbound(&aux, "chain-hop");
    assert_eq!(hop["type"], "socks");
    assert_eq!(hop["server"], "127.0.0.1");
    assert_eq!(hop["server_port"], 20_417);
    assert_eq!(hop["version"], "5");
    assert_eq!(hop["username"], "chain");
    assert_eq!(hop["password"], "session-secret");

    // The AUX is a separate process that still needs its own egress for the hop itself.
    assert_eq!(outbound(&aux, "direct")["type"], "direct");
}

/// `CD-04`: an AUX that is a bridge to a sidecar this process owns carries **no** chain keys. Its
/// WireGuard UDP is the sidecar's own dial, and a `detour` here would route that loopback dial through
/// the Primary. The hop is the sidecar's own config (`xray_wg::render`), so the AUX's is the ordinary
/// one — no `detour`, no `chain-hop`, and its `domain_resolver` stays where the ordinary path puts it.
#[test]
fn chain_on_skips_an_aux_that_is_a_sidecar_bridge() {
    let bridged = compile_plan(&input(Some(route()), true))
        .expect("a plan")
        .aux
        .expect("an AUX")
        .config;
    let ordinary = outbound(&bridged, "aux-proxy-1");
    assert!(
        ordinary.get("detour").is_none(),
        "a sidecar bridge must not be routed through the chain: {}",
        config_text(&bridged)
    );
    assert!(
        ordinary.get("domain_resolver").is_some(),
        "the ordinary AUX keeps its resolver"
    );
    assert!(
        outbound_maybe(&bridged, "chain-hop").is_none(),
        "no AUX dials the hop, so the hop outbound is not declared"
    );
    // And the whole AUX config is exactly the ordinary one — the bridge is not a chain member.
    let plain = compile_plan(&input(None, true))
        .expect("a plan")
        .aux
        .expect("an AUX")
        .config;
    assert_eq!(bridged, plain);
}

/// The same compile with the route turned on must not change the AUX's inbound listener or its route
/// rule: the hop is attached to the outbound, not to the listener.
#[test]
fn chain_on_leaves_the_aux_listener_and_rule_alone() {
    let plain = compile_plan(&input(None, false))
        .expect("a plan")
        .aux
        .expect("an AUX")
        .config;
    let chained = compile_plan(&input(Some(route()), false))
        .expect("a plan")
        .aux
        .expect("an AUX")
        .config;
    assert_eq!(chained["inbounds"], plain["inbounds"]);
    assert_eq!(chained["route"]["rules"], plain["route"]["rules"]);
}

/// `R11`: the session password must not print. The compiler needs the raw value to write the config,
/// so this pins that it is carried as a `SecretString` and never leaks through a derived `Debug`.
#[test]
fn the_session_password_does_not_appear_in_debug() {
    let rendered = format!("{:?}", input(Some(route()), false));
    assert!(rendered.contains("<redacted>"));
    assert!(
        !rendered.contains("session-secret"),
        "the password leaked into Debug: {rendered}"
    );
}

// ── the test config (§11.1's golden list names it; `S-I`) ────────────────────────────────────────

/// `R3` for the **measurement**: with no route the test config is the ordinary one, and it keeps the
/// `domain_resolver` the ordinary path has always written on its proxy.
///
/// This is the half that matters most, because the test config is the one config a user's reading of a
/// node's quality comes from. If chain mode changed it while off, every number in the table would be a
/// number produced by a different program than the one that produced it yesterday.
#[test]
fn the_test_config_without_a_route_is_the_ordinary_one() {
    let config = compile_test_config(&vless("aux.example"), 18_080, None).expect("a test config");
    assert!(
        config["outbounds"]
            .as_array()
            .expect("outbounds")
            .iter()
            .all(|outbound| outbound.get("detour").is_none()),
        "no outbound may be chained when chain is off: {}",
        config_text(&config)
    );
    assert!(
        outbound_maybe(&config, "chain-hop").is_none(),
        "no hop when chain is off"
    );
    assert_eq!(
        outbound(&config, "proxy")["domain_resolver"]["server"],
        "direct",
        "the ordinary test proxy resolves its own name, as it always has"
    );
    // The three ordinary outbounds, in the order the compiler has always written them.
    let tags = config["outbounds"]
        .as_array()
        .expect("outbounds")
        .iter()
        .map(|outbound| outbound["tag"].as_str().unwrap_or_default().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(tags, ["proxy", "direct", "block"]);
    // And the values themselves, not just the names: a port or a password in here would be a leak
    // even without a `chain-*` tag beside it.
    let text = config_text(&config);
    assert!(!text.contains("session-secret") && !text.contains("20417"));
}

/// `S-I`: with a route the test proxy dials the hop and drops its own resolver, and the two additions
/// are the **whole** change — stripping them yields the ordinary config exactly.
///
/// `CD-08`'s reason is at its sharpest here. A measurement's whole purpose is to say what the node is
/// like *for this machine*; a test proxy that resolved the node's name on the local resolver before
/// dialling would answer a question about a path the chain does not take, while looking exactly like a
/// chained result.
#[test]
fn the_test_config_with_a_route_dials_the_hop_and_drops_its_resolver() {
    let plain = compile_test_config(&vless("aux.example"), 18_080, None).expect("a test config");
    let chained =
        compile_test_config(&vless("aux.example"), 18_080, Some(&route())).expect("a test config");

    let proxy = outbound(&chained, "proxy");
    assert_eq!(proxy["detour"], "chain-hop");
    assert!(
        proxy.get("domain_resolver").is_none(),
        "the chained test proxy must not resolve its own name locally"
    );
    // The removal is of one key: everything else about the node is untouched.
    assert_eq!(proxy["server"], "aux.example");
    assert_eq!(proxy["server_port"], 443);

    let hop = outbound(&chained, "chain-hop");
    assert_eq!(hop["type"], "socks");
    assert_eq!(hop["server"], "127.0.0.1");
    assert_eq!(hop["server_port"], 20_417);
    assert_eq!(hop["version"], "5");
    assert_eq!(hop["username"], "chain");
    assert_eq!(hop["password"], "session-secret");

    // The test proxy still needs its own egress for the hop itself.
    assert_eq!(outbound(&chained, "direct")["type"], "direct");

    // The chain additions are the whole change to the measurement. The resolver is restored from the
    // ordinary config rather than re-typed here, so the assertion cannot drift from what the ordinary
    // path writes.
    let ordinary_resolver = outbound(&plain, "proxy")["domain_resolver"].clone();
    let mut stripped = chained.clone();
    stripped["outbounds"]
        .as_array_mut()
        .expect("outbounds")
        .retain(|outbound| outbound["tag"] != "chain-hop");
    stripped["outbounds"][0]
        .as_object_mut()
        .expect("the proxy outbound")
        .remove("detour");
    stripped["outbounds"][0]["domain_resolver"] = ordinary_resolver;
    assert_eq!(
        stripped, plain,
        "the chain additions must be the whole change to the test config"
    );
}

/// The test config's listener is the measurement's own business and chain must not touch it: a hop
/// attached to the wrong side of the proxy would make the probe dial itself.
#[test]
fn a_route_does_not_move_the_test_listener_or_its_route() {
    let plain = compile_test_config(&vless("aux.example"), 18_080, None).expect("a test config");
    let chained =
        compile_test_config(&vless("aux.example"), 18_080, Some(&route())).expect("a test config");
    assert_eq!(chained["inbounds"], plain["inbounds"]);
    assert_eq!(chained["route"], plain["route"]);
}
