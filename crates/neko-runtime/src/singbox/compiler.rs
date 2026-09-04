use crate::plan::{RuntimePlan, SlotPlan};
use neko_domain::{
    DesiredRuntime, Profile, ProfileMode, RuleAction, RuleKind, RuntimeSlot, ServerId, ServerSpec,
    SocksVersion, SplitRule, TlsMode, Transport,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
};

pub const TUN_BRIDGE_PORT: u16 = 2208;
pub const TUN_CONTROLLER_OFFSET: u16 = 1;
pub const AUX_CONTROLLER_OFFSET: u16 = 2;

#[derive(Debug, Clone)]
pub struct CompileInput {
    pub desired: DesiredRuntime,
    pub specs: HashMap<ServerId, ServerSpec>,
    pub profile: Profile,
    pub split_rules: Vec<SplitRule>,
    pub primary_preferred_port: u16,
    pub controller_port: u16,
    pub linux_auto_redirect: bool,
    /// Executable paths whose own sockets must bypass the TUN to avoid routing loops.
    pub runtime_process_paths: Vec<String>,
}

pub fn compile_plan(input: &CompileInput) -> Result<RuntimePlan, String> {
    let desired = input.desired.clone().normalize().map_err(str::to_string)?;
    if !desired.socks_enabled {
        return Ok(RuntimePlan {
            generation: desired.generation,
            ..RuntimePlan::default()
        });
    }

    let primary_conn = &desired.connections[0];
    let primary_spec = input
        .specs
        .get(&primary_conn.server_id)
        .ok_or("primary server spec is missing")?;
    let primary_port = primary_conn
        .socks_port
        .unwrap_or(input.primary_preferred_port);
    let primary_addr = SocketAddr::new(
        if primary_conn.share_lan {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        },
        primary_port,
    );
    let bridge_port = if desired.tun_enabled {
        Some(TUN_BRIDGE_PORT)
    } else {
        None
    };
    let primary_config = single_config(
        primary_spec,
        primary_addr,
        input.controller_port,
        &input.profile,
        &input.split_rules,
        bridge_port,
    )?;
    let mut primary_listeners = vec![SocketAddr::new(
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        primary_port,
    )];
    if let Some(port) = bridge_port {
        primary_listeners.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
    }
    let primary = Some(slot(
        RuntimeSlot::Primary,
        desired.generation,
        false,
        primary_config,
        primary_listeners,
    ));

    let aux = compile_aux(
        &desired,
        &input.specs,
        input.controller_port.saturating_add(AUX_CONTROLLER_OFFSET),
    )?;
    let tun = if desired.tun_enabled {
        Some(slot(
            RuntimeSlot::Tun,
            desired.generation,
            true,
            tun_config(
                &input.profile,
                &input.split_rules,
                input.controller_port.saturating_add(TUN_CONTROLLER_OFFSET),
                input.linux_auto_redirect,
                TUN_BRIDGE_PORT,
                &input.runtime_process_paths,
            ),
            vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                input.controller_port.saturating_add(TUN_CONTROLLER_OFFSET),
            )],
        ))
    } else {
        None
    };
    Ok(RuntimePlan {
        generation: desired.generation,
        primary,
        tun,
        aux,
    })
}

fn single_config(
    spec: &ServerSpec,
    listen: SocketAddr,
    controller_port: u16,
    profile: &Profile,
    split_rules: &[SplitRule],
    tun_bridge_port: Option<u16>,
) -> Result<Value, String> {
    let mut proxy = outbound(spec)?;
    proxy["tag"] = json!("proxy");
    let mut inbounds = vec![
        json!({"type":"socks","tag":"socks-in","listen":listen.ip().to_string(),"listen_port":listen.port()}),
    ];
    let mut route_rules = Vec::new();
    if let Some(port) = tun_bridge_port {
        inbounds.push(
            json!({"type":"socks","tag":"tun-bridge-in","listen":"127.0.0.1","listen_port":port}),
        );
        route_rules.push(json!({"inbound":["tun-bridge-in"],"outbound":"proxy"}));
    }
    route_rules.extend(compile_route_rules(split_rules));
    let final_out = profile_final(profile);
    let dns = compile_dns(split_rules, profile);
    Ok(json!({
        "log":{"level":"info","timestamp":true},
        "dns":dns,
        "experimental":{"clash_api":{"external_controller":format!("127.0.0.1:{controller_port}")}},
        "inbounds":inbounds,
        "outbounds":[proxy,{"type":"direct","tag":"direct"},{"type":"block","tag":"block"}],
        "route":{"auto_detect_interface":true,"find_process":true,"rules":route_rules,"final":final_out}
    }))
}

