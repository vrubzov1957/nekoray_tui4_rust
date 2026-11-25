// Tests extracted from `crates/neko-tui/src/chain_view.rs` (lines 686-1519) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::{
    ChainMegaMember, ChainMember, ChainSession, DesiredRuntime, GroupId, ProfileId,
    RuntimeConnection, SecretString,
};

/// An endpoint lookup over a fixed table, keyed by server id. Owns its strings, so the returned
/// closure borrows nothing — which is what the `use<>` on its return type says and what lets a
/// test hold it beside the snapshot.
fn endpoints(
    pairs: &[(ServerId, &str, u16)],
) -> impl Fn(ServerId) -> Option<(String, u16)> + use<> {
    let pairs: Vec<(ServerId, String, u16)> = pairs
        .iter()
        .map(|(id, host, port)| (*id, (*host).to_owned(), *port))
        .collect();
    move |id| {
        pairs
            .iter()
            .find(|(known, _, _)| *known == id)
            .map(|(_, host, port)| (host.clone(), *port))
    }
}

/// A protocol lookup over a fixed table, for the one conditional line that needs one.
fn protocols(
    pairs: &[(ServerId, ProtocolKind)],
) -> impl Fn(ServerId) -> Option<ProtocolKind> + use<> {
    let pairs = pairs.to_vec();
    move |id| {
        pairs
            .iter()
            .find(|(known, _)| *known == id)
            .map(|(_, kind)| *kind)
    }
}

/// A plan that holds `primary` when one is named, with a chain session in it either way.
fn plan(primary: Option<ServerId>) -> DesiredRuntime {
    DesiredRuntime {
        generation: 4,
        profile_id: ProfileId::new(),
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections: primary
            .map(|server_id| RuntimeConnection {
                group_id: GroupId::new(),
                server_id,
                profile_id: ProfileId::new(),
                socks_port: None,
                primary: true,
                share_lan: false,
                parent_port: None,
            })
            .into_iter()
            .collect(),
        chain: Some(ChainSession {
            port: 20_417,
            password: SecretString::new("session-secret"),
            generation: 4,
        }),
    }
}

fn snapshot(chain: ChainSnapshot, desired: Option<DesiredRuntime>) -> RuntimeSnapshot {
    RuntimeSnapshot {
        desired,
        chain,
        ..RuntimeSnapshot::default()
    }
}

fn intent_only() -> ChainSnapshot {
    ChainSnapshot {
        intent: true,
        ..ChainSnapshot::default()
    }
}

fn applied(primary: ServerId, members: Vec<ServerId>) -> ChainSnapshot {
    ChainSnapshot {
        intent: true,
        applied: true,
        primary: Some(primary),
        members: members
            .into_iter()
            .enumerate()
            .map(|(index, server)| ChainMember {
                server,
                port: 2081 + u16::try_from(index).expect("a test has fewer than 16 members"),
            })
            .collect(),
        mega: Vec::new(),
    }
}

// ── the footer (§7.3, as the maintainer restated it) ─────────────────────────────────────────

/// Intent off is the ordinary footer, and it says **nothing** about chain.
#[test]
fn an_off_intent_has_no_chain_line() {
    let state = ChainFooter::of(&snapshot(ChainSnapshot::default(), None));
    assert_eq!(state, ChainFooter::Off);
    assert_eq!(state.text(), None);
    assert!(!state.is_on());
    assert!(!state.is_running());
}

/// Intent on, nothing applied: **pending**.
#[test]
fn a_plan_is_pending() {
    let state = ChainFooter::of(&snapshot(intent_only(), None));
    assert_eq!(state, ChainFooter::Pending);
    assert_eq!(state.text().as_deref(), Some("CHAIN PENDING"));
    assert!(state.is_on(), "the intent is what paints the footer");
    assert!(!state.is_running(), "a plan is not a running chain");
}

/// A Primary **in the plan** that is not up is `Pending` too. The old cut spent the label's width
/// on the difference between the two plan states; the maintainer's cut does not, and the
/// difference stays where it was already drawn — the `m` map (`§7.4`).
#[test]
fn a_plan_with_a_primary_that_is_down_is_pending_too() {
    let primary = ServerId::new();
    let planned = snapshot(intent_only(), Some(plan(Some(primary))));
    let state = ChainFooter::of(&planned);
    assert_eq!(state, ChainFooter::Pending);
    assert_eq!(state.text().as_deref(), Some("CHAIN PENDING"));
}

