// Tests extracted from `crates/neko-runtime/src/singbox/compiler.rs` (lines 1882-4059) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::{
    AnyTlsSpec, EchConfig, Endpoint, GroupId, HttpProxySpec, Hysteria2Spec, HysteriaSpec,
    ImportFormat, NaiveSpec, ProfileId, RealityOptions, RuleId, SecretString, ShadowsocksSpec,
    SourceKind, SourceMeta, TlsOptions, VlessSpec, XhttpMode,
};

/// No exclusions of either kind.
///
/// Named because it is the value most of these tests want and because it is the one that carries
/// a promise: it must render exactly what the configuration rendered before either argument
/// existed. A test that means "the ordinary case" should have to say so.
const NOTHING_EXCLUDED: TunExclusions<'static> = TunExclusions {
    interfaces: &[],
    endpoints: &[],
};

fn source() -> SourceMeta {
    SourceMeta {
        source_kind: SourceKind::Manual,
        source_name: None,
        imported_at_ms: 0,
        original_format: ImportFormat::Uri,
    }
}

fn routed_ports() -> Vec<u16> {
    (2080..=2087).chain(3081..=3084).collect()
}

fn global_profile() -> Profile {
    Profile {
        id: ProfileId::new(),
        name: "p".into(),
        selected_group_id: None,
        selected_server_id: None,
        ports: routed_ports(),
        active: true,
    }
}

/// The two shapes of a plan this iteration has to tell apart: a node sing-box dials itself, and a node
/// that is a **bridge to a sidecar this process owns** (`ADR-0117`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectionShape {
    OrdinaryPrimary,
    BridgePrimary,
    OrdinaryAux,
    BridgeAux,
}

fn vless_spec(host: &str) -> ServerSpec {
    ServerSpec::Vless(VlessSpec {
        endpoint: Endpoint {
            host: host.into(),
            port: 443,
        },
        uuid: SecretString::new("f23bb427c1f94373876c2f43e9f790f3"),
        flow: None,
        encryption: None,
        transport: Transport::Tcp,
        tls: TlsOptions {
            mode: TlsMode::Tls,
            server_name: Some(host.into()),
            ..TlsOptions::default()
        },
        packet_encoding: None,
        source: source(),
    })
}

/// What the control layer hands the compiler for a WARP node: a loopback SOCKS dial to its sidecar.
fn bridge_spec(port: u16) -> ServerSpec {
    ServerSpec::Socks(neko_domain::SocksSpec {
        endpoint: Endpoint {
            host: "127.0.0.1".into(),
            port,
        },
        version: neko_domain::SocksVersion::V5,
        username: None,
        password: None,
        source: source(),
    })
}

fn runtime_connection(
    server_id: ServerId,
    port: u16,
    primary: bool,
) -> neko_domain::RuntimeConnection {
    neko_domain::RuntimeConnection {
        group_id: GroupId::new(),
        server_id,
        profile_id: ProfileId::new(),
        socks_port: Some(port),
        primary,
        share_lan: false,
        parent_port: None,
    }
}

fn plan_with(shape: ConnectionShape) -> RuntimePlan {
    plan_with_tun(shape, None)
}

/// A plan whose TUN is on through `target`, or off when `target` is `None`… which is not the same
/// question as "a Primary TUN". The two are told apart by [`plan_with_primary_tun`].
///
/// `tun_aux_port` is set **after** `normalize` would drop a target with no member behind it, so
/// the harness only ever builds targets that exist — which is what the compiler is entitled to
/// assume (`DesiredRuntime::normalize`).
fn plan_with_tun(shape: ConnectionShape, target: Option<u16>) -> RuntimePlan {
    build(shape, target.is_some(), target)
}

/// The ordinary installation: TUN on, exiting through the Primary's bridge.
fn plan_with_primary_tun(shape: ConnectionShape) -> RuntimePlan {
    build(shape, true, None)
}

fn build(shape: ConnectionShape, tun_enabled: bool, target: Option<u16>) -> RuntimePlan {
    let primary_id = ServerId::new();
    let aux_id = ServerId::new();
    let mut specs = HashMap::new();
    let mut connections = Vec::new();
    let mut sidecar_nodes = Vec::new();
    match shape {
        ConnectionShape::OrdinaryPrimary => {
            specs.insert(primary_id, vless_spec("primary.example"));
            connections.push(runtime_connection(primary_id, 2080, true));
        }
        ConnectionShape::BridgePrimary => {
            specs.insert(primary_id, bridge_spec(40_101));
            connections.push(runtime_connection(primary_id, 2080, true));
            sidecar_nodes.push(primary_id);
        }
        ConnectionShape::OrdinaryAux => {
            specs.insert(aux_id, vless_spec("aux.example"));
            connections.push(runtime_connection(aux_id, 2081, false));
        }
        ConnectionShape::BridgeAux => {
            specs.insert(aux_id, bridge_spec(40_102));
            connections.push(runtime_connection(aux_id, 2081, false));
            sidecar_nodes.push(aux_id);
        }
    }
    compile_plan(&CompileInput {
        desired: DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled,
            tun_aux_port: target,
            connections,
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
        chain: None,
        sidecar_nodes,
        name_forwarding_sidecars: Vec::new(),
        mega_in_ports: HashMap::new(),
        shuffle_in_ports: HashMap::new(),
    })
    .expect("a plan")
}

#[test]
fn test_config_uses_explicit_modern_domain_resolvers() {
    let spec = ServerSpec::Vless(VlessSpec {
        endpoint: Endpoint {
            host: "proxy.example".into(),
            port: 443,
        },
        uuid: SecretString::new("f23bb427c1f94373876c2f43e9f790f3"),
        flow: None,
        encryption: None,
        transport: Transport::Tcp,
        tls: TlsOptions {
            mode: TlsMode::Tls,
            server_name: Some("edge.example:443".into()),
            ..TlsOptions::default()
        },
        packet_encoding: None,
        source: source(),
    });

    let config = compile_test_config(&spec, 18080, None).expect("compile test config");
    assert_eq!(
        config["route"]["default_domain_resolver"]["server"],
        "direct"
    );
    assert_eq!(
        config["outbounds"][0]["domain_resolver"]["server"],
        "direct"
    );
    assert_eq!(
        config["outbounds"][0]["uuid"],
        "f23bb427-c1f9-4373-876c-2f43e9f790f3"
    );
    assert_eq!(config["outbounds"][0]["tls"]["server_name"], "edge.example");

    let primary = single_config(
        &spec,
        "127.0.0.1:2080".parse().expect("primary listen"),
        9090,
        &[],
        None,
        &HashMap::new(),
        None,
        None,
        false,
        true,
    )
    .expect("compile primary config");
    assert_eq!(
        primary["route"]["default_domain_resolver"]["server"],
        "direct"
    );
    assert_eq!(
        primary["outbounds"][0]["domain_resolver"]["server"],
        "direct"
    );
    assert_eq!(primary["dns"]["servers"][2]["detour"], "proxy");
}

/// `ADR-0164`: a Primary that is a bridge to its own sidecar resolves the client's destination name
/// **through the tunnel** before the bridge is dialled.
///
/// Without this a SOCKS5 client hands Xray the name, Xray asks the local resolver before the packet
/// enters WireGuard, and a name the network poisons (`www.youtube.com` answered `NXDOMAIN` on the
/// maintainer's Windows network) fails as if the site did not exist — while the very same tunnel
/// reaches it by address. Measured on the live machine: address → 200, name → TLS failure.
#[test]
fn a_primary_that_is_a_sidecar_bridge_resolves_the_name_through_the_tunnel() {
    let plan = plan_with(ConnectionShape::BridgePrimary);
    let primary = plan.primary.expect("a Primary").config;
    let rules = primary["route"]["rules"].as_array().expect("route rules");
    assert_eq!(
        rules.first(),
        Some(&json!({
            "inbound":["socks-in"],
            "action":"resolve",
            "server":"remote",
            "strategy":"prefer_ipv4"
        })),
        "the bridge's name must be resolved before a user rule can end evaluation: {primary}"
    );
    // The resolver it names exists, and it rides the very outbound it is resolving for.
    let remote = primary["dns"]["servers"]
        .as_array()
        .expect("dns servers")
        .iter()
        .find(|server| server["tag"] == "remote")
        .expect("the remote resolver");
    assert_eq!(remote["detour"], "proxy");
    assert_eq!(remote["server"], "1.1.1.1");
}

/// The same bridge with the router **off** still names a resolver the `dns` block declares.
///
/// `ADR-0247` removes the router's rules from an unserved channel, but not `ADR-0164`'s
/// `resolve` action: a sidecar bridge cannot resolve a name itself, so the action stays. A
/// `dns` block that forgot the server its own rule names would be a config sing-box rejects at
/// load, which is exactly the class of failure this iteration must not add.
#[test]
fn an_unserved_sidecar_primary_keeps_the_resolver_its_resolve_rule_names() {
    let primary_id = ServerId::new();
    let mut specs = HashMap::new();
    specs.insert(primary_id, bridge_spec(40_101));
    let mut profile = global_profile();
    profile.ports.clear();
    let plan = compile_plan(&CompileInput {
        desired: DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![runtime_connection(primary_id, 2080, true)],
            chain: None,
        },
        specs,
        profile,
        split_rules: Vec::new(),
        primary_preferred_port: 2080,
        controller_port: 9090,
        linux_auto_redirect: false,
        runtime_process_paths: Vec::new(),
        tun_exclude_interfaces: Vec::new(),
        tun_route_exclude_endpoints: Vec::new(),
        chain: None,
        sidecar_nodes: vec![primary_id],
        name_forwarding_sidecars: Vec::new(),
        mega_in_ports: HashMap::new(),
        shuffle_in_ports: HashMap::new(),
    })
    .expect("a plan");
    let primary = plan.primary.expect("a Primary").config;
    let resolve = primary["route"]["rules"]
        .as_array()
        .expect("route rules")
        .iter()
        .find(|rule| rule["action"] == json!("resolve"))
        .expect("the sidecar's resolve action");
    let tag = resolve["server"].as_str().expect("a resolver tag");
    assert!(
        primary["dns"]["servers"]
            .as_array()
            .expect("dns servers")
            .iter()
            .any(|server| server["tag"] == json!(tag)),
        "the resolve rule names {tag:?}, which the dns block must declare: {primary}"
    );
    // Off means no router rule, not "a different tunnel".
    assert_eq!(primary["route"]["final"], "proxy");
    assert_eq!(
        primary["dns"]["final"], "remote",
        "hijacked and sidecar-resolved names still leave through the tunnel"
    );
}

