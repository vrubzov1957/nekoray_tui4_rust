use crate::chain::{
    chain_hop_socks, chain_in_inbound, chain_in_rule, mega_in_inbound, mega_in_rule, mega_in_tag,
    set_detour, strip_domain_resolver,
};
use crate::plan::{RuntimePlan, SlotPlan};
use neko_domain::{
    ChainHop, ChainRoute, DesiredRuntime, Endpoint, Profile, ProfileMode, RuleAction, RuleKind,
    RuntimeSlot, ServerId, ServerSpec, SocksVersion, SplitRule, TlsMode, Transport,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
};

pub const TUN_CONTROLLER_OFFSET: u16 = 1;
pub const AUX_CONTROLLER_OFFSET: u16 = 2;
/// The clash controller of the **first** third-level process; each further chain adds one.
///
/// Every process needs its own controller, and the three offsets are distinct so the TUN, the AUX and
/// the first child never collide. The third level may hold several chains, so the offset is a base
/// and the index is added to it.
pub const MEGA_CONTROLLER_OFFSET: u16 = 3;

/// The tag of the encrypted resolver `compile_dns` emits, riding the tunnel's own outbound.
///
/// Named because two places now hand it a name: the DNS rules, and the `resolve` action a bridge needs
/// (`ADR-0164`). A literal in both would be a second spelling of one tag, and a rule that names a tag
/// nobody declared is a config sing-box refuses at start.
const REMOTE_DNS_TAG: &str = "remote";

/// The address strategy every resolver and `resolve` action uses, in one place.
const DNS_STRATEGY: &str = "prefer_ipv4";

/// How many answers the core's DNS cache keeps, stated rather than defaulted (iteration 63).
///
/// `dns/client.go` computes `max(options.CacheCapacity, 1024)`, so this cannot *enable* a cache that
/// a configuration has turned off and cannot make it smaller than 1024 — the field is written for the
/// reader, not for the engine. It is worth writing because the `resolve` action (`ADR-0164`) is the
/// first rule in this product that asks the DNS client for an answer per connection, and the next
/// person to touch it must be able to see, in the emitted document, that those answers are cached and
/// that `disable_cache` is not set. A cache-less `resolve` would be one DoH round trip per
/// destination name; `dns: cached` lines at `debug` are how a measurement tells the two apart.
const DNS_CACHE_CAPACITY: u32 = 4096;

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
    /// Interfaces whose traffic must not enter the TUN, for `exclude_interface`.
    ///
    /// Resolved by the caller from [`super::bypass`] and passed in rather than read here, because this
    /// module is a pure function: it never enumerates interfaces and never asks what platform it is
    /// on. **Empty is a normal value** — it is what every platform whose mechanism is not the TUN's own
    /// configuration produces — so an empty list must never be read as an error.
    ///
    /// The list is only ever non-empty on Linux: `sing-box` documents interface rules as Linux-only
    /// and refuses a configuration that uses them elsewhere, which is why the gate lives in
    /// `bypass::tun_exclude_interfaces` and not here.
    pub tun_exclude_interfaces: Vec<String>,
    /// Tunnel-transport endpoints whose traffic must not enter the TUN.
    ///
    /// A WARP sidecar speaks WireGuard/MASQUE from an ordinary socket, and on macOS nothing binds it
    /// to the physical interface — `sockopt.interface` is Linux-only in Xray-core, and the generated
    /// sidecar config sets no `sockopt` at all. With `auto_route` up, the sidecar's packets therefore
    /// enter the TUN, where `process_path` routes them to `direct` and re-originates the flow. **A
    /// session re-originated this way does not survive the round trip**: measured on this machine,
    /// with the endpoint captured the tunnel goes dead — plain traffic times out, the browser fails
    /// at DNS — while every process in the chain reports healthy and the TUN log shows the sidecar's
    /// packet correctly matched and sent `direct`. Excluding the endpoint from the route keeps the
    /// transport out of the TUN altogether, which is the only fix that does not depend on the
    /// re-origination being transparent.
    ///
    /// Filled by the caller from the plan's WARP nodes, because the spec this function receives has
    /// already been bridged to a loopback SOCKS dial and no longer carries the endpoint
    /// (`ADR-0117`). Empty is a normal value and reproduces the pre-fix configuration exactly.
    pub tun_route_exclude_endpoints: Vec<Endpoint>,
    /// The chain route, when intent is on (`CD-01`, `CD-03`).
    ///
    /// `None` is the ordinary mode and must render **byte-for-byte** what it rendered before this
    /// field existed (`R3`): `chain-in` and the `detour` are added only when a route is present. The
    /// route never reaches a config that is not compiled while intent is on, so `S-K` holds (a
    /// restart rebuilds no chain).
    pub chain: Option<ChainRoute>,
    /// The AUX nodes whose plan entry is a **bridge to a sidecar** this process owns — a `WGx`/`MASQUEx`
    /// node (`ADR-0117`). In chain mode these carry no `detour`: the hop is the sidecar's own dial
    /// (`CD-04`), and a `detour` on the bridge would route its loopback dial through the Primary.
    ///
    /// Produced by the control layer, which is where the bridge is made and the only place that
    /// knows a spec was replaced with a synthetic SOCKS dial. Empty is a normal value and reproduces
    /// the ordinary configuration exactly.
    pub sidecar_nodes: Vec<ServerId>,
    /// The **internal** loopback port each third-level child enters its parent AUX through
    /// (`ADR-0240`), keyed by the child's public `308n` port.
    ///
    /// Allocated by the coordinator rather than here: the choice needs a liveness probe and has to
    /// survive across applies (a different number would restart the parent), and this module is a
    /// pure function. Empty is a normal value — an ordinary plan has no third level.
    pub mega_in_ports: HashMap<u16, u16>,
}