/// Applied with **no** member: `chain-in` is up and nothing is going through it. Its own state,
/// because it is the one that most easily looks like a chain doing its job.
#[test]
fn an_applied_chain_with_no_member_is_ready() {
    let state = ChainFooter::of(&snapshot(applied(ServerId::new(), Vec::new()), None));
    assert_eq!(state, ChainFooter::Ready);
    assert_eq!(state.text().as_deref(), Some("CHAIN READY"));
    assert!(!state.is_running());
}

/// Applied with members: the label carries the **count**, which is the one number a footer can
/// show that the user cannot otherwise see from it.
#[test]
fn an_applied_chain_with_members_counts_them() {
    let primary = ServerId::new();
    let one = ChainFooter::of(&snapshot(
        applied(primary, vec![ServerId::new()]),
        Some(plan(Some(primary))),
    ));
    assert_eq!(one, ChainFooter::Active { chains: 1, mega: 0 });
    assert_eq!(one.text().as_deref(), Some("CHAIN ACTIVE (1)"));
    assert!(one.is_running());

    let two = ChainFooter::of(&snapshot(
        applied(primary, vec![ServerId::new(), ServerId::new()]),
        Some(plan(Some(primary))),
    ));
    assert_eq!(two.text().as_deref(), Some("CHAIN ACTIVE (2)"));
}

/// A third-level chain is counted after the plus (`ADR-0243`): the first number is the AUX
/// channels, the second the exits that hang off them.
#[test]
fn a_third_level_is_counted_after_the_plus() {
    let primary = ServerId::new();
    let parent = ServerId::new();
    let exit = ServerId::new();
    let mut chain = applied(primary, vec![parent]);
    chain.mega = vec![ChainMegaMember {
        parent,
        parent_port: 2081,
        server: exit,
        port: 3081,
    }];
    let state = ChainFooter::of(&snapshot(chain, None));
    assert_eq!(state, ChainFooter::Active { chains: 1, mega: 1 });
    assert_eq!(state.text().as_deref(), Some("CHAIN ACTIVE (1+1)"));
}

/// The armed-mode chip names the **channel** and the way out, in one sentence the footer can
/// paint without a second line (`ADR-0243`).
#[test]
fn the_mega_badge_names_the_channel_and_the_way_out() {
    assert_eq!(
        mega_badge_text(2082),
        "MEGA-CHAIN MANAGEMENT MODE FOR :2082 (Esc to exit)"
    );
}

/// The four labels are four different strings. A state the interface shows as a label has to be
/// distinguishable **in words**, because `ADR-0037` forbids the colour being the only signal.
#[test]
fn the_four_labels_are_distinct() {
    let primary = ServerId::new();
    let labels: Vec<Option<String>> = [
        ChainFooter::of(&snapshot(ChainSnapshot::default(), None)),
        ChainFooter::of(&snapshot(intent_only(), None)),
        ChainFooter::of(&snapshot(applied(primary, Vec::new()), None)),
        ChainFooter::of(&snapshot(applied(primary, vec![ServerId::new()]), None)),
    ]
    .iter()
    .map(ChainFooter::text)
    .collect();
    assert_eq!(
        labels,
        vec![
            None,
            Some("CHAIN PENDING".to_owned()),
            Some("CHAIN READY".to_owned()),
            Some("CHAIN ACTIVE (1)".to_owned()),
        ]
    );
}

// ── the button (§7.2) ────────────────────────────────────────────────────────────────────────

/// Three states, and the two that are lit must not be the same colour — that is the maintainer's
/// request, and the reason the control is not a `bool` any more.
#[test]
fn the_button_has_three_states() {
    assert_eq!(chain_control(&ChainSnapshot::default()), ChainControl::Off);
    assert_eq!(chain_control(&intent_only()), ChainControl::Armed);
    assert_eq!(
        chain_control(&applied(ServerId::new(), Vec::new())),
        ChainControl::Armed,
        "applied with nothing in it is not a running chain"
    );
    assert_eq!(
        chain_control(&applied(ServerId::new(), vec![ServerId::new()])),
        ChainControl::Active
    );
}