/// No emitted resolver document may disable its cache, and every one states the capacity.
///
/// Iteration 63 was asked whether the `resolve` rule of `ADR-0164` had broken the resolver's
/// cache, because a cache-less `resolve` is one DoH round trip per destination name — and a panel
/// of `dns: lookup succeed` lines, which is what raised the question. It had not: `actionResolve`
/// passes `DisableCache: false`, and the client keeps a `freelru` of
/// `max(cache_capacity, 1024)`. This test is what keeps that true — the field is written so a
/// reader can see the cache exists, and `disable_cache` may never appear in a document this
/// compiler emits.
#[test]
fn no_emitted_resolver_document_disables_its_cache() {
    for shape in [
        ConnectionShape::OrdinaryPrimary,
        ConnectionShape::BridgePrimary,
        ConnectionShape::OrdinaryAux,
        ConnectionShape::BridgeAux,
    ] {
        let plan = plan_with(shape);
        let configs = plan
            .primary
            .map(|slot| slot.config)
            .into_iter()
            .chain(plan.aux.map(|slot| slot.config));
        for config in configs {
            let dns = &config["dns"];
            assert_eq!(
                dns["cache_capacity"], 4096,
                "the cache must be stated, not left to a default: {config}"
            );
            assert!(
                dns.get("disable_cache").is_none(),
                "a disabled cache is one round trip per name: {config}"
            );
        }
    }
}

/// The ordinary node is untouched: it must keep receiving the **name** so the far end resolves it.
///
/// Resolving it here would be the regression the chain contract already refuses (`CD-08`), and it
/// would send a DNS query out of the tunnel for a node that never needed one.
#[test]
fn an_ordinary_primary_emits_no_resolve_rule() {
    let plan = plan_with(ConnectionShape::OrdinaryPrimary);
    let primary = plan.primary.expect("a Primary").config;
    let rules = primary["route"]["rules"].as_array().expect("route rules");
    assert!(
        rules
            .iter()
            .all(|rule| rule.get("action") != Some(&json!("resolve"))),
        "an ordinary node resolves at the far end: {primary}"
    );
    assert_eq!(
        primary["outbounds"][0]["domain_resolver"]["server"],
        "direct"
    );
}

/// An AUX that is a bridge resolves through **its own** tunnel, with a resolver whose `detour` is
/// that AUX's outbound — and the ordinary AUX keeps the two-server, no-rule document it had.
#[test]
fn only_a_sidecar_aux_carries_its_own_tunneled_resolver() {
    let plan = plan_with(ConnectionShape::BridgeAux);
    let aux = plan.aux.expect("an AUX").config;
    let rules = aux["route"]["rules"].as_array().expect("route rules");
    assert_eq!(
        rules.first(),
        Some(&json!({
            "inbound":["aux-socks-in-1"],
            "action":"resolve",
            "server":"aux-remote-1",
            "strategy":"prefer_ipv4"
        })),
        "the AUX must resolve before its own route rule: {aux}"
    );
    assert_eq!(rules[1]["inbound"][0], "aux-socks-in-1");
    assert_eq!(rules[1]["outbound"], "aux-proxy-1");
    let resolver = aux["dns"]["servers"]
        .as_array()
        .expect("dns servers")
        .iter()
        .find(|server| server["tag"] == "aux-remote-1")
        .expect("the AUX's own resolver");
    assert_eq!(resolver["detour"], "aux-proxy-1");
    assert_eq!(
        aux["dns"]["final"], "local",
        "the ordinary resolver stays the default"
    );

    let ordinary = plan_with(ConnectionShape::OrdinaryAux)
        .aux
        .expect("an AUX")
        .config;
    let servers = ordinary["dns"]["servers"].as_array().expect("dns servers");
    assert_eq!(
        servers.len(),
        1,
        "an ordinary AUX declares only `local`: {ordinary}"
    );
    let rules = ordinary["route"]["rules"].as_array().expect("route rules");
    assert_eq!(rules.len(), 1, "an ordinary AUX has one rule: {ordinary}");
    assert_eq!(rules[0]["outbound"], "aux-proxy-1");
}

/// A sidecar whose engine **forwards the name** gets no `action:"resolve"` rule (`ADR-0251`).
///
/// `mieru` hands the destination to `mita`, which resolves it on the far side. Pre-resolving it
/// here would lose the remote resolver's geo/split-DNS and add a DoH round trip the protocol does
/// not need — the one place a `mieru` bridge differs from the WireGuard/MASQUE bridges
/// `ADR-0164` was written for. The contrast half proves the exemption is the list and not a
/// silently dead rule.
#[test]
fn a_name_forwarding_sidecar_has_no_resolve_rule() {
    let primary_id = ServerId::new();
    let aux_id = ServerId::new();
    let mut specs = HashMap::new();
    specs.insert(primary_id, bridge_spec(40_101));
    specs.insert(aux_id, bridge_spec(40_102));
    let compile = |forwarding: Vec<ServerId>| {
        compile_plan(&CompileInput {
            desired: DesiredRuntime {
                generation: 1,
                profile_id: ProfileId::new(),
                socks_enabled: true,
                tun_enabled: false,
                tun_aux_port: None,
                connections: vec![
                    runtime_connection(primary_id, 2080, true),
                    runtime_connection(aux_id, 2081, false),
                ],
                chain: None,
            },
            specs: specs.clone(),
            profile: global_profile(),
            split_rules: Vec::new(),
            primary_preferred_port: 2080,
            controller_port: 9090,
            linux_auto_redirect: false,
            runtime_process_paths: Vec::new(),
            tun_exclude_interfaces: Vec::new(),
            tun_route_exclude_endpoints: Vec::new(),
            chain: None,
            sidecar_nodes: vec![primary_id, aux_id],
            name_forwarding_sidecars: forwarding,
            mega_in_ports: HashMap::new(),
            shuffle_in_ports: HashMap::new(),
        })
        .expect("a plan")
    };
    let has_resolve = |config: &serde_json::Value| {
        config["route"]["rules"]
            .as_array()
            .expect("route rules")
            .iter()
            .any(|rule| rule["action"] == json!("resolve"))
    };

    let forwarding = compile(vec![primary_id, aux_id]);
    let primary = forwarding.primary.expect("a Primary").config;
    let aux = forwarding.aux.expect("an AUX").config;
    assert!(
        !has_resolve(&primary),
        "the Primary forwards the name to mita: {primary}"
    );
    assert!(
        !has_resolve(&aux),
        "the AUX forwards the name to mita: {aux}"
    );
    assert!(
        !aux["dns"]["servers"]
            .as_array()
            .expect("dns servers")
            .iter()
            .any(|server| server["tag"] == "aux-remote-1"),
        "no resolver is emitted for a lookup nothing performs: {aux}"
    );

    let local = compile(Vec::new());
    assert!(
        has_resolve(&local.primary.expect("a Primary").config),
        "a bridge that resolves locally still needs the rule (ADR-0164)"
    );
}

