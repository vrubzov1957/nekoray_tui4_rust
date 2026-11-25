// Tests extracted from `crates/neko-domain/src/layer.rs` (lines 1176-2207) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::server::ProtocolKind;

/// Iteration 66: the remedy names the carrier of the machine that reads it, and never another
/// platform's. A Windows reader told to run `colima start` is being told to install a macOS VM,
/// which is worse than no advice: it sends them to a command that cannot exist for them.
#[test]
fn a_skip_remedy_speaks_for_the_platform_that_prints_it() {
    let carrier =
        skip_remedy(&SkipReason::ContainerMissing).expect("a missing carrier is actionable");
    let (own, foreign): (&str, &[&str]) = if cfg!(target_os = "macos") {
        (
            "colima start",
            &["just zapret-ctr-carrier", "systemctl start docker"],
        )
    } else if cfg!(target_os = "windows") {
        ("WSL2", &["colima start", "systemctl start docker"])
    } else {
        (
            "systemctl start docker",
            &["colima start", "just zapret-ctr-carrier"],
        )
    };
    assert!(
        carrier.contains(own),
        "the remedy names this platform's carrier: {carrier}"
    );
    for other in foreign {
        assert!(
            !carrier.contains(other),
            "another platform's carrier must not appear: {carrier}"
        );
    }
    assert!(
        skip_remedy(&SkipReason::NotAuthorized)
            .is_some_and(|text| text.contains("nekotui helper install")),
        "an unauthorized TUN names the command that authorizes it"
    );
    assert_eq!(
        skip_remedy(&SkipReason::ServerGone),
        None,
        "a lost server is not a stopped daemon"
    );
}

fn profile() -> ProfileId {
    ProfileId::new()
}

fn member(slot: Option<u16>) -> LayerMember {
    LayerMember {
        group_id: GroupId::new(),
        group_name_hint: "Main".into(),
        server_id: ServerId::new(),
        server_name_hint: "node".into(),
        slot,
        share_lan: false,
    }
}

fn exit(strategy: &str, slot: Option<u16>) -> LayerExit {
    LayerExit {
        strategy: strategy.into(),
        engine: None,
        name_hint: strategy.into(),
        slot,
        share_lan: false,
    }
}

fn layer() -> RuntimeLayer {
    RuntimeLayer {
        schema_version: LAYER_SCHEMA_VERSION,
        saved_at_ms: 1_700_000_000_000,
        profile_id: profile(),
        profile_name_hint: "Default".into(),
        routing_off: false,
        socks: true,
        tun: false,
        tun_slot: None,
        tun_mega_slot: None,
        system_proxy: false,
        chain: false,
        tier_armed: false,
        primary: Some(member(None)),
        aux: Vec::new(),
        mega: Vec::new(),
        zapret: Vec::new(),
        saved_base_port: ports::DEFAULT_BASE_PORT,
        saved_running: 1,
        saved_planned: 1,
    }
}

/// Facts that make `layer` restorable: every member present and chain-supported, TUN authorized,
/// the proxy free, no busy ports, the layer's profile active.
fn facts(layer: &RuntimeLayer) -> RestoreFacts {
    let mut servers = HashMap::new();
    for server_id in layer
        .primary
        .iter()
        .chain(layer.aux.iter())
        .map(|member| member.server_id)
        .chain(layer.mega.iter().map(|child| child.server_id))
    {
        servers.insert(
            server_id,
            ServerFacts {
                group_id: GroupId::new(),
                chain_support: ChainSupport::Supported,
                protocol: ProtocolKind::Vless,
            },
        );
    }
    RestoreFacts {
        profile_exists: true,
        servers,
        strategies: layer.zapret.iter().map(|e| e.strategy.clone()).collect(),
        container_runtime: true,
        tun_ready: true,
        system_proxy_free: true,
        busy_ports: HashSet::new(),
        base_now: layer.saved_base_port,
    }
}

const CLOSED: RestoreCapabilities = RestoreCapabilities {
    chain_restore: false,
    tun_with_chain: false,
};
const OPEN: RestoreCapabilities = RestoreCapabilities {
    chain_restore: true,
    tun_with_chain: true,
};

fn plan(layer: &RuntimeLayer, facts: &RestoreFacts, caps: RestoreCapabilities) -> RestorePlan {
    match plan_restore(layer, facts, caps) {
        RestoreVerdict::Ready(plan) => plan,
        RestoreVerdict::Refused(refusal) => panic!("expected Ready, got {refusal:?}"),
    }
}