pub fn compile_plan(input: &CompileInput) -> Result<RuntimePlan, String> {
    let desired = input.desired.clone().normalize().map_err(str::to_string)?;
    if !desired.socks_enabled {
        return Ok(RuntimePlan {
            generation: desired.generation,
            ..RuntimePlan::default()
        });
    }
    validate_split_rule_capabilities(&input.split_rules)?;
    // The TUN bridge is a function of the block base, never a constant (`P0.2`, `ADR-0132`). The
    // base is `primary_preferred_port`, the configured `socks_port` the caller passes in.
    let tun_bridge = neko_domain::tun_bridge_port(input.primary_preferred_port);
    // Where the TUN's one outbound dials (`ADR-0169`). `None` is the Primary, and the listener is the
    // bridge above; `Some(port)` is an AUX channel's **own** SOCKS listener, which needs no bridge:
    // the AUX process carries no split rules and its one route rule is "this inbound → this outbound"
    // (`compile_aux`), so its port already means exactly what `tun-bridge-in` means on the Primary.
    let tun_aux = desired.tun_aux_target();
    // A Primary TUN's bridge inbound is built into the Primary's config, so a tunnel with no Primary
    // would be a capture whose exit has no listener. Refuse rather than emit that plan. An AUX TUN
    // has its own listener and therefore needs no Primary at all — the AUX-only runtime is a state
    // this product already represents (`DesiredRuntime::normalize`).
    if desired.tun_enabled && tun_aux.is_none() && !desired.has_primary() {
        return Err("TUN requires a Primary connection".into());
    }

    // The Primary is optional. `normalize` above guarantees it is at most one and, when present, at
    // index 0 — but it is looked up by the role flag so an AUX-only set renders no Primary slot
    // rather than building one from a connection that never asked to be it.
    let chain = input.chain.as_ref();
    let primary = if let Some(primary_conn) = desired.primary() {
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
        // `ADR-0169`: the bridge inbound exists **only** for a Primary TUN. An AUX TUN dials that
        // channel's own listener, so leaving the bridge compiled would be a second, silent claim
        // about where the tunnel exits — and a port bound for nothing.
        let bridge_port = if desired.tun_enabled && tun_aux.is_none() {
            Some(tun_bridge)
        } else {
            None
        };
        // A WARP node is a **SOCKS dial to its own sidecar** (`ADR-0117`), and that sidecar resolves a
        // destination *name* with the local resolver before its packets enter the tunnel
        // (`proxy/wireguard/client.go` calls the core DNS client, which is `localdns` unless the
        // sidecar config declares a `dns` block — and it must not: Xray's own DNS transports dial
        // through `internet.DialSystem`, i.e. outside the tunnel). So for a bridge the name has to be
        // resolved **here**, through the tunnel, and the bridge has to be handed an address.
        let primary_is_sidecar = input.sidecar_nodes.contains(&primary_conn.server_id);
        let primary_config = single_config(
            primary_spec,
            primary_addr,
            input.controller_port,
            &input.profile,
            &input.split_rules,
            bridge_port,
            chain,
            primary_is_sidecar,
        )?;
        let mut primary_listeners = vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            primary_port,
        )];
        if let Some(port) = bridge_port {
            primary_listeners.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
        }
        // `chain-in` is a real listener of the Primary process, so the readiness probe must cover it:
        // a Primary that bound 2080 but not the chain entry would otherwise report ready while every
        // AUX is failing (`I5`).
        if let Some(route) = chain {
            primary_listeners.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), route.port));
        }
        Some(slot(
            RuntimeSlot::Primary,
            desired.generation,
            false,
            primary_config,
            primary_listeners,
        ))
    } else {
        None
    };

    let aux = compile_aux(
        &desired,
        &input.specs,
        input.controller_port.saturating_add(AUX_CONTROLLER_OFFSET),
        chain,
        &input.sidecar_nodes,
        &input.mega_in_ports,
    )?;
    // The third level is compiled only with a route: without a session there is no `chain-in` for the
    // AUX to hop through, and `normalize` has already removed every child. The two barriers are
    // deliberate (`ADR-0240`): a child that survived here would start as a direct listener.
    let mega = compile_mega(
        &desired,
        &input.specs,
        input.controller_port,
        chain,
        &input.sidecar_nodes,
        &input.mega_in_ports,
    )?;
    let tun = if desired.tun_enabled {
        // The one listener the TUN's outbound dials: the Primary's bridge, or the AUX channel's own
        // SOCKS port (`ADR-0169`). Everything else about the capture — the route rules, the DNS, the
        // process exclusions, the platform fields — is the same for both targets, which is what makes
        // this a change of *where* the TUN exits rather than of what it does.
        let upstream_port = tun_aux.unwrap_or(tun_bridge);
        Some(slot(
            RuntimeSlot::Tun,
            desired.generation,
            true,
            tun_config(
                &input.profile,
                &input.split_rules,
                input.controller_port.saturating_add(TUN_CONTROLLER_OFFSET),
                input.linux_auto_redirect,
                upstream_port,
                &input.runtime_process_paths,
                &TunExclusions {
                    interfaces: &input.tun_exclude_interfaces,
                    endpoints: &input.tun_route_exclude_endpoints,
                },
            )?,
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
        mega,
    })
}

/// The sing-box config a **measurement** runs (`§11.1`'s golden list names the test config).
///
/// Public rather than crate-private for one reason: the golden test that proves chain mode leaves it
/// byte-for-byte alone when it is off lives in `tests/chain_golden.rs`, and that test can only assert
/// what the product actually emits if it calls the product's own builder. It starts no process and
/// reads no state — it is a pure function over a spec, a port and an optional route.
///
/// # Errors
///
/// When the spec cannot be rendered as a sing-box outbound, or when the route cannot be attached to
/// it. Both are the same class of refusal the plan's own compile makes.
pub fn compile_test_config(
    spec: &ServerSpec,
    listen_port: u16,
    chain: Option<&ChainRoute>,
) -> Result<Value, String> {
    let mut proxy = outbound(spec)?;
    proxy["tag"] = json!("proxy");
    let mut outbounds = vec![proxy];
    // The measurement's chain arm, and it is deliberately the **same three calls** an AUX makes
    // (`CD-03`, `CD-08`): the test config's proxy is the one outbound that dials the measured node, so
    // it takes the hop and loses its own resolver exactly as an AUX proxy does. Two paths that built
    // the same thing by different code would be two places for `S1`'s live half to disagree about.
    if let Some(route) = chain {
        let proxy = outbounds
            .first_mut()
            .ok_or("the test proxy outbound is missing")?;
        strip_domain_resolver(proxy);
        set_detour(proxy).map_err(str::to_owned)?;
        outbounds.push(chain_hop_socks(route.port, route.password.expose()));
    }
    outbounds.push(json!({"type":"direct","tag":"direct"}));
    outbounds.push(json!({"type":"block","tag":"block"}));
    Ok(json!({
        "log":{"level":"warn","timestamp":true},
        "dns":{"servers":[{"type":"local","tag":"direct"}],"final":"direct"},
        "inbounds":[
            {"type":"mixed","tag":"test-in","listen":"127.0.0.1","listen_port":listen_port}
        ],
        "outbounds":outbounds,
        "route":{
            "auto_detect_interface":true,
            "rules":[],
            "final":"proxy",
            "default_domain_resolver":domain_resolver("direct")
        }
    }))
}

/// The `sing-box-lx` sidecar's ordinary-node config.
///
/// This is the one place an ordinary node is rendered on the fork (`ADR-0212`): a SOCKS listener on
/// `listen_port`, one proxy outbound built by the same [`outbound_with`] the plan uses, and — in chain
/// mode — the same `detour` + `chain-hop` pair an AUX carries in every other sidecar. The plan then
/// dials the listener through `synthetic_socks_spec`, exactly as it dials a WARP or AWG sidecar, so
/// the control layer, the port policy, the digest and the sweep are unchanged.
pub(crate) fn lx_sidecar_config(
    spec: &ServerSpec,
    listen_port: u16,
    hop: Option<&ChainHop>,
) -> Result<Value, String> {
    let mut proxy = outbound_with(spec, true)?;
    proxy["tag"] = json!("proxy");
    let mut outbounds = vec![proxy];
    // The same three calls `compile_test_config` makes for a chained measurement (`CD-03`, `CD-08`):
    // the proxy carries the hop, loses its own resolver, and the hop outbound names the Primary's
    // loopback `chain-in`.
    if let Some(hop) = hop {
        let proxy = outbounds
            .first_mut()
            .ok_or("the lx sidecar proxy outbound is missing")?;
        strip_domain_resolver(proxy);
        set_detour(proxy)?;
        outbounds.push(chain_hop_socks(hop.port, hop.password.expose()));
    }
    outbounds.push(json!({"type":"direct","tag":"direct"}));
    outbounds.push(json!({"type":"block","tag":"block"}));
    Ok(json!({
        "log":{"level":"warn","timestamp":true},
        "dns":{"servers":[{"type":"local","tag":"direct"}],"final":"direct"},
        "inbounds":[
            {"type":"mixed","tag":"sidecar-in","listen":"127.0.0.1","listen_port":listen_port}
        ],
        "outbounds":outbounds,
        "route":{
            "auto_detect_interface":true,
            "rules":[],
            "final":"proxy",
            "default_domain_resolver":domain_resolver("direct")
        }
    }))
}

