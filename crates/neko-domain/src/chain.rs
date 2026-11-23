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

use crate::ids::ServerId;
use crate::server::{ProtocolKind, SecretString, ServerSpec};
use serde::{Deserialize, Serialize};

/// The user name every chain-related SOCKS credential carries (`CD-05`).
///
/// The password is the per-session secret and lives in the chain session, not here.
pub const CHAIN_USER: &str = "chain";

// ── Diagnostics (handbook §9) ───────────────────────────────────────────────────────────────────
//
// §9 makes chain logging **mandatory**: six events, written to the existing rotating diagnostics
// stream under one `tracing` target, so that a support conversation about chain mode has a record
// without anyone having to reproduce it. Until iteration 50 none of them existed, and the cost of
// that was measured: a live investigation of the measurement path had to be conducted by reading
// sing-box's own stderr, because the product said nothing.
//
// # Why the *names* live here
//
// `neko-domain` is the pure crate — types, policy, ports, errors — and has no `tracing` dependency;
// it must not gain one, because logging is I/O and this crate is the one thing in the workspace that
// does not do any. The two crates that *do* emit (`neko-runtime` and `neko-control`) do not depend on
// each other, so neither can own a list the other reads. String constants are the one thing all three
// can share without moving a dependency: the spelling is stated once here, and each site emits it.
//
// # The rule the emissions are held to
//
// A chain event may name the generation, the epoch, the port, the server and the error code. It may
// **not** carry the session password (`R11`, `CD-21`). That is not left to discipline: the password is
// a [`SecretString`](crate::SecretString), whose `Debug` prints `<redacted>`, and
// `scripts/verify-static.py` asserts no emission site names it.

/// The `tracing` target every chain diagnostic uses.
pub const CHAIN_LOG_TARGET: &str = "chain";

/// The chain intent was switched on or off. Fields: `enabled`, `generation`.
pub const CHAIN_LOG_INTENT_CHANGED: &str = "chain.intent_changed";
/// An apply produced a live `chain-in`. Fields: `generation`, `epoch`, `primary`.
pub const CHAIN_LOG_APPLIED: &str = "chain.applied";
/// An operation was refused because of chain. Fields: `code`, `server`, `role`.
pub const CHAIN_LOG_REFUSED: &str = "chain.refused";
/// An admissible `chain-in` port was taken and the next one was tried. Fields: `port`.
pub const CHAIN_LOG_PORT_RETRY: &str = "chain.port_retry";
/// The `WGx` sidecar was rebuilt because the chain's `epoch` moved. Fields: `epoch`.
pub const CHAIN_LOG_SIDECAR_RESTARTED: &str = "chain.sidecar_restarted";
/// A chained measurement was cancelled, normally by a generation bump. Fields: `server`.
pub const CHAIN_LOG_MEASURE_CANCELLED: &str = "chain.measure_cancelled";
/// The applied plan's own upstream stopped answering, or its Primary was gone, and the plan was
/// re-applied. Fields: `reason`, `generation`, `strikes`, `attempt`.
pub const CHAIN_LOG_UPSTREAM_RESTARTED: &str = "chain.upstream_restarted";

/// Every chain event name, for the static verifier and for a reader who wants the list in one place.
pub const CHAIN_LOG_EVENTS: &[&str] = &[
    CHAIN_LOG_INTENT_CHANGED,
    CHAIN_LOG_APPLIED,
    CHAIN_LOG_REFUSED,
    CHAIN_LOG_PORT_RETRY,
    CHAIN_LOG_SIDECAR_RESTARTED,
    CHAIN_LOG_MEASURE_CANCELLED,
    CHAIN_LOG_UPSTREAM_RESTARTED,
];