// ── §16.1 ────────────────────────────────────────────────────────────────────────────────────

/// `R11`/`ADR-0124`: a layer cannot carry a secret, and the guard is over the serialised form.
#[test]
fn a_secret_never_serialises() {
    let mut layer = layer();
    layer.chain = true;
    let json = serde_json::to_string(&layer).expect("serialise");
    for forbidden in ["password", "pass", "20417", "secret", "private_key"] {
        assert!(
            !json.contains(forbidden),
            "the layer leaked `{forbidden}`: {json}"
        );
    }
}

/// I-3: one server, one role.
#[test]
fn integrity_rejects_duplicate_server_in_roles() {
    let mut layer = layer();
    let shared = ServerId::new();
    layer.primary = Some(LayerMember {
        server_id: shared,
        ..member(None)
    });
    layer.aux = vec![LayerMember {
        server_id: shared,
        ..member(Some(1))
    }];
    assert!(layer.integrity().is_err());
}

/// I-4: a slot is held once, across members and exits alike.
#[test]
fn integrity_rejects_duplicate_slots_across_members_and_exits() {
    let mut layer = layer();
    layer.aux = vec![member(Some(3))];
    layer.zapret = vec![exit("general ALT9", Some(3))];
    assert!(layer.integrity().is_err());
    // Distinct slots are fine, including two exits of different strategies.
    layer.zapret = vec![exit("general ALT9", Some(4))];
    assert!(layer.integrity().is_ok());
}

/// I-6: SOCKS off means nothing is connected.
#[test]
fn integrity_rejects_socks_off_with_members() {
    let mut layer = layer();
    layer.socks = false;
    layer.primary = None;
    layer.aux = vec![member(Some(1))];
    assert!(layer.integrity().is_err());
    // An exit alone is not constrained by I-6 (`ADR-0048`).
    layer.aux.clear();
    layer.zapret = vec![exit("s", Some(1))];
    assert!(layer.integrity().is_ok());
}

/// I-7: an armed tier beside a chain is a state the product cannot reach.
#[test]
fn integrity_rejects_tier_armed_with_chain() {
    let mut layer = layer();
    layer.chain = true;
    layer.tier_armed = true;
    assert!(layer.integrity().is_err());
    layer.tier_armed = false;
    assert!(layer.integrity().is_ok());
}

/// `F-09`: a chain with no Primary is a legal thing to **save** and a refusal to **restore**.
#[test]
fn chain_without_primary_saves_and_refuses_on_restore() {
    let mut layer = layer();
    layer.chain = true;
    layer.primary = None;
    assert!(
        layer.integrity().is_ok(),
        "capture must accept this state (`F-09`)"
    );
    let facts = facts(&layer);
    assert_eq!(
        plan_restore(&layer, &facts, CLOSED),
        RestoreVerdict::Refused(RestoreRefusal::PrimaryMissingForChain {
            name_hint: String::new()
        })
    );
}

/// P6, spelled on its own so a regression names the rule it broke.
#[test]
fn chain_on_without_primary_refuses() {
    let mut layer = layer();
    layer.chain = true;
    layer.primary = None;
    let facts = facts(&layer);
    assert!(matches!(
        plan_restore(&layer, &facts, OPEN),
        RestoreVerdict::Refused(RestoreRefusal::PrimaryMissingForChain { .. })
    ));
}

/// P7: the Primary is in the layer but gone from the catalogue — the name hint travels.
#[test]
fn chain_on_with_deleted_primary_refuses() {
    let mut layer = layer();
    layer.chain = true;
    layer.primary = Some(LayerMember {
        server_name_hint: "gone-node".into(),
        ..member(None)
    });
    let mut facts = facts(&layer);
    facts.servers.clear();
    assert_eq!(
        plan_restore(&layer, &facts, OPEN),
        RestoreVerdict::Refused(RestoreRefusal::PrimaryMissingForChain {
            name_hint: "gone-node".into()
        })
    );
}

/// `F-01`: with the chain gate closed, **every** AUX is skipped rather than raised directly.
#[test]
fn chain_snapshot_without_chain_restore_skips_all_aux() {
    let mut layer = layer();
    layer.chain = true;
    layer.aux = vec![member(Some(1)), member(Some(2))];
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, CLOSED);
    assert_eq!(plan.chain, ChainOutcome::NotRestored);
    assert!(plan.aux.is_empty(), "no AUX may be raised directly");
    let aux_skips = plan
        .skipped
        .iter()
        .filter(|s| {
            matches!(
                s,
                Skipped::Aux {
                    reason: SkipReason::ChainNotRestored,
                    ..
                }
            )
        })
        .count();
    assert_eq!(aux_skips, 2);
    assert!(plan.skipped.contains(&Skipped::Chain {
        reason: SkipReason::ChainNotRestored
    }));
}