fn single_config(
    spec: &ServerSpec,
    listen: SocketAddr,
    controller_port: u16,
    profile: &Profile,
    split_rules: &[SplitRule],
    tun_bridge_port: Option<u16>,
    chain: Option<&ChainRoute>,
    base_is_sidecar: bool,
) -> Result<Value, String> {
    let mut proxy = outbound(spec)?;
    proxy["tag"] = json!("proxy");
    let mut inbounds = vec![
        json!({"type":"socks","tag":"socks-in","listen":listen.ip().to_string(),"listen_port":listen.port()}),
    ];
    let mut route_rules = Vec::new();
    // `CD-06`: the chain rule stands **first**, before the TUN bridge and every user rule, so no
    // split rule can route a chained AUX request somewhere other than the Primary's own proxy.
    if let Some(route) = chain {
        inbounds.push(chain_in_inbound(route.port, route.password.expose()));
        route_rules.push(chain_in_rule());
    }
    if let Some(port) = tun_bridge_port {
        inbounds.push(
            json!({"type":"socks","tag":"tun-bridge-in","listen":"127.0.0.1","listen_port":port}),
        );
        route_rules.push(json!({"inbound":["tun-bridge-in"],"outbound":"proxy"}));
    }
    // `ADR-0164`: a SOCKS client's destination name is resolved **through the tunnel** when the
    // outbound is a bridge to a sidecar this process owns. The sidecar cannot resolve it: it either
    // asks the local resolver before the packet enters the tunnel (poisoned names, `NXDOMAIN`) or it
    // would have to send its own DNS outside the tunnel. `remote` is the DoH server `compile_dns`
    // already emits, whose `detour` is this very outbound; its address is the literal `1.1.1.1`, so
    // the lookup cannot recurse into itself.
    //
    // The rule stands before the user rules because a matching rule ends route evaluation; it is a
    // **non-terminating** action, so a user's `domain` rule after it still matches by name — measured
    // on the pinned 1.14.3 (`router: resolved […]` then `match[1] domain=… => reject`). It is scoped to
    // `socks-in` so the TUN bridge (which already resolves through `hijack-dns`) and, above all,
    // `chain-in` — a chained AUX's name belongs to the hop (`CD-08`) — are untouched.
    if base_is_sidecar {
        route_rules.push(json!({
            "inbound":["socks-in"],
            "action":"resolve",
            "server":REMOTE_DNS_TAG,
            "strategy":DNS_STRATEGY
        }));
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
        "route":{
            "auto_detect_interface":true,
            "find_process":true,
            "rules":route_rules,
            "final":final_out,
            "default_domain_resolver":domain_resolver("direct")
        }
    }))
}

fn compile_aux(
    desired: &DesiredRuntime,
    specs: &HashMap<ServerId, ServerSpec>,
    controller_port: u16,
    chain: Option<&ChainRoute>,
    sidecar_nodes: &[ServerId],
    mega_in_ports: &HashMap<u16, u16>,
) -> Result<Option<SlotPlan>, String> {
    // The AUX channels are the non-Primary members, read by role rather than by position: with the
    // Primary held zero or one times, `.skip(1)` would drop a real AUX channel on an AUX-only set.
    let aux = desired.aux().collect::<Vec<_>>();
    if aux.is_empty() {
        return Ok(None);
    }
    let mut inbounds = Vec::new();
    let mut outbounds = Vec::new();
    let mut rules = Vec::new();
    // `ADR-0164`: one resolver per AUX that is a bridge to a sidecar this process owns, and one
    // `resolve` rule that stands before that AUX's own route rule. The two are collected separately so
    // the ordinary AUX config keeps the exact shape it has always had — no server, no rule, `final`
    // still `local`.
    let mut resolve_rules = Vec::new();
    let mut dns_servers = vec![json!({"type":"local","tag":"local"})];
    let mut listeners = Vec::new();
    // Whether any AUX actually dials through the hop. When every AUX is a sidecar bridge, the
    // `chain-hop` outbound would be declared and never used.
    let mut any_chained = false;
    for (idx, conn) in aux.into_iter().enumerate() {
        let spec = specs
            .get(&conn.server_id)
            .ok_or("AUX server spec is missing")?;
        let port = conn.socks_port.ok_or("AUX SOCKS port was not allocated")?;
        let in_tag = format!("aux-socks-in-{}", idx + 1);
        let out_tag = format!("aux-proxy-{}", idx + 1);
        inbounds.push(json!({"type":"socks","tag":in_tag,"listen":if conn.share_lan{"0.0.0.0"}else{"127.0.0.1"},"listen_port":port}));
        let mut out = outbound(spec)?;
        out["tag"] = json!(out_tag);
        out["domain_resolver"] = domain_resolver("local");
        // `CD-04`: an AUX whose entry is a bridge to a sidecar this process owns (`WGx`/`MASQUEx`) carries
        // no chain keys. Its WireGuard UDP is the sidecar's own dial, and a `detour` here would send
        // that loopback dial through the Primary and back. The hop lives in the sidecar's config
        // instead (`xray_wg::render`).
        if chain.is_some() && !sidecar_nodes.contains(&conn.server_id) {
            // `CD-08`: the proxy's own server name must not be resolved on the local resolver before
            // the dial, or the lookup leaves the machine outside the chain. The key is removed, not
            // changed; the value above stays for the ordinary (non-chain) path, which is not passed
            // through here.
            strip_domain_resolver(&mut out);
            // `CD-03`: the AUX's proxy dials the Primary's `chain-in` and then the node. The `detour`
            // names the hop outbound; the AUX itself stays a separate process.
            set_detour(&mut out).map_err(str::to_owned)?;
            any_chained = true;
        }
        // A sidecar bridge cannot resolve a destination name remotely: Xray's `wireguard` outbound
        // asks the local resolver before the packet enters the tunnel (see `compile_plan`'s note and
        // `ADR-0164`). So this AUX resolves the name itself, through **its own** tunnel: the resolver's
        // `detour` is the bridge outbound, whose destination is a literal address, so the lookup cannot
        // recurse. A chained sidecar bridge is no exception — its hop lives inside the sidecar's config
        // (`CD-04`), so the same detour rides the chain and the name never leaves the tunnel.
        if sidecar_nodes.contains(&conn.server_id) {
            let resolver_tag = format!("aux-remote-{}", idx + 1);
            dns_servers.push(remote_doh(&resolver_tag, &out_tag));
            resolve_rules.push(json!({
                "inbound":[in_tag.clone()],
                "action":"resolve",
                "server":resolver_tag,
                "strategy":DNS_STRATEGY
            }));
        }
        outbounds.push(out);
        // `ADR-0240`: every child of **this** channel enters through its own `mega-in` on loopback
        // and leaves through this AUX's own outbound — the one that already carries the hop into the
        // Primary. One inbound and one rule per child, before the AUX's own rule so the chain rules
        // stay together (`CD-06`).
        let mut children = desired
            .mega()
            .filter(|child| child.parent_port == Some(port))
            .collect::<Vec<_>>();
        children.sort_by_key(|child| child.socks_port);
        for child in children {
            let route = chain.ok_or("a third-level member requires chain intent")?;
            let child_port = child
                .socks_port
                .ok_or("third-level SOCKS port was not allocated")?;
            let mega_in = *mega_in_ports
                .get(&child_port)
                .ok_or("the mega-in port was not allocated")?;
            let tag = mega_in_tag(child_port);
            inbounds.push(mega_in_inbound(&tag, mega_in, route.password.expose()));
            rules.push(mega_in_rule(&tag, &out_tag));
            listeners.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), mega_in));
        }
        rules.push(json!({"inbound":[in_tag],"outbound":out_tag}));
        listeners.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
    }
    // One hop outbound serves every AUX that dials through it: they all dial the same `chain-in` with
    // the same session credentials (`CD-03`). Declared only when at least one AUX uses it.
    if let Some(route) = chain
        && any_chained
    {
        outbounds.push(chain_hop_socks(route.port, route.password.expose()));
    }
    outbounds.push(json!({"type":"direct","tag":"direct"}));
    resolve_rules.extend(rules);
    let config = json!({
        "log":{"level":"info","timestamp":true},
        "dns":{"servers":dns_servers,"final":"local","cache_capacity":DNS_CACHE_CAPACITY},
        "experimental":{"clash_api":{"external_controller":format!("127.0.0.1:{controller_port}")}},
        "inbounds":inbounds,
        "outbounds":outbounds,
        "route":{
            "auto_detect_interface":true,
            "find_process":true,
            "rules":resolve_rules,
            "final":"direct",
            "default_domain_resolver":domain_resolver("local")
        }
    });
    Ok(Some(slot(
        RuntimeSlot::Aux,
        desired.generation,
        false,
        config,
        listeners,
    )))
}

