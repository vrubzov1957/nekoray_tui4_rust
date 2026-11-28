use crate::chain::{
    chain_hop_socks, chain_in_inbound, chain_in_rule, mega_in_inbound, mega_in_rule, mega_in_tag,
    set_detour, strip_domain_resolver,
};
use crate::plan::{RuntimePlan, SlotPlan};
use neko_domain::{
    ChainHop, ChainRoute, DesiredRuntime, Endpoint, Profile, RuntimeSlot, ServerId, ServerSpec,
    SocksVersion, SplitRule, TlsMode, Transport,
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

/// The tag of the encrypted resolver `plain_dns` emits, riding the tunnel's own outbound.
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
    /// The nodes whose plan entry is a **bridge to a sidecar** this process owns — a `WGx`/`MASQUEx`
    /// node (`ADR-0117`), or any AUX/third-level node whose stored backend needs Xray or
    /// `sing-box-lx` (`ADR-0210`, `ADR-0212`). In chain mode these carry no `detour`: the hop is the
    /// sidecar's own dial (`CD-04`, `ADR-0248`), and a `detour` on the bridge would route its
    /// loopback dial through the chain and back.
    ///
    /// Produced by the control layer, which is where the bridge is made and the only place that
    /// knows a spec was replaced with a synthetic SOCKS dial. Empty is a normal value and reproduces
    /// the ordinary configuration exactly.
    pub sidecar_nodes: Vec<ServerId>,
    /// Bridge nodes whose engine **forwards** a destination name to its far side instead of resolving
    /// it locally (`ADR-0251`).
    ///
    /// `sidecar_nodes` answers "the plan dials a loopback bridge". This answers the other half:
    /// "the sidecar will hand the name to the remote endpoint". A `mieru` sidecar does, so
    /// `sing-box` must **not** add the `action:"resolve"` rule `ADR-0164` needs for WireGuard/MASQUE
    /// bridges — that rule would resolve the name through DoH before the profile sees it, losing the
    /// remote resolver's geo/split-DNS and adding a round trip. Empty is a normal value and
    /// reproduces the pre-`mieru` configuration exactly.
    pub name_forwarding_sidecars: Vec<ServerId>,
    /// The **internal** loopback port each third-level child enters its parent AUX through
    /// (`ADR-0240`), keyed by the child's public `308n` port.
    ///
    /// Allocated by the coordinator rather than here: the choice needs a liveness probe and has to
    /// survive across applies (a different number would restart the parent), and this module is a
    /// pure function. Empty is a normal value — an ordinary plan has no third level.
    pub mega_in_ports: HashMap<u16, u16>,
    /// The **private** loopback entry every channel owns, keyed by its public SOCKS port
    /// (`ADR-0247`).
    ///
    /// A shuffle rule is a redirect for traffic that reached the router from outside; the hop it
    /// makes must therefore not re-enter a listener that applies the table. `to-<port>` dials this
    /// entry instead of the public listener, and the entry has exactly one rule — this channel's own
    /// upstream. That is what makes "shuffled at most once" a property of the configuration rather
    /// than of the order the rules happen to be in: even a rule that names its own listener lands
    /// here and stops instead of recursing. The ports are loopback-only, allocated and remembered by
    /// the coordinator (a changing number restarts the channel), and invisible to the user.
    ///
    /// Empty is a normal value: a plan with no emitted rule needs no entry, and the tests that only
    /// pin the pre-router shape pass no map so `to-<port>` still dials the public port.
    pub shuffle_in_ports: HashMap<u16, u16>,
}