/// The chain **intent** (`CD-01`): `Some` means the user asked for chain mode.
///
/// It exists only while intent is on, and its `port` and `password` are fixed for that whole time
/// (`CD-05`). It lives in [`crate::DesiredRuntime::chain`] and is never written to disk or to a
/// snapshot: the password is a secret (`R11`) and the intent itself is not persisted (`CD-01`).
///
/// The password is a [`SecretString`], so `Debug` prints `<redacted>` and [`ChainRoute`], the
/// compiler's view of the same facts, cannot leak it either.
#[derive(Debug, Clone)]
pub struct ChainSession {
    /// The Primary's loopback `chain-in` port, from `20000…32767` (`CD-05`).
    pub port: u16,
    /// 32 bytes of a CSPRNG, base64. The session credential, shared by every hop.
    pub password: SecretString,
    /// `desired.generation` at the moment intent went on (`§5.3`).
    pub generation: u64,
}

/// The compiler's view of a [`ChainSession`] (`CD-03`, `CD-04`).
///
/// It carries exactly the two facts a generated config needs — the port and the password — and
/// nothing else. The password stays a [`SecretString`] rather than a `String` so that the derived
/// `Debug` of `CompileInput` redacts it and no `tracing` call can print it by accident (`R11`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainRoute {
    pub port: u16,
    pub password: SecretString,
}

impl ChainRoute {
    /// The route for a session. A clone of the secret, not a move: the session outlives the apply
    /// that compiled it.
    #[must_use]
    pub fn from_session(session: &ChainSession) -> Self {
        Self {
            port: session.port,
            password: session.password.clone(),
        }
    }
}

/// The hop a `WGx` sidecar carries: the session's route and the `epoch` it was built for
/// (`CD-04`, `CD-09`).
///
/// A [`ChainRoute`] is what the compiler writes into a sing-box config; a `ChainHop` is what the
/// control layer hands the `WireGuard` sidecar, and the two differ by exactly one fact — the
/// `epoch`. It is here because the sidecar's identity is the triple `(node, epoch, spec_hash)`
/// (`§4.6`): a Primary restart is a new `epoch`, and the hop moving with it is what restarts the
/// sidecar instead of leaving it holding a UDP flow through a listener that is gone (`CD-09`).
///
/// The password stays a [`SecretString`] so the derived `Debug` of whatever carries this hop redacts
/// it and no `tracing` call can print it by accident (`R11`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainHop {
    /// The Primary's `chain-in` port.
    pub port: u16,
    /// The session credential, shared with every other hop.
    pub password: SecretString,
    /// The chain `epoch` this hop was built for (`CD-09`).
    pub epoch: u64,
}

impl ChainHop {
    /// The hop for a route at an `epoch`. A clone of the secret, not a move: the session outlives
    /// the apply that built the hop.
    #[must_use]
    pub fn from_route(route: &ChainRoute, epoch: u64) -> Self {
        Self {
            port: route.port,
            password: route.password.clone(),
            epoch,
        }
    }
}

/// The chain **fact** (`CD-02`): set only after an apply whose Primary carries `chain-in`.
///
/// `applied.chain.is_some()` implies `desired.chain.is_some()` and a live Primary; the converse does
/// not hold, because intent may be on while no Primary works (`S-A`, `S-G`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedChain {
    /// The `ChainSession.generation` this apply was built from (`§5.3`).
    pub session_generation: u64,
    /// Counts `chain-in` (re)starts (`CD-09`). Incremented once per successful Primary start while a
    /// route is present; the `WGx` sidecar seam keys on it.
    pub epoch: u64,
    /// The Primary the chain runs through.
    pub primary: ServerId,
}

/// One **second-level** AUX channel, as the interface reads it.
///
/// The server names the node; the port names the channel it listens on (`2082`). Both are needed: the
/// server is what a row prints, and the port is what the user types into an application and what the
/// `m` window labels a route with. Neither is a secret (`R11` covers the credential, not the port).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainMember {
    /// The AUX node.
    pub server: ServerId,
    /// Its local SOCKS port, e.g. `2082`.
    pub port: u16,
}