/// `F-01`/`CD-13`: the Primary is still raised, and the zapret exits go up **directly**.
#[test]
fn chain_snapshot_without_chain_restore_keeps_primary_and_zapret_direct() {
    let mut layer = layer();
    layer.chain = true;
    layer.aux = vec![member(Some(1))];
    layer.zapret = vec![exit("general ALT9", Some(5))];
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, CLOSED);
    assert!(plan.primary.is_some(), "the Primary stands on its own");
    assert_eq!(plan.zapret.len(), 1, "zapret is independent of the chain");
    assert_eq!(plan.chain, ChainOutcome::NotRestored);
}

/// `F-10`: a chain whose every AUX is skipped becomes a chain of one — off, with a warning.
#[test]
fn chain_on_without_remaining_aux_turns_off_with_warning() {
    let mut layer = layer();
    layer.chain = true;
    layer.aux = vec![member(Some(1)), member(Some(2))];
    let mut facts = facts(&layer);
    for server in facts.servers.values_mut() {
        server.chain_support = ChainSupport::Unsupported(ChainBlock::Mu);
    }
    // The Primary must stay supported so P7 does not fire first.
    facts.servers.insert(
        layer.primary.as_ref().expect("primary").server_id,
        ServerFacts {
            group_id: GroupId::new(),
            chain_support: ChainSupport::Supported,
            protocol: ProtocolKind::Vless,
        },
    );
    let plan = plan(&layer, &facts, OPEN);
    assert_eq!(plan.chain, ChainOutcome::Off);
    assert_eq!(plan.aux.len(), 0, "no AUX may join a chain of none");
    assert!(plan.warnings.contains(&LayerWarning::ChainNoAuxLeft));
    let unsupported = plan
        .skipped
        .iter()
        .filter(|s| {
            matches!(
                s,
                Skipped::Aux {
                    reason: SkipReason::Unsupported { .. },
                    ..
                }
            )
        })
        .count();
    assert_eq!(unsupported, 2);
}

/// `F-05`/P12: a foreign listener on a pinned port skips **that** member, not the whole plan.
#[test]
fn busy_foreign_port_skips_member_not_refuses() {
    let mut layer = layer();
    let pinned = member(Some(3));
    let pinned_id = pinned.server_id;
    layer.aux = vec![pinned, member(Some(4))];
    let mut facts = facts(&layer);
    let port = ports::DEFAULT_BASE_PORT + 3;
    facts.busy_ports.insert(port);
    let plan = plan(&layer, &facts, CLOSED);
    assert_eq!(plan.aux.len(), 1, "the free member is still raised");
    assert!(plan.skipped.contains(&Skipped::Aux {
        name_hint: layer.aux[0].server_name_hint.clone(),
        group_hint: layer.aux[0].group_name_hint.clone(),
        reason: SkipReason::PortBusy { port },
    }));
    // And the port is the one the *slot* pins, not the member's stored number.
    assert_eq!(pinned_id, layer.aux[0].server_id);
}

/// P13: TUN needs the Primary it bridges through.
#[test]
fn tun_without_primary_is_skipped() {
    let mut layer = layer();
    layer.tun = true;
    layer.primary = None;
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, CLOSED);
    assert!(!plan.tun);
    assert!(plan.skipped.contains(&Skipped::Tun {
        reason: SkipReason::NeedsPrimary
    }));
}

/// P13: TUN beside a chain waits for the `tun_with_chain` gate.
#[test]
fn tun_with_chain_is_skipped_unless_capability() {
    let mut layer = layer();
    layer.chain = true;
    layer.tun = true;
    layer.aux = vec![member(Some(1))];
    let facts = facts(&layer);
    let closed = plan(&layer, &facts, CLOSED);
    assert!(!closed.tun);
    assert!(closed.skipped.contains(&Skipped::Tun {
        reason: SkipReason::ChainTunDisabled
    }));
    let open = plan(&layer, &facts, OPEN);
    assert!(open.tun, "with the gate open TUN rides with the chain");
}

/// P13/§1.2: TUN without a live authorization is skipped — the restore never prompts.
#[test]
fn tun_not_authorized_is_skipped_never_prompts() {
    let mut layer = layer();
    layer.tun = true;
    let mut facts = facts(&layer);
    facts.tun_ready = false;
    let plan = plan(&layer, &facts, CLOSED);
    assert!(!plan.tun);
    assert!(plan.skipped.contains(&Skipped::Tun {
        reason: SkipReason::NotAuthorized
    }));
}

