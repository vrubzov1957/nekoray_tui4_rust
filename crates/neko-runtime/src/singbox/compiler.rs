use crate::plan::{RuntimePlan, SlotPlan};
use crate::ports::allocate;
use neko_domain::{
    DesiredRuntime, Profile, ProfileMode, RuntimeSlot, ServerId, ServerSpec, TlsMode, Transport,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
};

#[derive(Debug, Clone)]
pub struct CompileInput {
    pub desired: DesiredRuntime,
    pub specs: HashMap<ServerId, ServerSpec>,
    pub profile: Profile,
    pub primary_preferred_port: u16,
    pub controller_port: u16,
    pub linux_auto_redirect: bool,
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
        .unwrap_or(allocate(input.primary_preferred_port, 127).map_err(|e| e.to_string())?);
    let primary_addr = SocketAddr::new(
        if primary_conn.share_lan {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        },
        primary_port,
    );
    let primary_config = single_config(
        primary_spec,
        primary_addr,
        input.controller_port,
        &input.profile,
    )?;
    let primary = Some(slot(
        RuntimeSlot::Primary,
        desired.generation,
        false,
        primary_config,
        vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            primary_port,
        )],
    ));

    let mut aux = None;
    if desired.connections.len() > 1 {
        let mut inbounds = Vec::new();
        let mut outbounds = Vec::new();
        let mut rules = Vec::new();
        let mut listeners = Vec::new();
        for (idx, conn) in desired.connections.iter().skip(1).enumerate() {
            let spec = input
                .specs
                .get(&conn.server_id)
                .ok_or("AUX server spec is missing")?;
            let port = conn.socks_port.unwrap_or(
                allocate(
                    primary_port.saturating_add(1 + u16::try_from(idx).unwrap_or(0)),
                    127,
                )
                .map_err(|e| e.to_string())?,
            );
            let in_tag = format!("aux-in-{idx}");
            let out_tag = format!("aux-out-{idx}");
            inbounds.push(json!({"type":"socks","tag":in_tag,"listen":if conn.share_lan{"0.0.0.0"}else{"127.0.0.1"},"listen_port":port}));
            let mut out = outbound(spec)?;
            out["tag"] = json!(out_tag);
            outbounds.push(out);
            rules.push(json!({"inbound":[in_tag],"outbound":out_tag}));
            listeners.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
        }
        outbounds.push(json!({"type":"direct","tag":"direct"}));
        let cfg = json!({"log":{"level":"info","timestamp":true},"inbounds":inbounds,"outbounds":outbounds,"route":{"rules":rules,"final":"direct"}});
        aux = Some(slot(
            RuntimeSlot::Aux,
            desired.generation,
            false,
            cfg,
            listeners,
        ));
    }
    let tun = if desired.tun_enabled {
        let cfg = json!({"log":{"level":"info","timestamp":true},"inbounds":[{"type":"tun","tag":"tun-in","interface_name":"nekotui0","address":["172.19.0.1/30"],"mtu":9000,"auto_route":true,"auto_redirect":input.linux_auto_redirect}],"outbounds":[{"type":"socks","tag":"proxy","server":"127.0.0.1","server_port":primary_port},{"type":"direct","tag":"direct"}],"route":{"auto_detect_interface":true,"final":"proxy"}});
        Some(slot(
            RuntimeSlot::Tun,
            desired.generation,
            true,
            cfg,
            vec![],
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
) -> Result<Value, String> {
    let mut proxy = outbound(spec)?;
    proxy["tag"] = json!("proxy");
    let final_out = match profile.mode {
        ProfileMode::Direct => "direct",
        ProfileMode::Block => "block",
        _ => "proxy",
    };
    Ok(
        json!({"log":{"level":"info","timestamp":true},"experimental":{"clash_api":{"external_controller":format!("127.0.0.1:{controller_port}")}},"inbounds":[{"type":"socks","tag":"socks-in","listen":listen.ip().to_string(),"listen_port":listen.port()}],"outbounds":[proxy,{"type":"direct","tag":"direct"},{"type":"block","tag":"block"}],"route":{"auto_detect_interface":true,"final":final_out}}),
    )
}

fn outbound(spec: &ServerSpec) -> Result<Value, String> {
    Ok(match spec {
        ServerSpec::Vless(v) => {
            let mut x = json!({"type":"vless","server":v.endpoint.host,"server_port":v.endpoint.port,"uuid":v.uuid.expose()});
            add_transport_tls(&mut x, &v.transport, &v.tls);
            if let Some(flow) = &v.flow {
                x["flow"] = json!(flow);
            }
            x
        }
        ServerSpec::Vmess(v) => {
            let mut x = json!({"type":"vmess","server":v.endpoint.host,"server_port":v.endpoint.port,"uuid":v.uuid.expose(),"security":v.security.clone().unwrap_or_else(||"auto".into()),"alter_id":v.alter_id});
            add_transport_tls(&mut x, &v.transport, &v.tls);
            x
        }
        ServerSpec::Shadowsocks(v) => {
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
            x
        }
        ServerSpec::Tuic(v) => {
            let mut x = json!({"type":"tuic","server":v.endpoint.host,"server_port":v.endpoint.port,"uuid":v.uuid.expose(),"password":v.password.expose(),"udp_over_stream":v.udp_over_stream});
            add_tls(&mut x, &v.tls);
            if let Some(cc) = &v.congestion_control {
                x["congestion_control"] = json!(cc);
            }
            x
        }
        ServerSpec::Socks(v) => {
            json!({"type":"socks","server":v.endpoint.host,"server_port":v.endpoint.port,"username":v.username.as_ref().map(|s|s.expose()),"password":v.password.as_ref().map(|s|s.expose())})
        }
    })
}
fn add_transport_tls(x: &mut Value, t: &Transport, tls: &neko_domain::TlsOptions) {
    match t {
        Transport::Tcp => {}
        Transport::WebSocket { path, host } => {
            x["transport"] = json!({"type":"ws","path":path,"headers":host.as_ref().map(|h|json!({"Host":h})).unwrap_or(json!({}))})
        }
        Transport::Grpc { service_name } => {
            x["transport"] = json!({"type":"grpc","service_name":service_name})
        }
        Transport::Http { path, host } => {
            x["transport"] = json!({"type":"http","path":path,"host":host})
        }
        Transport::HttpUpgrade { path, host } => {
            x["transport"] = json!({"type":"httpupgrade","path":path,"host":host})
        }
    };
    add_tls(x, tls)
}
fn add_tls(x: &mut Value, tls: &neko_domain::TlsOptions) {
    if tls.mode == TlsMode::Disabled {
        return;
    }
    let mut v = json!({"enabled":true,"server_name":tls.server_name,"insecure":tls.allow_insecure,"alpn":tls.alpn});
    if let Some(fp) = &tls.utls_fingerprint {
        v["utls"] = json!({"enabled":true,"fingerprint":fp});
    }
    if let Some(r) = &tls.reality {
        v["reality"] = json!({"enabled":true,"public_key":r.public_key,"short_id":r.short_id});
    }
    x["tls"] = v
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