/// A sidecar bridge's private shuffle entry resolves the destination name too (`ADR-0164`).
///
/// The entry's only rule is the same bridge dial as the public listener. Without its own
/// `resolve` rule a shuffle hop would hand the sidecar an unresolved name, which the sidecar
/// resolves on the system resolver — the leak `ADR-0164` exists to prevent.
#[test]
fn a_sidecar_private_entry_resolves_its_destination_too() {
    let primary_id = ServerId::new();
    let aux_id = ServerId::new();
    let mut specs = HashMap::new();
    specs.insert(primary_id, vless_spec("primary.example"));
    specs.insert(aux_id, bridge_spec(40_102));
    let mut profile = global_profile();
    profile.ports = vec![2081];
    let plan = compile_plan(&CompileInput {
        desired: DesiredRuntime {
            generation: 1,
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![
                runtime_connection(primary_id, 2080, true),
                runtime_connection(aux_id, 2081, false),
            ],
            chain: None,
        },
        specs,
        profile,
        split_rules: vec![domain_rule("blocked.example", 2080)],
        primary_preferred_port: 2080,
        controller_port: 9090,
        linux_auto_redirect: false,
        runtime_process_paths: Vec::new(),
        tun_exclude_interfaces: Vec::new(),
        tun_route_exclude_endpoints: Vec::new(),
        chain: None,
        sidecar_nodes: vec![aux_id],
        name_forwarding_sidecars: Vec::new(),
        mega_in_ports: HashMap::new(),
        shuffle_in_ports: HashMap::from([(2080, 20_080), (2081, 20_081)]),
    })
    .expect("a plan");
    let aux = plan.aux.expect("an AUX").config;
    let resolve = aux["route"]["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .find(|rule| rule["action"] == "resolve")
        .expect("the AUX resolves its own names");
    assert_eq!(
        resolve["inbound"],
        json!(["aux-socks-in-1", "aux-shuffle-in-1"]),
        "both the public listener and the private entry need the resolve: {aux}"
    );
}

#[test]
fn primary_dns_routes_remote_queries_through_proxy() {
    let dns = plain_dns();
    let servers = dns["servers"].as_array().expect("dns servers");
    let remote = servers
        .iter()
        .find(|server| server["tag"] == "remote")
        .expect("remote resolver");
    assert_eq!(remote["type"], "https");
    assert_eq!(remote["detour"], "proxy");
    assert_eq!(remote["tls"]["server_name"], "cloudflare-dns.com");
    assert_eq!(dns["final"], "remote", "no lookup leaves the tunnel");
    assert!(
        dns.get("rules").is_none(),
        "the shuffle model needs no DNS-side rule"
    );
}

#[test]
fn shadowsocks_sip003_plugin_maps_to_sing_box_fields() {
    let spec = ServerSpec::Shadowsocks(ShadowsocksSpec {
        endpoint: Endpoint {
            host: "ss.example".into(),
            port: 8388,
        },
        method: "aes-128-gcm".into(),
        password: SecretString::new("secret"),
        plugin: Some("obfs-local".into()),
        plugin_opts: Some("obfs=http;obfs-host=cdn.example".into()),
        source: source(),
    });

    let mapped = outbound(&spec).expect("map supported SIP003 plugin");
    assert_eq!(mapped["plugin"], "obfs-local");
    assert_eq!(mapped["plugin_opts"], "obfs=http;obfs-host=cdn.example");
}

#[test]
fn shadowsocks_unknown_sip003_plugin_fails_closed() {
    let spec = ServerSpec::Shadowsocks(ShadowsocksSpec {
        endpoint: Endpoint {
            host: "ss.example".into(),
            port: 8388,
        },
        method: "aes-128-gcm".into(),
        password: SecretString::new("secret"),
        plugin: Some("mystery-plugin;mode=test".into()),
        plugin_opts: None,
        source: source(),
    });

    let error = outbound(&spec).expect_err("unknown SIP003 plugin must fail closed");
    assert!(error.contains("unsupported Shadowsocks SIP003 plugin"));
}

/// The compiler is reachable with a spec that never went through the importer — a stored row from
/// an older build, an edited server — so it canonicalizes the name itself rather than assuming the
/// normalizer ran. `simple-obfs` is the project name of the binary SIP003 calls `obfs-local`, and
/// sing-box accepts only the latter; emitting the alias would produce a config it refuses.
#[test]
fn shadowsocks_sip003_alias_is_canonicalized_before_it_reaches_sing_box() {
    let spec = ServerSpec::Shadowsocks(ShadowsocksSpec {
        endpoint: Endpoint {
            host: "ss.example".into(),
            port: 8388,
        },
        method: "aes-128-gcm".into(),
        password: SecretString::new("secret"),
        plugin: Some("Simple-Obfs".into()),
        plugin_opts: Some("obfs=http".into()),
        source: source(),
    });

    let mapped = outbound(&spec).expect("an alias is a name to translate, not a refusal");
    assert_eq!(mapped["plugin"], "obfs-local");
    assert_eq!(mapped["plugin_opts"], "obfs=http");
}

#[test]
fn hysteria_share_pin_is_not_reinterpreted_as_spki_pin() {
    let spec = ServerSpec::Hysteria2(Hysteria2Spec {
        endpoint: Endpoint {
            host: "hy.example".into(),
            port: 443,
        },
        password: SecretString::new("secret"),
        tls: TlsOptions {
            mode: TlsMode::Tls,
            server_name: Some("hy.example".into()),
            certificate_pin_sha256: Some("deadbeef".into()),
            ..TlsOptions::default()
        },
        obfs: None,
        obfs_password: None,
        up_mbps: None,
        down_mbps: None,
        server_ports: Vec::new(),
        hop_interval: None,
        source: source(),
    });

    let mapped = outbound(&spec).expect("map hysteria2 outbound");
    assert!(mapped["tls"].get("certificate_public_key_sha256").is_none());
    assert_eq!(mapped["domain_resolver"]["server"], "direct");
}

#[test]
fn vless_encryption_is_rendered_only_by_the_lx_builder() {
    let mut spec = vless_spec("enc.example");
    let ServerSpec::Vless(v) = &mut spec else {
        unreachable!()
    };
    v.encryption = Some("mlkem768x25519plus.random.0rtt.AAAA".into());

    let error = outbound(&spec).expect_err("stock sing-box rejects the field outright");
    assert!(error.contains("sing-box-lx"), "{error}");

    let mapped = outbound_with(&spec, true).expect("lx renders the security layer");
    assert_eq!(mapped["encryption"], "mlkem768x25519plus.random.0rtt.AAAA");
}

#[test]
fn ech_is_rendered_as_the_pem_block_sing_box_reads() {
    let mut spec = vless_spec("ech.example");
    {
        let ServerSpec::Vless(v) = &mut spec else {
            unreachable!()
        };
        v.tls.ech = Some(EchConfig {
            config_list: Some("AHn+DQB1AA==".into()),
        });
    }
    let mapped = outbound(&spec).expect("render ech");
    let config = mapped["tls"]["ech"]["config"]
        .as_array()
        .expect("a config list");
    assert_eq!(config.len(), 1);
    let pem = config[0].as_str().expect("a pem string");
    assert!(pem.starts_with("-----BEGIN ECH CONFIGS-----\n"), "{pem}");
    assert!(pem.contains("AHn+DQB1AA=="), "{pem}");
    assert!(pem.ends_with("-----END ECH CONFIGS-----\n"), "{pem}");

    // `ech=true` without a list enables ECH through DNS; it must not invent a config.
    let ServerSpec::Vless(v) = &mut spec else {
        unreachable!()
    };
    v.tls.ech = Some(EchConfig { config_list: None });
    let mapped = outbound(&spec).expect("render ech without a list");
    assert_eq!(mapped["tls"]["ech"], json!({"enabled": true}));
}

#[test]
fn hysteria_v1_renders_auth_obfs_and_port_hopping() {
    let spec = ServerSpec::Hysteria(HysteriaSpec {
        endpoint: Endpoint {
            host: "hy1.example".into(),
            port: 443,
        },
        auth: SecretString::new("auth"),
        tls: TlsOptions {
            mode: TlsMode::Tls,
            server_name: Some("hy1.example".into()),
            ..TlsOptions::default()
        },
        obfs: Some("xplus".into()),
        obfs_password: Some(SecretString::new("obfspass")),
        up_mbps: Some(50),
        down_mbps: Some(80),
        server_ports: vec!["6000:6100".into()],
        hop_interval: Some("30s".into()),
        source: source(),
    });
    let mapped = outbound(&spec).expect("stock sing-box builds hysteria v1");
    assert_eq!(mapped["type"], "hysteria");
    assert_eq!(mapped["auth_str"], "auth");
    assert_eq!(mapped["obfs"], "obfspass");
    assert_eq!(mapped["server_ports"], json!(["6000:6100"]));
    assert_eq!(mapped["hop_interval"], "30s");
    assert_eq!(mapped["tls"]["enabled"], true);
}

#[test]
fn an_http_proxy_renders_basic_credentials_and_tls() {
    for (mode, name) in [(TlsMode::Disabled, "plain"), (TlsMode::Tls, "tls")] {
        let spec = ServerSpec::Http(HttpProxySpec {
            endpoint: Endpoint {
                host: "proxy.example".into(),
                port: 8443,
            },
            username: Some(SecretString::new("alice")),
            password: Some(SecretString::new("s3cret")),
            tls: TlsOptions {
                mode,
                server_name: Some("proxy.example".into()),
                ..TlsOptions::default()
            },
            source: source(),
        });
        let mapped = outbound(&spec).expect("stock sing-box builds http");
        assert_eq!(mapped["type"], "http");
        assert_eq!(mapped["username"], "alice");
        assert_eq!(mapped["password"], "s3cret");
        if mode == TlsMode::Disabled {
            assert!(mapped.get("tls").is_none(), "{name}: {mapped}");
        } else {
            assert_eq!(mapped["tls"]["enabled"], true, "{name}");
            assert_eq!(mapped["tls"]["server_name"], "proxy.example", "{name}");
        }
    }
}

#[test]
fn xray_only_transports_fail_closed_in_every_sing_box_builder() {
    for transport in [
        Transport::TcpHttpHeader {
            path: Some("/x".into()),
            host: Some("cdn.example".into()),
        },
        Transport::Mkcp {
            header_type: Some("srtp".into()),
            seed: Some("seed".into()),
        },
    ] {
        let mut spec = vless_spec("t.example");
        let ServerSpec::Vless(v) = &mut spec else {
            unreachable!()
        };
        v.transport = transport;
        for allow_xhttp in [false, true] {
            let error = outbound_with(&spec, allow_xhttp)
                .expect_err("no pinned sing-box build speaks these transports");
            assert!(error.contains("Xray"), "{error}");
        }
    }
}

/// The corpus writes these options as JSON numbers, and some of them are floats. A string-typed
/// engine field decoded with `strconv.Atoi` refuses `"1000000.0"` at start; an integral number is
/// an integer string, and a fractional one keeps its decimals (it is a different wire shape, not
/// a formatting choice).
#[test]
fn an_integral_xhttp_option_is_rendered_without_a_decimal_point() {
    let mut spec = vless_spec("x.example");
    let ServerSpec::Vless(v) = &mut spec else {
        unreachable!()
    };
    v.transport = Transport::Xhttp {
        path: "/x".into(),
        host: None,
        mode: XhttpMode::Auto,
        extra: Some(
            r#"{"scMaxEachPostBytes":1000000.0,"scMinPostsIntervalMs":30.0,"xPaddingBytes":1.5}"#
                .into(),
        ),
    };
    let mapped = outbound_with(&spec, true).expect("lx renders xhttp");
    let transport = &mapped["transport"];
    assert_eq!(
        transport["sc_max_each_post_bytes"], "1000000",
        "an integral float is the integer the engine parses"
    );
    assert_eq!(transport["sc_min_posts_interval_ms"], "30");
    assert_eq!(
        transport["x_padding_bytes"], "1.5",
        "a fractional value is not invented into an integer"
    );
}

#[test]
fn xhttp_extra_is_flattened_onto_the_lx_transport() {
    let mut spec = vless_spec("x.example");
    let ServerSpec::Vless(v) = &mut spec else {
        unreachable!()
    };
    v.transport = Transport::Xhttp {
        path: "/x".into(),
        host: Some("cdn.example".into()),
        mode: XhttpMode::StreamUp,
        extra: Some(
            r#"{"xPaddingBytes":128,"scMaxEachPostBytes":1000000,"scMinPostsIntervalMs":30,"noGRPCHeader":true,"unrepresentable":true}"#
                .into(),
        ),
    };
    assert!(outbound(&spec).is_err(), "stock has no xhttp");

    let mapped = outbound_with(&spec, true).expect("lx renders xhttp");
    let transport = &mapped["transport"];
    assert_eq!(transport["type"], "xhttp");
    assert_eq!(transport["mode"], "stream-up");
    // lx decodes these into `string` fields, so a JSON number is coerced, not passed through.
    assert_eq!(transport["x_padding_bytes"], "128");
    assert_eq!(transport["sc_max_each_post_bytes"], "1000000");
    assert_eq!(transport["sc_min_posts_interval_ms"], "30");
    assert_eq!(transport["no_grpc_header"], true);
    assert!(
        transport.get("unrepresentable").is_none(),
        "an unknown key is dropped, not copied: {transport}"
    );
}

/// The live corpus's `xmux` block, in the spelling `sing-box-lx` decodes.
///
/// The regression: the renderer mapped Xray's `cMaxLifetimeMs` to a key lx does not have, and
/// `sing-box-lx check` refused the whole config with `unknown field "c_max_lifetime_ms"` — every
/// XHTTP row in the live catalogue exited before it could be measured. The same mapping also
/// coerced `"16-32"`-style ranges to integers, silently replacing a tuned pool with "unlimited".
#[test]
fn xhttp_xmux_is_rendered_in_the_spelling_lx_decodes() {
    let mut spec = vless_spec("x.example");
    let ServerSpec::Vless(v) = &mut spec else {
        unreachable!()
    };
    v.transport = Transport::Xhttp {
        path: "/".into(),
        host: Some("cdn.example".into()),
        mode: XhttpMode::Auto,
        extra: Some(
            r#"{"xmux":{"maxConcurrency":"16-32","maxConnections":0,"cMaxReuseTimes":"64-128","cMaxLifetimeMs":0,"hMaxRequestTimes":"800-900","hKeepAlivePeriod":0}}"#
                .into(),
        ),
    };
    let mapped = outbound_with(&spec, true).expect("lx renders xhttp");
    let xmux = &mapped["transport"]["xmux"];
    assert_eq!(xmux["max_concurrency"], "16-32");
    assert_eq!(xmux["max_connections"], 0);
    assert_eq!(xmux["c_max_reuse_times"], "64-128");
    assert_eq!(xmux["h_max_request_times"], "800-900");
    assert_eq!(xmux["h_keep_alive_period"], 0);
    assert!(
        xmux.get("c_max_lifetime_ms").is_none(),
        "lx has no such field and refuses the whole config: {xmux}"
    );
}

#[test]
fn http_transports_map_host_to_sing_box_host_header() {
    let mut http = json!({});
    add_transport_tls(
        &mut http,
        &Transport::Http {
            path: Some("/edge".into()),
            host: Some("cdn.example".into()),
        },
        &neko_domain::TlsOptions::default(),
        false,
    )
    .expect("map http transport");
    assert_eq!(http["transport"]["type"], "http");
    assert_eq!(http["transport"]["headers"]["Host"], "cdn.example");

    let mut upgrade = json!({});
    add_transport_tls(
        &mut upgrade,
        &Transport::HttpUpgrade {
            path: "/upgrade".into(),
            host: Some("front.example".into()),
        },
        &neko_domain::TlsOptions::default(),
        false,
    )
    .expect("map httpupgrade transport");
    assert_eq!(upgrade["transport"]["headers"]["Host"], "front.example");
}

#[test]
fn shuffle_rules_keep_order_and_can_negate() {
    let profile = global_profile();
    let rules = vec![
        SplitRule {
            id: RuleId::new(),
            profile_id: profile.id,
            value: "yandex.ru".into(),
            negate: false,
            enabled: true,
            sort_order: 20,
            target_port: 4081,
        },
        SplitRule {
            id: RuleId::new(),
            profile_id: profile.id,
            value: "google.com".into(),
            negate: true,
            enabled: true,
            sort_order: 10,
            target_port: 4082,
        },
    ];
    let compiled = compile_route_rules_scoped(&rules, "socks-in", 0);
    assert_eq!(compiled[0]["type"], "logical", "sort order is priority");
    assert_eq!(compiled[0]["mode"], "and");
    assert_eq!(compiled[0]["rules"][0]["inbound"], json!(["socks-in"]));
    assert_eq!(compiled[0]["rules"][1]["domain_suffix"][0], "google.com");
    assert_eq!(
        compiled[0]["rules"][1]["invert"], true,
        "the negation belongs to the domain sub-rule, not the whole rule"
    );
    assert!(
        compiled[0].get("invert").is_none(),
        "a flat invert would leak the rule to every other inbound"
    );
    assert_eq!(compiled[0]["outbound"], "to-4082");
    assert_eq!(compiled[1]["inbound"], json!(["socks-in"]));
    assert_eq!(compiled[1]["domain_suffix"][0], "yandex.ru");
    assert!(compiled[1].get("invert").is_none());
    assert_eq!(compiled[1]["outbound"], "to-4081");
}

#[test]
fn macos_tun_leaves_interface_name_and_stack_to_sing_box() {
    let mut inbound = json!({"type":"tun"});
    apply_tun_platform_fields(&mut inbound, "macos", true);
    assert!(inbound.get("interface_name").is_none());
    assert!(inbound.get("stack").is_none());
    assert!(inbound.get("auto_redirect").is_none());
}

#[test]
fn linux_tun_uses_named_system_stack_and_requested_auto_redirect() {
    let mut inbound = json!({"type":"tun"});
    apply_tun_platform_fields(&mut inbound, "linux", false);
    assert_eq!(inbound["interface_name"], "nekotui0");
    assert_eq!(inbound["stack"], "system");
    assert_eq!(inbound["auto_redirect"], false);
}

#[test]
fn tun_infrastructure_precedes_user_rules_and_excludes_runtime_process() {
    let profile = global_profile();
    let rules = vec![SplitRule {
        id: RuleId::new(),
        profile_id: profile.id,
        value: "example.com".into(),
        negate: false,
        enabled: true,
        sort_order: 0,
        target_port: 4081,
    }];
    let cfg = tun_config(
        &rules,
        &HashMap::new(),
        9098,
        true,
        neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
        &["/opt/nekotui/bin/sing-box".into()],
        &NOTHING_EXCLUDED,
        true,
    )
    .expect("tun config");
    let route = cfg["route"]["rules"].as_array().expect("rules");
    assert_eq!(route[0]["network"], "icmp");
    assert_eq!(route[1]["outbound"], "direct");
    assert_eq!(route[1]["process_path"][0], "/opt/nekotui/bin/sing-box");
    assert_eq!(route[2]["action"], "sniff");
    assert_eq!(route[3]["action"], "hijack-dns");
    assert_eq!(route[4]["domain_suffix"][0], "example.com");
    assert_eq!(route[4]["outbound"], "to-4081");
    assert_eq!(cfg["route"]["default_domain_resolver"]["server"], "direct");
    assert_eq!(cfg["dns"]["servers"][2]["detour"], "proxy");
    assert!(
        cfg["inbounds"][0]["route_exclude_address"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
    );
}

/// Handbook §13.3, criterion W-3 п.3: the WARP sidecar is in the TUN rule's `process_path`.
///
/// The failure this guards against is silent and total: with `Primary = WARP` and TUN on,
/// sing-box captures the sidecar's own packets, and the tunnel stops carrying traffic while every
/// process in the chain is alive and reporting healthy.
///
/// **What this rule does *not* do is fix that.** This test originally claimed the sidecar's
/// packets would be captured again and the emergency channel would become a loop; measurement
/// (`ADR-0120`) showed something narrower and worse — **one** capture is enough. The captured
/// packet *is* matched here and *is* sent `direct`, and the re-originated WireGuard/MASQUE
/// session still does not come back, so the rule is satisfied while the tunnel is dead. The fix
/// is to keep the transport out of the TUN altogether
/// ([`the_tun_keeps_the_plans_tunnel_endpoints_out_of_its_route`]); this rule remains as the
/// correct destination for any sidecar packet that *does* enter, and this test pins its shape.
#[test]
fn the_warp_sidecar_is_excluded_from_the_tun_route_by_process_path() {
    let with_three = tun_config(
        &[],
        &HashMap::new(),
        9098,
        true,
        neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
        &[
            "/opt/nekotui/bin/sing-box".into(),
            "/opt/nekotui/bin/xray".into(),
            "/opt/nekotui/bin/nekotui-helper".into(),
        ],
        &NOTHING_EXCLUDED,
        true,
    )
    .expect("tun config");
    let rule = &with_three["route"]["rules"][1];
    assert_eq!(rule["outbound"], "direct");
    let paths: Vec<&str> = rule["process_path"]
        .as_array()
        .expect("process_path")
        .iter()
        .map(|value| value.as_str().expect("a string"))
        .collect();
    assert_eq!(
        paths,
        [
            "/opt/nekotui/bin/nekotui-helper",
            "/opt/nekotui/bin/sing-box",
            "/opt/nekotui/bin/xray",
        ],
        "the list is sorted and deduplicated, so a missing path changes the whole vector"
    );

    // The other half: an installation whose process list holds only the two engines must not
    // gain a placeholder or an empty string in a rule sing-box would reject.
    let without_third = tun_config(
        &[],
        &HashMap::new(),
        9098,
        true,
        neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
        &[
            "/opt/nekotui/bin/sing-box".into(),
            "/opt/nekotui/bin/xray".into(),
        ],
        &NOTHING_EXCLUDED,
        true,
    )
    .expect("tun config");
    let before: Vec<String> = without_third["route"]["rules"][1]["process_path"]
        .as_array()
        .expect("process_path")
        .iter()
        .map(|value| value.as_str().expect("a string").to_owned())
        .collect();
    assert_eq!(
        before,
        ["/opt/nekotui/bin/sing-box", "/opt/nekotui/bin/xray"],
        "no engine must mean one fewer path, not a different rule"
    );
}

/// `ADR-0120`: the plan's tunnel endpoints land in the TUN's `route_exclude_address`.
///
/// This is the fix. The transport a WARP sidecar speaks is a UDP flow the capturing TUN would
/// otherwise swallow, and a swallowed flow does not survive being re-originated — measured on
/// this machine as a plain-traffic timeout with DNS as the first visible casualty, while the
/// sidecar, the plan and the TUN all reported healthy. Keeping the endpoint out of the route is
/// the only fix that does not depend on the re-origination being transparent, because it stops
/// the transport from entering the TUN in the first place.
///
/// The empty case is asserted as **equality with the fixed list**, not merely as "no error". The
/// whole reason the endpoints are appended rather than replacing the list is that a plan with no
/// WARP node must render byte-for-byte the configuration it rendered before this argument
/// existed; asserting the absence of an error would pass even if the fixed set had been dropped.
#[test]
fn the_tun_keeps_the_plans_tunnel_endpoints_out_of_its_route() {
    let routes = |cfg: &Value| -> Vec<String> {
        cfg["inbounds"][0]["route_exclude_address"]
            .as_array()
            .expect("route_exclude_address")
            .iter()
            .map(|value| value.as_str().expect("a string").to_owned())
            .collect()
    };

    let no_tunnel = tun_config(
        &[],
        &HashMap::new(),
        9098,
        true,
        neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
        &[],
        &NOTHING_EXCLUDED,
        true,
    )
    .expect("tun config");
    let fixed = routes(&no_tunnel);
    assert_eq!(fixed.len(), 27, "the fixed LAN/reserved set: {fixed:?}");

    // The whitespace is deliberate — an endpoint read back from a row can carry it, and the
    // prefix is built from the parsed address rather than the raw string, so it must not leak
    // into the route. The repeated address on a *different port* is the other half: a route
    // excludes an address, not a socket.
    let endpoints = vec![
        Endpoint {
            host: " 162.159.192.8 ".into(),
            port: 2408,
        },
        Endpoint {
            host: "2606:4700::1".into(),
            port: 2408,
        },
        Endpoint {
            host: "162.159.192.8".into(),
            port: 500,
        },
    ];
    let with_tunnel = tun_config(
        &[],
        &HashMap::new(),
        9098,
        true,
        neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
        &[],
        &TunExclusions {
            interfaces: &[],
            endpoints: &endpoints,
        },
        true,
    )
    .expect("tun config");
    let with_routes = routes(&with_tunnel);
    assert_eq!(
        &with_routes[..fixed.len()],
        fixed.as_slice(),
        "the fixed set keeps its own order and is not disturbed"
    );
    assert_eq!(
        &with_routes[fixed.len()..],
        ["162.159.192.8/32", "2606:4700::1/128"],
        "v4 is a /32 and v6 a /128, sorted, deduplicated, and appended after the fixed set"
    );

    // A host name cannot become a route. Refusing the plan is the honest outcome: shipping one
    // would hand the machine a tunnel that is inside the very TUN carrying it, and the user would
    // see only "no internet".
    let named = vec![Endpoint {
        host: "engage.cloudflareclient.com".into(),
        port: 2408,
    }];
    let err = tun_config(
        &[],
        &HashMap::new(),
        9098,
        true,
        neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
        &[],
        &TunExclusions {
            interfaces: &[],
            endpoints: &named,
        },
        true,
    )
    .expect_err("a host-name endpoint is refused");
    assert!(err.contains("engage.cloudflareclient.com"), "{err}");
    assert!(err.contains("must be an IP address"), "{err}");
}

/// The edge container's interfaces reach `exclude_interface`, and nothing else does.
///
/// Two assertions, because the pair is the contract: the exclusions the caller resolved must
/// arrive in the configuration, and an empty list must leave the key **absent** rather than
/// present-and-empty. `sing-box` rejects interface rules on every platform but Linux, so a key
/// written empty would turn a normal value into a configuration that will not start.
#[test]
fn the_tun_excludes_exactly_the_interfaces_the_caller_resolved() {
    let excluded = vec!["docker0".to_owned(), "br-1a2b3c4d5e6f".to_owned()];
    let with = tun_config(
        &[],
        &HashMap::new(),
        9098,
        true,
        neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
        &[],
        &TunExclusions {
            interfaces: &excluded,
            endpoints: &[],
        },
        true,
    )
    .expect("tun config");
    assert_eq!(with["inbounds"][0]["exclude_interface"][0], "docker0");
    assert_eq!(
        with["inbounds"][0]["exclude_interface"][1],
        "br-1a2b3c4d5e6f"
    );

    let without = tun_config(
        &[],
        &HashMap::new(),
        9098,
        true,
        neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
        &[],
        &NOTHING_EXCLUDED,
        true,
    )
    .expect("tun config");
    assert!(
        without["inbounds"][0].get("exclude_interface").is_none(),
        "an empty exclusion list must omit the key, not write it empty"
    );
}

fn naive_spec(tls: TlsOptions, quic: bool) -> ServerSpec {
    ServerSpec::Naive(NaiveSpec {
        endpoint: Endpoint {
            host: "naive.example".into(),
            port: 443,
        },
        username: Some(SecretString::new("alice")),
        password: Some(SecretString::new("secret")),
        quic,
        tls,
        source: source(),
    })
}

const ANYTLS_PUBLIC_KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn anytls_spec() -> AnyTlsSpec {
    AnyTlsSpec {
        endpoint: Endpoint {
            host: "anytls.example".into(),
            port: 10443,
        },
        password: SecretString::new("secret"),
        tls: TlsOptions {
            mode: TlsMode::Reality,
            server_name: Some("cdn.example".into()),
            utls_fingerprint: Some("firefox".into()),
            reality: Some(RealityOptions {
                public_key: ANYTLS_PUBLIC_KEY.into(),
                short_id: Some("0123456789abcdef".into()),
            }),
            ..TlsOptions::default()
        },
        idle_session_check_interval: Some("30s".into()),
        idle_session_timeout: Some("45s".into()),
        min_idle_session: Some(2),
        source: source(),
    }
}

/// The judged AnyTLS link's session tuning is part of the outbound, and a node that states none
/// renders exactly the pre-`ADR-0257` shape (the runtime's own defaults apply).
#[test]
fn anytls_outbound_carries_the_session_tuning() {
    let mapped = outbound(&ServerSpec::AnyTls(anytls_spec())).expect("map anytls outbound");
    assert_eq!(mapped["type"], "anytls");
    assert_eq!(mapped["idle_session_check_interval"], "30s");
    assert_eq!(mapped["idle_session_timeout"], "45s");
    assert_eq!(mapped["min_idle_session"], 2);
    assert_eq!(mapped["tls"]["reality"]["public_key"], ANYTLS_PUBLIC_KEY);

    let bare = ServerSpec::AnyTls(AnyTlsSpec {
        idle_session_check_interval: None,
        idle_session_timeout: None,
        min_idle_session: None,
        ..anytls_spec()
    });
    let mapped = outbound(&bare).expect("map bare anytls outbound");
    assert!(mapped.get("idle_session_check_interval").is_none());
    assert!(mapped.get("idle_session_timeout").is_none());
    assert!(mapped.get("min_idle_session").is_none());
}

/// The whole reported path in one test: the vpnctl link is accepted by the importer, its Reality
/// block and session tuning survive normalization, and the compiler emits them where sing-box reads
/// them. On the base commit the import preview rejects the link as "no supported proxy entries".
#[test]
fn a_vpnctl_anytls_reality_link_compiles_to_an_outbound() {
    let link = "anytls://c2VjcmV0LXBhc3N3b3Jk@203.0.113.10:10443?security=reality&sni=cdn.example&fp=firefox&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=0123456789abcdef&min_idle_session=2&idle_session_check_interval=30s&idle_session_timeout=30s#atls1";
    let preview =
        neko_import::preview_text(link, source(), neko_import::source::SourceLimits::default())
            .expect("preview");
    assert!(
        preview.invalid.is_empty(),
        "the link was rejected: {:?}",
        preview.invalid
    );
    let mapped = outbound(&preview.servers[0].spec).expect("compile imported node");
    assert_eq!(mapped["type"], "anytls");
    assert_eq!(mapped["server"], "203.0.113.10");
    assert_eq!(mapped["server_port"], 10443);
    assert_eq!(mapped["password"], "c2VjcmV0LXBhc3N3b3Jk");
    assert_eq!(mapped["min_idle_session"], 2);
    assert_eq!(mapped["idle_session_check_interval"], "30s");
    assert_eq!(mapped["idle_session_timeout"], "30s");
    assert_eq!(mapped["tls"]["enabled"], true);
    assert_eq!(mapped["tls"]["server_name"], "cdn.example");
    assert_eq!(mapped["tls"]["utls"]["fingerprint"], "firefox");
    assert_eq!(
        mapped["tls"]["reality"]["public_key"],
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
    );
    assert_eq!(mapped["tls"]["reality"]["short_id"], "0123456789abcdef");
}

/// The exact outbound shape sing-box's `protocol/naive` expects, and **only** the TLS fields it
/// accepts: no `insecure: false`, no empty `alpn`, no uTLS. Those are not cosmetic — sing-box
/// rejects a non-empty `alpn` and an enabled `insecure` outright.
#[test]
fn naive_outbound_is_type_naive_with_minimal_tls() {
    let mapped = outbound(&naive_spec(
        TlsOptions {
            mode: TlsMode::Tls,
            server_name: Some("cdn.example:443".into()),
            ..TlsOptions::default()
        },
        true,
    ))
    .expect("map naive outbound");
    assert_eq!(mapped["type"], "naive");
    assert_eq!(mapped["server"], "naive.example");
    assert_eq!(mapped["server_port"], 443);
    assert_eq!(mapped["username"], "alice");
    assert_eq!(mapped["password"], "secret");
    assert_eq!(mapped["quic"], true);
    assert_eq!(mapped["tls"]["enabled"], true);
    assert_eq!(mapped["tls"]["server_name"], "cdn.example");
    assert!(
        mapped["tls"].get("insecure").is_none(),
        "sing-box rejects an explicit insecure field on naive"
    );
    assert!(
        mapped["tls"].get("alpn").is_none(),
        "an empty alpn list is still a field sing-box refuses"
    );
    assert_eq!(mapped["domain_resolver"]["server"], "direct");
}

#[test]
fn naive_outbound_fails_closed_on_tls_fields_sing_box_rejects() {
    let cases = [
        TlsOptions {
            mode: TlsMode::Tls,
            allow_insecure: true,
            ..TlsOptions::default()
        },
        TlsOptions {
            mode: TlsMode::Tls,
            alpn: vec!["h2".into()],
            ..TlsOptions::default()
        },
        TlsOptions {
            mode: TlsMode::Tls,
            utls_fingerprint: Some("chrome".into()),
            ..TlsOptions::default()
        },
        TlsOptions {
            mode: TlsMode::Tls,
            certificate_pin_sha256: Some("AAAA".into()),
            ..TlsOptions::default()
        },
        TlsOptions {
            mode: TlsMode::Reality,
            reality: Some(RealityOptions {
                public_key: "0123456789abcdef".into(),
                short_id: None,
            }),
            ..TlsOptions::default()
        },
    ];
    for tls in cases {
        let error = outbound(&naive_spec(tls.clone(), false))
            .expect_err("sing-box cannot represent this TLS block");
        assert!(
            error.contains("naive outbound cannot represent"),
            "unexpected message for {tls:?}: {error}"
        );
    }
}

// ── The router serves a port (`ADR-0247`) ─────────────────────────────────────────────────

fn plan_with_router(profile: Profile, split_rules: Vec<SplitRule>) -> RuntimePlan {
    let primary_id = ServerId::new();
    let aux_id = ServerId::new();
    let mut specs = HashMap::new();
    specs.insert(primary_id, vless_spec("primary.example"));
    specs.insert(aux_id, vless_spec("aux.example"));
    // The coordinator's gate, mirrored: private entries exist exactly when the router emits
    // rules. A fixed pair is enough here and keeps the port numbers out of every assertion.
    let emits_rules = !profile.ports.is_empty()
        && split_rules
            .iter()
            .any(|rule| rule.enabled && rule.target_port != 0 && !rule.value.trim().is_empty());
    let shuffle_in_ports = if emits_rules {
        HashMap::from([(2080, 20_080), (2081, 20_081)])
    } else {
        HashMap::new()
    };
    compile_plan(&CompileInput {
        desired: DesiredRuntime {
            generation: 1,
            profile_id: profile.id,
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![
                runtime_connection(primary_id, 2080, true),
                runtime_connection(aux_id, 2081, false),
            ],
            chain: None,
        },
        specs,
        profile,
        split_rules,
        primary_preferred_port: 2080,
        controller_port: 9090,
        linux_auto_redirect: false,
        runtime_process_paths: Vec::new(),
        tun_exclude_interfaces: Vec::new(),
        tun_route_exclude_endpoints: Vec::new(),
        chain: None,
        sidecar_nodes: Vec::new(),
        name_forwarding_sidecars: Vec::new(),
        mega_in_ports: HashMap::new(),
        shuffle_in_ports,
    })
    .expect("a plan")
}

fn domain_rule(value: &str, target: u16) -> SplitRule {
    SplitRule {
        id: RuleId::new(),
        profile_id: ProfileId::new(),
        value: value.to_owned(),
        negate: false,
        enabled: true,
        sort_order: 10,
        target_port: target,
    }
}

/// A router with no ports serves none — the new base state. Every listener keeps the pre-router
/// shape, and no rule of the router reaches the engine.
#[test]
fn a_router_with_no_ports_routes_nothing() {
    let mut profile = global_profile();
    profile.ports = Vec::new();
    let plan = plan_with_router(profile, vec![domain_rule("blocked.example", 2081)]);
    let primary = plan.primary.expect("primary").config;
    let rules = primary["route"]["rules"].as_array().expect("rules");
    assert!(
        rules.iter().all(|rule| !has_domain_rule(rule)),
        "an off router emits no split rule: {rules:?}"
    );
    assert_eq!(primary["route"]["final"], "proxy");
    assert_eq!(
        primary["dns"]["final"], "remote",
        "off removes the router's rules, not the channel's tunneled resolver"
    );
    let aux = plan.aux.expect("aux").config;
    let rules = aux["route"]["rules"].as_array().expect("rules");
    assert_eq!(rules.len(), 1, "{rules:?}");
    assert_eq!(rules[0]["inbound"], json!(["aux-socks-in-1"]));
}

/// A rule of a router that serves only `2081` must not reach the Primary's listener. The served
/// listener ends with its own node, because there is no default target any more.
#[test]
fn a_routers_rules_are_scoped_to_the_ports_it_serves() {
    let mut profile = global_profile();
    profile.ports = vec![2081];
    let plan = plan_with_router(profile, vec![domain_rule("yandex.ru", 2082)]);
    let primary = plan.primary.expect("primary").config;
    assert!(
        primary["route"]["rules"]
            .as_array()
            .expect("rules")
            .iter()
            .all(|rule| !has_domain_rule(rule)),
        "2080 is not served"
    );
    let aux = plan.aux.expect("aux").config;
    let rules = aux["route"]["rules"].as_array().expect("rules");
    let routed = rules
        .iter()
        .find(|rule| has_domain_rule(rule))
        .expect("the served listener gets the rule");
    assert_eq!(routed["inbound"], json!(["aux-socks-in-1"]));
    assert_eq!(routed["outbound"], "to-2082");
    let own = rules
        .iter()
        .find(|rule| rule["inbound"] == json!(["aux-socks-in-1"]) && !has_domain_rule(rule))
        .expect("the listener's own rule");
    assert_eq!(
        own["outbound"], "aux-proxy-1",
        "no match keeps the channel that was dialled"
    );
}

/// A rule can name another **local SOCKS channel**, which is the maintainer's "send this domain
/// to :2081". The compiler declares the outbound and points the rule at it.
#[test]
fn a_rule_can_name_another_local_channel() {
    let mut profile = global_profile();
    profile.ports = vec![2080];
    let plan = plan_with_router(profile, vec![domain_rule("yandex.ru", 2081)]);
    let primary = plan.primary.expect("primary").config;
    let rule = primary["route"]["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .find(|rule| has_domain_rule(rule))
        .expect("the rule");
    assert_eq!(rule["outbound"], "to-2081");
    let outbound = primary["outbounds"]
        .as_array()
        .expect("outbounds")
        .iter()
        .find(|outbound| outbound["tag"] == "to-2081")
        .expect("the target outbound");
    assert_eq!(outbound["type"], "socks");
    assert_eq!(
        outbound["server_port"], 20_081,
        "the hop enters the target's private entry, not its public listener"
    );
    assert_eq!(outbound["server"], "127.0.0.1");
}

/// A target that is also an inbound is a real redirect from the other inbounds and a no-op on
/// its own listener (`ADR-0247`).
///
/// This is the maintainer's case: `2080` and `2081` are both inbound, the rule is
/// `not .ru → 2081`, and traffic that arrives on `2080` must leave through the channel on
/// `2081`. The listener on `2081` never receives the rule, because there it would send the
/// flow back into itself; that omission is the loop guard, not a dropped rule.
#[test]
fn a_rule_targeting_an_inbound_port_moves_the_other_inbounds() {
    let mut profile = global_profile();
    profile.ports = vec![2080, 2081];
    let mut rule = domain_rule(".ru", 2081);
    rule.negate = true;
    let plan = plan_with_router(profile, vec![rule]);

    let primary = plan.primary.expect("primary").config;
    let emitted = primary["route"]["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .find(|rule| has_domain_rule(rule))
        .expect("2080 gets the rule");
    assert_eq!(emitted["type"], "logical");
    assert_eq!(emitted["rules"][0]["inbound"], json!(["socks-in"]));
    assert_eq!(emitted["rules"][1]["domain_suffix"], json!([".ru"]));
    assert_eq!(emitted["rules"][1]["invert"], true);
    assert!(
        emitted.get("invert").is_none(),
        "a flat invert would leak the negated rule onto every other listener"
    );
    assert_eq!(emitted["outbound"], "to-2081");
    assert!(
        primary["outbounds"]
            .as_array()
            .expect("outbounds")
            .iter()
            .any(|outbound| outbound["tag"] == "to-2081" && outbound["server_port"] == 20_081),
        "the redirect dials the target's private entry: {:?}",
        primary["outbounds"]
    );

    let aux = plan.aux.expect("aux").config;
    let rules = aux["route"]["rules"].as_array().expect("rules");
    assert!(
        rules.iter().all(|rule| !has_domain_rule(rule)),
        "2081 must not re-enter itself: {rules:?}"
    );
    assert!(
        rules.iter().any(|rule| {
            rule["inbound"] == json!(["aux-socks-in-1"]) && rule["outbound"] == "aux-proxy-1"
        }),
        "a flow that arrives on 2081 keeps its own channel: {rules:?}"
    );
    assert!(
        aux["inbounds"]
            .as_array()
            .expect("inbounds")
            .iter()
            .any(|inbound| inbound["tag"] == "aux-shuffle-in-1"
                && inbound["listen"] == "127.0.0.1"
                && inbound["listen_port"] == 20_081),
        "the private entry is the shuffle's destination: {:?}",
        aux["inbounds"]
    );
    assert!(
        self_dials(&primary).is_empty() && self_dials(&aux).is_empty(),
        "no slot may dial a listener of its own process"
    );
}

/// Whether a rule carries a domain condition, flat or inside a `logical` rule.
///
/// The logical shape is the one a negated rule uses, and a test that only looks at the top level
/// would read a leaked rule as "no domain rule" — the exact failure this iteration fixed.
fn has_domain_rule(rule: &Value) -> bool {
    rule.get("domain_suffix").is_some()
        || rule["rules"]
            .as_array()
            .is_some_and(|subs| subs.iter().any(|sub| sub.get("domain_suffix").is_some()))
}

/// Every rule that asks a listener to dial the very port it is listening on (`ADR-0247`).
///
/// This is the shape that froze the maintainer's chain run: `aux-socks-in-2` on `2081` sent the
/// flow to `to-2081`, which is the same listener, and sing-box opened connections until the
/// screen was full of `context canceled`.
fn self_dials(config: &Value) -> Vec<Value> {
    let ports: HashMap<&str, u64> = config["inbounds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|inbound| Some((inbound["tag"].as_str()?, inbound["listen_port"].as_u64()?)))
        .collect();
    let dialled: HashMap<&str, u64> = config["outbounds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|outbound| Some((outbound["tag"].as_str()?, outbound["server_port"].as_u64()?)))
        .collect();
    config["route"]["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|rule| {
            let Some(port) = rule["outbound"].as_str().and_then(|tag| {
                dialled
                    .get(tag)
                    .copied()
                    .or_else(|| tag.strip_prefix("to-")?.parse::<u64>().ok())
            }) else {
                return false;
            };
            rule["inbound"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(
                    rule["rules"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|sub| sub["inbound"].as_array())
                        .flatten(),
                )
                .filter_map(Value::as_str)
                .any(|tag| ports.get(tag) == Some(&port))
        })
        .cloned()
        .collect()
}

/// The last guard: even a rule that reaches the slot with the wrong scoping is removed before
/// the configuration is hashed, written or started (`ADR-0247`).
#[test]
fn a_slot_removes_a_rule_that_dials_its_own_listener() {
    let config = json!({
        "inbounds":[
            {"type":"socks","tag":"aux-socks-in-1","listen":"127.0.0.1","listen_port":2081},
            {"type":"socks","tag":"aux-socks-in-2","listen":"127.0.0.1","listen_port":2083}
        ],
        "outbounds":[
            {"type":"socks","tag":"to-2081","server":"127.0.0.1","server_port":2081},
            {"type":"direct","tag":"direct"}
        ],
        "route":{
            "rules":[
                {"domain_suffix":[".ru"],"inbound":["aux-socks-in-1"],"outbound":"to-2081"},
                {"domain_suffix":[".ru"],"inbound":["aux-socks-in-2"],"outbound":"to-2081"},
                {"domain_suffix":[".ru"],"outbound":"to-2083"},
                {"inbound":["aux-socks-in-2"],"outbound":"aux-proxy-2"}
            ],
            "final":"direct"
        }
    });
    let sealed = slot(RuntimeSlot::Aux, 1, false, config, Vec::new()).config;
    let rules = sealed["route"]["rules"].as_array().expect("rules");
    assert_eq!(rules.len(), 2, "{rules:?}");
    assert_eq!(rules[0]["inbound"], json!(["aux-socks-in-2"]));
    assert_eq!(rules[0]["outbound"], "to-2081");
    assert_eq!(rules[1]["outbound"], "aux-proxy-2");
    assert!(
        self_dials(&sealed).is_empty(),
        "a listener never dials itself: {sealed}"
    );
}

/// A TUN slot listens on no local port, so an unscoped redirect to a channel port is legitimate
/// there and the seal must leave it alone.
#[test]
fn the_seal_keeps_an_unscoped_rule_when_the_process_does_not_listen_on_the_target() {
    let config = json!({
        "inbounds":[{"type":"tun","tag":"tun-in"}],
        "outbounds":[{"type":"socks","tag":"to-2081","server":"127.0.0.1","server_port":2081}],
        "route":{"rules":[{"domain_suffix":[".ru"],"outbound":"to-2081"}],"final":"proxy"}
    });
    let sealed = slot(RuntimeSlot::Tun, 1, true, config, Vec::new()).config;
    assert_eq!(sealed["route"]["rules"].as_array().expect("rules").len(), 1);
}

/// The seal follows the port a rule **dials**, not the number in its tag (`ADR-0247`).
///
/// `to-2081` now dials the target's private `20081`: on the public listener that is a harmless
/// redirect, on the private entry itself it is the recursion the seal must remove.
#[test]
fn the_seal_follows_the_private_port_a_rule_dials() {
    let config = json!({
        "inbounds":[
            {"type":"socks","tag":"aux-socks-in-1","listen":"0.0.0.0","listen_port":2081},
            {"type":"socks","tag":"aux-shuffle-in-1","listen":"127.0.0.1","listen_port":20081}
        ],
        "outbounds":[
            {"type":"socks","tag":"to-2081","server":"127.0.0.1","server_port":20081},
            {"type":"direct","tag":"direct"}
        ],
        "route":{
            "rules":[
                {"domain_suffix":[".ru"],"inbound":["aux-socks-in-1"],"outbound":"to-2081"},
                {"domain_suffix":[".ru"],"inbound":["aux-shuffle-in-1"],"outbound":"to-2081"},
                {"domain_suffix":[".ru"],"outbound":"to-2081"},
                {"inbound":["aux-shuffle-in-1"],"outbound":"aux-proxy-1"}
            ],
            "final":"direct"
        }
    });
    let sealed = slot(RuntimeSlot::Aux, 1, false, config, Vec::new()).config;
    let rules = sealed["route"]["rules"].as_array().expect("rules");
    assert_eq!(rules.len(), 2, "{rules:?}");
    assert_eq!(rules[0]["inbound"], json!(["aux-socks-in-1"]));
    assert_eq!(rules[1]["outbound"], "aux-proxy-1");
    assert!(self_dials(&sealed).is_empty());
}

/// A rule whose destination is the only inbound has nowhere to move to, so no rule is emitted —
/// and no target outbound is referenced. This is the degenerate self-target.
#[test]
fn a_rule_targeting_the_only_inbound_emits_no_rule() {
    let mut profile = global_profile();
    profile.ports = vec![2080];
    let plan = plan_with_router(profile, vec![domain_rule("yandex.ru", 2080)]);
    let primary = plan.primary.expect("primary").config;
    assert!(
        primary["route"]["rules"]
            .as_array()
            .expect("rules")
            .iter()
            .all(|rule| !has_domain_rule(rule)),
        "the listener cannot redirect to itself"
    );
    assert_eq!(primary["route"]["final"], "proxy");
}

/// The hop a shuffle rule makes lands on the target's **private** entry (`ADR-0247`).
///
/// This is the property the maintainer's loop needed: the flow leaves `2080`, enters the channel
/// on `2081` through a listener that has one rule (that channel's own upstream) and stops. The
/// public listener on `2081` never sees it, so a rule naming `2081` cannot re-enter itself even
/// if an emitter ever writes it there.
#[test]
fn a_shuffle_hop_lands_on_the_private_entry_and_stops() {
    let mut profile = global_profile();
    profile.ports = vec![2080, 2081];
    let mut rule = domain_rule(".ru", 2081);
    rule.negate = true;
    let plan = plan_with_router(profile, vec![rule]);

    let aux = plan.aux.expect("aux").config;
    let inbounds = aux["inbounds"].as_array().expect("inbounds");
    let private = inbounds
        .iter()
        .find(|inbound| inbound["tag"] == "aux-shuffle-in-1")
        .expect("the private entry");
    assert_eq!(private["type"], "socks");
    assert_eq!(private["listen"], "127.0.0.1");
    assert_eq!(private["listen_port"], 20_081);
    let rules = aux["route"]["rules"].as_array().expect("rules");
    let landing = rules
        .iter()
        .find(|rule| rule["inbound"] == json!(["aux-shuffle-in-1"]))
        .expect("the private entry's rule");
    assert_eq!(landing["outbound"], "aux-proxy-1");
    assert!(
        landing.get("domain_suffix").is_none(),
        "the private entry never applies the table: {landing}"
    );
    assert_eq!(
        rules
            .iter()
            .filter(|rule| rule["outbound"] == "aux-proxy-1")
            .count(),
        2,
        "the public listener and the private entry both end at this channel: {rules:?}"
    );
}

/// The target list is every **active channel**, so a channel the router does not serve still
/// needs a private entry — otherwise a rule naming it would dial its public listener, which is
/// exactly the re-entry the private entry exists to prevent (`ADR-0247`).
#[test]
fn a_channel_the_router_does_not_serve_still_gets_a_private_entry() {
    let mut profile = global_profile();
    profile.ports = vec![2080];
    let plan = plan_with_router(profile, vec![domain_rule("yandex.ru", 2081)]);
    let aux = plan.aux.expect("aux").config;
    assert!(
        aux["route"]["rules"]
            .as_array()
            .expect("rules")
            .iter()
            .all(|rule| !has_domain_rule(rule)),
        "the router does not serve 2081"
    );
    assert!(
        aux["inbounds"]
            .as_array()
            .expect("inbounds")
            .iter()
            .any(|inbound| inbound["tag"] == "aux-shuffle-in-1"
                && inbound["listen_port"] == 20_081),
        "a target outside the served set still has a private entry: {:?}",
        aux["inbounds"]
    );
    let landing = aux["route"]["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .find(|rule| rule["inbound"] == json!(["aux-shuffle-in-1"]))
        .expect("the private entry's rule");
    assert_eq!(landing["outbound"], "aux-proxy-1");
}

/// A rule with no target is what a legacy backup carries; it is dropped, not turned into port 0.
#[test]
fn a_rule_with_no_target_is_dropped() {
    let mut profile = global_profile();
    profile.ports = vec![2080];
    let plan = plan_with_router(profile, vec![domain_rule("yandex.ru", 0)]);
    let primary = plan.primary.expect("primary").config;
    assert!(
        primary["route"]["rules"]
            .as_array()
            .expect("rules")
            .iter()
            .all(|rule| !has_domain_rule(rule))
    );
}

// ── The TUN's exit (`ADR-0169`) ─────────────────────────────────────────────────────────────

/// One Primary and one ordinary AUX, with the TUN exiting through the AUX on `2081`.
///
/// The shape the whole decision is about: the capture is unchanged, only the listener its one
/// outbound dials moves — from the Primary's dedicated bridge to the AUX channel's own port.
fn plan_with_primary_and_aux_tun() -> RuntimePlan {
    plan_with_primary_and_aux_tun_for(global_profile())
}

/// The same two-level plan with the router row under test: `_for` exists so the TUN's resolver
/// and rules can be asserted for an off router as well as a routed one (`ADR-0247`).
fn plan_with_primary_and_aux_tun_for(profile: Profile) -> RuntimePlan {
    let primary_id = ServerId::new();
    let aux_id = ServerId::new();
    let mut specs = HashMap::new();
    specs.insert(primary_id, vless_spec("primary.example"));
    specs.insert(aux_id, vless_spec("aux.example"));
    compile_plan(&CompileInput {
        desired: DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            tun_aux_port: Some(2081),
            connections: vec![
                runtime_connection(primary_id, 2080, true),
                runtime_connection(aux_id, 2081, false),
            ],
            chain: None,
        },
        specs,
        profile,
        split_rules: Vec::new(),
        primary_preferred_port: 2080,
        controller_port: 9090,
        linux_auto_redirect: false,
        runtime_process_paths: Vec::new(),
        tun_exclude_interfaces: Vec::new(),
        tun_route_exclude_endpoints: Vec::new(),
        chain: None,
        sidecar_nodes: Vec::new(),
        name_forwarding_sidecars: Vec::new(),
        mega_in_ports: HashMap::new(),
        shuffle_in_ports: HashMap::new(),
    })
    .expect("a plan")
}

/// The TUN's one outbound is a SOCKS dial, and for an AUX TUN it names the **AUX channel's** port.
/// The `proxy` tag is unchanged, so every rule and the DNS `detour` that name it keep working —
/// that is what makes this a change of destination rather than of configuration.
#[test]
fn an_aux_tun_dials_the_channels_own_socks_port() {
    let plan = plan_with_primary_and_aux_tun();
    let tun = plan.tun.expect("the TUN slot");
    assert_eq!(tun.config["outbounds"][0]["type"], "socks");
    assert_eq!(tun.config["outbounds"][0]["server"], "127.0.0.1");
    assert_eq!(
        tun.config["outbounds"][0]["server_port"], 2081,
        "the AUX channel's own listener, not the Primary's bridge"
    );
    assert_eq!(tun.config["route"]["final"], "proxy");
    assert_eq!(
        tun.config["dns"]["servers"][2]["detour"], "proxy",
        "the encrypted resolver rides the same outbound, so DNS exits through the AUX too"
    );
}

/// `ADR-0247`: an off router removes its rules from the TUN, **not** the tunnel from its resolver.
///
/// A hijacked DNS query is answered from the TUN's `dns` block. `final: local` would resolve it
/// with the system resolver on the physical interface — the leak the product exists to avoid.
#[test]
fn an_off_router_keeps_the_tuns_dns_on_the_tunnel() {
    let mut profile = global_profile();
    profile.ports.clear();
    let plan = plan_with_primary_and_aux_tun_for(profile);
    let tun = plan.tun.expect("the TUN slot");
    assert_eq!(
        tun.config["dns"]["final"], "remote",
        "off means no router rule, not a local resolver"
    );
    assert_eq!(tun.config["dns"]["servers"][2]["detour"], "proxy");
    assert_eq!(tun.config["route"]["final"], "proxy");
    assert!(
        tun.config["route"]["rules"]
            .as_array()
            .expect("rules")
            .iter()
            .all(|rule| !has_domain_rule(rule)),
        "no rule of an off router reaches the capture: {}",
        tun.config["route"]["rules"]
    );
}

/// The bridge exists for a Primary TUN and must not be compiled for an AUX one: a listener bound
/// for nothing is a second, silent claim about where the tunnel exits (`ADR-0169` decision 3).
#[test]
fn an_aux_tun_leaves_the_primary_without_a_bridge_listener() {
    let plan = plan_with_primary_and_aux_tun();
    let primary = plan.primary.expect("the Primary slot");
    let tags = primary.config["inbounds"]
        .as_array()
        .expect("inbounds")
        .iter()
        .filter_map(|inbound| inbound["tag"].as_str())
        .collect::<Vec<_>>();
    assert!(
        !tags.contains(&"tun-bridge-in"),
        "an AUX TUN must not bind the Primary's bridge: {tags:?}"
    );
    assert!(
        primary
            .expected_listeners
            .iter()
            .all(|listener| listener.port() != neko_domain::tun_bridge_port(2080)),
        "the bridge port is not a listener of the Primary any more"
    );
}

/// The behaviour every existing installation has, asserted byte-for-byte on the two values that
/// identify it: the bridge is bound and it is what the TUN dials. This is the regression guard for
/// "`t` on a Primary-only runtime did not change".
#[test]
fn a_primary_tun_still_binds_and_dials_the_bridge() {
    let plan = plan_with_primary_tun(ConnectionShape::OrdinaryPrimary);
    let bridge = neko_domain::tun_bridge_port(2080);
    let tun = plan.tun.expect("the TUN slot");
    assert_eq!(tun.config["outbounds"][0]["server_port"], bridge);
    let primary = plan.primary.expect("the Primary slot");
    let inbound = primary.config["inbounds"]
        .as_array()
        .expect("inbounds")
        .iter()
        .find(|inbound| inbound["tag"] == "tun-bridge-in")
        .expect("the bridge inbound");
    assert_eq!(inbound["listen_port"], bridge);
    assert_eq!(inbound["listen"], "127.0.0.1");
    assert!(
        primary
            .expected_listeners
            .iter()
            .any(|listener| listener.port() == bridge),
        "readiness has to cover the listener the TUN dials"
    );
}

/// Chain mode is untouched by the target: the hop lives on the AUX's **outbound**, so a TUN that
/// dials that channel's port rides the chain without knowing it exists, and the TUN's own config
/// gains no chain key (`CD-03`, `CD-04`, `ADR-0169`).
#[test]
fn an_aux_tun_rides_the_chain_without_learning_about_it() {
    let primary_id = ServerId::new();
    let aux_id = ServerId::new();
    let mut specs = HashMap::new();
    specs.insert(primary_id, vless_spec("primary.example"));
    specs.insert(aux_id, vless_spec("aux.example"));
    let route = ChainRoute {
        port: 20_417,
        password: SecretString::new("session-secret"),
    };
    let plan = compile_plan(&CompileInput {
        desired: DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            tun_aux_port: Some(2081),
            connections: vec![
                runtime_connection(primary_id, 2080, true),
                runtime_connection(aux_id, 2081, false),
            ],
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
        chain: Some(route),
        sidecar_nodes: Vec::new(),
        name_forwarding_sidecars: Vec::new(),
        mega_in_ports: HashMap::new(),
        shuffle_in_ports: HashMap::new(),
    })
    .expect("a chained plan with an AUX TUN");

    // The chain is exactly where it was: `chain-in` on the Primary, and a `detour` on the AUX's
    // outbound that names the hop.
    let primary = plan.primary.expect("the Primary slot");
    let tags = primary.config["inbounds"]
        .as_array()
        .expect("inbounds")
        .iter()
        .filter_map(|inbound| inbound["tag"].as_str())
        .collect::<Vec<_>>();
    assert!(
        tags.contains(&"chain-in"),
        "the hop is still the Primary's: {tags:?}"
    );
    let aux = plan.aux.expect("the AUX slot");
    assert!(
        aux.config["outbounds"][0].get("detour").is_some(),
        "the AUX still dials through the hop"
    );

    // And the capture: it dials the AUX's port and says nothing about the chain.
    let tun = plan.tun.expect("the TUN slot");
    assert_eq!(tun.config["outbounds"][0]["server_port"], 2081);
    assert!(tun.config["outbounds"][0].get("detour").is_none());
    assert_eq!(
        tun.config["inbounds"].as_array().expect("inbounds").len(),
        1,
        "the capture's only inbound is the tun device"
    );
}

/// A third-level exit is a connection like any other, so `share_lan` moves its listener to
/// `0.0.0.0` exactly as it does one level up (`ADR-0246`). The published port does not change:
/// the row's `^` becoming `=` is the table's reading of this one field.
#[test]
fn a_third_level_exit_moves_its_listener_to_the_lan() {
    let primary_id = ServerId::new();
    let aux_id = ServerId::new();
    let child_id = ServerId::new();
    let mut specs = HashMap::new();
    specs.insert(primary_id, vless_spec("primary.example"));
    specs.insert(aux_id, vless_spec("aux.example"));
    specs.insert(child_id, vless_spec("child.example"));
    let route = ChainRoute {
        port: 20_417,
        password: SecretString::new("session-secret"),
    };
    let mut child = runtime_connection(child_id, 3081, false);
    child.parent_port = Some(2081);
    child.share_lan = true;
    let mut mega_in_ports = HashMap::new();
    mega_in_ports.insert(3081, 40_081);

    let plan = compile_plan(&CompileInput {
        desired: DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: false,
            tun_aux_port: None,
            connections: vec![
                runtime_connection(primary_id, 2080, true),
                runtime_connection(aux_id, 2081, false),
                child,
            ],
            chain: Some(neko_domain::ChainSession {
                port: 20_417,
                password: SecretString::new("session-secret"),
                generation: 1,
            }),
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
        chain: Some(route),
        sidecar_nodes: Vec::new(),
        name_forwarding_sidecars: Vec::new(),
        mega_in_ports,
        shuffle_in_ports: HashMap::new(),
    })
    .expect("a shared third-level plan");

    let mega = plan.mega.first().expect("the third-level slot");
    let inbound = mega.config["inbounds"]
        .as_array()
        .expect("inbounds")
        .iter()
        .find(|inbound| inbound["tag"] == "auxm-in")
        .expect("the third-level inbound");
    assert_eq!(inbound["listen"], "0.0.0.0");
    assert_eq!(inbound["listen_port"], 3081);
}

/// An AUX-only runtime with a TUN on it is legal: the capture's exit is the AUX channel, and no
/// Primary is needed for a listener that already exists. Before `ADR-0169` this plan was refused
/// by name, which is why the assertion is on the TUN slot existing rather than on an error.
#[test]
fn an_aux_only_plan_can_carry_a_tun() {
    let plan = plan_with_tun(ConnectionShape::OrdinaryAux, Some(2081));
    assert!(plan.primary.is_none(), "no Primary is involved");
    let tun = plan.tun.expect("the TUN slot");
    assert_eq!(tun.config["outbounds"][0]["server_port"], 2081);
    assert!(plan.aux.is_some());
}

/// A Primary TUN on a plan with no Primary is still refused: its bridge inbound lives in the
/// Primary's own config, so the capture would have no exit at all.
#[test]
fn a_primary_tun_still_requires_a_primary() {
    // The AUX has a spec, so the only thing that can refuse this plan is the missing Primary.
    let aux_id = ServerId::new();
    let mut specs = HashMap::new();
    specs.insert(aux_id, vless_spec("aux.example"));
    let input = CompileInput {
        desired: DesiredRuntime {
            generation: 1,
            profile_id: ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            tun_aux_port: None,
            connections: vec![runtime_connection(aux_id, 2081, false)],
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
        chain: None,
        sidecar_nodes: Vec::new(),
        name_forwarding_sidecars: Vec::new(),
        mega_in_ports: HashMap::new(),
        shuffle_in_ports: HashMap::new(),
    };
    let error = compile_plan(&input).expect_err("a Primary TUN needs a Primary");
    assert!(
        error.contains("TUN requires a Primary connection"),
        "the refusal has to name the reason: {error}"
    );
}