// ── the map (§7.4) ───────────────────────────────────────────────────────────────────────────

/// No chain, no map: the window shows nothing rather than an empty box.
#[test]
fn there_is_no_map_without_an_intent() {
    assert_eq!(
        ChainMap::of(&snapshot(ChainSnapshot::default(), None), &endpoints(&[])),
        None
    );
}

/// Waiting: a headline and no routes, and the disclosure is absent because there is no chain to
/// disclose.
#[test]
fn a_waiting_map_has_no_routes_and_no_disclosure() {
    let map =
        ChainMap::of(&snapshot(intent_only(), None), &endpoints(&[])).expect("an intent is a map");
    assert_eq!(map.headline, "Chain: waiting for a primary");
    assert_eq!(map.routes, Vec::<String>::new());
    assert_eq!(map.note, None);
    assert_eq!(
        map.lines(),
        vec![
            "Chain: waiting for a primary",
            "  (no AUX server is connected)"
        ]
    );
}

/// Applied: one route per member, in plan order, the disclosure is always present (`R-18`), and
/// each hop is named by its **endpoint** rather than by its name — a chain is a path, and two hops
/// a subscription gave the same name would otherwise be indistinguishable.
#[test]
fn an_active_map_lists_one_route_per_member_and_discloses_the_address() {
    let primary = ServerId::new();
    let oslo = ServerId::new();
    let lima = ServerId::new();
    let chain = applied(primary, vec![oslo, lima]);
    let map = ChainMap::of(
        &snapshot(chain, Some(plan(Some(primary)))),
        &endpoints(&[
            (primary, "203.0.113.10", 443),
            (oslo, "198.51.100.7", 8443),
            (lima, "192.0.2.44", 443),
        ]),
    )
    .expect("an applied chain is a map");
    assert_eq!(map.headline, "Chain: active");
    assert_eq!(
        map.routes,
        vec![
            "You → 203.0.113.10:443 → 198.51.100.7:8443 → destination",
            "You → 203.0.113.10:443 → 192.0.2.44:443 → destination"
        ]
    );
    assert_eq!(
        map.note.as_deref(),
        Some("The remote server sees the primary's IP, not yours.")
    );
    assert_eq!(map.lines().len(), 4, "{:?}", map.lines());
}

/// A third-level chain is the same path with one more hop (`ADR-0243`), and the note says which
/// node the destination can name — the exit, not the AUX.
#[test]
fn a_third_level_route_has_five_nodes() {
    let primary = ServerId::new();
    let parent = ServerId::new();
    let exit = ServerId::new();
    let mut chain = applied(primary, vec![parent]);
    chain.mega = vec![ChainMegaMember {
        parent,
        parent_port: 2081,
        server: exit,
        port: 3081,
    }];
    let map = ChainMap::of(
        &snapshot(chain, Some(plan(Some(primary)))),
        &endpoints(&[
            (primary, "203.0.113.10", 443),
            (parent, "198.51.100.7", 8443),
            (exit, "192.0.2.44", 443),
        ]),
    )
    .expect("an applied chain is a map");
    assert_eq!(
        map.routes,
        vec![
            "You → 203.0.113.10:443 → 198.51.100.7:8443 → destination",
            "You → 203.0.113.10:443 → 198.51.100.7:8443 → 192.0.2.44:443 → destination"
        ]
    );
    assert!(
        map.note
            .as_deref()
            .is_some_and(|note| note.contains("third-level exit's IP")),
        "{:?}",
        map.note
    );
}

/// A hop the catalogue does not hold prints `unknown` and is **not** dropped: a route with a hole
/// in it is a truthful picture of a plan naming a server this group does not contain, and
/// shortening the path would hide exactly that.
#[test]
fn an_unknown_hop_is_named_rather_than_dropped() {
    let primary = ServerId::new();
    let member = ServerId::new();
    let map = ChainMap::of(
        &snapshot(applied(primary, vec![member]), None),
        &endpoints(&[]),
    )
    .expect("an applied chain is a map");
    assert_eq!(
        map.routes,
        vec!["You → unknown → unknown → destination".to_owned()]
    );
}