// ── ADR-0169: the TUN's target ───────────────────────────────────────────────────────────────

/// A layer whose TUN rides an AUX channel: the Primary, one AUX on slot 1, and the TUN on it.
fn layer_with_aux_tun() -> RuntimeLayer {
    let mut layer = layer();
    layer.tun = true;
    layer.aux = vec![member(Some(1))];
    layer.tun_slot = Some(1);
    layer
}

/// The target survives planning: the plan names the channel, and nothing is skipped.
#[test]
fn an_aux_tun_is_planned_onto_its_own_channel() {
    let layer = layer_with_aux_tun();
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, CLOSED);
    assert!(plan.tun);
    assert_eq!(plan.tun_slot, Some(1));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
}

/// An AUX TUN needs **no Primary** — that is the point of the gesture. The TUN dials the
/// channel's own SOCKS port, so the Primary's absence says nothing about it.
#[test]
fn an_aux_tun_needs_no_primary() {
    let mut layer = layer_with_aux_tun();
    layer.primary = None;
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, CLOSED);
    assert!(plan.tun, "an AUX TUN must not wait for a Primary");
    assert_eq!(plan.tun_slot, Some(1));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
}

/// The channel is skipped, so the TUN goes with it: there is no port left to dial.
#[test]
fn an_aux_tun_goes_when_its_channel_goes() {
    let layer = layer_with_aux_tun();
    let mut facts = facts(&layer);
    facts.servers.remove(&layer.aux[0].server_id);
    let plan = plan(&layer, &facts, CLOSED);
    assert!(!plan.tun);
    assert_eq!(
        plan.tun_slot, None,
        "a target with no channel must not survive"
    );
    assert!(plan.skipped.contains(&Skipped::Tun {
        reason: SkipReason::TunChannelGone
    }));
}

/// With the chain gate closed every AUX is dropped (`F-01`), and the TUN names **that** rather
/// than "the channel is gone" — which would send the user looking for a deleted server.
#[test]
fn an_aux_tun_under_a_closed_chain_gate_names_the_chain() {
    let mut layer = layer_with_aux_tun();
    layer.chain = true;
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, CLOSED);
    assert!(!plan.tun);
    assert!(plan.skipped.contains(&Skipped::Tun {
        reason: SkipReason::ChainNotRestored
    }));
}

/// With the gate open the channel and its TUN both come back.
#[test]
fn an_aux_tun_rides_the_chain_when_the_gate_is_open() {
    let mut layer = layer_with_aux_tun();
    layer.chain = true;
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, OPEN);
    assert!(plan.tun);
    assert_eq!(plan.tun_slot, Some(1));
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
}

/// A version 1 payload has no `tun_slot` key at all. It must deserialise, its TUN must be read
/// as the Primary's, and the interpretation must be **stated** rather than silent (`ADR-0169`).
#[test]
fn a_version_one_payload_reads_as_a_primary_tun() {
    let mut layer = layer();
    layer.tun = true;
    let mut value = serde_json::to_value(&layer).expect("serialise");
    let object = value.as_object_mut().expect("an object");
    // Exactly what the old build wrote: the same document, minus the key that did not exist.
    object.remove("tun_slot");
    object.insert("schema_version".into(), serde_json::json!(1));
    let legacy: RuntimeLayer =
        serde_json::from_value(value).expect("a version 1 payload still reads");
    assert!(legacy.tun);
    assert_eq!(legacy.tun_slot, None, "a missing key is the old meaning");

    let facts = facts(&legacy);
    let plan = plan(&legacy, &facts, CLOSED);
    assert!(
        plan.tun,
        "the TUN is restored, on the only channel v1 could mean"
    );
    assert_eq!(plan.tun_slot, None);
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
    assert!(
        plan.warnings
            .contains(&LayerWarning::LegacyPrimaryTun { saved_schema: 1 }),
        "{:?}",
        plan.warnings
    );
}

/// A version 1 layer with the TUN **off** has nothing to interpret, so it says nothing.
#[test]
fn a_version_one_layer_without_a_tun_says_nothing() {
    let mut layer = layer();
    layer.schema_version = 1;
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, CLOSED);
    assert!(
        !plan
            .warnings
            .iter()
            .any(|warning| matches!(warning, LayerWarning::LegacyPrimaryTun { .. })),
        "{:?}",
        plan.warnings
    );
}