/// One process per **third-level** chain (`ADR-0240`).
///
/// The shape is `compile_aux`'s for a single member, one level down: a SOCKS listener on the child's
/// public port, the node's own outbound carrying a `detour` to a `chain-hop`, and that hop aimed at
/// the **parent AUX's** `mega-in`. The only differences are the hop's target and the fact that this
/// process carries exactly one chain — which is why a failure here can be reported without touching
/// the two-level chain.
///
/// # Why a sidecar-backed child is refused
///
/// An Xray/`sing-box-lx`/WARP exit is bridged by the control layer to a loopback SOCKS sidecar, and
/// that sidecar is what dials the node. For a third level the sidecar's dial has to pass through the
/// parent's `mega-in` too, which means the control layer has to know the internal port — the same
/// handoff an AUX sidecar already gets for `chain-in`. Until that is wired (iteration 91), such a
/// child would dial its node **directly**, outside the chain. Refusing is the only answer that cannot
/// leak traffic.
fn compile_mega(
    desired: &DesiredRuntime,
    specs: &HashMap<ServerId, ServerSpec>,
    controller_port: u16,
    chain: Option<&ChainRoute>,
    sidecar_nodes: &[ServerId],
    mega_in_ports: &HashMap<u16, u16>,
) -> Result<Vec<SlotPlan>, String> {
    let Some(route) = chain else {
        // No session, no third level (`R2`). `normalize` has removed the members already; returning
        // empty here is the second barrier, for a caller that compiled a plan without normalising.
        return Ok(Vec::new());
    };
    let mut slots = Vec::new();
    for (index, child) in desired.mega().enumerate() {
        let child_port = child
            .socks_port
            .ok_or("third-level SOCKS port was not allocated")?;
        if sidecar_nodes.contains(&child.server_id) {
            return Err(format!(
                "the third-level node on port {child_port} is carried by a sidecar; its hop into \
                 the parent AUX is not wired yet (ADR-0240)"
            ));
        }
        let mega_in = *mega_in_ports
            .get(&child_port)
            .ok_or("the mega-in port was not allocated")?;
        let spec = specs
            .get(&child.server_id)
            .ok_or("third-level server spec is missing")?;
        let mut proxy = outbound(spec)?;
        proxy["tag"] = json!("proxy");
        // `CD-08`'s reason, one level down: the child's node name is dialled through the parent's
        // `mega-in`, so asking the local resolver for it first would take the lookup outside the
        // chain.
        strip_domain_resolver(&mut proxy);
        set_detour(&mut proxy).map_err(str::to_owned)?;
        let listen = if child.share_lan {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        };
        let child_controller = controller_port
            .saturating_add(MEGA_CONTROLLER_OFFSET)
            .saturating_add(u16::try_from(index).unwrap_or(0));
        let config = json!({
            "log":{"level":"info","timestamp":true},
            // The child's own destination names are resolved the way an AUX resolves them (`local`):
            // the chain carries the **connection**, and matching an existing shape is what keeps the
            // measured path the measured path.
            "dns":{"servers":[{"type":"local","tag":"local"}],"final":"local","cache_capacity":DNS_CACHE_CAPACITY},
            "experimental":{"clash_api":{"external_controller":format!("127.0.0.1:{child_controller}")}},
            "inbounds":[{"type":"socks","tag":"auxm-in","listen":listen,"listen_port":child_port}],
            "outbounds":[
                proxy,
                chain_hop_socks(mega_in, route.password.expose()),
                {"type":"direct","tag":"direct"},
                {"type":"block","tag":"block"}
            ],
            "route":{
                "auto_detect_interface":true,
                "rules":[{"inbound":["auxm-in"],"outbound":"proxy"}],
                "final":"direct",
                "default_domain_resolver":domain_resolver("local")
            }
        });
        slots.push(slot(
            RuntimeSlot::Mega,
            desired.generation,
            false,
            config,
            vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), child_port)],
        ));
    }
    Ok(slots)
}

/// What the TUN must **not** capture, in the two vocabularies sing-box accepts for it.
///
/// One value rather than two arguments because the two lists answer one question — "which traffic
/// here is not ours to take?" — and because both are resolved by the caller rather than computed
/// here: the interfaces are Linux-only (`bypass::tun_exclude_interfaces`) and the endpoints are only
/// known before the spec is bridged (`ADR-0117`). Keeping them together is also what stops the pair
/// from growing a third member unnoticed.
struct TunExclusions<'a> {
    /// Interfaces left alone (`exclude_interface`, Linux only). Empty omits the key entirely.
    interfaces: &'a [String],
    /// Tunnel endpoints kept out of the route (`ADR-0120`).
    endpoints: &'a [Endpoint],
}

fn tun_config(
    profile: &Profile,
    split_rules: &[SplitRule],
    controller_port: u16,
    linux_auto_redirect: bool,
    // The loopback listener the capture's one outbound dials: the Primary's `tun-bridge-in`, or an
    // AUX channel's own SOCKS port (`ADR-0169`). The capture does not know which it is, and must not:
    // everything above this line is the same for both.
    upstream_port: u16,
    runtime_process_paths: &[String],
    exclusions: &TunExclusions<'_>,
) -> Result<Value, String> {
    // Infrastructure rules precede user rules. In particular, sing-box processes must never
    // recursively route their own remote sockets back into the TUN.
    let mut rules = vec![json!({"inbound":["tun-in"],"network":"icmp","outbound":"direct"})];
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
        "type":"tun","tag":"tun-in","address":["172.19.0.1/30"],"mtu":9000,
        "auto_route":true,"strict_route":true,
        "route_exclude_address":tun_route_exclusions(exclusions.endpoints)?
    });
    // The edge container's traffic must not be captured, and a TUN that captures it terminates the
    // connection — which discards the desync the container applied to it (`bypass`'s module docs).
    // An empty list is how a platform that cannot express this says so, and it is why the key is
    // omitted rather than written empty: `sing-box` rejects interface rules off Linux, so the absence
    // of the key is the only shape that starts everywhere.
    if !exclusions.interfaces.is_empty() {
        tun_inbound["exclude_interface"] = json!(exclusions.interfaces);
    }
    apply_tun_platform_fields(&mut tun_inbound, std::env::consts::OS, linux_auto_redirect);
    Ok(json!({
        "log":{"level":"info","timestamp":true},
        "dns":compile_dns(split_rules, profile),
        "experimental":{"clash_api":{"external_controller":format!("127.0.0.1:{controller_port}")}},
        "inbounds":[tun_inbound],
        "outbounds":[
            {"type":"socks","tag":"proxy","server":"127.0.0.1","server_port":upstream_port,"version":"5"},
            {"type":"direct","tag":"direct"},{"type":"block","tag":"block"}
        ],
        "route":{
            "auto_detect_interface":true,
            "find_process":true,
            "rules":rules,
            "final":profile_final(profile),
            "default_domain_resolver":domain_resolver("direct")
        }
    }))
}