/// An applied chain with no members is still a map: the disclosure is about the chain, not about
/// the members, so it stays.
#[test]
fn an_active_map_with_no_members_still_discloses() {
    let map = ChainMap::of(
        &snapshot(applied(ServerId::new(), Vec::new()), None),
        &endpoints(&[]),
    )
    .expect("an applied chain is a map");
    assert_eq!(map.routes, Vec::<String>::new());
    assert!(map.note.is_some());
    assert_eq!(
        map.lines(),
        vec![
            "Chain: active",
            "  (no AUX server is connected)",
            "The remote server sees the primary's IP, not yours."
        ]
    );
}

// ── the prompt (§7.5) ────────────────────────────────────────────────────────────────────────

/// M-1: intent off, no Primary — the plan, and no restart to warn about.
#[test]
fn the_enable_prompt_without_a_primary_describes_a_plan() {
    let prompt = ChainPrompt::for_press(&snapshot(ChainSnapshot::default(), None), &protocols(&[]));
    assert!(prompt.enable);
    assert!(
        prompt.body.contains("turns on as a plan"),
        "{}",
        prompt.body
    );
    assert!(
        !prompt.body.contains("restarts the primary"),
        "M-1 must not warn about a restart that cannot happen: {}",
        prompt.body
    );
}

/// M-2: intent off, a Primary in the plan — the restart, the broken chain and the address
/// disclosure, all three, because they are the three things a user cannot discover afterwards.
#[test]
fn the_enable_prompt_with_a_primary_names_the_cost() {
    let prompt = ChainPrompt::for_press(
        &snapshot(ChainSnapshot::default(), Some(plan(Some(ServerId::new())))),
        &protocols(&[]),
    );
    assert!(prompt.enable);
    for claim in [
        "restarts the primary",
        "stop too",
        "sees the primary's IP, not yours",
    ] {
        assert!(
            prompt.body.contains(claim),
            "{claim} missing: {}",
            prompt.body
        );
    }
}

/// M-3: applied — the disable prompt, and it confirms.
#[test]
fn the_press_while_applied_asks_to_disable() {
    let prompt = ChainPrompt::for_press(
        &snapshot(applied(ServerId::new(), vec![ServerId::new()]), None),
        &protocols(&[]),
    );
    assert!(!prompt.enable);
    assert_eq!(prompt.title, " Disable chain mode? ");
    assert!(
        prompt.body.contains("keeps working as usual"),
        "{}",
        prompt.body
    );
}

/// Turning the chain off takes the third level with it, and the prompt says so — once, with the
/// count, and with the TUN only when the TUN actually rides one of those exits (`ADR-0243`).
#[test]
fn the_disable_prompt_names_the_third_level_it_also_stops() {
    let primary = ServerId::new();
    let parent = ServerId::new();
    let exit = ServerId::new();
    let mut chain = applied(primary, vec![parent]);
    chain.mega = vec![ChainMegaMember {
        parent,
        parent_port: 2081,
        server: exit,
        port: 3081,
    }];
    let plain = ChainPrompt::for_press(&snapshot(chain.clone(), None), &protocols(&[]));
    assert!(
        plain
            .body
            .contains("The third-level chain that enters through them"),
        "{}",
        plain.body
    );
    assert!(!plain.body.contains("TUN"), "no TUN is up: {}", plain.body);

    let mut desired = plan(None);
    desired.tun_enabled = true;
    desired.tun_aux_port = Some(3081);
    let with_tun = ChainPrompt::for_press(&snapshot(chain, Some(desired)), &protocols(&[]));
    assert!(
        with_tun
            .body
            .contains("The TUN exits through one of those third-level chains"),
        "{}",
        with_tun.body
    );
}

/// No implementation term reaches the interface (`R15`).
#[test]
fn no_prompt_mentions_an_implementation_term() {
    let bodies = [
        ChainPrompt::for_press(&snapshot(ChainSnapshot::default(), None), &protocols(&[])),
        ChainPrompt::for_press(
            &snapshot(ChainSnapshot::default(), Some(plan(Some(ServerId::new())))),
            &protocols(&[]),
        ),
        ChainPrompt::for_press(
            &snapshot(applied(ServerId::new(), Vec::new()), None),
            &protocols(&[]),
        ),
    ];
    for prompt in bodies {
        for term in ["chain-in", "chain-hop", "detour", "dialerProxy", "sockopt"] {
            assert!(
                !prompt.body.contains(term) && !prompt.title.contains(term),
                "{term} reached the interface: {}",
                prompt.body
            );
        }
    }
}