/// A **current** layer with a Primary TUN is not legacy: the fallback is for old payloads only,
/// and a warning here would fire on every save this build makes.
#[test]
fn a_current_layer_with_a_primary_tun_is_not_called_legacy() {
    let mut layer = layer();
    layer.tun = true;
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, CLOSED);
    assert!(plan.tun);
    assert!(
        !plan
            .warnings
            .iter()
            .any(|warning| matches!(warning, LayerWarning::LegacyPrimaryTun { .. })),
        "{:?}",
        plan.warnings
    );
}

/// I-8: a target without the TUN is a stale field, and reading it back would mean "the TUN was
/// on this channel" on the next restore.
#[test]
fn integrity_rejects_a_target_without_a_tun() {
    let mut layer = layer();
    layer.aux = vec![member(Some(1))];
    layer.tun_slot = Some(1);
    let error = layer.integrity().expect_err("a target with no TUN");
    assert!(error.contains("I-8"), "{error}");
}

/// I-8: a target no AUX channel holds is a port the restore could not dial.
#[test]
fn integrity_rejects_a_target_no_channel_holds() {
    let mut layer = layer();
    layer.tun = true;
    layer.tun_slot = Some(3);
    let error = layer.integrity().expect_err("a target with no channel");
    assert!(error.contains("I-8"), "{error}");
}

/// I-8: and the target must be a real slot.
#[test]
fn integrity_rejects_a_target_outside_the_block() {
    let mut layer = layer();
    layer.tun = true;
    layer.aux = vec![member(Some(1))];
    layer.tun_slot = Some(AUX_SLOTS + 1);
    let error = layer.integrity().expect_err("a slot outside the block");
    assert!(error.contains("I-8"), "{error}");
}

/// The layer carries the target through the wire form, which is what the store writes and reads.
#[test]
fn the_tun_target_round_trips_through_the_wire() {
    let layer = layer_with_aux_tun();
    let json = serde_json::to_string(&layer).expect("serialise");
    assert!(json.contains("\"tun_slot\":1"), "{json}");
    let back: RuntimeLayer = serde_json::from_str(&json).expect("deserialise");
    assert_eq!(back, layer);
}

/// P14: the system proxy dials the Primary, so it needs one.
#[test]
fn system_proxy_without_primary_is_skipped() {
    let mut layer = layer();
    layer.system_proxy = true;
    layer.primary = None;
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, CLOSED);
    assert!(!plan.system_proxy);
    assert!(plan.skipped.contains(&Skipped::SystemProxy {
        reason: SkipReason::NeedsPrimary
    }));
}

/// P14/`ADR-0008`: a proxy somebody else changed is not ours to touch.
#[test]
fn system_proxy_externally_modified_is_skipped() {
    let mut layer = layer();
    layer.system_proxy = true;
    let mut facts = facts(&layer);
    facts.system_proxy_free = false;
    let plan = plan(&layer, &facts, CLOSED);
    assert!(!plan.system_proxy);
    assert!(plan.skipped.contains(&Skipped::SystemProxy {
        reason: SkipReason::ExternallyModified
    }));
}

/// A deleted router never blocks a restore (`ADR-0247`): the plan keeps every member it can
/// raise, and one warning says routing will be off.
#[test]
fn a_missing_router_is_planned_with_a_warning() {
    let layer = layer();
    let mut facts = facts(&layer);
    facts.profile_exists = false;
    match plan_restore(&layer, &facts, CLOSED) {
        RestoreVerdict::Ready(plan) => {
            assert_eq!(plan.profile_id, layer.profile_id);
            assert!(
                plan.warnings.contains(&LayerWarning::ShuffleProfileGone),
                "the plan says routing is off: {:?}",
                plan.warnings
            );
        }
        other => panic!("a missing router is a warning, not a refusal: {other:?}"),
    }
}

/// P2: a layer from a newer build is refused, not guessed at.
#[test]
fn unknown_schema_refuses() {
    let mut layer = layer();
    layer.schema_version = LAYER_SCHEMA_VERSION + 1;
    let facts = facts(&layer);
    assert_eq!(
        plan_restore(&layer, &facts, CLOSED),
        RestoreVerdict::Refused(RestoreRefusal::UnknownSchema {
            found: LAYER_SCHEMA_VERSION + 1
        })
    );
}

