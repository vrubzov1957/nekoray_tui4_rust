//! The WARP tunnel's own vocabulary: what a probe concluded, and which program ran it.
//!
//! # What is left here, and why
//!
//! Iteration 39 rolled the subsystem back to "a label on an ordinary group" (`ADR-0117`), and
//! `ADR-0118` finished it: a WARP node is an ordinary `servers` row whose `spec_json` carries its
//! credentials, its sidecar listens on an OS-chosen loopback port, and there is **no snapshot of a
//! subsystem** to publish because the group and its rows *are* the state. The vocabulary that
//! described that snapshot — `WarpPhase`, `WarpProfileSource`, `WarpProfileSummary`, `WarpSnapshot`
//! — is gone with it.
//!
//! What remains is the part the runtime genuinely owns:
//!
//! * [`WarpVerdict`] and [`WarpProbeReport`] — the answer to "is traffic really going through the
//!   tunnel", which is the one honest question a sidecar cannot answer by listening (`ADR-0037`/
//!   `0052`: an interface may not claim a state the subsystem is not in).
//! * [`WarpIncident`] — the evidence that narrows a failure to *which* transport did not tunnel.
//! * [`WarpEngineKind`] — which program renders a node's tunnel.
//!
//! `WarpTunnelKind` and `WARP_GROUP_NAME` live in [`crate::warp_node`], beside the specs they
//! describe.
//!
//! # Secrets are elsewhere, and cannot be here
//!
//! `device id`, `access token` and `private key` are `neko_runtime::warp`, written to the node's own
//! `spec_json` and to a transient `0600` config while the sidecar runs — never to a backup, an event
//! or an API response (rules §22.11/§22.12). Nothing in this module can hold a secret: every type
//! here is a name, a number or a verdict.

use crate::ErrorCode;
use serde::{Deserialize, Serialize};

/// The name the legacy single `account.json` is given when it is folded into a node row.
///
/// Named rather than generated so that the fold is idempotent **by name**: a machine that already has
/// this node must not grow a second copy of the same account on the next launch. It says `MASQUE`
/// because that is the transport the legacy registration actually produced — the account file
/// predates the `WireGuard` branch (`ADR-0078` decision 2, supplement C6).
pub const WARP_LEGACY_PROFILE_NAME: &str = "WARP (MASQUE)";

/// What one probe of one variant concluded.
///
/// `Off` is a successful answer and a negative one: the request completed and Cloudflare said the
/// connection is *not* through WARP. That is a different fact from [`WarpVerdict::Unreachable`], and
/// keeping them apart is what lets a start tell "this endpoint is reachable and is not ours" from
/// "this endpoint did not answer" — the first is a variant problem, the second a network problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpVerdict {
    /// The trace body said `warp=on`.
    On,
    /// The trace body said `warp=plus` — WARP+, which is the same tunnel on a paid plan.
    Plus,
    /// The request succeeded and Cloudflare reported a connection that is not through WARP.
    Off,
    /// No answer at all within the budget: DNS, TCP, TLS or the tunnel.
    Unreachable,
    /// Something answered, but not with a trace this parser understands.
    Error,
}

impl WarpVerdict {
    /// Whether this verdict means the tunnel works on the variant that produced it.
    ///
    /// The one predicate "admitted" is defined by. `Off` deliberately does not count: a reachable
    /// Cloudflare edge that reports the client is *not* tunnelled is exactly the state that would make
    /// a "connected" indicator lie while nothing routes anywhere.
    #[must_use]
    pub const fn is_tunnelled(self) -> bool {
        matches!(self, Self::On | Self::Plus)
    }

    /// The stable string this verdict is logged and rendered as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Plus => "plus",
            Self::Off => "off",
            Self::Unreachable => "unreachable",
            Self::Error => "error",
        }
    }
}

/// Which program carries a node's tunnel.
///
/// An engine is a **property of a node's transport**, not a global switch. Since `ADR-0203` both
/// transports are the `xray` sidecar: `WireGuard` is an outbound with the release's own `finalmask`
/// noise, MASQUE is a `masqueSettings.warp` outbound. `usque` is kept for exactly one release as the
/// rollback path behind `AppConfig::warp_masque_engine`; it is deprecated and scheduled for removal
/// in the release after `0.1.74`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarpEngineKind {
    /// The `xray` sidecar: `WireGuard` outbound plus `streamSettings.finalmask.udp[noise]`, and the
    /// `masque` outbound since `ADR-0203`.
    Xray,
    /// The `usque` sidecar: MASQUE over HTTP/3 or HTTP/2.
    ///
    /// Deprecated (`ADR-0203`): no new node is written for it and no default selects it. It survives
    /// only so a configuration that says `warp_masque_engine = "usque"` still starts for one release.
    /// Removal checklist: delete this variant, [`Self::requires_transport_flag`], the
    /// `render_config`/`render` pair in `neko_runtime::warp::spec`, `UsqueResolver`, and
    /// `AppConfig::{usque_path, warp_masque_engine}`.
    #[deprecated(
        since = "0.1.74",
        note = "MASQUE runs on Xray (`ADR-0203`); `usque` is a transitional rollback and is removed \
                in the next release"
    )]
    Usque,
}