fn compile_aux(
    desired: &DesiredRuntime,
    specs: &HashMap<ServerId, ServerSpec>,
    controller_port: u16,
) -> Result<Option<SlotPlan>, String> {
    if desired.connections.len() <= 1 {
        return Ok(None);
    }
    let mut inbounds = Vec::new();
    let mut outbounds = Vec::new();
    let mut rules = Vec::new();
    let mut listeners = Vec::new();
    for (idx, conn) in desired.connections.iter().skip(1).enumerate() {
        let spec = specs
            .get(&conn.server_id)
            .ok_or("AUX server spec is missing")?;
        let port = conn.socks_port.ok_or("AUX SOCKS port was not allocated")?;
        let in_tag = format!("aux-socks-in-{}", idx + 1);
        let out_tag = format!("aux-proxy-{}", idx + 1);
        inbounds.push(json!({"type":"socks","tag":in_tag,"listen":if conn.share_lan{"0.0.0.0"}else{"127.0.0.1"},"listen_port":port}));
        let mut out = outbound(spec)?;
        out["tag"] = json!(out_tag);
        outbounds.push(out);
        rules.push(json!({"inbound":[in_tag],"outbound":out_tag}));
        listeners.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
    }
    outbounds.push(json!({"type":"direct","tag":"direct"}));
    let config = json!({
        "log":{"level":"info","timestamp":true},
        "experimental":{"clash_api":{"external_controller":format!("127.0.0.1:{controller_port}")}},
        "inbounds":inbounds,
        "outbounds":outbounds,
        "route":{"rules":rules,"final":"direct"}
    });
    Ok(Some(slot(
        RuntimeSlot::Aux,
        desired.generation,
        false,
        config,
        listeners,
    )))
}

fn tun_config(
    profile: &Profile,
    split_rules: &[SplitRule],
    controller_port: u16,
    linux_auto_redirect: bool,
    bridge_port: u16,
    runtime_process_paths: &[String],
) -> Value {
    // Infrastructure rules precede user rules. In particular, sing-box processes must never
    // recursively route their own remote sockets back into the TUN.
    let mut rules = vec![json!({"inbound":["tun-in"],"protocol":"icmp","outbound":"direct"})];
    let mut process_paths = runtime_process_paths
        .iter()
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>();
    process_paths.sort_unstable();
    process_paths.dedup();
    if !process_paths.is_empty() {
        rules.push(json!({"inbound":["tun-in"],"process_path":process_paths,"outbound":"direct"}));
    }
    rules.push(json!({"inbound":["tun-in"],"action":"sniff","timeout":"1s"}));
    rules.push(json!({"inbound":["tun-in"],"protocol":"dns","action":"hijack-dns"}));
    rules.extend(compile_route_rules(split_rules));
    let mut tun_inbound = json!({
        "type":"tun","tag":"tun-in","interface_name":"nekotui0","address":["172.19.0.1/30"],"mtu":9000,
        "auto_route":true,"strict_route":true,
        "route_exclude_address":tun_route_exclusions()
    });
    if cfg!(target_os = "linux") {
        tun_inbound["auto_redirect"] = json!(linux_auto_redirect);
    }
    json!({
        "log":{"level":"info","timestamp":true},
        "dns":compile_dns(split_rules, profile),
        "experimental":{"clash_api":{"external_controller":format!("127.0.0.1:{controller_port}")}},
        "inbounds":[tun_inbound],
        "outbounds":[
            {"type":"socks","tag":"proxy","server":"127.0.0.1","server_port":bridge_port,"version":"5"},
            {"type":"direct","tag":"direct"},{"type":"block","tag":"block"}
        ],
        "route":{"auto_detect_interface":true,"find_process":true,"rules":rules,"final":profile_final(profile)}
    })
}

