//! Chain mode's control-side policy: the pre-flight an apply runs before it touches a process
//! (handbook §5.1, §5.2 step 1, `CD-11`, `CD-12`).
//!
//! # Why this is not in the TUI or the API
//!
//! Whether a node may sit behind a chain is a **fact**, and its single source is
//! [`neko_domain::chain_support`] (`R12`). The pre-flight here is where control asks that question
//! and turns a refusal into the error an apply returns, so the TUI and the API can present the
//! answer without recomputing it (`R8`). Nothing here starts a process or reads the runtime: it is a
//! pure function over the plan's specifications, which is what makes it testable without a stand.

use neko_domain::{
    ChainBlock, ChainRoute, ChainSupport, ChainWarning, ErrorCode, PublicError, RuntimeSnapshot,
    ServerId, ServerSpec, chain_support, mega_support,
};

/// The sentence a user reads when a protocol cannot go through a chain (M-7), without any internal
/// term (`R15`).
///
/// One function rather than a message written at each refusal site: the enable pre-flight and the
/// per-AUX connect path must say the same thing about the same block, or the reason a node is refused
/// would depend on which button was pressed.
#[must_use]
pub fn refusal_text(block: ChainBlock) -> &'static str {
    match block {
        ChainBlock::Mu => {
            "this node cannot run through a chain; for WARP, use a WireGuard node instead"
        }
        // Never produced since `ADR-0210`: an Xray-required node runs as an Xray sidecar with its own
        // chain hop. The sentence is kept because the enum arm is, and a stored message that names the
        // block has to stay readable.
        ChainBlock::XrayRequired => {
            "this node needed a backend the chain did not carry in an earlier version; it now runs \
             through its own sidecar"
        }
        ChainBlock::WgDisabled => "WireGuard through the chain is disabled on this build",
    }
}

/// The sentence that explains why one server cannot hold both roles (`§7.5` M-9), without any internal
/// term (`R15`).
///
/// `chain_intent` picks the **reason**, because the two cases are genuinely different and the user is
/// owed the true one: with chain mode on, the point is that a chain of one server buys nothing; with it
/// off, the point is simply that a server is either the Primary or an AUX channel. One function rather
/// than a string at the refusal site, so the daemon's message and the modal that presents it cannot
/// come to disagree (`R12`).
#[must_use]
pub fn aux_matches_primary_text(chain_intent: bool) -> &'static str {
    if chain_intent {
        "A chain of one server gives no benefit. Use another server as the AUX channel, or \
         disconnect the primary first."
    } else {
        "A server is either the primary or an AUX channel. Use another server, or disconnect the \
         primary first."
    }
}

/// Whether turning chain mode **off** also releases every AUX channel.
///
/// # This is a product decision, and it is not settled
///
/// Chain mode is a promise about *where traffic goes* (`R2`): an AUX that exists to run behind the
/// hop has no business dialling out on its own the moment the hop is removed. Turning the mode off
/// used to leave the AUX listeners running with no chain in their config, so they silently became
/// direct channels — the exact outcome the mode exists to prevent, arrived at by *leaving* it.
///
/// The opposite reading is defensible: a user who disables the chain may still want the channels
/// they had, now direct, rather than losing them. That is a decision for the product owner, not for
/// the call site, so it lives here as a named constant. `true` (today) releases every non-Primary
/// connection when chain mode is turned off; `false` keeps them and lets them come up independently.
///
/// The constant is read in exactly one place, [`connections_after_chain_off`], so flipping it is one
/// edit and the two behaviours are pinned by the same test.
pub const RELEASE_AUX_ON_CHAIN_OFF: bool = true;

/// The connections that survive chain mode being turned off.
///
/// A pure function over the plan's member list rather than an expression at the call site, because
/// the decision above is the kind that must be testable without a runtime, a database or a Key of
/// its own. The Primary is kept in both readings: chain mode is a property of the *AUX* channels, and
/// dropping the connection the user pressed `Enter` on would be a second, unasked-for action.
#[must_use]
pub fn connections_after_chain_off(
    connections: Vec<neko_domain::RuntimeConnection>,
) -> Vec<neko_domain::RuntimeConnection> {
    if RELEASE_AUX_ON_CHAIN_OFF {
        connections
            .into_iter()
            .filter(|connection| connection.primary)
            .collect()
    } else {
        connections
    }
}

