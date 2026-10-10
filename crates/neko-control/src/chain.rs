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
    ChainBlock, ChainSupport, ChainWarning, ErrorCode, PublicError, ServerSpec, chain_support,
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

/// Check every AUX member against [`chain_support`] (`CD-12`, `§5.2` step 1).
///
/// `primary` is the spec of the node that would carry the chain, or `None` when no Primary is
/// connected yet. A plan with no Primary is legitimate (`S-A`), so the check still runs and answers
/// what it can; the missing-Primary refusal is the connect path's, not the enable pre-flight's.
///
/// # Errors
///
/// [`ErrorCode::UnsupportedProtocol`] for the **first** member that cannot chain, with the node's
/// protocol and the block's sentence in the detail. Fail-closed (`CD-12`): the whole enable is
/// refused rather than applying a plan the compiler could not build a hop for.
pub fn check_members<'a, I>(members: I, primary: Option<&ServerSpec>) -> Result<(), PublicError>
where
    I: IntoIterator<Item = &'a ServerSpec>,
{
    for member in members {
        if let ChainSupport::Unsupported(block) = chain_support(member, primary) {
            return Err(PublicError::new(
                ErrorCode::UnsupportedProtocol,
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

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{
        Endpoint, ImportFormat, SecretString, SourceKind, SourceMeta, TlsMode, TlsOptions,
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
        assert_eq!(error.code, ErrorCode::UnsupportedProtocol);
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
}