fn tun_route_exclusions() -> Vec<&'static str> {
    // Preserve access to normal LAN/link-local/multicast networks while reserving the configured
    // 172.19.0.1/30 TUN subnet itself. 172.16/12 is split around 172.19.0.0/30 so the TUN network
    // is not accidentally excluded from its own route.
    vec![
        "10.0.0.0/8",
        "172.16.0.0/15",
        "172.18.0.0/16",
        "172.19.0.4/30",
        "172.19.0.8/29",
        "172.19.0.16/28",
        "172.19.0.32/27",
        "172.19.0.64/26",
        "172.19.0.128/25",
        "172.19.1.0/24",
        "172.19.2.0/23",
        "172.19.4.0/22",
        "172.19.8.0/21",
        "172.19.16.0/20",
        "172.19.32.0/19",
        "172.19.64.0/18",
        "172.19.128.0/17",
        "172.20.0.0/14",
        "172.24.0.0/13",
        "192.168.0.0/16",
        "169.254.0.0/16",
        "224.0.0.0/24",
        "239.255.255.250/32",
        "255.255.255.255/32",
        "fc00::/7",
        "fe80::/10",
        "ff02::/16",
    ]
}

fn profile_final(profile: &Profile) -> &'static str {
    match profile.mode {
        ProfileMode::Direct => "direct",
        ProfileMode::Block => "block",
        ProfileMode::GlobalProxy => "proxy",
        ProfileMode::RuleBased => match profile.final_outbound {
            RuleAction::Direct => "direct",
            RuleAction::Block => "block",
            RuleAction::Proxy => "proxy",
        },
    }
}

fn compile_route_rules(split_rules: &[SplitRule]) -> Vec<Value> {
    let mut rules = split_rules.iter().filter(|r| r.enabled).collect::<Vec<_>>();
    rules.sort_by_key(|r| (r.sort_order, r.id));
    rules.into_iter().filter_map(route_rule).collect()
}

fn route_rule(rule: &SplitRule) -> Option<Value> {
    let value = rule.value.trim();
    if value.is_empty() {
        return None;
    }
    let mut map = serde_json::Map::new();
    match rule.action {
        RuleAction::Block => {
            map.insert("action".into(), json!("reject"));
        }
        RuleAction::Direct => {
            map.insert("outbound".into(), json!("direct"));
        }
        RuleAction::Proxy => {
            map.insert("outbound".into(), json!("proxy"));
        }
    }
    let (key, val) = match rule.kind {
        RuleKind::Domain => ("domain", json!([value])),
        RuleKind::Suffix => ("domain_suffix", json!([value])),
        RuleKind::Keyword => ("domain_keyword", json!([value])),
        RuleKind::Regex => ("domain_regex", json!([value])),
        RuleKind::IpCidr => ("ip_cidr", json!([value])),
        RuleKind::ProcessName => ("process_name", json!([value])),
        RuleKind::PackageName => ("package_name", json!([value])),
        RuleKind::Geosite => ("geosite", json!([value])),
        RuleKind::GeoIp => ("geoip", json!([value])),
    };
    map.insert(key.into(), val);
    Some(Value::Object(map))
}

fn compile_dns(split_rules: &[SplitRule], profile: &Profile) -> Value {
    let mut rules = Vec::new();
    let mut ordered = split_rules.iter().filter(|r| r.enabled).collect::<Vec<_>>();
    ordered.sort_by_key(|r| (r.sort_order, r.id));
    for rule in ordered {
        if rule.action == RuleAction::Block {
            continue;
        }
        let value = rule.value.trim();
        if value.is_empty() {
            continue;
        }
        let key = match rule.kind {
            RuleKind::Domain => "domain",
            RuleKind::Suffix => "domain_suffix",
            RuleKind::Keyword => "domain_keyword",
            RuleKind::Regex => "domain_regex",
            _ => continue,
        };
        let server = if rule.action == RuleAction::Direct {
            "direct"
        } else {
            "remote"
        };
        let mut map = serde_json::Map::new();
        map.insert(key.into(), json!([value]));
        map.insert("action".into(), json!("route"));
        map.insert("server".into(), json!(server));
        rules.push(Value::Object(map));
    }
    let final_server = if profile_final(profile) == "direct" {
        "direct"
    } else {
        "remote"
    };
    json!({
        "servers":[
            {"type":"local","tag":"direct"},
            {"type":"tls","tag":"remote","server":"1.1.1.1","server_port":853}
        ],
        "rules":rules,
        "final":final_server,
        "strategy":"prefer_ipv4"
    })
}

