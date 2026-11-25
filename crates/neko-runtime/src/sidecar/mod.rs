//! The generic sidecar layer: one process owner, one renderer per engine, one dispatch.
//!
//! # Why this module exists
//!
//! The product has always reached an engine that is not the plan's own `sing-box` through a loopback
//! SOCKS sidecar: the plan dials `socks://127.0.0.1:<port>`, and a process this product owns carries
//! the real tunnel (`ADR-0117`, `ADR-0113`). Until iteration 78 there was exactly one such engine —
//! `xray`, running WARP's two transports — so the machinery lived in `warp`. Iteration 78 added two
//! more jobs, neither of them WARP:
//!
//! * **`AmneziaWG`** (`ADR-0209`) on `sing-box-lx`: stock `sing-box` has no `wireguard` *endpoint* with
//!   obfuscation, and Xray's outbound has no field for it either.
//! * **An AUX that needs Xray** (`ADR-0210`): a VLESS/XHTTP, `unsafe` uTLS or vision-udp443 node in
//!   chain mode. Its renderer is `xray`'s own plan builder plus a `chain-hop` outbound, and its
//!   lifecycle is the one this layer already implements.
//! * **An ordinary node that needs `sing-box-lx`** (`ADR-0212`): an XHTTP node whose stored backend is
//!   the fork, including the no-TLS VLESS shape Xray 26 refuses. Its renderer is the stock outbound
//!   builder with the one lx-only transport enabled (`sidecar::lx`).
//!
//! # What is generic, and what is not
//!
//! Generic (here):
//!
//! * [`SidecarJob`] — what a sidecar is for, and the three facts the actor needs about it (engine,
//!   label, whether WARP's probe applies).
//! * [`render`] — the one dispatch from a job to a [`crate::warp::SidecarLaunch`].
//! * [`process`] — the process owner: port reservation, `0600` config, pid identity, readiness,
//!   `SIGTERM`→kill, sweep. It knows nothing about any protocol.
//! * [`resolver`] — engine kind → binary path, with the same precedence for every engine.
//!
//! Not generic, and deliberately: each renderer. `warp::xray_wg` and `warp::xray_masque` render WARP
//! accounts; `sidecar::awg` renders an lx `wireguard` endpoint; `sidecar::xray` renders an ordinary
//! Xray outbound with a chain hop. A fourth engine means one more renderer and one more resolver
//! entry, not a change to the actor, the port policy, the digest or the sweep (`ADR-0209`).

pub mod awg;
pub mod lx;
pub mod mieru;
pub mod process;
pub mod resolver;

pub use resolver::{SidecarInfo, SidecarResolver};

use crate::warp::SidecarLaunch;
use crate::warp::profile::WarpSecrets;
use crate::warp::spec::render_for;
use neko_domain::{
    AwgSpec, ChainHop, ErrorCode, MieruSpec, PublicError, ServerSpec, SidecarEngineKind,
};

/// What one sidecar is carrying. The four answers are the node kinds the product runs outside the
/// plan's own binary.
///
/// The spec is carried **whole**, not as a rendered config: the actor re-renders when the chain
/// `epoch` moves, and a renderer is a pure function of the spec, the port and the hop. That is what
/// lets a restart reuse the held port without the caller having to rebuild anything.
#[derive(Debug, Clone, serde::Serialize)]
pub enum SidecarJob {
    /// A WARP node: `WireGuard` or MASQUE, both on Xray (`ADR-0203`).
    Warp(Box<WarpSecrets>),
    /// An `AmneziaWG` node, on `sing-box-lx` (`ADR-0209`).
    Awg(Box<AwgSpec>),
    /// An ordinary node that needs Xray, on `xray` (`ADR-0210`).
    ///
    /// Only a spec whose **stored** backend is `Xray` is ever wrapped here; a stock sing-box node in
    /// the plan is compiled in, not sidecarred.
    Xray(Box<ServerSpec>),
    /// An ordinary node that needs `sing-box-lx`, on `sing-box-lx` (`ADR-0212`).
    ///
    /// XHTTP is the transport that sends an ordinary node here: the plan's own binary has no XHTTP,
    /// and Xray refuses the no-TLS VLESS shape 281 live rows carry. The renderer is the stock
    /// outbound builder with that one transport enabled.
    Lx(Box<ServerSpec>),
    /// A `mieru` profile, on the `mieru` client (`ADR-0251`).
    ///
    /// The profile is carried whole: the renderer writes it verbatim into the client's JSON config.
    Mieru(Box<MieruSpec>),
}