/// One **third-level** chain (`Primary → AUX → AUXM`), as the interface reads it.
///
/// The third level is named twice — by the AUX it enters through and by the node that exits — because
/// both are what a user has to be able to tell apart on screen. `parent_port` is the **public** AUX
/// port (`2082`), the channel's identity (`ADR-0239`); `port` is the third level's own listener
/// (`3083`), which is what an application points at. Neither the internal `mega-in` listener nor the
/// session credential is part of this shape (`R11`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainMegaMember {
    /// The second-level AUX the traffic enters through.
    pub parent: ServerId,
    /// That AUX channel's public SOCKS port, e.g. `2082`.
    pub parent_port: u16,
    /// The node that exits to the destination.
    pub server: ServerId,
    /// The third level's own SOCKS port, e.g. `3083`.
    pub port: u16,
}

/// What the UI and the API read about chain (`§4.2`).
///
/// No password and no `epoch`: the password is a secret (`R11`), and `epoch` is diagnostics only. The
/// channel ports are **not** secrets — a user reads them off the screen and types them into an
/// application — so the snapshot carries them, and the map does not have to reconstruct the plan to
/// label a route. `members` and `mega` are empty whenever `applied` is false.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainSnapshot {
    /// `desired.chain.is_some()`.
    pub intent: bool,
    /// `applied.chain.is_some()`.
    pub applied: bool,
    /// The Primary the chain runs through, when applied.
    pub primary: Option<ServerId>,
    /// The second-level AUX channels, in plan order.
    pub members: Vec<ChainMember>,
    /// The third-level chains, in plan order.
    ///
    /// `#[serde(default)]` because the field is newer than the snapshots that carry it: an older
    /// daemon's answer has no third level, and its absence is the correct meaning.
    #[serde(default)]
    pub mega: Vec<ChainMegaMember>,
}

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
    /// Kept for the vocabulary of a stored message; **never produced** since `ADR-0203`.
    ///
    /// `Mu` was refused because `usque` had no upstream dialler (`CD-25`, `S6`). The MASQUE node now
    /// runs through Xray's `sockopt.dialerProxy`, so the block has no state left to describe.
    Mu,
    /// Kept for the vocabulary of a stored message; **never produced** since `ADR-0210`.
    ///
    /// An AUX that needs Xray used to be refused because the chain's sing-box hop did not carry it.
    /// The node now runs as an Xray sidecar with its own `chain-hop` outbound (`sockopt.dialerProxy`),
    /// so the block has no state left to describe — the same retirement `Mu` went through.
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

/// Whether `aux` may run through a chain whose **immediate upstream** is `primary`.
///
/// `primary` is `None` when no Primary is applied. That case is still answered, because a plan may
/// be made before its Primary is connected (`S-A`, `Q-09`).
///
/// The name is historical: at the second level the upstream *is* the Primary. At the third level the
/// upstream is the AUX, and [`mega_support`] is the named call that says so.
#[must_use]
pub fn chain_support(aux: &ServerSpec, primary: Option<&ServerSpec>) -> ChainSupport {
    chain_support_for(aux.protocol(), primary.map(ServerSpec::protocol))
}

/// Whether `child` may sit at the **third** level behind `parent`.
///
/// The table is [`chain_support`]'s, read with the node's immediate upstream instead of the Primary:
/// a QUIC child over a QUIC transit AUX is [`ChainWarning::QuicOverQuic`] even when the Primary is
/// TCP, because the two congestion controllers meet at that hop and nowhere else (`M-10`). A separate
/// entry point rather than a comment at the call site, so the "which node is the upstream" question
/// has one answer in the model (`R12`).
#[must_use]
pub fn mega_support(child: &ServerSpec, parent: &ServerSpec) -> ChainSupport {
    chain_support(child, Some(parent))
}