/// P15/`F-08`: arming survives only with the chain off and nothing steering.
#[test]
fn tier_armed_only_when_chain_off_and_no_exits() {
    let mut layer = layer();
    layer.tier_armed = true;
    let base_facts = facts(&layer);
    assert!(plan(&layer, &base_facts, CLOSED).tier_armed);

    // An exit in the layer means the tier is not what was steering.
    let mut with_exit = layer.clone();
    with_exit.zapret = vec![exit("general ALT9", Some(1))];
    let exit_facts = facts(&with_exit);
    assert!(!plan(&with_exit, &exit_facts, CLOSED).tier_armed);

    // And a chain — even one that could not be restored — keeps it off.
    let mut with_chain = layer.clone();
    with_chain.chain = true;
    with_chain.tier_armed = false;
    let chain_facts = facts(&with_chain);
    assert!(!plan(&with_chain, &chain_facts, OPEN).tier_armed);
}

/// `ZT-1`: an exit with no pinned slot matches nothing, ever.
#[test]
fn unpinned_exit_is_never_matched() {
    let unpinned = exit("general ALT9", None);
    assert!(!unpinned.matches(ports::DEFAULT_BASE_PORT, "general ALT9", None, 2081));
    let pinned = exit("general ALT9", Some(1));
    assert!(pinned.matches(ports::DEFAULT_BASE_PORT, "general ALT9", None, 2081));
    assert!(!pinned.matches(ports::DEFAULT_BASE_PORT, "general ALT9", None, 2082));
    assert!(!pinned.matches(ports::DEFAULT_BASE_PORT, "other", None, 2081));
    // `ADR-0086`: the same name on the other engine is a different exit, so a snapshot that
    // knows its engine does not adopt the container running its namesake.
    let mut second = exit("general ALT9", Some(1));
    second.engine = Some(EngineFamily::Nfqws2);
    assert!(!second.matches(
        ports::DEFAULT_BASE_PORT,
        "general ALT9",
        Some(EngineFamily::Nfqws1),
        2081
    ));
    assert!(second.matches(
        ports::DEFAULT_BASE_PORT,
        "general ALT9",
        Some(EngineFamily::Nfqws2),
        2081
    ));
    // Unknown on either side is "as before", not "the other engine".
    assert!(second.matches(ports::DEFAULT_BASE_PORT, "general ALT9", None, 2081));
}

/// P8: a gone AUX is a named partial, not a refusal.
#[test]
fn missing_aux_is_partial_and_named() {
    let mut layer = layer();
    let gone = LayerMember {
        server_name_hint: "gone".into(),
        ..member(Some(1))
    };
    layer.aux = vec![gone.clone(), member(Some(2))];
    let mut facts = facts(&layer);
    facts.servers.remove(&gone.server_id);
    let plan = plan(&layer, &facts, CLOSED);
    assert_eq!(plan.aux.len(), 1);
    assert!(plan.skipped.contains(&Skipped::Aux {
        name_hint: "gone".into(),
        group_hint: gone.group_name_hint.clone(),
        reason: SkipReason::ServerGone,
    }));
}

/// §8.5: the same input gives the same verdict.
#[test]
fn plan_is_deterministic() {
    let mut layer = layer();
    layer.aux = vec![member(Some(1)), member(Some(2)), member(Some(3))];
    let mut facts = facts(&layer);
    facts.servers.remove(&layer.aux[1].server_id);
    let first = plan_restore(&layer, &facts, CLOSED);
    let second = plan_restore(&layer, &facts, CLOSED);
    assert_eq!(first, second);
}

/// §8.3: with no chain in the layer, the chain capability changes nothing.
#[test]
fn plan_restore_is_identical_for_both_capability_values_when_chain_absent() {
    let mut layer = layer();
    layer.aux = vec![member(Some(1))];
    layer.tun = true;
    let facts = facts(&layer);
    assert_eq!(
        plan_restore(&layer, &facts, CLOSED),
        plan_restore(&layer, &facts, OPEN)
    );
}

