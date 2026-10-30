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
    ServerId, ServerSpec, chain_support,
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
        ChainBlock::XrayRequired => {
            "this node needs a backend the chain does not carry; use it as the primary instead"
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

    /// A node that needs the Xray backend is refused by name, and the refusal carries the block's
    /// sentence rather than an internal term.
    #[test]
    fn an_xray_only_member_refuses_the_enable() {
        let members = [vless(Some("xtls-rprx-vision-udp443"))];
        let error = check_members(&members, None).expect_err("an Xray-only member is refused");
        assert_eq!(error.code, ErrorCode::ChainUnsupportedProtocol);
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| { detail == refusal_text(ChainBlock::XrayRequired) }),
            "the detail names the reason a user can act on: {:?}",
            error.detail
        );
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

    /// A node that cannot go through a chain is **refused**, not measured direct (`R2`). The refusal
    /// carries the block's own sentence, so this site says what the enable pre-flight and the AUX
    /// connect say about the same node.
    #[test]
    fn a_node_that_cannot_chain_is_refused_rather_than_measured_directly() {
        let primary = ServerId::new();
        let node = ServerId::new();
        let snapshot = applied_snapshot(primary);
        let xray_only = vless(Some("xtls-rprx-vision-udp443"));
        let error = measurement_route(&snapshot, node, &xray_only, Some(&vless(None)))
            .expect_err("an Xray-only node cannot be measured through a chain");
        assert_eq!(error.code, ErrorCode::ChainUnsupportedProtocol);
        assert_eq!(
            error.detail.as_deref(),
            Some(refusal_text(ChainBlock::XrayRequired)),
            "the refusal names the reason a user can act on"
        );
        assert!(
            error.message.contains("VLESS"),
            "the message names the protocol: {}",
            error.message
        );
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
}