/// The footer's texts are held to the same rule, because they are on screen far more often.
#[test]
fn no_footer_state_mentions_an_implementation_term() {
    let states = [
        ChainFooter::Pending,
        ChainFooter::Ready,
        ChainFooter::Active { chains: 2, mega: 0 },
    ];
    for state in states {
        let text = state.text().expect("a state names itself");
        for term in ["chain-in", "chain-hop", "detour", "dialerProxy", "sockopt"] {
            assert!(!text.contains(term), "{term} reached the footer: {text}");
        }
    }
}

// ── the generation the confirmation quotes (§4.2) ────────────────────────────────────────────

/// The token is the plan's generation when there is a plan, and the applied one when there is
/// not — the same derivation `set_chain` makes, which is the point of the helper.
#[test]
fn the_quoted_generation_is_the_plans_or_the_applied_one() {
    let mut with_plan = snapshot(intent_only(), Some(plan(Some(ServerId::new()))));
    with_plan.applied.generation = 11;
    assert_eq!(plan_generation(&with_plan), 4, "the plan's generation wins");

    let mut without_plan = snapshot(intent_only(), None);
    without_plan.applied.generation = 11;
    assert_eq!(
        plan_generation(&without_plan),
        11,
        "with no plan the applied generation is the current one"
    );
}

// ── the intercepts (§7.5 M-4…M-10) ───────────────────────────────────────────────────────────

/// Every intercept has a title, a body and a defined `Enter` behaviour; the three refusals have no
/// action to release, and the four warnings do.
///
/// The split is the `R8` line: `AuxNeedsPrimary`, `Unsupported` and `AuxIsPrimary` present a
/// decision the daemon already made, so a confirmation button on them would offer to retry a
/// refusal.
#[test]
fn only_the_warnings_are_actionable() {
    let actionable = [
        ChainIntercept::SwitchPrimary {
            id: ServerId::new(),
            from: "Tokyo".to_owned(),
            to: "Oslo".to_owned(),
            quic_over_quic: false,
        },
        ChainIntercept::ZapretBypasses,
        ChainIntercept::QuicInChain {
            id: ServerId::new(),
            port: Some(2081),
        },
        ChainIntercept::DisconnectPrimary {
            id: ServerId::new(),
            name: "Tokyo".to_owned(),
            and_delete: false,
        },
        ChainIntercept::DisconnectPrimary {
            id: ServerId::new(),
            name: "Tokyo".to_owned(),
            and_delete: true,
        },
    ];
    for intercept in actionable {
        assert!(
            intercept.is_actionable(),
            "{intercept:?} releases the action it interrupted"
        );
        assert!(intercept.confirm_label().is_some());
        assert_ne!(intercept.body(), "");
    }
    let refusals = [
        ChainIntercept::AuxNeedsPrimary,
        ChainIntercept::Unsupported {
            reason: "this node cannot run through a chain".to_owned(),
        },
        ChainIntercept::AuxIsPrimary {
            reason: "A chain of one server gives no benefit.".to_owned(),
        },
    ];
    for intercept in refusals {
        assert!(
            !intercept.is_actionable(),
            "{intercept:?} is a refusal, not a question"
        );
        assert_eq!(intercept.confirm_label(), None);
        assert_ne!(intercept.body(), "");
    }
}

/// M-4 names both ends of the move: a prompt that said "switch the primary?" without saying to
/// **what** would be a question the user cannot answer.
#[test]
fn the_switch_prompt_names_both_primaries() {
    let intercept = ChainIntercept::SwitchPrimary {
        id: ServerId::new(),
        from: "Tokyo".to_owned(),
        to: "Oslo".to_owned(),
        quic_over_quic: false,
    };
    let body = intercept.body();
    assert!(body.contains("\"Oslo\""), "{body}");
    assert!(body.contains("\"Tokyo\""), "{body}");
    assert!(body.contains("dropped"), "the cost is named: {body}");
}