impl WarpEngineKind {
    /// The stable string this engine is stored, logged and rendered as.
    #[must_use]
    #[allow(deprecated)]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Xray => "xray",
            Self::Usque => "usque",
        }
    }

    /// Every engine this build can actually run.
    ///
    /// The list the resolver and the start loop iterate. It is a slice rather than a `match` on the
    /// enum so a variant added to the type but not to the list shows up as a compile error in the one
    /// place that pairs the two (the exhaustive `match` in [`Self::requires_transport_flag`]).
    #[allow(deprecated)]
    pub const ALL: &'static [Self] = &[Self::Xray, Self::Usque];

    /// Whether this engine's launch needs a per-transport flag (`usque --http2`).
    ///
    /// The exhaustive `match` is the point: adding an engine forces a decision here rather than
    /// silently defaulting to "no flag".
    ///
    /// Deprecated with [`WarpEngineKind::Usque`]: the flag belongs to that renderer, and the Xray
    /// renderer encodes the transport in the config's `alpn` instead.
    #[must_use]
    #[deprecated(
        since = "0.1.74",
        note = "the `--http2` flag belongs to the deprecated usque renderer (`ADR-0203`)"
    )]
    #[allow(deprecated)]
    pub const fn requires_transport_flag(self) -> bool {
        match self {
            Self::Xray => false,
            Self::Usque => true,
        }
    }
}

/// One variant's probe, as the start loop and the incident record see it.
///
/// The `detail` is **already redacted** at the point it is constructed (handbook §15.2, `ADR-0078`
/// decision 6): a field that bypassed redaction upstream would be a leak with several downstream
/// copies, so there is nothing to filter at a boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpProbeReport {
    /// The `WarpVariant::id` this probe was for.
    pub variant: String,
    /// When the probe ran, in Unix milliseconds.
    pub at_ms: i64,
    pub verdict: WarpVerdict,
    /// The round trip Cloudflare reported in the trace body, when the body carried one.
    pub latency_ms: Option<u32>,
    /// Redacted: never an account address, a token or a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl WarpProbeReport {
    /// Whether this probe found a working tunnel.
    #[must_use]
    pub fn is_success(&self) -> bool {
        self.verdict.is_tunnelled()
    }
}

/// One failure of a start, with the evidence that narrows it.
///
/// Kept apart from [`PublicError::detail`](crate::PublicError::detail) — which is one sentence —
/// because the user's next action depends on *which* variants failed and how. "WARP is unreachable"
/// and "three of four variants are unreachable and the fourth answered `warp=off`" are the same
/// failure and different problems.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpIncident {
    pub code: ErrorCode,
    /// A sentence in the user's language, naming what to do next.
    pub message: String,
    /// Every variant that was tried, in the order it was tried.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub per_variant: Vec<WarpProbeReport>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_on_and_plus_mean_the_tunnel_carries_traffic() {
        assert!(WarpVerdict::On.is_tunnelled());
        assert!(WarpVerdict::Plus.is_tunnelled());
        assert!(!WarpVerdict::Off.is_tunnelled());
        assert!(!WarpVerdict::Unreachable.is_tunnelled());
        assert!(!WarpVerdict::Error.is_tunnelled());
    }

    #[test]
    #[allow(deprecated)]
    fn the_verdict_and_engine_strings_are_the_stored_ones() {
        assert_eq!(WarpVerdict::On.as_str(), "on");
        assert_eq!(WarpVerdict::Plus.as_str(), "plus");
        assert_eq!(WarpVerdict::Off.as_str(), "off");
        assert_eq!(WarpVerdict::Unreachable.as_str(), "unreachable");
        assert_eq!(WarpVerdict::Error.as_str(), "error");
        assert_eq!(WarpEngineKind::Xray.as_str(), "xray");
        // The legacy engine's spelling stays stable for one release: a stored
        // `warp_profiles.engine = 'usque'` must keep reading as itself (`ADR-0203`).
        assert_eq!(WarpEngineKind::Usque.as_str(), "usque");
        assert_eq!(WarpEngineKind::ALL.len(), 2);
        assert!(!WarpEngineKind::Xray.requires_transport_flag());
        assert!(WarpEngineKind::Usque.requires_transport_flag());
    }

    #[test]
    fn a_report_is_a_success_exactly_when_its_verdict_tunnelled() {
        let report = |verdict| WarpProbeReport {
            variant: "h3".to_owned(),
            at_ms: 1,
            verdict,
            latency_ms: None,
            detail: None,
        };
        assert!(report(WarpVerdict::On).is_success());
        assert!(report(WarpVerdict::Plus).is_success());
        assert!(!report(WarpVerdict::Off).is_success());
        assert!(!report(WarpVerdict::Unreachable).is_success());
    }
}