/// The same third-level question over two **protocols** rather than two specifications.
///
/// The snapshot layer does not hold a [`ServerSpec`]: it holds the protocol beside each server as a
/// fact (`ServerFacts`), because a restore cannot load a spec for a row that may be gone. Without
/// this entry point the restore would have to answer the third-level table itself, which is the
/// second copy of the policy `R12` forbids — and the copy would drift the day a protocol is added.
#[must_use]
pub fn mega_support_for(child: ProtocolKind, parent: ProtocolKind) -> ChainSupport {
    chain_support_for(child, Some(parent))
}

/// The table itself, over the two facts it reads. Kept separate so each row is testable without
/// building a full server specification.
///
/// The backend is deliberately **not** one of the facts: an auxiliary that needs Xray runs as an
/// Xray sidecar with its own chain hop (`ADR-0210`), and one that needs `sing-box-lx` runs as an lx
/// sidecar (`ADR-0209`). Both reach the chain through their own `chain-hop` outbound, so the engine
/// a node needs stopped being a reason to refuse it. Passing it here would only invite a table row
/// that refuses a working engine.
fn chain_support_for(aux: ProtocolKind, primary: Option<ProtocolKind>) -> ChainSupport {
    match aux {
        ProtocolKind::Hysteria | ProtocolKind::Hysteria2 | ProtocolKind::Tuic => {
            if primary.is_some_and(is_quic_protocol) {
                ChainSupport::Warned(ChainWarning::QuicOverQuic)
            } else {
                ChainSupport::Warned(ChainWarning::QuicInChain)
            }
        }
        // `Wg`, `Masque` and `Awg` are `Supported` here (`ADR-0203`, `ADR-0209`): every sidecar
        // kind dials its own hop through its engine's dialer — Xray's `sockopt.dialerProxy` for the
        // WARP pair, an lx `detour` for AmneziaWG. Whether `Wg` stays so depended on `S3`, which
        // the `WgDisabled` block describes if it fails; that block is not produced today.
        _ => ChainSupport::Supported,
    }
}