fn apply_tun_platform_fields(inbound: &mut Value, os: &str, linux_auto_redirect: bool) {
    // macOS only accepts utun-style names for this backend. Both the Go reference and Throne let
    // sing-box allocate the device there instead of forcing a Linux-style interface name.
    if os != "macos" {
        inbound["interface_name"] = json!("nekotui0");
        inbound["stack"] = json!("system");
    }
    if os == "linux" {
        inbound["auto_redirect"] = json!(linux_auto_redirect);
    }
}

/// The TUN's `route_exclude_address`: the fixed LAN/reserved set, then the plan's tunnel endpoints.
///
/// The fixed part preserves access to normal LAN/link-local/multicast networks while reserving the
/// configured 172.19.0.1/30 TUN subnet itself. 172.16/12 is split around 172.19.0.0/30 so the TUN
/// network is not accidentally excluded from its own route.
///
/// The endpoints go last, sorted, and the fixed list is left in its own order so that a plan with no
/// WARP node renders byte-for-byte what it rendered before this argument existed.
///
/// # Errors
///
/// When an endpoint is not an IP address. It has to be a static prefix to become a route, and a host
/// name would silently leave the transport inside the TUN — which is the failure this list exists to
/// prevent. `ADR-0102` already fixes an endpoint as `IP:port`, so this only fires on a row that
/// violates that, and it is better to refuse the plan than to hand the machine a dead tunnel.
fn tun_route_exclusions(exclude_endpoints: &[Endpoint]) -> Result<Vec<String>, String> {
    let mut exclusions: Vec<String> = [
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
    .into_iter()
    .map(str::to_owned)
    .collect();
    let mut endpoints: Vec<String> = Vec::new();
    for endpoint in exclude_endpoints {
        let host = endpoint.host.trim();
        let address: IpAddr = host.parse().map_err(|_| {
            format!(
                "the tunnel endpoint {host:?} must be an IP address to be kept out of the TUN's \
                 route; a host name cannot be excluded statically"
            )
        })?;
        let prefix = match address {
            IpAddr::V4(_) => format!("{address}/32"),
            IpAddr::V6(_) => format!("{address}/128"),
        };
        if !exclusions.contains(&prefix) && !endpoints.contains(&prefix) {
            endpoints.push(prefix);
        }
    }
    endpoints.sort_unstable();
    exclusions.append(&mut endpoints);
    Ok(exclusions)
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

fn validate_split_rule_capabilities(split_rules: &[SplitRule]) -> Result<(), String> {
    if let Some(rule) = split_rules
        .iter()
        .find(|rule| rule.enabled && matches!(rule.kind, RuleKind::Geosite | RuleKind::GeoIp))
    {
        return Err(format!(
            "split rule {:?} uses legacy GeoIP/Geosite matching removed from sing-box 1.12; pinned sing-box 1.13 requires rule-set migration before this rule can be applied",
            rule.kind
        ));
    }
    Ok(())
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
        RuleKind::Geosite | RuleKind::GeoIp => return None,
    };
    map.insert(key.into(), val);
    Some(Value::Object(map))
}

fn compile_dns(split_rules: &[SplitRule], profile: &Profile) -> Value {
    let mut rules = vec![json!({
        "domain_suffix":[".local",".lan",".home",".home.arpa"],
        "domain_regex":[r"^[^.]+\.?$"],
        "action":"route",
        "server":"local"
    })];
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
            {"type":"local","tag":"local"},
            {"type":"local","tag":"direct"},
            remote_doh(REMOTE_DNS_TAG, "proxy")
        ],
        "rules":rules,
        "final":final_server,
        "cache_capacity":DNS_CACHE_CAPACITY
    })
}

/// An encrypted resolver whose transport is handed to an outbound by tag.
///
/// The address is a **literal** `1.1.1.1` on purpose: a resolver reached by name would need the
/// resolver it is trying to be, and the `detour` would then be the dial that needs the answer. The TLS
/// name is the one Cloudflare's certificate carries.
fn remote_doh(tag: &str, detour: &str) -> Value {
    json!({
        "type":"https",
        "tag":tag,
        "server":"1.1.1.1",
        "server_port":443,
        "path":"/dns-query",
        "detour":detour,
        "tls":{"enabled":true,"server_name":"cloudflare-dns.com"}
    })
}

fn domain_resolver(server: &str) -> Value {
    json!({"server":server,"strategy":DNS_STRATEGY})
}

fn outbound(spec: &ServerSpec) -> Result<Value, String> {
    // The plan's own binary has no XHTTP (`ADR-0212`); only the lx sidecar renders that transport.
    outbound_with(spec, false)
}