pub fn compile_plan(input: &CompileInput) -> Result<RuntimePlan, String> {
    let desired = input.desired.clone().normalize().map_err(str::to_string)?;
    if !desired.socks_enabled {
        return Ok(RuntimePlan {
            generation: desired.generation,
            ..RuntimePlan::default()
        });
    }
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
    // The channel a Primary TUN rides is the **Primary's own public port**, not the bridge listener
    // it dials (`ADR-0247`): the router is assigned to client-facing channels, and the bridge is an
    // implementation detail between two of our processes.
    let primary_channel_port = desired
        .primary()
        .and_then(|conn| conn.socks_port)
        .unwrap_or(input.primary_preferred_port);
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
        // `ADR-0251`: a bridge that forwards the name must not also be pre-resolved here.
        let primary_resolves_locally = primary_is_sidecar
            && !input
                .name_forwarding_sidecars
                .contains(&primary_conn.server_id);
        let primary_routed = input.profile.serves(primary_port);
        let primary_shuffle_in = input.shuffle_in_ports.get(&primary_port).copied();
        let primary_config = single_config(
            primary_spec,
            primary_addr,
            input.controller_port,
            &input.split_rules,
            primary_shuffle_in,
            &input.shuffle_in_ports,
            bridge_port,
            chain,
            primary_resolves_locally,
            primary_routed,
        )?;
        let mut primary_listeners = vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            primary_port,
        )];
        if let Some(port) = bridge_port {
            primary_listeners.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
        }
        // The private shuffle entry is a real listener of this process too, so the readiness probe
        // must cover it: a Primary that is ready to shuffle but not ready to receive its own hop
        // would fail every redirected flow with a connection refused (`ADR-0247`).
        if let Some(port) = primary_shuffle_in {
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
        &input.name_forwarding_sidecars,
        &input.mega_in_ports,
        &input.shuffle_in_ports,
        &input.profile,
        &input.split_rules,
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
        &input.shuffle_in_ports,
        &input.profile,
        &input.split_rules,
    )?;
    let tun = if desired.tun_enabled {
        // The one listener the TUN's outbound dials: the Primary's bridge, or the AUX channel's own
        // SOCKS port (`ADR-0169`). Everything else about the capture — the route rules, the DNS, the
        // process exclusions, the platform fields — is the same for both targets, which is what makes
        // this a change of *where* the TUN exits rather than of what it does.
        let upstream_port = tun_aux.unwrap_or(tun_bridge);
        // Which channel the capture actually exits through is what the router serves: the AUX's own
        // public port, or the Primary's. `upstream_port` may be the bridge, which no router names.
        let tun_router_port = tun_aux.unwrap_or(primary_channel_port);
        Some(slot(
            RuntimeSlot::Tun,
            desired.generation,
            true,
            tun_config(
                &input.split_rules,
                &input.shuffle_in_ports,
                input.controller_port.saturating_add(TUN_CONTROLLER_OFFSET),
                input.linux_auto_redirect,
                upstream_port,
                &input.runtime_process_paths,
                &TunExclusions {
                    interfaces: &input.tun_exclude_interfaces,
                    endpoints: &input.tun_route_exclude_endpoints,
                },
                input.profile.serves(tun_router_port),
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

#[allow(clippy::too_many_arguments)]
fn single_config(
    spec: &ServerSpec,
    listen: SocketAddr,
    controller_port: u16,
    split_rules: &[SplitRule],
    shuffle_in: Option<u16>,
    shuffle_in_ports: &HashMap<u16, u16>,
    tun_bridge_port: Option<u16>,
    chain: Option<&ChainRoute>,
    base_resolves_locally: bool,
    routed: bool,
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
    // `ADR-0247`: the private entry a shuffle rule dials. It is loopback-only, has no table, and
    // exists whether or not this channel is served — a rule may name an active channel the router
    // does not shuffle. It is the reason a self-target cannot recurse.
    if let Some((inbound, rule)) = shuffle_inbound("shuffle-in", shuffle_in, "proxy") {
        inbounds.push(inbound);
        route_rules.push(rule);
    }
    // `ADR-0164`: a SOCKS client's destination name is resolved **through the tunnel** when the
    // outbound is a bridge to a sidecar this process owns. The sidecar cannot resolve it: it either
    // asks the local resolver before the packet enters the tunnel (poisoned names, `NXDOMAIN`) or it
    // would have to send its own DNS outside the tunnel. `remote` is the DoH server `plain_dns`
    // already emits, whose `detour` is this very outbound; its address is the literal `1.1.1.1`, so
    // the lookup cannot recurse into itself.
    //
    // The rule stands before the user rules because a matching rule ends route evaluation; it is a
    // **non-terminating** action, so a user's `domain` rule after it still matches by name — measured
    // on the pinned 1.14.3 (`router: resolved […]` then `match[1] domain=… => reject`). It is scoped to
    // `socks-in` and the private shuffle entry so the TUN bridge (which already resolves through
    // `hijack-dns`) and, above all, `chain-in` — a chained AUX's name belongs to the hop (`CD-08`) —
    // are untouched. The private entry needs it too: a shuffle hop may name this sidecar channel, and
    // the entry's one rule is the same sidecar dial, so without the resolve the name would reach the
    // sidecar unresolved (`ADR-0164`).
    if base_resolves_locally {
        let mut inbounds = vec!["socks-in"];
        if shuffle_in.is_some() {
            inbounds.push("shuffle-in");
        }
        route_rules.push(json!({
            "inbound":inbounds,
            "action":"resolve",
            "server":REMOTE_DNS_TAG,
            "strategy":DNS_STRATEGY
        }));
    }
    let target_ports = if routed {
        shuffle_targets(split_rules)
    } else {
        std::collections::BTreeSet::new()
    };
    // `ADR-0247`: a router that does not serve this port applies nothing. The listener still forwards
    // to its own upstream — a client that dialled the SOCKS port asked for that node — and a served
    // one forwards to its own upstream too unless a shuffle rule matches. There is no default target
    // any more: `final` is always this channel's node.
    if routed {
        route_rules.extend(compile_route_rules_scoped(
            split_rules,
            "socks-in",
            listen.port(),
        ));
    }
    let dns = plain_dns();
    let mut outbounds = vec![
        proxy,
        json!({"type":"direct","tag":"direct"}),
        json!({"type":"block","tag":"block"}),
    ];
    outbounds.extend(target_outbounds(&target_ports, shuffle_in_ports));
    Ok(json!({
        "log":{"level":"info","timestamp":true},
        "dns":dns,
        "experimental":{"clash_api":{"external_controller":format!("127.0.0.1:{controller_port}")}},
        "inbounds":inbounds,
        "outbounds":outbounds,
        "route":{
            "auto_detect_interface":true,
            "find_process":true,
            "rules":route_rules,
            "final":"proxy",
            "default_domain_resolver":domain_resolver("direct")
        }
    }))
}

/// The resolver of a channel the router does not serve (`ADR-0247`).
///
/// "The router does not apply" is about the router's **rules**, not about the transport: the
/// channel keeps resolving through its own tunnel exactly as it did before the router existed. `final: remote` is the load-bearing part. The TUN plane answers hijacked queries from
/// this block, and `local` would hand them to the system resolver on the physical interface — the
/// leak `ADR-0164` exists to prevent. A SOCKS listener forwards a client's destination name inside
/// the proxy protocol, so this block mostly serves the TUN and the sidecar `resolve` action.
///
/// The `direct` server is declared even though no rule of this shape selects it: a Primary that is a
/// bridge to its own sidecar still carries `ADR-0164`'s `resolve` action, and a rule that names a
/// server the `dns` block does not declare is a config sing-box refuses to load.
fn plain_dns() -> Value {
    json!({
        "servers":[
            {"type":"local","tag":"local"},
            {"type":"local","tag":"direct"},
            remote_doh(REMOTE_DNS_TAG, "proxy")
        ],
        "final":"remote",
        "cache_capacity":DNS_CACHE_CAPACITY
    })
}

#[allow(clippy::too_many_arguments)]
fn compile_aux(
    desired: &DesiredRuntime,
    specs: &HashMap<ServerId, ServerSpec>,
    controller_port: u16,
    chain: Option<&ChainRoute>,
    sidecar_nodes: &[ServerId],
    name_forwarding_sidecars: &[ServerId],
    mega_in_ports: &HashMap<u16, u16>,
    shuffle_in_ports: &HashMap<u16, u16>,
    profile: &Profile,
    split_rules: &[SplitRule],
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
    // Every local SOCKS port an emitted shuffle rule names (`ADR-0247`).
    let mut routed_targets = std::collections::BTreeSet::new();
    for (idx, conn) in aux.into_iter().enumerate() {
        let spec = specs
            .get(&conn.server_id)
            .ok_or("AUX server spec is missing")?;
        let port = conn.socks_port.ok_or("AUX SOCKS port was not allocated")?;
        // `ADR-0247`: the router serves a subset of the listeners. A listener it does not serve
        // keeps the pre-router shape: one rule, this inbound → this channel's own node.
        let routed = profile.serves(port);
        if routed {
            routed_targets.extend(shuffle_targets(split_rules));
        }
        let in_tag = format!("aux-socks-in-{}", idx + 1);
        let out_tag = format!("aux-proxy-{}", idx + 1);
        // Named here because the sidecar's `resolve` rule below must cover it too, exactly like the
        // public listener: a shuffle hop may name this bridge channel (`ADR-0164`, `ADR-0247`).
        let private_tag = format!("aux-shuffle-in-{}", idx + 1);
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
        // A bridge that forwards the name (a `mieru` profile) needs no `resolve` rule: the far side
        // resolves it (`ADR-0251`). A WireGuard/MASQUE bridge does, for the reason above.
        if sidecar_nodes.contains(&conn.server_id)
            && !name_forwarding_sidecars.contains(&conn.server_id)
        {
            let resolver_tag = format!("aux-remote-{}", idx + 1);
            dns_servers.push(remote_doh(&resolver_tag, &out_tag));
            let mut inbounds = vec![in_tag.clone()];
            if shuffle_in_ports.contains_key(&port) {
                inbounds.push(private_tag.clone());
            }
            resolve_rules.push(json!({
                "inbound":inbounds,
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
        // The private entry a shuffle rule dials when this channel is the target. It has exactly
        // one rule — this channel's upstream, hop included — so the flow is not shuffled twice, and
        // a listener that lists its own port cannot recurse. It stands **before** the table so no
        // table rule can ever see a flow the router itself sent here; it is still correct if the
        // ordering changes, because the table is scoped rather than global. It exists even when the
        // router does not serve this port: the target list is every active channel (`ADR-0247`).
        if let Some((inbound, rule)) =
            shuffle_inbound(&private_tag, shuffle_in_ports.get(&port).copied(), &out_tag)
        {
            inbounds.push(inbound);
            rules.push(rule);
            listeners.push(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                shuffle_in_ports[&port],
            ));
        }
        if routed {
            // `ADR-0247`: the shuffle rules apply to this listener only, and a flow no rule matches
            // keeps this channel's own node. The process-wide `final` stays `direct`, so a listener
            // the router does not serve is untouched by any of this.
            rules.extend(compile_route_rules_scoped(split_rules, &in_tag, port));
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
    outbounds.extend(target_outbounds(&routed_targets, shuffle_in_ports));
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
/// # A sidecar-backed child (`ADR-0248`)
///
/// An Xray/`sing-box-lx`/WARP exit is bridged by the control layer to a loopback SOCKS sidecar, and
/// that sidecar is what dials the node. The chain stays intact because the **sidecar carries the
/// hop**: control hands its renderer the parent's `mega-in` port (reserved before the sidecar is
/// started, `ADR-0248`), and the renderer puts it in `sockopt.dialerProxy`/`detour`. This slot
/// therefore dials the sidecar and must **not** add a `detour` of its own — the child's entry into
/// the parent already happened inside the sidecar, and a second one would send the loopback dial
/// through the chain and back.
///
/// The contract with the control layer is therefore "bridge a sidecar node before it reaches this
/// function": a caller that skipped the bridge would compile the node into this process, which is
/// not the engine the node was classified for — the apply then fails rather than leaking, and there
/// is no supported unbridged shape.
#[allow(clippy::too_many_arguments)]
fn compile_mega(
    desired: &DesiredRuntime,
    specs: &HashMap<ServerId, ServerSpec>,
    controller_port: u16,
    chain: Option<&ChainRoute>,
    sidecar_nodes: &[ServerId],
    mega_in_ports: &HashMap<u16, u16>,
    shuffle_in_ports: &HashMap<u16, u16>,
    profile: &Profile,
    split_rules: &[SplitRule],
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
        let mega_in = *mega_in_ports
            .get(&child_port)
            .ok_or("the mega-in port was not allocated")?;
        let spec = specs
            .get(&child.server_id)
            .ok_or("third-level server spec is missing")?;
        // `ADR-0248`: a sidecar-carried child is already bridged to a loopback SOCKS dial, and its
        // own config carries the hop into the parent's `mega-in`. Adding one here would chain the
        // loopback dial a second time.
        let sidecar = sidecar_nodes.contains(&child.server_id);
        let mut proxy = outbound(spec)?;
        proxy["tag"] = json!("proxy");
        if !sidecar {
            // `CD-08`'s reason, one level down: the child's node name is dialled through the
            // parent's `mega-in`, so asking the local resolver for it first would take the lookup
            // outside the chain.
            strip_domain_resolver(&mut proxy);
            set_detour(&mut proxy).map_err(str::to_owned)?;
        }
        let listen = if child.share_lan {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        };
        let child_controller = controller_port
            .saturating_add(MEGA_CONTROLLER_OFFSET)
            .saturating_add(u16::try_from(index).unwrap_or(0));
        // `ADR-0247`: a third-level listener is routed by the active router only when the router
        // serves its public port. Otherwise it keeps `ADR-0240`'s one rule.
        let routed = profile.serves(child_port);
        let mut inbounds =
            vec![json!({"type":"socks","tag":"auxm-in","listen":listen,"listen_port":child_port})];
        let mut listeners = vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), child_port)];
        let mut route_rules = Vec::new();
        // `ADR-0247`: the private entry a shuffle rule dials. The child is an active channel even
        // when the router does not shuffle its public port, so a rule naming it must land here
        // instead of on `auxm-in` (which would re-run the table). It stands before the table for the
        // same reason as an AUX's entry.
        if let Some((inbound, rule)) = shuffle_inbound(
            &format!("auxm-shuffle-{child_port}"),
            shuffle_in_ports.get(&child_port).copied(),
            "proxy",
        ) {
            inbounds.push(inbound);
            route_rules.push(rule);
            listeners.push(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                shuffle_in_ports[&child_port],
            ));
        }
        if routed {
            route_rules.extend(compile_route_rules_scoped(
                split_rules,
                "auxm-in",
                child_port,
            ));
        }
        route_rules.push(json!({"inbound":["auxm-in"],"outbound":"proxy"}));
        // The target outbounds are only ever referenced by rules, so declaring them for an unrouted
        // listener would be a port with no sender.
        let targets = if routed {
            shuffle_targets(split_rules)
        } else {
            std::collections::BTreeSet::new()
        };
        // A sidecar child's hop lives in the sidecar, so this process has nothing to dial through
        // it; declaring the outbound would be a listener no rule can name (`ADR-0248`).
        let mut outbounds = vec![proxy];
        if !sidecar {
            outbounds.push(chain_hop_socks(mega_in, route.password.expose()));
        }
        outbounds.push(json!({"type":"direct","tag":"direct"}));
        outbounds.push(json!({"type":"block","tag":"block"}));
        outbounds.extend(target_outbounds(&targets, shuffle_in_ports));
        let config = json!({
            "log":{"level":"info","timestamp":true},
            // The child's own destination names are resolved the way an AUX resolves them (`local`):
            // the chain carries the **connection**, and matching an existing shape is what keeps the
            // measured path the measured path.
            "dns":{"servers":[{"type":"local","tag":"local"}],"final":"local","cache_capacity":DNS_CACHE_CAPACITY},
            "experimental":{"clash_api":{"external_controller":format!("127.0.0.1:{child_controller}")}},
            "inbounds":inbounds,
            "outbounds":outbounds,
            "route":{
                "auto_detect_interface":true,
                "rules":route_rules,
                "final":"direct",
                "default_domain_resolver":domain_resolver("local")
            }
        });
        slots.push(slot(
            RuntimeSlot::Mega,
            desired.generation,
            false,
            config,
            listeners,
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

#[allow(clippy::too_many_arguments)]
fn tun_config(
    split_rules: &[SplitRule],
    shuffle_in_ports: &HashMap<u16, u16>,
    controller_port: u16,
    linux_auto_redirect: bool,
    // The loopback listener the capture's one outbound dials: the Primary's `tun-bridge-in`, or an
    // AUX channel's own SOCKS port (`ADR-0169`). The capture does not know which it is, and must not:
    // everything above this line is the same for both.
    upstream_port: u16,
    runtime_process_paths: &[String],
    exclusions: &TunExclusions<'_>,
    routed: bool,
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
    if routed {
        rules.extend(compile_route_rules_scoped(
            split_rules,
            "tun-in",
            upstream_port,
        ));
    }
    let target_ports = if routed {
        shuffle_targets(split_rules)
    } else {
        std::collections::BTreeSet::new()
    };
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
    let dns = plain_dns();
    let mut outbounds = vec![
        json!({"type":"socks","tag":"proxy","server":"127.0.0.1","server_port":upstream_port,"version":"5"}),
        json!({"type":"direct","tag":"direct"}),
        json!({"type":"block","tag":"block"}),
    ];
    outbounds.extend(target_outbounds(&target_ports, shuffle_in_ports));
    Ok(json!({
        "log":{"level":"info","timestamp":true},
        "dns":dns,
        "experimental":{"clash_api":{"external_controller":format!("127.0.0.1:{controller_port}")}},
        "inbounds":[tun_inbound],
        "outbounds":outbounds,
        "route":{
            "auto_detect_interface":true,
            "find_process":true,
            "rules":rules,
            "final":"proxy",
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

/// The outbound tag a local SOCKS target port is reached by (`ADR-0247`).
fn target_tag(port: u16) -> String {
    format!("to-{port}")
}

/// The rules the compiler will consider, in priority order (`ADR-0247`).
///
/// A rule with no pattern or no destination is dropped — a legacy backup can still produce one.
/// A rule whose destination is one of the router's own inbound ports is **kept**: it is a real
/// redirect for every inbound except that port. The per-inbound emitter removes it from the one
/// listener that would send the flow back into itself, which is the loop guard.
fn effective_rules<'a>(split_rules: &'a [SplitRule]) -> Vec<&'a SplitRule> {
    let mut rules = split_rules
        .iter()
        .filter(|rule| rule.enabled && rule.target_port != 0)
        .filter(|rule| !rule.value.trim().is_empty())
        .collect::<Vec<_>>();
    rules.sort_by_key(|rule| (rule.sort_order, rule.id));
    rules
}

/// Every local port an emitted rule names.
///
/// A `BTreeSet` so the outbounds are declared in a stable order and a plan is byte-comparable across
/// runs, which the golden tests rely on.
fn shuffle_targets(split_rules: &[SplitRule]) -> std::collections::BTreeSet<u16> {
    effective_rules(split_rules)
        .into_iter()
        .map(|rule| rule.target_port)
        .collect()
}

/// One `socks` outbound per target port, named by [`target_tag`].
///
/// The dial does **not** go to the target's public listener: it goes to the private entry the owning
/// channel binds (`ADR-0247`), which routes to that channel without applying the shuffle table. A
/// port with no private entry (a rule naming something the plan does not own) keeps the public dial
/// and simply fails there, which is the same "missing" the window reports.
fn target_outbounds(
    ports: &std::collections::BTreeSet<u16>,
    shuffle_in: &HashMap<u16, u16>,
) -> Vec<Value> {
    ports
        .iter()
        .map(|port| {
            json!({
                "type":"socks","tag":target_tag(*port),"server":"127.0.0.1",
                "server_port":shuffle_in.get(port).copied().unwrap_or(*port),"version":"5"
            })
        })
        .collect()
}

/// The private loopback outbound and rule that make one channel a shuffle **destination**
/// (`ADR-0247`).
///
/// `tag` is unique inside the config, `port` is the private entry and `outbound` is the channel's own
/// upstream. The rule is scoped to this inbound alone, so it cannot be reached by traffic that
/// arrived on the public listener; the table is not copied here at all. Returns `None` when the
/// coordinator did not allocate an entry (routing off, or a plan compiled without a map).
fn shuffle_inbound(tag: &str, port: Option<u16>, outbound: &str) -> Option<(Value, Value)> {
    let port = port?;
    Some((
        json!({"type":"socks","tag":tag,"listen":"127.0.0.1","listen_port":port}),
        json!({"inbound":[tag],"outbound":outbound}),
    ))
}

/// One inbound's copy of the shuffle table (`ADR-0247`).
///
/// Each rule matches only traffic that entered through `inbound`, because an AUX or third-level
/// process can hold several listeners and the router serves a subset of the ports. A rule whose
/// target is `own_port` is omitted here: on that listener the rule would mean "send it back to the
/// port it arrived on", which is a loop and no change at the same time. Every **other** inbound
/// still gets it, so `not .ru → 2081` genuinely moves traffic from 2080 to the channel on 2081.
fn compile_route_rules_scoped(
    split_rules: &[SplitRule],
    inbound: &str,
    own_port: u16,
) -> Vec<Value> {
    effective_rules(split_rules)
        .into_iter()
        .filter(|rule| rule.target_port != own_port)
        .filter_map(|rule| scoped_route_rule(rule, inbound))
        .collect()
}

/// One shuffle rule, scoped to the listener it was written for (`ADR-0247`).
///
/// `domain_suffix` is deliberately the only matcher: `yandex.ru` matches the domain and its
/// subdomains, `.yandex.ru` matches only subdomains, and `.ru` matches every name under the TLD.
///
/// A negated rule has to be a `logical` **and** of the scope and the inverted domain, not a flat rule
/// with `invert: true`. sing-box's `invert` negates the **whole** rule, so
/// `{inbound:["a"], domain_suffix:[".ru"], invert:true}` reads "not (arrived at `a` **and** is under
/// `.ru`)" — it matches every other inbound as well. That leak is what turned `not .ru → 2081` into a
/// process-wide rule and looped the AUX. The logical form keeps the two conditions independent: the
/// scope is a positive sub-rule, the domain is the inverted one, and the engine still evaluates the
/// table in first-match order.
fn scoped_route_rule(rule: &SplitRule, inbound: &str) -> Option<Value> {
    let value = rule.value.trim();
    if value.is_empty() || rule.target_port == 0 {
        return None;
    }
    let outbound = target_tag(rule.target_port);
    if rule.negate {
        return Some(json!({
            "type":"logical","mode":"and",
            "rules":[
                {"inbound":[inbound]},
                {"domain_suffix":[value],"invert":true}
            ],
            "outbound":outbound
        }));
    }
    Some(json!({
        "inbound":[inbound],
        "domain_suffix":[value],
        "outbound":outbound
    }))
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
                "server":v.endpoint.host,
                "server_port":v.endpoint.port,
                "password":v.password.expose()
            });
            if let Some(value) = &v.idle_session_check_interval {
                x["idle_session_check_interval"] = json!(value);
            }
            if let Some(value) = &v.idle_session_timeout {
                x["idle_session_timeout"] = json!(value);
            }
            if let Some(value) = v.min_idle_session {
                x["min_idle_session"] = json!(value);
            }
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
        ServerSpec::Wg(_) | ServerSpec::Awg(_) | ServerSpec::Masque(_) | ServerSpec::Mieru(_) => {
            return Err(
                "a sidecar node must be bridged to its SOCKS listener before compilation"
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

/// Xray's `XMUX` block, in the spelling `sing-box-lx` decodes (`option/v2ray_xhttp.go`).
///
/// Two rules the engine enforces and a naive key-for-key copy violates:
///
/// * **No `cMaxLifetimeMs`.** Xray has that field; lx does not (`V2RayXHTTPXmuxOptions` in
///   `option/v2ray_xhttp.go`), and lx's decoder rejects an unknown key outright — the whole config
///   fails with `unknown field "c_max_lifetime_ms"`, which is how every XHTTP row in the live
///   catalogue became unstartable. `h_max_reusable_secs` is a different quantity (seconds, not a
///   cosmetic millisecond lifetime) and is **not** a substitute.
/// * **Ranges stay ranges.** `maxConcurrency: "16-32"` is `XmuxRange`, which accepts the
///   `"min-max"` string, a bare number or a `[min,max]` array (`option/v2ray_xhttp_xmux_range.go`).
///   Coercing it to an integer, as the old mapping did, silently dropped every range and turned a
///   tuned pool into "unlimited". The value is passed through in the spelling lx accepts.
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
            // The one lx field that is a plain `int64`, not an `XmuxRange`
            // (`option/v2ray_xhttp.go:195`).
            "hKeepAlivePeriod" => {
                if let Some(value) = json_as_int(value) {
                    rendered.insert("h_keep_alive_period".to_owned(), json!(value));
                }
                continue;
            }
            // Deliberately unmapped: Xray's `cMaxLifetimeMs` has no lx counterpart, and the engine
            // refuses a key it does not know.
            _ => continue,
        };
        if let Some(value) = xmux_range(value) {
            rendered.insert(mapped.to_owned(), value);
        }
    }
    (!rendered.is_empty()).then(|| Value::Object(rendered))
}

/// One `XmuxRange` in a spelling `sing-box-lx` accepts: `"min-max"`, a bare integer or `[min,max]`.
fn xmux_range(value: &Value) -> Option<Value> {
    match value {
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| json!(text))
        }
        Value::Number(_) => json_as_int(value).map(|value| json!(value)),
        Value::Array(items) => {
            let mut numbers = Vec::with_capacity(items.len());
            for item in items {
                numbers.push(json_as_int(item)?);
            }
            matches!(numbers.len(), 1 | 2).then(|| json!(numbers))
        }
        _ => None,
    }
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

/// Repairs every route rule that would dial a listener this same config owns (`ADR-0247`).
///
/// The emitters already scope each copy of the shuffle table and omit the listener a rule's target
/// names. This is the **last** guard, applied at the single point every slot's JSON passes through:
/// whatever wrote the rule — a future emitter, a restored plan, a tag whose port changed after the
/// rule was composed — a configuration can never ask a listener to dial its own address, which is
/// the recursion the maintainer saw as hundreds of `aux-socks-in-2 → to-2081` lines and no traffic.
///
/// The comparison uses the **port the rule actually dials**, read from its outbound, not the number
/// in the `to-<port>` tag: since `ADR-0247`'s private entry, `to-2081` may legitimately dial
/// `127.0.0.1:20081`, and a rule on the public `2081` that does so is a harmless one-hop redirect,
/// while the same rule landing on the private entry on `20081` is the real loop the seal drops.
///
/// For a rule that names its inbounds, the looping tags are removed; if none is left, the rule is
/// dropped. An **unscoped** rule that dials a port this process listens on is dropped whole rather
/// than narrowed: widening it to the remaining listeners would silently capture a listener the
/// rule was never meant for (`chain-in` above all, `CD-06`). Removing a rule is the "no change" the
/// shuffle model promises — the flow keeps the channel that listener would otherwise carry.
fn seal_self_loops(config: &mut Value) {
    let ports: HashMap<String, u64> = config["inbounds"]
        .as_array()
        .map(|inbounds| {
            inbounds
                .iter()
                .filter_map(|inbound| {
                    Some((
                        inbound["tag"].as_str()?.to_owned(),
                        inbound["listen_port"].as_u64()?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let dialled: HashMap<String, u64> = config["outbounds"]
        .as_array()
        .map(|outbounds| {
            outbounds
                .iter()
                .filter_map(|outbound| {
                    Some((
                        outbound["tag"].as_str()?.to_owned(),
                        outbound["server_port"].as_u64()?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let Some(rules) = config["route"]["rules"].as_array_mut() else {
        return;
    };
    let mut kept = Vec::with_capacity(rules.len());
    for rule in rules.drain(..) {
        let Some(port) = rule["outbound"].as_str().and_then(|tag| {
            dialled
                .get(tag)
                .copied()
                .or_else(|| tag.strip_prefix("to-")?.parse::<u64>().ok())
        }) else {
            kept.push(rule);
            continue;
        };
        let loops = |tag: &str| ports.get(tag) == Some(&port);
        // A negated rule carries its scope inside the `logical` sub-rules; reading only the flat
        // `inbound` key would treat it as unscoped and drop a legitimate redirect.
        let scoped: Vec<String> = rule["inbound"]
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
            .map(str::to_owned)
            .collect();
        if scoped.is_empty() {
            if !ports.values().any(|listen| *listen == port) {
                kept.push(rule);
            }
        } else if !scoped.iter().any(|tag| loops(tag)) {
            kept.push(rule);
        }
    }
    *rules = kept;
}

fn slot(
    slot: RuntimeSlot,
    generation: u64,
    privileged: bool,
    mut config: Value,
    expected_listeners: Vec<SocketAddr>,
) -> SlotPlan {
    seal_self_loops(&mut config);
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
mod tests;