/// Check every AUX member against [`chain_support`] (`CD-12`, `§5.2` step 1).
///
/// `primary` is the spec of the node that would carry the chain, or `None` when no Primary is
/// connected yet. A plan with no Primary is legitimate (`S-A`), so the check still runs and answers
/// what it can; the missing-Primary refusal is the connect path's, not the enable pre-flight's.
///
/// Called from **two** sites — the enable pre-flight and the per-AUX connect — and that is why it
/// takes an iterator rather than a single spec: the two must refuse the same node the same way, and a
/// second copy of the loop is how they would come to disagree.
///
/// # Errors
///
/// [`ErrorCode::ChainUnsupportedProtocol`] for the **first** member that cannot chain, with the node's
/// protocol in the message and the block's sentence in the detail. Fail-closed (`CD-12`): the whole
/// enable is refused rather than applying a plan the compiler could not build a hop for.
pub fn check_members<'a, I>(members: I, primary: Option<&ServerSpec>) -> Result<(), PublicError>
where
    I: IntoIterator<Item = &'a ServerSpec>,
{
    for member in members {
        if let ChainSupport::Unsupported(block) = chain_support(member, primary) {
            // §9's `chain.refused`, emitted **at** the refusal rather than by each caller: the two
            // sites that use this loop must log the same thing about the same block, and a log line
            // written by the caller is how they would come to differ. The block itself is logged, so a
            // reader can tell "this node can never chain" from "this node cannot chain behind *that*
            // primary" without reproducing anything.
            tracing::info!(
                target: neko_domain::CHAIN_LOG_TARGET,
                event = neko_domain::CHAIN_LOG_REFUSED,
                code = ?ErrorCode::ChainUnsupportedProtocol,
                protocol = %member.protocol(),
                role = "aux",
                block = ?block,
                "a chain member was refused"
            );
            return Err(PublicError::new(
                ErrorCode::ChainUnsupportedProtocol,
                format!("{} cannot be used through a chain", member.protocol()),
            )
            .detail(refusal_text(block)));
        }
    }
    Ok(())
}

/// The strongest warning across the members, if any (`M-10`).
///
/// `QuicOverQuic` outranks `QuicInChain`: it is the same QUIC-in-chain case with a QUIC Primary on
/// top, and the modal's conditional line is about exactly that. This is what the TUI reads to decide
/// whether M-10 is shown; the decision of whether to proceed is the user's (`Q-08`).
#[must_use]
pub fn strongest_warning<'a, I>(members: I, primary: Option<&ServerSpec>) -> Option<ChainWarning>
where
    I: IntoIterator<Item = &'a ServerSpec>,
{
    let mut strongest = None;
    for member in members {
        if let ChainSupport::Warned(warning) = chain_support(member, primary) {
            strongest = match (strongest, warning) {
                (_, ChainWarning::QuicOverQuic) => Some(ChainWarning::QuicOverQuic),
                (None, warning) => Some(warning),
                (existing, _) => existing,
            };
        }
    }
    strongest
}

/// The third-level counterpart of [`check_members`] (`ADR-0242`).
///
/// The child is judged against its **immediate parent** rather than the Primary: the two congestion
/// controllers of a QUIC pair meet at that hop and nowhere else (`M-10`), and an AUX is the entry the
/// child actually dials. One site — the mega key — so the refusal cannot drift from the one the
/// compiler would produce.
///
/// # Errors
///
/// [`ErrorCode::ChainUnsupportedProtocol`] for the child that cannot sit behind this parent, with the
/// block's sentence in the detail (the same sentence every other refusal uses).
pub fn check_mega_members<'a, I>(children: I, parent: &ServerSpec) -> Result<(), PublicError>
where
    I: IntoIterator<Item = &'a ServerSpec>,
{
    for child in children {
        if let ChainSupport::Unsupported(block) = mega_support(child, parent) {
            tracing::info!(
                target: neko_domain::CHAIN_LOG_TARGET,
                event = neko_domain::CHAIN_LOG_REFUSED,
                code = ?ErrorCode::ChainUnsupportedProtocol,
                protocol = %child.protocol(),
                role = "mega",
                block = ?block,
                "a third-level member was refused"
            );
            return Err(PublicError::new(
                ErrorCode::ChainUnsupportedProtocol,
                format!(
                    "{} cannot be used behind this AUX channel",
                    child.protocol()
                ),
            )
            .detail(refusal_text(block)));
        }
    }
    Ok(())
}