/// M-7's body carries the daemon's own sentence: the block reason is the actionable part, and
/// inventing a second wording here would let the modal and the refusal disagree.
#[test]
fn the_unsupported_body_carries_the_daemons_sentence() {
    let reason = "this node cannot run through a chain; for WARP, use a WireGuard node instead";
    let intercept = ChainIntercept::Unsupported {
        reason: reason.to_owned(),
    };
    assert!(intercept.body().contains(reason));
}

/// `R15`: no implementation term reaches an intercept, which is the same rule the prompts and the
/// footer are held to — and these are on screen in the middle of a flow, where a leak would be
/// read as an instruction.
#[test]
fn no_intercept_mentions_an_implementation_term() {
    let intercepts = [
        ChainIntercept::SwitchPrimary {
            id: ServerId::new(),
            from: "A".to_owned(),
            to: "B".to_owned(),
            quic_over_quic: false,
        },
        ChainIntercept::AuxNeedsPrimary,
        ChainIntercept::ZapretBypasses,
        ChainIntercept::Unsupported {
            reason: "reason".to_owned(),
        },
        ChainIntercept::QuicInChain {
            id: ServerId::new(),
            port: None,
        },
        ChainIntercept::DisconnectPrimary {
            id: ServerId::new(),
            name: "A".to_owned(),
            and_delete: false,
        },
        ChainIntercept::DisconnectPrimary {
            id: ServerId::new(),
            name: "A".to_owned(),
            and_delete: true,
        },
        ChainIntercept::AuxIsPrimary {
            reason: "reason".to_owned(),
        },
    ];
    for intercept in intercepts {
        let text = format!("{}{}", intercept.title(), intercept.body());
        for term in ["chain-in", "chain-hop", "detour", "dialerProxy", "sockopt"] {
            assert!(!text.contains(term), "{term} reached the interface: {text}");
        }
    }
}

// ── the QUIC-over-QUIC line (§7.5's last paragraph, `R2`) ───────────────────────────────────

/// A plan with a Primary and the named AUX members, which is what the line's two ends need.
fn plan_of(primary: ServerId, aux: Vec<ServerId>) -> DesiredRuntime {
    let mut plan = plan(Some(primary));
    plan.connections
        .extend(aux.into_iter().map(|server_id| RuntimeConnection {
            group_id: GroupId::new(),
            server_id,
            profile_id: ProfileId::new(),
            socks_port: None,
            primary: false,
            share_lan: false,
            parent_port: None,
        }));
    plan
}

/// The predicate is **both** ends (`R2`: «в обеих ролях»). The three negative cases are the point:
/// a single QUIC end is M-10's warning, and a line that fired on it would be a second, weaker copy
/// of a modal the user has already read.
#[test]
fn the_quic_predicate_requires_both_ends() {
    use ProtocolKind::{Hysteria2, Tuic, Vless};
    assert!(quic_over_quic(Some(Hysteria2), [Tuic]));
    assert!(quic_over_quic(Some(Tuic), [Hysteria2, Vless]));
    assert!(
        !quic_over_quic(Some(Hysteria2), [Vless]),
        "a QUIC primary alone is not QUIC over QUIC"
    );
    assert!(
        !quic_over_quic(Some(Vless), [Hysteria2]),
        "a QUIC aux alone is M-10's, not this one"
    );
    assert!(
        !quic_over_quic(None, [Hysteria2]),
        "no primary is not a pairing"
    );
    assert!(
        !quic_over_quic(Some(Hysteria2), []),
        "no AUX is not a pairing"
    );
}

/// M-2 carries the line exactly when the plan's two ends are QUIC, and the lookup is read from the
/// **plan** — which is what makes the answer true at enable time, when nothing is applied yet.
#[test]
fn the_enable_prompt_carries_the_quic_line_only_for_a_quic_pairing() {
    let primary = ServerId::new();
    let aux = ServerId::new();
    let snapshot_of = |plan: DesiredRuntime| snapshot(ChainSnapshot::default(), Some(plan));

    let both = snapshot_of(plan_of(primary, vec![aux]));
    let prompt = ChainPrompt::for_press(
        &both,
        &protocols(&[
            (primary, ProtocolKind::Hysteria2),
            (aux, ProtocolKind::Tuic),
        ]),
    );
    assert!(prompt.body.contains("QUIC over QUIC"), "{}", prompt.body);
    assert!(
        prompt.body.contains("restarts the primary"),
        "and nothing else moved"
    );

    let mixed = snapshot_of(plan_of(primary, vec![aux]));
    let prompt = ChainPrompt::for_press(
        &mixed,
        &protocols(&[
            (primary, ProtocolKind::Hysteria2),
            (aux, ProtocolKind::Vless),
        ]),
    );
    assert!(!prompt.body.contains("QUIC over QUIC"), "{}", prompt.body);
}

