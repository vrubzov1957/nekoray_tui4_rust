//! Chain mode's protocol policy (handbook §4.5, `CD-11`, `ADR-0127`).
//!
//! # One table, and nothing else decides
//!
//! Whether an AUX node may run through a chain is answered here and only here (`R12`). The function
//! is pure: it reads a node's protocol, the backend the node already requires, and the protocol of
//! the Primary it would sit behind. It reads no state and performs no I/O, so the TUI and the API
//! can show its answer without deciding anything themselves (`R8`).
//!
//! # The default is "allowed"
//!
//! A protocol is refused only when it is known not to work through a chain. Everything else is
//! `Supported`. That is deliberate (`CD-11`): a new protocol should not be blocked by a table that
//! nobody thought to extend. The table is also the emergency switch (`CD-20`): a protocol found
//! broken after release moves to `Unsupported` in a patch release, and nothing else changes.

use crate::server::{ProtocolKind, RequiredBackend, ServerSpec};

/// The user name every chain-related SOCKS credential carries (`CD-05`).
///
/// The password is the per-session secret and lives in the chain session, not here.
pub const CHAIN_USER: &str = "chain";

/// A chain works, but the result is worse in a way the user should see before it starts (M-10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainWarning {
    /// QUIC (Hysteria2, TUIC) inside a chain. Its loss recovery runs on top of another tunnel.
    QuicInChain,
    /// QUIC inside a chain whose Primary is also QUIC: two congestion controllers, one on the other.
    QuicOverQuic,
}

/// A node that cannot run through a chain, and the reason in one word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainBlock {
    /// WARP over MASQUE (`usque`). `usque` has no upstream-proxy option (`CD-25`, `S6`).
    Mu,
    /// The node needs the Xray backend, which the chain's sing-box hop does not carry.
    XrayRequired,
    /// `WireGuard` through the Xray sidecar, when the `S3` spike shows `finalmask` and
    /// `sockopt.dialerProxy` do not work together on the pinned binary. Not produced yet: `S3`
    /// has not been run (see `docs/architecture/chain-spike-results-v1.md`).
    WgDisabled,
}

/// The answer for one AUX node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainSupport {
    Supported,
    Warned(ChainWarning),
    Unsupported(ChainBlock),
}

impl ChainSupport {
    /// Whether a chain may be built for the node at all. A `Warned` node may be; the warning is
    /// shown first, and the user decides.
    #[must_use]
    pub const fn is_usable(self) -> bool {
        !matches!(self, Self::Unsupported(_))
    }
}

/// Whether `aux` may run through a chain whose Primary is `primary`.
///
/// `primary` is `None` when no Primary is applied. That case is still answered, because a plan may
/// be made before its Primary is connected (`S-A`, `Q-09`).
#[must_use]
pub fn chain_support(aux: &ServerSpec, primary: Option<&ServerSpec>) -> ChainSupport {
    chain_support_for(
        aux.protocol(),
        aux.required_backend(),
        primary.map(ServerSpec::protocol),
    )
}

/// The table itself, over the three facts it reads. Kept separate so each row is testable without
/// building a full server specification.
fn chain_support_for(
    aux: ProtocolKind,
    backend: RequiredBackend,
    primary: Option<ProtocolKind>,
) -> ChainSupport {
    // Checked first: `usque` is refused whatever its backend says, and its backend is `sing-box`.
    if aux == ProtocolKind::Mu {
        return ChainSupport::Unsupported(ChainBlock::Mu);
    }
    if backend == RequiredBackend::Xray {
        return ChainSupport::Unsupported(ChainBlock::XrayRequired);
    }
    match aux {
        ProtocolKind::Hysteria2 | ProtocolKind::Tuic => {
            if primary.is_some_and(is_quic) {
                ChainSupport::Warned(ChainWarning::QuicOverQuic)
            } else {
                ChainSupport::Warned(ChainWarning::QuicInChain)
            }
        }
        // `Wgx` is `Supported` here. Whether it stays so depends on `S3`, which has not run; the
        // `WgDisabled` block is the answer if it fails, and it is not produced until then.
        _ => ChainSupport::Supported,
    }
}

/// The QUIC-based protocols, the only ones whose warning depends on the Primary.
const fn is_quic(protocol: ProtocolKind) -> bool {
    matches!(protocol, ProtocolKind::Hysteria2 | ProtocolKind::Tuic)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{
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

    /// The default is "allowed": an ordinary VLESS node needs nothing from Xray and is usable.
    #[test]
    fn an_ordinary_node_is_supported_through_a_chain() {
        let aux = vless(Some("xtls-rprx-vision"));
        assert_eq!(aux.required_backend(), RequiredBackend::SingBox);
        assert_eq!(chain_support(&aux, None), ChainSupport::Supported);
        assert_eq!(
            chain_support(&aux, Some(&vless(None))),
            ChainSupport::Supported
        );
    }

    /// The Xray-only classification from `ServerSpec::required_backend` is the refusal, and the
    /// table does not keep a second copy of it. Here it is driven by the real vision-udp443 flow.
    #[test]
    fn a_node_that_needs_xray_is_refused_with_the_xray_reason() {
        let aux = vless(Some("xtls-rprx-vision-udp443"));
        assert_eq!(aux.required_backend(), RequiredBackend::Xray);
        assert_eq!(
            chain_support(&aux, None),
            ChainSupport::Unsupported(ChainBlock::XrayRequired)
        );
        assert!(!chain_support(&aux, None).is_usable());
    }

    /// Row by row, over the facts the table reads. The rows below are the table in §4.5.
    #[test]
    fn each_row_of_the_table_gives_its_answer() {
        use ProtocolKind as P;
        let sing = RequiredBackend::SingBox;
        let xray = RequiredBackend::Xray;

        // Supported rows.
        for kind in [
            P::Vless,
            P::Vmess,
            P::Trojan,
            P::Shadowsocks,
            P::Socks,
            P::Wgx,
        ] {
            assert_eq!(
                chain_support_for(kind, sing, None),
                ChainSupport::Supported,
                "{kind}"
            );
        }

        // QUIC: a warning, and a stronger one over a QUIC Primary.
        for kind in [P::Hysteria2, P::Tuic] {
            assert_eq!(
                chain_support_for(kind, sing, Some(P::Vless)),
                ChainSupport::Warned(ChainWarning::QuicInChain),
                "{kind} over TCP primary"
            );
            assert_eq!(
                chain_support_for(kind, sing, Some(P::Hysteria2)),
                ChainSupport::Warned(ChainWarning::QuicOverQuic),
                "{kind} over QUIC primary"
            );
        }

        // Mu is refused whatever the backend says.
        assert_eq!(
            chain_support_for(P::Mu, sing, None),
            ChainSupport::Unsupported(ChainBlock::Mu)
        );
        assert_eq!(
            chain_support_for(P::Mu, xray, None),
            ChainSupport::Unsupported(ChainBlock::Mu)
        );

        // Any node that needs Xray is refused, whatever its protocol.
        assert_eq!(
            chain_support_for(P::Vless, xray, None),
            ChainSupport::Unsupported(ChainBlock::XrayRequired)
        );
    }

    /// A QUIC primary warns only QUIC auxiliaries. A TCP auxiliary over a QUIC primary is not the
    /// case the warning describes, so it is `Supported`.
    #[test]
    fn a_quic_primary_does_not_warn_a_tcp_auxiliary() {
        assert_eq!(
            chain_support_for(
                ProtocolKind::Vless,
                RequiredBackend::SingBox,
                Some(ProtocolKind::Hysteria2)
            ),
            ChainSupport::Supported
        );
    }
}