impl SidecarJob {
    /// The engine binary this job needs.
    #[must_use]
    pub const fn engine(&self) -> SidecarEngineKind {
        match self {
            Self::Warp(_) | Self::Xray(_) => SidecarEngineKind::Xray,
            Self::Awg(_) | Self::Lx(_) => SidecarEngineKind::SingBoxLx,
            Self::Mieru(_) => SidecarEngineKind::Mieru,
        }
    }

    /// Whether the engine's own "is this really WARP" answer is required after start-up.
    ///
    /// Only a WARP tunnel can give that answer (`ADR-0154`); every other job is asked the generic
    /// upstream question instead. The distinction is load-bearing: asking `warp=on` of an AWG tunnel
    /// would condemn a working tunnel and restart it forever.
    #[must_use]
    pub fn requires_warp_probe(&self) -> bool {
        match self {
            Self::Warp(secrets) => secrets.requires_warp_probe(),
            Self::Awg(_) | Self::Xray(_) | Self::Lx(_) | Self::Mieru(_) => false,
        }
    }

    /// The name the snapshot and the incident record use for this run.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            // WARP's label is the *attempt's* (`wg:<address>:<port>`, `h3`, `h2`), which is why the
            // actor passes the attempt back to [`render`] rather than reading a label here.
            Self::Warp(_) => "warp".to_owned(),
            Self::Awg(spec) => format!("awg:{}:{}", spec.tunnel.host, spec.tunnel.port),
            Self::Xray(spec) => {
                let endpoint = spec.endpoint();
                format!("xray:{}:{}", endpoint.host, endpoint.port)
            }
            Self::Lx(spec) => {
                let endpoint = spec.endpoint();
                format!("lx:{}:{}", endpoint.host, endpoint.port)
            }
            Self::Mieru(spec) => {
                let endpoint = spec.endpoint();
                format!("mieru:{}:{}", endpoint.host, endpoint.port)
            }
        }
    }

    /// Whether this job is a WARP node — the one question the actor's probe policy asks of a job
    /// whose secret type it no longer reads directly.
    #[must_use]
    pub const fn is_warp(&self) -> bool {
        matches!(self, Self::Warp(_))
    }
}

/// Render `job` into the bytes and argv the engine is started with.
///
/// WARP takes the attempt the actor is currently trying (its variant table is a measurement, not a
/// property of the account); the other three jobs have exactly one way to be rendered, and an attempt
/// is ignored — a caller that passes one is not wrong, it just has nothing to choose.
///
/// `hop` is chain mode's route+epoch. Every renderer places it on the sidecar's own dial:
/// `sockopt.dialerProxy` for Xray, a `detour` for lx (`ADR-0203`, `ADR-0209`, `ADR-0210`,
/// `ADR-0212`).
///
/// # Errors
///
/// The renderer's own refusal. A config that cannot be rendered must not reach a spawn: the engine's
/// message about it would be three layers from the reason the user can act on.
pub fn render(
    job: &SidecarJob,
    attempt: Option<&crate::warp::WarpAttempt>,
    port: u16,
    config_path: &std::path::Path,
    hop: Option<&ChainHop>,
    sni: &str,
) -> Result<SidecarLaunch, PublicError> {
    match (job, attempt) {
        (SidecarJob::Warp(secrets), Some(attempt)) => {
            render_for(secrets, attempt, port, config_path, hop, sni)
        }
        (SidecarJob::Warp(_), None) => Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "a WARP sidecar needs an attempt to render",
        )
        .detail("the attempt names the transport and endpoint; without it there is no config")),
        (SidecarJob::Awg(spec), _) => awg::render(spec, port, config_path, hop),
        (SidecarJob::Xray(spec), _) => {
            crate::sidecar::xray_aux_render(spec, port, config_path, hop)
        }
        (SidecarJob::Lx(spec), _) => lx::render(spec, port, config_path, hop),
        (SidecarJob::Mieru(spec), _) => mieru::render(spec, port, config_path, hop),
    }
}