/// M-1 has no primary to pair with and M-3 is a disable, so neither can carry the line — and the
/// lookup is not even consulted for them.
#[test]
fn the_other_prompts_never_carry_the_quic_line() {
    let no_primary = ChainPrompt::for_press(
        &snapshot(ChainSnapshot::default(), None),
        &protocols(&[(ServerId::new(), ProtocolKind::Hysteria2)]),
    );
    assert!(!no_primary.body.contains("QUIC over QUIC"));

    let disable = ChainPrompt::for_press(
        &snapshot(applied(ServerId::new(), Vec::new()), None),
        &protocols(&[]),
    );
    assert!(!disable.body.contains("QUIC over QUIC"));
}

/// M-4 carries the **same** line from the **same** constant, so a user who reads it in one modal
/// and again in the other is told one thing about one pairing.
#[test]
fn the_switch_prompt_carries_the_same_quic_line() {
    let with = ChainIntercept::SwitchPrimary {
        id: ServerId::new(),
        from: "Tokyo".to_owned(),
        to: "Oslo".to_owned(),
        quic_over_quic: true,
    };
    assert!(with.body().contains("QUIC over QUIC"), "{}", with.body());

    let without = ChainIntercept::SwitchPrimary {
        id: ServerId::new(),
        from: "Tokyo".to_owned(),
        to: "Oslo".to_owned(),
        quic_over_quic: false,
    };
    assert!(
        !without.body().contains("QUIC over QUIC"),
        "{}",
        without.body()
    );
}

// ── M-8 and M-9 (§7.5, §8.3) ────────────────────────────────────────────────────────────────

/// M-8 names the row and the cost, and confirms.
#[test]
fn the_disconnect_prompt_names_the_row_and_its_cost() {
    let intercept = ChainIntercept::DisconnectPrimary {
        id: ServerId::new(),
        name: "Tokyo".to_owned(),
        and_delete: false,
    };
    assert_eq!(intercept.title(), " Disconnect the primary? ");
    assert_eq!(intercept.confirm_label(), Some("disconnect"));
    let body = intercept.body();
    assert!(body.contains("\"Tokyo\""), "{body}");
    assert!(body.contains("AUX server"), "the cost is named: {body}");
    assert!(
        body.contains("stays on as a plan"),
        "the mode survives the disconnect: {body}"
    );
}

/// The delete route into M-8 is a different act, so it reads as one: the title, the verb and the
/// body all say delete rather than disconnect.
#[test]
fn the_delete_route_into_m8_is_a_different_title_and_verb() {
    let intercept = ChainIntercept::DisconnectPrimary {
        id: ServerId::new(),
        name: "Tokyo".to_owned(),
        and_delete: true,
    };
    assert_eq!(intercept.title(), " Delete the primary? ");
    assert_eq!(intercept.confirm_label(), Some("delete"));
    assert!(
        intercept.body().contains("Delete \"Tokyo\""),
        "{}",
        intercept.body()
    );
}

/// M-9 is a refusal whose body **is** the daemon's sentence, verbatim: the modal and the refusal
/// cannot describe the same block differently if the modal has nothing of its own to say.
#[test]
fn m9_is_a_refusal_that_carries_the_daemons_sentence() {
    let reason = "A chain of one server gives no benefit. Use another server as the AUX channel, \
                  or disconnect the primary first.";
    let intercept = ChainIntercept::AuxIsPrimary {
        reason: reason.to_owned(),
    };
    assert_eq!(intercept.title(), " This server is the primary ");
    assert_eq!(intercept.confirm_label(), None);
    assert_eq!(intercept.body(), reason);
    assert!(!intercept.is_actionable());
}