/// The same builder with the **lx-only** transports enabled.
///
/// One description of a VLESS/VMess/Trojan outbound serves both engines: the stock plan compiles it
/// with `allow_xhttp = false`, and the `sing-box-lx` sidecar compiles it with `true`. A second
/// Xray-shaped renderer for the sidecar would be a second place for every field to drift, and the
/// two engines already share the schema for every field except the one transport.
fn outbound_with(spec: &ServerSpec, allow_xhttp: bool) -> Result<Value, String> {
    let mut value = match spec {
        ServerSpec::Vless(v) => {
            let mut x = json!({"type":"vless","server":v.endpoint.host,"server_port":v.endpoint.port,"uuid":sing_box_uuid("vless uuid", v.uuid.expose())?});
            add_transport_tls(&mut x, &v.transport, &v.tls, allow_xhttp)?;
            if let Some(flow) = &v.flow {
                x["flow"] = json!(flow);
            }
            if let Some(encryption) = v.encryption_layer() {
                // Stock sing-box rejects the field outright (`unknown field "encryption"`); only
                // the lx outbound builder may emit it (`ADR-0231`).
                if !allow_xhttp {
                    return Err(
                        "vless encryption cannot be rendered by stock sing-box; it requires the \
                         sing-box-lx build"
                            .into(),
                    );
                }
                x["encryption"] = json!(encryption);
            }
            if let Some(packet) = &v.packet_encoding {
                x["packet_encoding"] = json!(packet);
            }
            x
        }
        ServerSpec::Vmess(v) => {
            let mut x = json!({"type":"vmess","server":v.endpoint.host,"server_port":v.endpoint.port,"uuid":sing_box_uuid("vmess uuid", v.uuid.expose())?,"security":v.security.clone().unwrap_or_else(||"auto".into()),"alter_id":v.alter_id});
            add_transport_tls(&mut x, &v.transport, &v.tls, allow_xhttp)?;
            x
        }
        ServerSpec::Shadowsocks(v) => {
            // The stored method keeps whatever spelling the link used; sing-box accepts only the
            // `-ietf-` names, and this is the one place the two vocabularies meet (`ADR-0210`).
            let method = neko_domain::sing_box_shadowsocks_method(&v.method).ok_or_else(|| {
                format!(
                    "unsupported Shadowsocks cipher for sing-box: {}",
                    v.method.trim().to_ascii_lowercase()
                )
            })?;
            let mut x = json!({"type":"shadowsocks","server":v.endpoint.host,"server_port":v.endpoint.port,"method":method,"password":v.password.expose()});
            if let Some(raw_plugin) = v
                .plugin
                .as_deref()
                .map(str::trim)
                .filter(|plugin| !plugin.is_empty())
            {
                let (plugin, inline_opts) = raw_plugin
                    .split_once(';')
                    .map_or((raw_plugin, None), |(plugin, opts)| (plugin, Some(opts)));
                // The same translation the importer applies, from the one place that owns it: a
                // share link says `simple-obfs` for the binary SIP003 calls `obfs-local`, and sing-box
                // accepts only the latter. Doing this here as well as in the normalizer is not
                // duplication — this function is reachable with a spec that never went through the
                // importer (a stored row written by an older build, an edited server), and the failure
                // mode of a name that arrives uncanonicalized is a config sing-box refuses.
                let Some(plugin) = neko_domain::canonical_sip003_plugin(plugin) else {
                    return Err(format!(
                        "unsupported Shadowsocks SIP003 plugin for sing-box: {}",
                        plugin.trim().to_ascii_lowercase()
                    ));
                };
                x["plugin"] = json!(plugin);
                let opts = v
                    .plugin_opts
                    .as_deref()
                    .map(str::trim)
                    .filter(|opts| !opts.is_empty())
                    .or_else(|| inline_opts.map(str::trim).filter(|opts| !opts.is_empty()));
                if let Some(opts) = opts {
                    x["plugin_opts"] = json!(opts);
                }
            }
            x
        }
        ServerSpec::Trojan(v) => {
            let mut x = json!({"type":"trojan","server":v.endpoint.host,"server_port":v.endpoint.port,"password":v.password.expose()});
            add_transport_tls(&mut x, &v.transport, &v.tls, allow_xhttp)?;
            x
        }
        ServerSpec::Hysteria2(v) => {
            let mut x = json!({"type":"hysteria2","server":v.endpoint.host,"server_port":v.endpoint.port,"password":v.password.expose()});
            // Hysteria share-link pinSHA256 is not the same semantic as sing-box's
            // certificate_public_key_sha256. Keep the imported value for round-trip, but do not
            // silently reinterpret it in generated runtime config (reference mapper parity).
            add_tls_with_pin_policy(&mut x, &v.tls, false);
            if let Some(obfs) = &v.obfs {
                x["obfs"] = json!({"type":obfs,"password":v.obfs_password.as_ref().map_or("", neko_domain::SecretString::expose)});
            }
            if let Some(up) = v.up_mbps {
                x["up_mbps"] = json!(up);
            }
            if let Some(down) = v.down_mbps {
                x["down_mbps"] = json!(down);
            }
            if !v.server_ports.is_empty() {
                x["server_ports"] = json!(&v.server_ports);
            }
            if let Some(hop) = &v.hop_interval {
                x["hop_interval"] = json!(hop);
            }
            x
        }
        ServerSpec::Hysteria(v) => {
            let mut x = json!({"type":"hysteria","server":v.endpoint.host,"server_port":v.endpoint.port,"auth_str":v.auth.expose()});
            add_tls(&mut x, &v.tls);
            if let Some(password) = &v.obfs_password {
                x["obfs"] = json!(password.expose());
            }
            if let Some(up) = v.up_mbps {
                x["up_mbps"] = json!(up);
            }
            if let Some(down) = v.down_mbps {
                x["down_mbps"] = json!(down);
            }
            if !v.server_ports.is_empty() {
                x["server_ports"] = json!(&v.server_ports);
            }
            if let Some(hop) = &v.hop_interval {
                x["hop_interval"] = json!(hop);
            }
            x
        }
        ServerSpec::Tuic(v) => {
            let mut x = json!({"type":"tuic","server":v.endpoint.host,"server_port":v.endpoint.port,"uuid":sing_box_uuid("tuic uuid", v.uuid.expose())?,"password":v.password.expose(),"udp_over_stream":v.udp_over_stream});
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
        ServerSpec::Http(v) => {
            let mut x =
                json!({"type":"http","server":v.endpoint.host,"server_port":v.endpoint.port});
            if let Some(username) = &v.username {
                x["username"] = json!(username.expose());
            }
            if let Some(password) = &v.password {
                x["password"] = json!(password.expose());
            }
            add_tls(&mut x, &v.tls);
            x
        }
        ServerSpec::AnyTls(v) => {
            if v.tls.mode == TlsMode::Disabled {
                return Err("anytls outbound requires TLS".into());
            }
            let mut x = json!({
                "type":"anytls",
                "type":"anytls",
                "server":v.endpoint.host,
                "server_port":v.endpoint.port,
                "password":v.password.expose()
            });
            add_tls(&mut x, &v.tls);
            x
        }
        ServerSpec::Naive(v) => {
            let mut x = json!({
                "type":"naive",
                "server":v.endpoint.host,
                "server_port":v.endpoint.port,
                "quic":v.quic
            });
            if let Some(username) = &v.username {
                x["username"] = json!(username.expose());
            }
            if let Some(password) = &v.password {
                x["password"] = json!(password.expose());
            }
            x["tls"] = naive_tls(&v.tls)?;
            x
        }
        // A sidecar node is a **SOCKS dial to its own sidecar** from the plan's point of view
        // (`ADR-0117`, as `ADR-0113` decided; `ADR-0209` adds AmneziaWG to the same shape) — but
        // the dial address is a *start-time* decision over the ordinary AUX pool, and this module
        // is a pure function over the spec: the spec does not carry a sidecar endpoint, so it
        // cannot be read here. The caller bridges the node first —
        // `synthetic_socks_spec(&spec, sidecar_port)` — and compiles **that**; reaching this arm
        // unbridged is a caller bug, refused rather than silently dialled somewhere.
        ServerSpec::Wg(_) | ServerSpec::Awg(_) | ServerSpec::Masque(_) => {
            return Err(
                "a WARP node must be bridged to its sidecar's SOCKS listener before compilation"
                    .to_owned(),
            );
        }
    };
    value["domain_resolver"] = domain_resolver("direct");
    Ok(value)
}

fn sing_box_uuid(label: &str, raw: &str) -> Result<String, String> {
    uuid::Uuid::parse_str(raw.trim())
        .map(|value| value.hyphenated().to_string())
        .map_err(|_| format!("{label} is invalid"))
}

fn add_transport_tls(
    x: &mut Value,
    transport: &Transport,
    tls: &neko_domain::TlsOptions,
    allow_xhttp: bool,
) -> Result<(), String> {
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
            x["transport"] = json!({"type":"grpc","service_name":service_name});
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
        // XHTTP is a Project X transport that only `sing-box-lx` implements (`ADR-0212`). The plan's
        // own binary reaching this arm means the caller skipped the sidecar bridge; falling through
        // would silently emit a raw TCP outbound that cannot connect, so fail closed.
        Transport::Xhttp {
            path,
            host,
            mode,
            extra,
        } => {
            if !allow_xhttp {
                return Err(
                    "xhttp transport cannot be rendered by sing-box; it requires the sing-box-lx \
                     sidecar"
                        .into(),
                );
            }
            let mut xhttp = json!({"type":"xhttp","path":path,"mode":mode.as_str()});
            if let Some(host) = host {
                xhttp["host"] = json!(host);
            }
            if let Some(extra) = extra.as_deref().and_then(xhttp_extra_fields) {
                for (key, value) in extra {
                    xhttp[key] = value;
                }
            }
            x["transport"] = xhttp;
        }
        // The two transports only Xray speaks. A config built for stock sing-box or lx must not
        // pretend to run one: falling through would emit a raw TCP outbound that cannot connect.
        Transport::TcpHttpHeader { .. } => {
            return Err(
                "Xray's TCP HTTP-header transport cannot be rendered by sing-box; the node \
                 requires the Xray sidecar"
                    .into(),
            );
        }
        Transport::Mkcp { .. } => {
            return Err(
                "the mKCP transport cannot be rendered by sing-box; the node requires the Xray \
                 sidecar"
                    .into(),
            );
        }
    }
    add_tls(x, tls);
    Ok(())
}