/// The Xray-AUX renderer, kept in this module's dispatch rather than in a file of its own because it
/// is `crate::xray`'s plan builder plus exactly one thing: the hop.
fn xray_aux_render(
    spec: &ServerSpec,
    port: u16,
    config_path: &std::path::Path,
    hop: Option<&ChainHop>,
) -> Result<SidecarLaunch, PublicError> {
    crate::xray::sidecar_config(spec, port, config_path, hop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{AwgObfuscation, Endpoint, ImportFormat, SourceKind, SourceMeta, WgAccount};

    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::AmneziaWg,
        }
    }

    fn awg_spec() -> AwgSpec {
        AwgSpec {
            tunnel: Endpoint {
                host: "198.51.100.9".into(),
                port: 37330,
            },
            account: WgAccount {
                private_key: neko_domain::SecretString::new("placeholder-private-key"),
                address_v4: "10.8.1.7".into(),
                address_v6: String::new(),
                peer_public_key: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into(),
                mtu: 1280,
                reserved: None,
                pre_shared_key: None,
                keepalive: Some(25),
                device_id: String::new(),
                access_token: neko_domain::SecretString::new(""),
                endpoint_ports: Vec::new(),
                created_at_ms: 0,
            },
            keepalive: None,
            allowed_ips: Vec::new(),
            obfuscation: AwgObfuscation {
                s1: Some(105),
                ..AwgObfuscation::default()
            },
            source: source(),
        }
    }

    /// The engine a job names is the engine the badge names: `AWG` + `l`.
    #[test]
    fn an_awg_job_names_the_lx_engine() {
        let job = SidecarJob::Awg(Box::new(awg_spec()));
        assert_eq!(job.engine(), SidecarEngineKind::SingBoxLx);
        assert_eq!(job.engine().as_str(), "sing-box-lx");
        assert!(!job.requires_warp_probe());
        assert_eq!(job.label(), "awg:198.51.100.9:37330");
    }

    /// An ordinary XHTTP node on the fork is an `lx:` process, and it is **not** a WARP node: it has
    /// one rendering and no Cloudflare probe (`ADR-0212`).
    #[test]
    fn an_ordinary_lx_job_names_the_fork_and_needs_no_warp_probe() {
        let spec = ServerSpec::Vless(neko_domain::VlessSpec {
            endpoint: neko_domain::Endpoint {
                host: "cdn.example.com".into(),
                port: 443,
            },
            uuid: neko_domain::SecretString::new("11111111-1111-4111-8111-111111111111"),
            flow: None,
            encryption: None,
            transport: neko_domain::Transport::Xhttp {
                path: "/".into(),
                host: None,
                mode: neko_domain::XhttpMode::Auto,
                extra: None,
            },
            tls: neko_domain::TlsOptions::default(),
            packet_encoding: None,
            source: source(),
        });
        let job = SidecarJob::Lx(Box::new(spec));
        assert_eq!(job.engine(), SidecarEngineKind::SingBoxLx);
        assert!(!job.requires_warp_probe());
        assert!(!job.is_warp());
        assert_eq!(job.label(), "lx:cdn.example.com:443");
    }

    /// A WARP job is the only one asked Cloudflare's question, and it must be asked for exactly the
    /// accounts that can answer it (`ADR-0154`).
    #[test]
    fn only_a_warp_job_requires_the_warp_probe() {
        let secrets = WarpSecrets::WireGuard(crate::warp::WireGuardMaterial {
            account: WgAccount {
                private_key: neko_domain::SecretString::new("placeholder"),
                address_v4: "172.16.0.2".into(),
                address_v6: String::new(),
                peer_public_key: neko_domain::WARP_PEER_PUBLIC_KEY.to_owned(),
                mtu: 1280,
                reserved: None,
                pre_shared_key: None,
                keepalive: None,
                device_id: String::new(),
                access_token: neko_domain::SecretString::new(""),
                // An empty port list is a generated registration or an imported WARP `.conf` — the
                // shapes that must answer Cloudflare's question (`ADR-0154`).
                endpoint_ports: Vec::new(),
                created_at_ms: 0,
            },
            decoy: crate::warp::WarpDecoy::none(),
            endpoint: "162.159.195.1".into(),
        });
        let job = SidecarJob::Warp(Box::new(secrets));
        assert_eq!(job.engine(), SidecarEngineKind::Xray);
        assert!(job.requires_warp_probe());
        assert!(job.is_warp());
    }
}
