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
mod tests;