/// The caveat a third-level child carries, if any (`M-10`, `ADR-0242`).
///
/// A named single-node form of [`strongest_warning`], because the TUI shows the mega key's warning
/// **before** the act and has exactly one child in hand: the row under the cursor.
#[must_use]
pub fn mega_warning(child: &ServerSpec, parent: &ServerSpec) -> Option<ChainWarning> {
    match mega_support(child, parent) {
        ChainSupport::Warned(warning) => Some(warning),
        _ => None,
    }
}

/// How a measurement of `server_id` reaches its node: directly, or through an applied chain
/// (`S-I`, `S-I′`, `§5.3`, `R2`, `R12`).
///
/// Pure over the snapshot and the two specs, and that is the point: reaching an **applied** chain
/// through the service needs a real `sing-box`, and this decision is exactly the part worth pinning
/// without one. `primary_spec` is the spec of the node in the Primary role, or `None` when the plan
/// holds none — the same shape [`check_members`] takes, for the same reason.
///
/// Three answers, each a different fact:
///
/// * `Ok(None)` — no chain is applied, or the node **is** the Primary. The Primary's own dial is the
///   chain's entry rather than a hop through it (`CD-15`), so measuring it is an ordinary measurement
///   and its result is not marked.
/// * `Ok(Some(route))` — the node is measured through the chain.
/// * `Err` — a chain is applied and the node cannot go through it. Refused rather than measured
///   directly: a direct measurement while the chain is on is the outcome `R2` exists to prevent, and
///   a row marked "not through chain" would make the leak look like an ordinary result.
///
/// # Errors
///
/// [`ErrorCode::ChainUnsupportedProtocol`] for a node whose [`chain_support`] is `Unsupported`, with
/// the block's sentence in the detail — the same sentence the enable pre-flight and the AUX connect
/// use, so one block is described one way wherever it is met.
pub fn measurement_route(
    snapshot: &RuntimeSnapshot,
    server_id: ServerId,
    spec: &ServerSpec,
    primary_spec: Option<&ServerSpec>,
) -> Result<Option<ChainRoute>, PublicError> {
    // `applied` is the fact that matters: a `chain-in` listener exists only then.
    if snapshot.applied.chain.is_none() {
        return Ok(None);
    }
    let Some(desired) = snapshot.desired.as_ref() else {
        return Ok(None);
    };
    let Some(session) = desired.chain.as_ref() else {
        return Ok(None);
    };
    let Some(primary) = desired.primary() else {
        return Ok(None);
    };
    if primary.server_id == server_id {
        return Ok(None);
    }
    if let ChainSupport::Unsupported(block) = chain_support(spec, primary_spec) {
        // §9's `chain.refused`, the measurement's own site. `role = "measurement"` rather than `"aux"`
        // so a reader can tell the two apart: the same node can be refused for a different reason
        // here, because the test sidecar carries no hop (`ADR-0137`) and this is the refusal that
        // produces the red `error` row a user asks about.
        tracing::info!(
            target: neko_domain::CHAIN_LOG_TARGET,
            event = neko_domain::CHAIN_LOG_REFUSED,
            code = ?ErrorCode::ChainUnsupportedProtocol,
            server = %server_id,
            protocol = %spec.protocol(),
            role = "measurement",
            block = ?block,
            "a chained measurement was refused"
        );
        return Err(PublicError::new(
            ErrorCode::ChainUnsupportedProtocol,
            format!("{} cannot be measured through a chain", spec.protocol()),
        )
        .detail(refusal_text(block)));
    }
    Ok(Some(ChainRoute::from_session(session)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{
        AppliedChain, AppliedRuntime, ChainSession, DesiredRuntime, Endpoint, ImportFormat,
        ProfileId, RuntimeConnection, SecretString, SourceKind, SourceMeta, TlsMode, TlsOptions,
        Transport, VlessSpec,
    };

    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::Uri,
        }
    }

    fn vless(flow: Option<&str>) -> ServerSpec {
        ServerSpec::Vless(VlessSpec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
            flow: flow.map(str::to_owned),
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

    /// An ordinary node is admitted, so the enable is not refused by a table that does not know it.
    #[test]
    fn an_ordinary_member_passes_the_preflight() {
        let members = [vless(None)];
        assert!(check_members(&members, None).is_ok());
        assert_eq!(strongest_warning(&members, None), None);
    }

    /// A node that needs the Xray backend **passes** the pre-flight (`ADR-0210`): it runs as an Xray
    /// sidecar with its own `chain-hop`, so the backend stopped being a reason to refuse.
    #[test]
    fn an_xray_only_member_passes_the_preflight() {
        let members = [vless(Some("xtls-rprx-vision-udp443"))];
        assert!(check_members(&members, None).is_ok());
        assert_eq!(strongest_warning(&members, None), None);
    }

    fn hysteria2() -> ServerSpec {
        ServerSpec::Hysteria2(neko_domain::Hysteria2Spec {
            endpoint: Endpoint {
                host: "hy.example".into(),
                port: 443,
            },
            password: SecretString::new("secret"),
            tls: TlsOptions {
                mode: TlsMode::Tls,
                server_name: Some("hy.example".into()),
                ..TlsOptions::default()
            },
            obfs: None,
            obfs_password: None,
            up_mbps: None,
            down_mbps: None,
            server_ports: Vec::new(),
            hop_interval: None,
            source: source(),
        })
    }

    /// M-10's input: a QUIC member warns, and a QUIC Primary makes the warning the stronger one. The
    /// table itself is exhaustively tested in `neko-domain`; this is the aggregation over a plan.
    #[test]
    fn a_quic_member_warns_and_a_quic_primary_escalates_it() {
        let quic = hysteria2();
        assert_eq!(
            strongest_warning([&quic], Some(&vless(None))),
            Some(ChainWarning::QuicInChain)
        );
        assert_eq!(
            strongest_warning([&quic], Some(&hysteria2())),
            Some(ChainWarning::QuicOverQuic)
        );
    }

    // ── the measurement's route (`S-I`, `S-I′`) ──────────────────────────────────────────────────

    /// A snapshot with a chain **applied** through `primary`, and the session that carries it.
    fn applied_snapshot(primary: ServerId) -> RuntimeSnapshot {
        RuntimeSnapshot {
            desired: Some(DesiredRuntime {
                generation: 3,
                profile_id: ProfileId::new(),
                socks_enabled: true,
                tun_enabled: false,
                tun_aux_port: None,
                connections: vec![RuntimeConnection {
                    group_id: neko_domain::GroupId::new(),
                    server_id: primary,
                    profile_id: ProfileId::new(),
                    socks_port: Some(2080),
                    primary: true,
                    share_lan: false,
                    parent_port: None,
                }],
                chain: Some(ChainSession {
                    port: 20_417,
                    password: SecretString::new("session-secret"),
                    generation: 3,
                }),
            }),
            applied: AppliedRuntime {
                chain: Some(AppliedChain {
                    session_generation: 3,
                    epoch: 1,
                    primary,
                }),
                ..AppliedRuntime::default()
            },
            ..RuntimeSnapshot::default()
        }
    }

    /// Intent on, nothing applied (`S-A`): there is no `chain-in` to measure through, so the answer
    /// is "direct" — and the *operation* refusal (`S-I′`) is the guard's, not this function's.
    #[test]
    fn with_no_applied_chain_a_measurement_is_direct() {
        let snapshot = RuntimeSnapshot {
            desired: applied_snapshot(ServerId::new()).desired,
            ..RuntimeSnapshot::default()
        };
        assert_eq!(
            measurement_route(&snapshot, ServerId::new(), &vless(None), None),
            Ok(None)
        );
    }

    /// The Primary's own dial is the chain's entry, not a hop through it (`CD-15`), so measuring it
    /// is an ordinary measurement and its result is not marked as chained.
    #[test]
    fn the_primary_is_measured_directly() {
        let primary = ServerId::new();
        let snapshot = applied_snapshot(primary);
        assert_eq!(
            measurement_route(&snapshot, primary, &vless(None), Some(&vless(None))),
            Ok(None)
        );
    }

    /// A non-Primary member is measured through the chain, and the route carries the session's own
    /// port and password — the same pair the AUX hop and the `WGx` sidecar use.
    #[test]
    fn a_member_is_measured_through_the_chain() {
        let primary = ServerId::new();
        let node = ServerId::new();
        let snapshot = applied_snapshot(primary);
        let route = measurement_route(&snapshot, node, &vless(None), Some(&vless(None)))
            .expect("a chained measurement")
            .expect("a route");
        assert_eq!(route.port, 20_417);
        assert_eq!(route.password.expose(), "session-secret");
    }

    /// Measured **through** the chain, not direct (`R2`, `CD-13`): since `ADR-0210` the Xray-required
    /// node has a sidecar that carries the hop, so refusing it would deny a measurement the product
    /// can produce.
    #[test]
    fn an_xray_only_node_is_measured_through_the_chain() {
        let primary = ServerId::new();
        let node = ServerId::new();
        let snapshot = applied_snapshot(primary);
        let xray_only = vless(Some("xtls-rprx-vision-udp443"));
        let route = measurement_route(&snapshot, node, &xray_only, Some(&vless(None)))
            .expect("an Xray-only node may be measured through a chain");
        let route = route.expect("a route through the applied chain");
        assert_eq!(route.port, 20_417);
        assert_eq!(route.password.expose(), "session-secret");
    }

    /// The refusal is about the **role**, not about the node: the same Xray-only spec is measured
    /// normally when it is the Primary, because the Primary is never chained (`CD-15`). A check that
    /// looked at the spec alone would refuse the one node the user most needs a number for.
    #[test]
    fn the_primary_is_never_refused_for_needing_a_backend() {
        let primary = ServerId::new();
        let snapshot = applied_snapshot(primary);
        let xray_only = vless(Some("xtls-rprx-vision-udp443"));
        assert_eq!(
            measurement_route(&snapshot, primary, &xray_only, Some(&xray_only)),
            Ok(None)
        );
    }

    /// A **warned** member is measured, not refused (`M-10`, `Q-08`). This is the line between the
    /// table's two negative answers and it is the one a user is most likely to misread: `Warned` is
    /// advice about performance, so the measurement must run and the row must be able to earn a real
    /// number — a refusal here would turn "this may be slower" into a red `error` for a node that
    /// works, which is the outcome the policy table exists to avoid. `QUIC in a chain` is the case
    /// this is written for: the modal asks the user to proceed, and once they have, the probe is the
    /// ordinary chained probe.
    #[test]
    fn a_warned_member_is_measured_through_the_chain_rather_than_refused() {
        let primary = ServerId::new();
        let node = ServerId::new();
        let snapshot = applied_snapshot(primary);
        let quic = hysteria2();
        assert_eq!(
            chain_support(&quic, Some(&vless(None))),
            ChainSupport::Warned(ChainWarning::QuicInChain),
            "the table warns about this member; it does not block it"
        );
        let route = measurement_route(&snapshot, node, &quic, Some(&vless(None)))
            .expect("a warned member is not refused")
            .expect("and it is measured through the chain");
        assert_eq!(route.port, 20_417);
    }

    // ── the two roles (§7.5 M-9) ────────────────────────────────────────────────────────────────

    /// With chain mode on, the reason a server cannot hold both roles is the one M-9 gives: a chain of
    /// one server buys nothing. The sentence is the daemon's, so the modal that presents it cannot
    /// drift from the refusal that produced it (`R12`).
    #[test]
    fn the_chain_reason_names_the_chain_of_one() {
        let text = aux_matches_primary_text(true);
        assert!(text.contains("chain of one"), "{text}");
        assert!(text.contains("disconnect the primary first"), "{text}");
    }

    /// With chain mode **off** the same refusal has a different, truthful reason: there is no chain to
    /// be of one, and telling a user about a chain they did not turn on would be the wrong sentence in
    /// front of the right refusal.
    #[test]
    fn the_no_chain_reason_does_not_mention_a_chain_of_one() {
        let text = aux_matches_primary_text(false);
        assert!(!text.contains("chain of one"), "{text}");
        assert!(text.contains("primary or an AUX channel"), "{text}");
        assert!(text.contains("disconnect the primary first"), "{text}");
    }

    /// `R15`: neither sentence names any machinery. They are on screen in the middle of a flow, where
    /// a leaked implementation term would read as an instruction.
    #[test]
    fn neither_reason_names_an_implementation_term() {
        for chain_intent in [true, false] {
            let text = aux_matches_primary_text(chain_intent);
            for term in ["chain-in", "chain-hop", "detour", "dialerProxy", "sockopt"] {
                assert!(!text.contains(term), "{term} reached the interface: {text}");
            }
        }
    }

    // ── turning chain mode off (RELEASE_AUX_ON_CHAIN_OFF) ───────────────────────────────────────

    fn connection(server: neko_domain::ServerId, primary: bool) -> neko_domain::RuntimeConnection {
        neko_domain::RuntimeConnection {
            group_id: neko_domain::GroupId::new(),
            server_id: server,
            profile_id: neko_domain::ProfileId::new(),
            socks_port: Some(if primary { 2080 } else { 2081 }),
            primary,
            share_lan: false,
            parent_port: None,
        }
    }

    /// The constant is the whole policy, and its two readings are both pinned here so that flipping
    /// it cannot silently change which connections survive.
    ///
    /// With `RELEASE_AUX_ON_CHAIN_OFF` true — today's value — chain mode off leaves exactly the
    /// Primary: an AUX that existed to run behind the hop must not survive as a direct channel. The
    /// Primary is kept in both readings, because chain mode is a statement about the AUX channels and
    /// removing the connection the user chose would be a second action.
    #[test]
    fn chain_off_releases_every_aux_but_keeps_the_primary() {
        let primary = neko_domain::ServerId::new();
        let plan = vec![
            connection(primary, true),
            connection(neko_domain::ServerId::new(), false),
            connection(neko_domain::ServerId::new(), false),
        ];
        let kept = connections_after_chain_off(plan);
        if RELEASE_AUX_ON_CHAIN_OFF {
            assert_eq!(kept.len(), 1, "only the Primary survives: {kept:?}");
            assert!(kept[0].primary);
            assert_eq!(kept[0].server_id, primary);
        } else {
            assert_eq!(
                kept.len(),
                3,
                "the other reading keeps every channel: {kept:?}"
            );
        }
    }

    /// The boundary the release must not cross: an **AUX-only** plan has no member to keep, and the
    /// function must say so rather than inventing one. The caller reads this emptiness as "nothing to
    /// show", which is why `socks_enabled` is recomputed from the result.
    #[test]
    fn chain_off_over_an_aux_only_plan_releases_everything() {
        let plan = vec![
            connection(neko_domain::ServerId::new(), false),
            connection(neko_domain::ServerId::new(), false),
        ];
        let kept = connections_after_chain_off(plan);
        if RELEASE_AUX_ON_CHAIN_OFF {
            assert!(
                kept.is_empty(),
                "an AUX-only plan has no Primary to keep: {kept:?}"
            );
        } else {
            assert_eq!(kept.len(), 2);
        }
    }

    /// The release reaches the TUN too, through the model's own rule rather than a second copy of it:
    /// a TUN that exits through the released AUX has no channel left, so `normalize` takes it down.
    /// The composition is asserted here because the call site relies on it without restating it.
    #[test]
    fn chain_off_takes_down_a_tun_that_exited_through_an_aux() {
        if !RELEASE_AUX_ON_CHAIN_OFF {
            return;
        }
        let mut aux = connection(neko_domain::ServerId::new(), false);
        aux.socks_port = Some(2081);
        let desired = neko_domain::DesiredRuntime {
            generation: 1,
            profile_id: neko_domain::ProfileId::new(),
            socks_enabled: true,
            tun_enabled: true,
            tun_aux_port: Some(2081),
            connections: vec![connection(neko_domain::ServerId::new(), true), aux],
            chain: None,
        };
        let mut next = desired;
        next.connections = connections_after_chain_off(std::mem::take(&mut next.connections));
        let normalized = next.normalize().expect("the Primary is still a connection");
        assert!(
            !normalized.tun_enabled,
            "the TUN's channel was released, so the TUN comes down with it"
        );
        assert_eq!(normalized.tun_aux_port, None);
    }

    /// The third-level table is read with the **immediate parent**, not the Primary (`ADR-0242`):
    /// QUIC over QUIC is `QuicOverQuic` at that hop even when the Primary is TCP.
    #[test]
    fn a_third_level_is_judged_against_its_parent() {
        assert_eq!(
            mega_warning(&hysteria2(), &vless(None)),
            Some(ChainWarning::QuicInChain)
        );
        assert_eq!(
            mega_warning(&hysteria2(), &hysteria2()),
            Some(ChainWarning::QuicOverQuic)
        );
        assert_eq!(mega_warning(&vless(None), &hysteria2()), None);
        assert!(check_mega_members([&vless(None)], &hysteria2()).is_ok());
    }

    /// Turning the chain off releases the third level with it: a child has no entry of its own, so
    /// keeping it would be the direct listener the mode exists to prevent (`R2`).
    #[test]
    fn chain_off_releases_the_third_level() {
        if !RELEASE_AUX_ON_CHAIN_OFF {
            return;
        }
        let mut child = connection(neko_domain::ServerId::new(), false);
        child.parent_port = Some(2081);
        child.socks_port = Some(3081);
        let plan = vec![connection(neko_domain::ServerId::new(), true), child];
        let kept = connections_after_chain_off(plan);
        assert_eq!(kept.len(), 1);
        assert!(kept[0].primary);
    }
}