/// §10.2: the verdict travels the wire. A round trip through the serialised form is the only
/// check that catches a tagged enum that serialises and then fails to deserialise — the failure
/// in-process tests never reach because they only build the value.
#[test]
fn the_verdict_round_trips_through_the_wire() {
    let plan = RestorePlan {
        profile_id: profile(),
        socks: true,
        tun: true,
        tun_slot: Some(1),
        tun_mega_slot: None,
        system_proxy: false,
        chain: ChainOutcome::NotRestored,
        primary: Some(member(None)),
        aux: vec![member(Some(1))],
        mega: Vec::new(),
        zapret: vec![exit("general ALT9", Some(2))],
        tier_armed: false,
        skipped: vec![
            Skipped::Primary {
                name_hint: "p".into(),
                reason: SkipReason::ServerGone,
            },
            Skipped::Aux {
                name_hint: "a".into(),
                group_hint: "g".into(),
                reason: SkipReason::PortBusy { port: 2081 },
            },
            Skipped::Exit {
                strategy: "s".into(),
                reason: SkipReason::ContainerMissing,
            },
            Skipped::Exit {
                strategy: "s2".into(),
                reason: SkipReason::StartFailed,
            },
            Skipped::SystemProxy {
                reason: SkipReason::SystemProxyFailed,
            },
            Skipped::Tun {
                reason: SkipReason::NotAuthorized,
            },
            Skipped::SystemProxy {
                reason: SkipReason::ExternallyModified,
            },
            Skipped::Tun {
                reason: SkipReason::TunChannelGone,
            },
            Skipped::Chain {
                reason: SkipReason::ChainNotRestored,
            },
            Skipped::Aux {
                name_hint: "u".into(),
                group_hint: "g".into(),
                reason: SkipReason::Unsupported {
                    protocol_hint: "MASQUE".into(),
                },
            },
        ],
        warnings: vec![
            LayerWarning::WarnedChainNode {
                name_hint: "w".into(),
            },
            LayerWarning::ZapretDirectWhileChain {
                strategy: "s".into(),
            },
            LayerWarning::ChainNoAuxLeft,
            LayerWarning::LegacyPrimaryTun { saved_schema: 1 },
        ],
    };
    let verdict = RestoreVerdict::Ready(plan);
    let json = serde_json::to_string(&verdict).expect("serialise");
    let back: RestoreVerdict = serde_json::from_str(&json).expect("deserialise");
    assert_eq!(back, verdict);

    let refusal = RestoreVerdict::Refused(RestoreRefusal::UnknownSchema { found: 9 });
    let json = serde_json::to_string(&refusal).expect("serialise");
    let back: RestoreVerdict = serde_json::from_str(&json).expect("deserialise");
    assert_eq!(back, refusal);
}

// ── ADR-0242: the third chain level in a snapshot ───────────────────────────────────────────

fn mega_member(parent_slot: u16, slot: u16) -> LayerMegaMember {
    LayerMegaMember {
        group_id: GroupId::new(),
        group_name_hint: "Main".into(),
        server_id: ServerId::new(),
        server_name_hint: "exit".into(),
        parent_slot,
        slot,
        share_lan: false,
    }
}

/// A chain layer: the Primary, an AUX on slot 2, and a third level entering through it on
/// third-level slot 3.
fn layer_with_third_level() -> RuntimeLayer {
    let mut layer = layer();
    layer.chain = true;
    layer.aux = vec![member(Some(2))];
    layer.mega = vec![mega_member(2, 3)];
    layer
}

/// The child is in the plan, after the AUX set it depends on, and nothing is skipped.
#[test]
fn a_third_level_is_planned_after_its_aux() {
    let layer = layer_with_third_level();
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, OPEN);
    assert_eq!(plan.chain, ChainOutcome::On);
    assert_eq!(plan.aux.len(), 1);
    assert_eq!(plan.mega.len(), 1);
    assert_eq!(plan.mega[0].slot, 3);
    assert_eq!(plan.mega[0].parent_slot, 2);
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
}

/// A child whose entry channel was skipped has nowhere to enter, so it goes with it and the
/// report says **that**, not "the server is gone".
#[test]
fn a_third_level_whose_parent_was_skipped_is_skipped() {
    let mut layer = layer_with_third_level();
    // A second AUX keeps the chain itself alive, so the child is skipped for its **own** reason
    // rather than because the whole chain became a chain of one.
    layer.aux.push(member(Some(4)));
    let mut facts = facts(&layer);
    facts.servers.remove(&layer.aux[0].server_id);
    let plan = plan(&layer, &facts, OPEN);
    assert_eq!(plan.aux.len(), 1, "the other channel survives");
    assert!(plan.mega.is_empty());
    assert!(
        plan.skipped.iter().any(|skipped| matches!(
            skipped,
            Skipped::Mega {
                reason: SkipReason::MegaParentGone,
                ..
            }
        )),
        "{:?}",
        plan.skipped
    );
}

/// With the chain gate closed every AUX is dropped, and its children name the chain rather than
/// a missing parent.
#[test]
fn a_third_level_under_a_closed_chain_gate_names_the_chain() {
    let layer = layer_with_third_level();
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, CLOSED);
    assert!(plan.mega.is_empty());
    assert!(
        plan.skipped.iter().any(|skipped| matches!(
            skipped,
            Skipped::Mega {
                reason: SkipReason::ChainNotRestored,
                ..
            }
        )),
        "{:?}",
        plan.skipped
    );
}