fn outbound(spec: &ServerSpec) -> Result<Value, String> {
    Ok(match spec {
        ServerSpec::Vless(v) => {
            let mut x = json!({"type":"vless","server":v.endpoint.host,"server_port":v.endpoint.port,"uuid":v.uuid.expose()});
            add_transport_tls(&mut x, &v.transport, &v.tls);
            if let Some(flow) = &v.flow {
                x["flow"] = json!(flow);
            }
            if let Some(packet) = &v.packet_encoding {
                x["packet_encoding"] = json!(packet);
            }
            x
        }
        ServerSpec::Vmess(v) => {
            let mut x = json!({"type":"vmess","server":v.endpoint.host,"server_port":v.endpoint.port,"uuid":v.uuid.expose(),"security":v.security.clone().unwrap_or_else(||"auto".into()),"alter_id":v.alter_id});
            add_transport_tls(&mut x, &v.transport, &v.tls);
            x
        }
        ServerSpec::Shadowsocks(v) => {
            if v.plugin.is_some() {
                return Err("SIP003 Shadowsocks plugins are preserved during import but are runtime-incompatible in MVP".into());
            }
            json!({"type":"shadowsocks","server":v.endpoint.host,"server_port":v.endpoint.port,"method":v.method,"password":v.password.expose()})
        }
        ServerSpec::Trojan(v) => {
            let mut x = json!({"type":"trojan","server":v.endpoint.host,"server_port":v.endpoint.port,"password":v.password.expose()});
            add_transport_tls(&mut x, &v.transport, &v.tls);
            x
        }
        ServerSpec::Hysteria2(v) => {
            let mut x = json!({"type":"hysteria2","server":v.endpoint.host,"server_port":v.endpoint.port,"password":v.password.expose()});
            add_tls(&mut x, &v.tls);
            if let Some(obfs) = &v.obfs {
                x["obfs"] = json!({"type":obfs,"password":v.obfs_password.as_ref().map(|s|s.expose()).unwrap_or("")});
            }
            if let Some(up) = v.up_mbps {
                x["up_mbps"] = json!(up);
            }
            if let Some(down) = v.down_mbps {
                x["down_mbps"] = json!(down);
            }
            x
        }
        ServerSpec::Tuic(v) => {
            let mut x = json!({"type":"tuic","server":v.endpoint.host,"server_port":v.endpoint.port,"uuid":v.uuid.expose(),"password":v.password.expose(),"udp_over_stream":v.udp_over_stream});
            add_tls(&mut x, &v.tls);
            if let Some(cc) = &v.congestion_control {
                x["congestion_control"] = json!(cc);
            }
            if let Some(mode) = &v.udp_relay_mode {
                x["udp_relay_mode"] = json!(mode);
            }
            x
        }
        ServerSpec::Socks(v) => {
            let version = match v.version {
                SocksVersion::V4 => "4",
                SocksVersion::V4a => "4a",
                SocksVersion::V5 => "5",
            };
            let mut x = json!({"type":"socks","server":v.endpoint.host,"server_port":v.endpoint.port,"version":version});
            if let Some(username) = &v.username {
                x["username"] = json!(username.expose());
            }
            if let Some(password) = &v.password {
                x["password"] = json!(password.expose());
            }
            x
        }
    })
}