/// Map the Xray XHTTP `extra` object onto the flat fields `sing-box-lx` exposes.
///
/// The two speak the same wire shape with different envelopes: Xray nests everything under
/// `extra`, lx flattens the fields onto the transport with snake_case names. The corpus object also
/// carries fields neither build has. Returning `None` for an unknown key or an unrepresentable
/// value is deliberate: the documented defaults match lx's v1 shape, and a half-applied `extra`
/// would be a different wire shape from both. Keeping the whole object is better than guessing it.
fn xhttp_extra_fields(raw: &str) -> Option<Vec<(&'static str, Value)>> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let object = value.as_object()?;
    let mut rendered = Vec::new();
    for (key, value) in object {
        if value.is_null() {
            continue;
        }
        match key.as_str() {
            // The string-typed XHTTP options. The corpus stores some of them as JSON numbers; lx
            // decodes those into `string` fields and refuses the config outright.
            "xPaddingBytes"
            | "scMaxEachPostBytes"
            | "scMinPostsIntervalMs"
            | "scStreamUpServerSecs"
            | "uplinkChunkSize"
            | "xPaddingKey"
            | "xPaddingHeader"
            | "xPaddingMethod"
            | "xPaddingPlacement"
            | "uplinkHTTPMethod"
            | "path"
            | "host"
            | "mode" => {
                if let Some(value) = json_as_string(value) {
                    rendered.push((
                        match key.as_str() {
                            "xPaddingBytes" => "x_padding_bytes",
                            "scMaxEachPostBytes" => "sc_max_each_post_bytes",
                            "scMinPostsIntervalMs" => "sc_min_posts_interval_ms",
                            "scStreamUpServerSecs" => "sc_stream_up_server_secs",
                            "uplinkChunkSize" => "uplink_chunk_size",
                            "xPaddingKey" => "x_padding_key",
                            "xPaddingHeader" => "x_padding_header",
                            "xPaddingMethod" => "x_padding_method",
                            "xPaddingPlacement" => "x_padding_placement",
                            "uplinkHTTPMethod" => "uplink_http_method",
                            "path" => "path",
                            "host" => "host",
                            "mode" => "mode",
                            _ => unreachable!(),
                        },
                        value,
                    ));
                }
            }
            "xPaddingObfsMode" | "noGRPCHeader" | "noSSEHeader" => {
                if let Some(value) = value.as_bool() {
                    rendered.push((
                        match key.as_str() {
                            "xPaddingObfsMode" => "x_padding_obfs_mode",
                            "noGRPCHeader" => "no_grpc_header",
                            "noSSEHeader" => "no_sse_header",
                            _ => unreachable!(),
                        },
                        json!(value),
                    ));
                }
            }
            "scMaxConcurrentPosts" | "scMaxBufferedPosts" | "serverMaxHeaderBytes" => {
                if let Some(value) = json_as_int(value) {
                    rendered.push((
                        match key.as_str() {
                            "scMaxConcurrentPosts" => "sc_max_concurrent_posts",
                            "scMaxBufferedPosts" => "sc_max_buffered_posts",
                            "serverMaxHeaderBytes" => "server_max_header_bytes",
                            _ => unreachable!(),
                        },
                        json!(value),
                    ));
                }
            }
            "xmux" => {
                if let Some(value) = xhttp_xmux(value) {
                    rendered.push(("xmux", value));
                }
            }
            "headers" => {
                if value.is_object() {
                    rendered.push(("headers", value.clone()));
                }
            }
            // Everything else (`downloadSettings`, placement details this build does not model)
            // stays out. The documented defaults match lx's v1 wire shape, and applying only the
            // fields the engine has is closer to the link than refusing the whole object.
            _ => {}
        }
    }
    Some(rendered)
}

fn json_as_string(value: &Value) -> Option<Value> {
    match value {
        Value::String(_) => Some(value.clone()),
        Value::Number(number) => Some(Value::String(number_as_engine_string(number))),
        _ => None,
    }
}

/// A JSON number as the string a string-typed engine option expects.
///
/// Formatting a `serde_json::Number` directly gives `"1000000.0"` for a value the corpus wrote as
/// `1000000.0`, and `sing-box-lx` decodes these fields with `strconv.Atoi`: the engine exits at
/// start with `parse sc_max_each_post_bytes: strconv.Atoi: parsing "1000000.0": invalid syntax`,
/// and the row is reported as a node failure for a config we built. An integral value is therefore
/// rendered as an integer; a genuinely fractional one keeps its decimal form, because inventing an
/// integer there would be a different wire shape.
fn number_as_engine_string(number: &serde_json::Number) -> String {
    if let Some(integer) = number.as_i64() {
        return integer.to_string();
    }
    if let Some(integer) = number.as_u64() {
        return integer.to_string();
    }
    match number.as_f64() {
        Some(float) if float.is_finite() && float.fract() == 0.0 => {
            format!("{:0}", float.trunc())
        }
        Some(float) => float.to_string(),
        None => number.to_string(),
    }
}

fn json_as_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64)),
        Value::String(value) => value.trim().parse().ok(),
        _ => None,
    }
}

fn xhttp_xmux(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let mut rendered = serde_json::Map::new();
    for (key, value) in object {
        let mapped = match key.as_str() {
            "maxConcurrency" => "max_concurrency",
            "maxConnections" => "max_connections",
            "cMaxReuseTimes" => "c_max_reuse_times",
            "hMaxRequestTimes" => "h_max_request_times",
            "hMaxReusableSecs" => "h_max_reusable_secs",
            "hKeepAlivePeriod" => "h_keep_alive_period",
            "cMaxLifetimeMs" => "c_max_lifetime_ms",
            _ => continue,
        };
        if let Some(value) = json_as_int(value) {
            rendered.insert(mapped.to_owned(), json!(value));
        }
    }
    (!rendered.is_empty()).then(|| Value::Object(rendered))
}

/// The TLS block a `NaiveProxy` outbound accepts, and nothing else.
///
/// sing-box's `protocol/naive/outbound.go` rejects `insecure`, non-empty `alpn`, uTLS, Reality,
/// pins and version bounds at startup. Emitting them would produce a config that `sing-box check`
/// refuses with a message about a field the user never chose to set here; failing in the compiler
/// names the field and the reason. The normalizer marks such profiles unsupported before they reach
/// this function, so this arm is for a spec written by an older build or edited by hand.
fn naive_tls(tls: &neko_domain::TlsOptions) -> Result<Value, String> {
    if tls.mode == TlsMode::Reality {
        return Err("naive outbound cannot represent Reality".into());
    }
    if tls.allow_insecure {
        return Err("naive outbound cannot represent insecure TLS".into());
    }
    if !tls.alpn.is_empty() {
        return Err("naive outbound cannot represent a custom ALPN list".into());
    }
    if tls.utls_fingerprint.is_some() {
        return Err("naive outbound cannot represent a uTLS fingerprint".into());
    }
    if tls.certificate_pin_sha256.is_some() {
        return Err("naive outbound cannot represent a certificate pin".into());
    }
    let mut value = json!({"enabled":true});
    if let Some(server_name) = tls.server_name.as_deref() {
        value["server_name"] = json!(sing_box_server_name(server_name));
    }
    Ok(value)
}

fn add_tls(x: &mut Value, tls: &neko_domain::TlsOptions) {
    add_tls_with_pin_policy(x, tls, true);
}

fn add_tls_with_pin_policy(x: &mut Value, tls: &neko_domain::TlsOptions, render_pin: bool) {
    if tls.mode == TlsMode::Disabled {
        return;
    }
    let server_name = tls.server_name.as_deref().map(sing_box_server_name);
    let mut value = json!({"enabled":true,"server_name":server_name,"insecure":tls.allow_insecure,"alpn":tls.alpn});
    if let Some(fp) = &tls.utls_fingerprint {
        value["utls"] = json!({"enabled":true,"fingerprint":fp});
    }
    if render_pin && let Some(pin) = &tls.certificate_pin_sha256 {
        value["certificate_public_key_sha256"] = json!([pin]);
    }
    if let Some(reality) = &tls.reality {
        value["reality"] =
            json!({"enabled":true,"public_key":reality.public_key,"short_id":reality.short_id});
    }
    if tls.disable_sni {
        value["disable_sni"] = json!(true);
    }
    if let Some(ech) = &tls.ech {
        let mut block = json!({"enabled":true});
        if let Some(list) = &ech.config_list {
            block["config"] = json!([ech_configs_pem(list)]);
        }
        value["ech"] = block;
    }
    x["tls"] = value;
}