/// The third level's own run is checked for a busy port, exactly like the AUX block.
#[test]
fn a_third_level_on_a_busy_port_is_skipped() {
    let layer = layer_with_third_level();
    let mut facts = facts(&layer);
    let port = ports::mega_port(facts.base_now, 3).expect("slot three");
    facts.busy_ports.insert(port);
    let plan = plan(&layer, &facts, OPEN);
    assert!(plan.mega.is_empty());
    assert!(plan.skipped.contains(&Skipped::Mega {
        name_hint: "exit".into(),
        group_hint: "Main".into(),
        reason: SkipReason::PortBusy { port },
    }));
}

/// A QUIC child over a QUIC transit AUX is the third-level `QuicOverQuic` case, judged against
/// its **immediate** parent rather than the Primary (`M-10`).
#[test]
fn a_quic_child_over_a_quic_parent_is_warned() {
    let layer = layer_with_third_level();
    let mut facts = facts(&layer);
    let aux_id = layer.aux[0].server_id;
    let child_id = layer.mega[0].server_id;
    facts.servers.get_mut(&aux_id).expect("the parent").protocol = ProtocolKind::Hysteria2;
    facts
        .servers
        .get_mut(&child_id)
        .expect("the child")
        .protocol = ProtocolKind::Hysteria2;
    let plan = plan(&layer, &facts, OPEN);
    assert_eq!(plan.mega.len(), 1);
    assert!(
        plan.warnings.contains(&LayerWarning::WarnedMegaNode {
            name_hint: "exit".into()
        }),
        "{:?}",
        plan.warnings
    );
}

/// A third level without the chain flag is a direct listener the model forbids, so a layer that
/// carried one is corrupt rather than merely surprising (`I-10`).
#[test]
fn a_third_level_without_the_chain_is_a_corrupt_layer() {
    let mut layer = layer_with_third_level();
    layer.chain = false;
    let reason = layer
        .integrity()
        .expect_err("a direct third level is refused");
    assert!(reason.starts_with("I-10"), "{reason}");
}

/// The parent is a **slot of the AUX block**, and it has to be one this layer holds (`I-9`).
#[test]
fn a_third_level_must_enter_through_one_of_its_own_aux_slots() {
    let mut layer = layer_with_third_level();
    layer.aux[0].slot = Some(1);
    let reason = layer.integrity().expect_err("slot 2 is not held");
    assert!(reason.starts_with("I-9"), "{reason}");
}

/// The TUN can ride a third-level channel; it is recorded in its own field, so `2` cannot mean
/// both `2082` and `3082` (`ADR-0242`).
#[test]
fn a_tun_can_ride_a_third_level_channel() {
    let mut layer = layer_with_third_level();
    layer.tun = true;
    layer.tun_mega_slot = Some(3);
    let facts = facts(&layer);
    let plan = plan(&layer, &facts, OPEN);
    assert!(plan.tun);
    assert_eq!(plan.tun_mega_slot, Some(3));
    assert_eq!(plan.tun_slot, None);
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
}

/// A third-level TUN whose chain was skipped goes with it.
#[test]
fn a_third_level_tun_goes_when_its_chain_goes() {
    let mut layer = layer_with_third_level();
    layer.tun = true;
    layer.tun_mega_slot = Some(3);
    let mut facts = facts(&layer);
    facts.servers.remove(&layer.mega[0].server_id);
    let plan = plan(&layer, &facts, OPEN);
    assert!(!plan.tun);
    assert_eq!(plan.tun_mega_slot, None);
    assert!(plan.skipped.contains(&Skipped::Tun {
        reason: SkipReason::TunChannelGone
    }));
}

/// A version 2 payload has neither key, and reads as a layer with no third level.
#[test]
fn an_older_layer_reads_with_no_third_level() {
    let layer = layer();
    let mut value = serde_json::to_value(&layer).expect("serialise");
    let object = value.as_object_mut().expect("an object");
    object.remove("mega");
    object.remove("tun_mega_slot");
    object.insert("schema_version".into(), serde_json::json!(2));
    let older: RuntimeLayer = serde_json::from_value(value).expect("a version 2 payload reads");
    assert!(older.mega.is_empty());
    assert_eq!(older.tun_mega_slot, None);
    assert!(older.integrity().is_ok());
}