/// Whether a protocol is QUIC-based (`§4.5`, M-10).
///
/// Public because the **interface** has to ask this question too: M-10 is shown by the TUI before a
/// QUIC AUX is connected, and a second `matches!` there would be the protocol policy living in two
/// places (`R12`) — drifting the day a third QUIC protocol appears. The table's own escalation to
/// `QuicOverQuic` uses this function, so the two readings cannot disagree.
#[must_use]
pub const fn is_quic_protocol(protocol: ProtocolKind) -> bool {
    matches!(
        protocol,
        ProtocolKind::Hysteria | ProtocolKind::Hysteria2 | ProtocolKind::Tuic
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{
        Endpoint, ImportFormat, RequiredBackend, SourceKind, SourceMeta, TlsMode, TlsOptions,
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

    /// An Xray-requiring node is **no longer** refused (`ADR-0210`): it runs as an Xray sidecar with
    /// its own `chain-hop` outbound. The `XrayRequired` block is kept as vocabulary only.
    ///
    /// Here it is driven by the real vision-udp443 flow, which is still Xray-only (§H8).
    #[test]
    fn a_node_that_needs_xray_is_supported_through_a_chain() {
        let aux = vless(Some("xtls-rprx-vision-udp443"));
        assert_eq!(aux.required_backend(), RequiredBackend::Xray);
        assert_eq!(chain_support(&aux, None), ChainSupport::Supported);
        assert!(chain_support(&aux, None).is_usable());
        assert_eq!(
            chain_support(&aux, Some(&vless(None))),
            ChainSupport::Supported
        );
    }

    /// Row by row, over the facts the table reads. The rows below are the table in §4.5.
    #[test]
    fn each_row_of_the_table_gives_its_answer() {
        use ProtocolKind as P;

        // Supported rows.
        for kind in [
            P::Vless,
            P::Vmess,
            P::Trojan,
            P::Shadowsocks,
            P::Socks,
            P::Wg,
            P::Awg,
            P::Masque,
        ] {
            assert_eq!(
                chain_support_for(kind, None),
                ChainSupport::Supported,
                "{kind}"
            );
        }

        // QUIC: a warning, and a stronger one over a QUIC Primary.
        for kind in [P::Hysteria2, P::Tuic] {
            assert_eq!(
                chain_support_for(kind, Some(P::Vless)),
                ChainSupport::Warned(ChainWarning::QuicInChain),
                "{kind} over TCP primary"
            );
            assert_eq!(
                chain_support_for(kind, Some(P::Hysteria2)),
                ChainSupport::Warned(ChainWarning::QuicOverQuic),
                "{kind} over QUIC primary"
            );
        }
    }

    /// A QUIC primary warns only QUIC auxiliaries. A TCP auxiliary over a QUIC primary is not the
    /// case the warning describes, so it is `Supported`.
    #[test]
    fn a_quic_primary_does_not_warn_a_tcp_auxiliary() {
        assert_eq!(
            chain_support_for(ProtocolKind::Vless, Some(ProtocolKind::Hysteria2)),
            ChainSupport::Supported
        );
    }

    /// The sidecar hop is the route plus the `epoch`, and its secret must not print (`CD-09`,
    /// `R11`).
    #[test]
    fn a_chain_hop_carries_the_route_and_the_epoch_without_printing_the_secret() {
        let route = ChainRoute {
            port: 20_417,
            password: SecretString::new("session-secret"),
        };
        let hop = ChainHop::from_route(&route, 4);
        assert_eq!(hop.port, 20_417);
        assert_eq!(hop.password.expose(), "session-secret");
        assert_eq!(hop.epoch, 4);
        let rendered = format!("{hop:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("session-secret"));
    }

    /// The compiler's route is the session's two facts and nothing else, and the password stays a
    /// [`SecretString`] so `CompileInput`'s derived `Debug` redacts it (`R11`).
    #[test]
    fn a_chain_route_carries_the_sessions_port_and_secret() {
        let session = ChainSession {
            port: 20_417,
            password: SecretString::new("session-secret"),
            generation: 3,
        };
        let route = ChainRoute::from_session(&session);
        assert_eq!(route.port, session.port);
        assert_eq!(route.password.expose(), "session-secret");
        let rendered = format!("{route:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("session-secret"));
    }

    /// The snapshot defaults to "off": an AUX-only plan can hold intent with no applied chain, and
    /// the snapshot is the secret-free shape the UI reads (`§4.2`).
    #[test]
    fn a_default_chain_snapshot_is_off() {
        let snapshot = ChainSnapshot::default();
        assert!(!snapshot.intent);
        assert!(!snapshot.applied);
        assert!(snapshot.primary.is_none());
        assert_eq!(snapshot.members, Vec::new());
        assert_eq!(snapshot.mega, Vec::new());
    }

    /// The second-level member carries the channel it listens on, which is what the `m` window
    /// labels a route with and what the user points an application at.
    #[test]
    fn a_second_level_member_carries_its_channel_port() {
        let member = ChainMember {
            server: ServerId::new(),
            port: 2082,
        };
        let snapshot = ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(ServerId::new()),
            members: vec![member],
            mega: Vec::new(),
        };
        let json = serde_json::to_string(&snapshot).expect("serialise");
        let restored: ChainSnapshot = serde_json::from_str(&json).expect("deserialise");
        assert_eq!(restored, snapshot);
        assert_eq!(restored.members[0].port, 2082);
    }

    /// The third-level member names both ends and both channels: the AUX it enters through and its
    /// own listener. The internal `mega-in` port is not part of this shape.
    #[test]
    fn a_third_level_member_carries_both_channels() {
        let parent = ServerId::new();
        let exit = ServerId::new();
        let member = ChainMegaMember {
            parent,
            parent_port: 2082,
            server: exit,
            port: 3083,
        };
        let snapshot = ChainSnapshot {
            intent: true,
            applied: true,
            primary: Some(ServerId::new()),
            members: vec![ChainMember {
                server: parent,
                port: 2082,
            }],
            mega: vec![member],
        };
        let json = serde_json::to_string(&snapshot).expect("serialise");
        let restored: ChainSnapshot = serde_json::from_str(&json).expect("deserialise");
        assert_eq!(restored, snapshot);
        assert_eq!(restored.mega[0].parent_port, 2082);
        assert_eq!(restored.mega[0].port, 3083);
    }

    /// A snapshot written before the third level existed has no `mega` key. It must read as "no
    /// third level", not as a corrupt snapshot.
    #[test]
    fn a_snapshot_without_a_third_level_reads_as_none() {
        let json = r#"{"intent":true,"applied":true,"primary":null,"members":[]}"#;
        let snapshot: ChainSnapshot = serde_json::from_str(json).expect("an older snapshot reads");
        assert_eq!(snapshot.mega, Vec::new());
    }

    /// A Hysteria2 node, for the QUIC rows of the table.
    fn hysteria2() -> ServerSpec {
        ServerSpec::Hysteria2(crate::server::Hysteria2Spec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            password: SecretString::new("secret"),
            tls: TlsOptions::default(),
            obfs: None,
            obfs_password: None,
            up_mbps: None,
            down_mbps: None,
            server_ports: Vec::new(),
            hop_interval: None,
            source: source(),
        })
    }

    /// `M-10` is judged against the **immediate upstream**. A QUIC third level over a QUIC transit
    /// AUX is the over-QUIC warning even when the Primary is TCP: the two congestion controllers meet
    /// at the AUX, not at the Primary.
    #[test]
    fn a_third_level_is_judged_against_its_immediate_parent() {
        assert_eq!(
            mega_support(&hysteria2(), &hysteria2()),
            ChainSupport::Warned(ChainWarning::QuicOverQuic)
        );
        assert_eq!(
            mega_support(&hysteria2(), &vless(None)),
            ChainSupport::Warned(ChainWarning::QuicInChain)
        );
        assert_eq!(
            mega_support(&vless(None), &hysteria2()),
            ChainSupport::Supported
        );
    }

    /// The QUIC predicate is the table's, and the interface reads **this** one (`R12`): a second
    /// `matches!` in `neko-tui` would be the protocol policy living in two places, and the two would
    /// drift the day a third QUIC protocol appears. Pinned against the table's own escalation, so the
    /// predicate and the warning cannot come apart.
    #[test]
    fn the_quic_predicate_is_the_tables_own() {
        assert!(is_quic_protocol(ProtocolKind::Hysteria2));
        assert!(is_quic_protocol(ProtocolKind::Tuic));
        for protocol in [
            ProtocolKind::Vless,
            ProtocolKind::Vmess,
            ProtocolKind::Trojan,
            ProtocolKind::Shadowsocks,
            ProtocolKind::Socks,
            ProtocolKind::Wg,
            ProtocolKind::Awg,
            ProtocolKind::Masque,
            ProtocolKind::Masque,
        ] {
            assert!(
                !is_quic_protocol(protocol),
                "{protocol} is not a QUIC protocol"
            );
        }
        // The escalation and the predicate agree: a QUIC AUX under a QUIC Primary is the over-QUIC
        // warning, and it is exactly the predicate that decides it.
        assert_eq!(
            chain_support_for(ProtocolKind::Tuic, Some(ProtocolKind::Tuic)),
            ChainSupport::Warned(ChainWarning::QuicOverQuic)
        );
        assert_eq!(
            chain_support_for(ProtocolKind::Tuic, Some(ProtocolKind::Vless)),
            ChainSupport::Warned(ChainWarning::QuicInChain)
        );
    }
}