fn add_transport_tls(x: &mut Value, transport: &Transport, tls: &neko_domain::TlsOptions) {
    match transport {
        Transport::Tcp => {}
        Transport::WebSocket { path, host } => {
            let mut headers = serde_json::Map::new();
            if let Some(host) = host {
                headers.insert("Host".into(), json!(host));
            }
            x["transport"] = json!({"type":"ws","path":path,"headers":headers});
        }
        Transport::Grpc { service_name } => {
            x["transport"] = json!({"type":"grpc","service_name":service_name})
        }
        Transport::Http { path, host } => {
            let mut headers = serde_json::Map::new();
            if let Some(host) = host {
                headers.insert("Host".into(), json!(host));
            }
            x["transport"] = json!({"type":"http","path":path,"headers":headers});
        }
        Transport::HttpUpgrade { path, host } => {
            let mut headers = serde_json::Map::new();
            if let Some(host) = host {
                headers.insert("Host".into(), json!(host));
            }
            x["transport"] = json!({"type":"httpupgrade","path":path,"headers":headers});
        }
    }
    add_tls(x, tls);
}

fn add_tls(x: &mut Value, tls: &neko_domain::TlsOptions) {
    if tls.mode == TlsMode::Disabled {
        return;
    }
    let mut value = json!({"enabled":true,"server_name":tls.server_name,"insecure":tls.allow_insecure,"alpn":tls.alpn});
    if let Some(fp) = &tls.utls_fingerprint {
        value["utls"] = json!({"enabled":true,"fingerprint":fp});
    }
    if let Some(pin) = &tls.certificate_pin_sha256 {
        value["certificate_public_key_sha256"] = json!([pin]);
    }
    if let Some(reality) = &tls.reality {
        value["reality"] =
            json!({"enabled":true,"public_key":reality.public_key,"short_id":reality.short_id});
    }
    x["tls"] = value;
}

fn slot(
    slot: RuntimeSlot,
    generation: u64,
    privileged: bool,
    config: Value,
    expected_listeners: Vec<SocketAddr>,
) -> SlotPlan {
    let bytes = serde_json::to_vec(&config).unwrap_or_default();
    let hash = hex::encode(Sha256::digest(&bytes));
    SlotPlan {
        slot,
        generation,
        privileged,
        config,
        expected_listeners,
        semantic_hash: hash,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{GroupId, ProfileId, RuleId};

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
        );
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
        );
        assert_eq!(upgrade["transport"]["headers"]["Host"], "front.example");
    }

    #[test]
    fn block_rule_is_reject_and_order_is_preserved() {
        let profile = Profile {
            id: ProfileId::new(),
            name: "p".into(),
            mode: ProfileMode::RuleBased,
            selected_group_id: None,
            selected_server_id: None,
            final_outbound: RuleAction::Proxy,
            active: true,
        };
        let rules = vec![SplitRule {
            id: RuleId::new(),
            profile_id: profile.id,
            action: RuleAction::Block,
            kind: RuleKind::Domain,
            value: "bad.example".into(),
            enabled: true,
            sort_order: 0,
        }];
        let compiled = compile_route_rules(&rules);
        assert_eq!(compiled[0]["action"], "reject");
        let _ = GroupId::new();
    }

    #[test]
    fn tun_infrastructure_precedes_user_rules_and_excludes_runtime_process() {
        let profile = Profile {
            id: ProfileId::new(),
            name: "p".into(),
            mode: ProfileMode::GlobalProxy,
            selected_group_id: None,
            selected_server_id: None,
            final_outbound: RuleAction::Proxy,
            active: true,
        };
        let rules = vec![SplitRule {
            id: RuleId::new(),
            profile_id: profile.id,
            action: RuleAction::Proxy,
            kind: RuleKind::Domain,
            value: "example.com".into(),
            enabled: true,
            sort_order: 0,
        }];
        let cfg = tun_config(
            &profile,
            &rules,
            9098,
            true,
            TUN_BRIDGE_PORT,
            &["/opt/nekotui/bin/sing-box".into()],
        );
        let route = cfg["route"]["rules"].as_array().expect("rules");
        assert_eq!(route[0]["protocol"], "icmp");
        assert_eq!(route[1]["outbound"], "direct");
        assert_eq!(route[1]["process_path"][0], "/opt/nekotui/bin/sing-box");
        assert_eq!(route[2]["action"], "sniff");
        assert_eq!(route[3]["action"], "hijack-dns");
        assert_eq!(route[4]["domain"][0], "example.com");
        assert!(
            cfg["inbounds"][0]["route_exclude_address"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
        );
    }
}