/// The `ECH CONFIGS` PEM block sing-box reads, from the share link's Base64 `ECHConfigList`.
fn ech_configs_pem(config_list: &str) -> String {
    let mut out = String::from("-----BEGIN ECH CONFIGS-----\n");
    for chunk in config_list.as_bytes().chunks(64) {
        // The value is Base64, so every chunk is ASCII and this conversion cannot fail.
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push('\n');
    }
    out.push_str("-----END ECH CONFIGS-----\n");
    out
}

fn sing_box_server_name(raw: &str) -> String {
    let value = raw.trim();
    if let Ok(socket) = value.parse::<std::net::SocketAddr>() {
        return socket.ip().to_string();
    }
    if let Some((host, port)) = value.rsplit_once(':')
        && !host.is_empty()
        && port.parse::<u16>().is_ok()
        && !host.contains(':')
    {
        return host.trim_matches(|ch| matches!(ch, '[' | ']')).to_owned();
    }
    value.to_owned()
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
    use neko_domain::{
        EchConfig, Endpoint, GroupId, HttpProxySpec, Hysteria2Spec, HysteriaSpec, ImportFormat,
        NaiveSpec, ProfileId, RealityOptions, RuleId, SecretString, ShadowsocksSpec, SourceKind,
        SourceMeta, TlsOptions, VlessSpec, XhttpMode,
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
            mega_in_ports: HashMap::new(),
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
            &global_profile(),
            &[],
            None,
            None,
            false,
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

    #[test]
    fn primary_dns_routes_remote_queries_through_proxy() {
        let dns = compile_dns(&[], &global_profile());
        let servers = dns["servers"].as_array().expect("dns servers");
        let remote = servers
            .iter()
            .find(|server| server["tag"] == "remote")
            .expect("remote resolver");
        assert_eq!(remote["type"], "https");
        assert_eq!(remote["detour"], "proxy");
        assert_eq!(remote["tls"]["server_name"], "cloudflare-dns.com");
        assert_eq!(dns["rules"][0]["server"], "local");
        assert_eq!(dns["final"], "remote");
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
            neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
            &["/opt/nekotui/bin/sing-box".into()],
            &NOTHING_EXCLUDED,
        )
        .expect("tun config");
        let route = cfg["route"]["rules"].as_array().expect("rules");
        assert_eq!(route[0]["network"], "icmp");
        assert_eq!(route[1]["outbound"], "direct");
        assert_eq!(route[1]["process_path"][0], "/opt/nekotui/bin/sing-box");
        assert_eq!(route[2]["action"], "sniff");
        assert_eq!(route[3]["action"], "hijack-dns");
        assert_eq!(route[4]["domain"][0], "example.com");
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
        let profile = Profile {
            id: ProfileId::new(),
            name: "p".into(),
            mode: ProfileMode::GlobalProxy,
            selected_group_id: None,
            selected_server_id: None,
            final_outbound: RuleAction::Proxy,
            active: true,
        };
        let with_three = tun_config(
            &profile,
            &[],
            9098,
            true,
            neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
            &[
                "/opt/nekotui/bin/sing-box".into(),
                "/opt/nekotui/bin/xray".into(),
                "/opt/nekotui/bin/nekotui-helper".into(),
            ],
            &NOTHING_EXCLUDED,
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
            &profile,
            &[],
            9098,
            true,
            neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
            &[
                "/opt/nekotui/bin/sing-box".into(),
                "/opt/nekotui/bin/xray".into(),
            ],
            &NOTHING_EXCLUDED,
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
        let profile = Profile {
            id: ProfileId::new(),
            name: "p".into(),
            mode: ProfileMode::GlobalProxy,
            selected_group_id: None,
            selected_server_id: None,
            final_outbound: RuleAction::Proxy,
            active: true,
        };
        let routes = |cfg: &Value| -> Vec<String> {
            cfg["inbounds"][0]["route_exclude_address"]
                .as_array()
                .expect("route_exclude_address")
                .iter()
                .map(|value| value.as_str().expect("a string").to_owned())
                .collect()
        };

        let no_tunnel = tun_config(
            &profile,
            &[],
            9098,
            true,
            neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
            &[],
            &NOTHING_EXCLUDED,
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
            &profile,
            &[],
            9098,
            true,
            neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
            &[],
            &TunExclusions {
                interfaces: &[],
                endpoints: &endpoints,
            },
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
            &profile,
            &[],
            9098,
            true,
            neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
            &[],
            &TunExclusions {
                interfaces: &[],
                endpoints: &named,
            },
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
        let profile = Profile {
            id: ProfileId::new(),
            name: "p".into(),
            mode: ProfileMode::GlobalProxy,
            selected_group_id: None,
            selected_server_id: None,
            final_outbound: RuleAction::Proxy,
            active: true,
        };
        let excluded = vec!["docker0".to_owned(), "br-1a2b3c4d5e6f".to_owned()];
        let with = tun_config(
            &profile,
            &[],
            9098,
            true,
            neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
            &[],
            &TunExclusions {
                interfaces: &excluded,
                endpoints: &[],
            },
        )
        .expect("tun config");
        assert_eq!(with["inbounds"][0]["exclude_interface"][0], "docker0");
        assert_eq!(
            with["inbounds"][0]["exclude_interface"][1],
            "br-1a2b3c4d5e6f"
        );

        let without = tun_config(
            &profile,
            &[],
            9098,
            true,
            neko_domain::ports::TUN_BRIDGE_DEFAULT_PORT,
            &[],
            &NOTHING_EXCLUDED,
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

    #[test]
    fn legacy_geo_rules_fail_closed_for_pinned_sing_box() {
        let profile = Profile {
            id: ProfileId::new(),
            name: "p".into(),
            mode: ProfileMode::RuleBased,
            selected_group_id: None,
            selected_server_id: None,
            final_outbound: RuleAction::Proxy,
            active: true,
        };
        let rule = SplitRule {
            id: RuleId::new(),
            profile_id: profile.id,
            action: RuleAction::Proxy,
            kind: RuleKind::GeoIp,
            value: "private".into(),
            enabled: true,
            sort_order: 0,
        };
        let error =
            validate_split_rule_capabilities(&[rule]).expect_err("legacy GeoIP must fail closed");
        assert!(error.contains("rule-set migration"));
    }

    // ── The TUN's exit (`ADR-0169`) ─────────────────────────────────────────────────────────────

    /// One Primary and one ordinary AUX, with the TUN exiting through the AUX on `2081`.
    ///
    /// The shape the whole decision is about: the capture is unchanged, only the listener its one
    /// outbound dials moves — from the Primary's dedicated bridge to the AUX channel's own port.
    fn plan_with_primary_and_aux_tun() -> RuntimePlan {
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
            mega_in_ports: HashMap::new(),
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
            mega_in_ports: HashMap::new(),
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
            mega_in_ports,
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
            mega_in_ports: HashMap::new(),
        };
        let error = compile_plan(&input).expect_err("a Primary TUN needs a Primary");
        assert!(
            error.contains("TUN requires a Primary connection"),
            "the refusal has to name the reason: {error}"
        );
    }
}
