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

/// Whether the WARP group's per-service availability tester is compiled in (`ADR-0223`).
///
/// That tester is the narrow `svc` column and the nine-probe suite a speed test runs after the
/// verdict: `D+Y+G+C` for Discord, `YouTube`, Google and Cloudflare. It is **off by default** because
/// the colo column answers the question this group is actually read for, and the suite adds nine
/// TLS handshakes to every WARP speed test.
///
/// This is a compile-time switch on purpose: with `false` the compiler removes the call and the
/// column, and no runtime configuration can turn measurement back on. Flipping it to `true` is the
/// whole of the future mode — the schema, the summary fields and the classifier stay in place, so no
/// migration is needed. The persisted degree is still read; it is simply not displayed.
pub const WARP_SERVICE_SUITE_ENABLED: bool = false;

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
    ///
    /// When the body has no `warp_latency` line, this is the time the probe request itself took:
    /// the endpoint answered, and a measurement of the request is the only latency the tunnel can
    /// offer at that point (`ADR-0217`). A body value is still preferred, because it is Cloudflare's
    /// own number rather than this machine's path to it.
    pub latency_ms: Option<u32>,
    /// The Cloudflare point of presence the endpoint exits through (`colo=ARN`).
    ///
    /// Read from the **answer**, never derived from the address: the prefix-to-colo map is a
    /// property of the provider's BGP at one moment, and the measurement that matters is what
    /// Cloudflare says after the tunnel is up (`ADR-0217`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colo: Option<String>,
    /// The country Cloudflare sees the client from (`loc=RU`). Not the same thing as `colo`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loc: Option<String>,
    /// The egress address the trace reports (a WARP address, per device).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    /// Redacted: never an account address, a token or a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// A WARP device (an account) as the acquire panel lists it.
///
/// Secrets stay in the store's `account_json` column and never appear here: this is the shape the
/// interface selects from, renders and passes back by id. The Cloudflare `device_id` is public
/// (rule §22.11) and is the provenance a node records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpDeviceSummary {
    /// The catalogue row id — this product's own UUID, not Cloudflare's.
    pub id: String,
    /// The label the user sees, e.g. `2de4 (WireGuard)`.
    pub name: String,
    /// The transport the device was registered for. A device speaks one transport only.
    pub kind: crate::WarpTunnelKind,
    /// Cloudflare's device id. Public, and the identity a node is deduped by.
    pub device_id: String,
    pub created_at_ms: i64,
    #[serde(default)]
    pub last_used_at_ms: Option<i64>,
}

/// One measured endpoint of one device, as the acquire panel lists it.
///
/// Keyed by **device and address**, not by address alone: the cross-device experiment showed the
/// same Cloudflare address accepting one device and refusing another in the same window, so a scan
/// result without its device is not evidence (`ADR-0217`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpEndpointSummary {
    pub address: String,
    pub port: u16,
    /// `colo` from the tunnel's own trace answer, when the probe got one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colo: Option<String>,
    /// The measured round trip. `None` means the endpoint did not answer and is not offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u32>,
    pub measured_at_ms: i64,
}

impl WarpEndpointSummary {
    /// The `address:port` spelling the node's `tunnel` and the table's address column use.
    #[must_use]
    pub fn label(&self) -> String {
        format!("{}:{}", self.address, self.port)
    }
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
    fn the_verdict_strings_are_the_stored_ones() {
        assert_eq!(WarpVerdict::On.as_str(), "on");
        assert_eq!(WarpVerdict::Plus.as_str(), "plus");
        assert_eq!(WarpVerdict::Off.as_str(), "off");
        assert_eq!(WarpVerdict::Unreachable.as_str(), "unreachable");
        assert_eq!(WarpVerdict::Error.as_str(), "error");
    }

    #[test]
    fn a_report_is_a_success_exactly_when_its_verdict_tunnelled() {
        let report = |verdict| WarpProbeReport {
            variant: "h3".to_owned(),
            at_ms: 1,
            verdict,
            latency_ms: None,
            colo: None,
            loc: None,
            ip: None,
            detail: None,
        };
        assert!(report(WarpVerdict::On).is_success());
        assert!(report(WarpVerdict::Plus).is_success());
        assert!(!report(WarpVerdict::Off).is_success());
        assert!(!report(WarpVerdict::Unreachable).is_success());
    }
}
