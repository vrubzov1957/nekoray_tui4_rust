//! The DNS subsystem's own vocabulary (ADR-0066, `dns-subsystem-decision-v1.md` §D1–D9).
//!
//! # What this module is, and the one thing it is not
//!
//! `AdGuard Home` is a **bonus** subsystem: an encrypted, IP-literal resolver that runs in its own
//! container and exists so that the *transport* of a DNS answer stops being the weak link. It is not a
//! way to defeat DPI — Zapret and TUN already unblock what they unblock, independently of this — and
//! nothing here may make another subsystem depend on it. So this module carries only the facts the
//! interface and the transaction need, and it deliberately names **no** runtime slot: the resolver owns
//! no SOCKS channel, is not part of the AUX port pool (ADR-0059), and is not a `RuntimeSlot`.
//!
//! # Why the upstream type is not a `String`
//!
//! §D2 of the decision document is a *policy*, and a policy that lives in a comment is a policy that
//! erodes: "only encrypted, only IP-literals". [`DnsUpstream::parse`] is that policy as a function, so
//! the sweep, the seed config and the lint test all agree by construction rather than by review.

use serde::{Deserialize, Serialize};
use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, SocketAddr},
};

/// The port the containerised resolver listens on inside its netns **and** is published on.
pub const DNS_PORT: u16 = 53;

/// The address the resolver is published on **when the container runtime runs on this machine**.
///
/// The default, not the rule: [`is_publishable_endpoint`] carries the policy, and on macOS the
/// runtime is a virtual machine whose own address is the one this machine can reach (ADR-0071).
/// Loopback is still the right answer wherever the runtime binds the published port itself — Linux
/// and Windows — which is why it stays the constant every caller starts from.
pub const DNS_LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// The endpoint at `addr`, always on [`DNS_PORT`].
///
/// A function rather than a `const` because [`SocketAddr::new`] is not `const` on the pinned
/// toolchain; the *value* is still one value, and [`DnsSnapshot::endpoint`] is compared against it.
#[must_use]
pub fn endpoint_at(addr: IpAddr) -> SocketAddr {
    SocketAddr::new(addr, DNS_PORT)
}

/// The endpoint the system resolver is pointed at when the container runtime runs on this machine.
#[must_use]
pub fn loopback_endpoint() -> SocketAddr {
    endpoint_at(DNS_LOOPBACK)
}

/// Whether `addr` may be the address the resolver is published on.
///
/// The rule is **"a specific address, never a wildcard"**, and it is the one that decides whether this
/// machine becomes an open resolver:
///
/// * `0.0.0.0` and `::` are refused. Publishing on either makes the resolver answer on every address
///   this machine has, including the one the local network reaches — the single mistake in this
///   subsystem that a later release cannot undo, because it is reachable while it exists.
/// * Multicast and broadcast addresses are refused for the same reason at a smaller scale: they are
///   not addresses a resolver is reached at, they are groups.
/// * Loopback and any specific unicast address are allowed. Loopback is what Linux and Windows use,
///   because there the runtime binds the published port on this machine; a specific host address is
///   what macOS uses, because there the runtime is a virtual machine and the address the host reaches
///   it at is that machine's own (ADR-0071). Neither is reachable from the local network, which is the
///   property that matters — not the loopback spelling of it.
#[must_use]
pub fn is_publishable_endpoint(addr: IpAddr) -> bool {
    match addr {
        IpAddr::V4(v4) => !v4.is_unspecified() && !v4.is_multicast() && !v4.is_broadcast(),
        IpAddr::V6(v6) => !v6.is_unspecified() && !v6.is_multicast(),
    }
}

/// The observable state of the DNS subsystem, and the whole of what the header button may claim.
///
/// The five variants are the decision document's §D7 table, and the ordering is deliberate: `Off` and
/// `On` are the two ends, `Busy` is a transaction in flight, and `Ready`/`Degraded` are the two ways a
/// transaction can *end* without being `On` — the engine up but the system untouched, or applied but
/// no longer answering. ADR-0037/0052 forbid painting an intent: every variant is derived from
/// something observed, never from what the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DnsState {
    /// Nothing is applied and nothing is running that we know of.
    #[default]
    Off,
    /// A transaction is in flight (preflight → apply). The button shows a spinner.
    Busy,
    /// The engine answers, the canary passes, and **the system resolver was not touched**.
    ///
    /// The state a machine lands in when the container is healthy but the apply step has not run —
    /// including every platform whose backend is unsupported, where this plus an instruction is the
    /// honest end of the transaction.
    Ready,
    /// The system resolver points at the resolver's endpoint and the canary passed recently. Lilac.
    ///
    /// Which endpoint that is depends on the container runtime, not on this program (ADR-0071); see
    /// [`DnsSnapshot::is_pointed_at`].
    On,
    /// Applied, but the canary fails or the system resolver drifted. Amber, and never fought over.
    Degraded,
}

impl DnsState {
    /// The stable string this state is stored and logged as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Busy => "busy",
            Self::Ready => "ready",
            Self::On => "on",
            Self::Degraded => "degraded",
        }
    }

    /// Whether the subsystem believes it is **serving names** — the predicate the toggle's direction
    /// and the rollback rule are decided on.
    ///
    /// `Ready` is deliberately excluded: the engine is up but the system resolver still points at the
    /// provider, so turning "off" would have nothing to roll back, and calling it on would be the
    /// claim ADR-0037 forbids.
    #[must_use]
    pub const fn is_engaged(self) -> bool {
        matches!(self, Self::On | Self::Degraded)
    }
}

/// Which operating-system mechanism the system resolver is changed through (§D3).
///
/// A closed enum rather than a string, because the *set* of supported backends is what the preflight
/// checks and what the modal names when it refuses: a platform that is not in this list gets `Ready`
/// plus a copyable instruction, never a half-applied change.
///
/// The serde spellings are written out rather than derived, so that the string this value is persisted
/// and logged as is exactly [`DnsBackendKind::as_str`] — a derived `snake_case` would spell the first
/// variant `mac_os_networksetup`, and a stored value that disagrees with the one the code prints is how
/// a reader ends up with two names for one thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DnsBackendKind {
    /// macOS: `networksetup -setdnsservers <service> <endpoint>` over the active services.
    #[serde(rename = "macos-networksetup")]
    MacOsNetworksetup,
    /// Linux: `resolvectl dns <link> <endpoint>` on the links that carry the default route.
    #[serde(rename = "systemd-resolved")]
    SystemdResolved,
    /// Windows: `Set-DnsClientServerAddress` over the physical, Up adapters.
    #[serde(rename = "windows-dnsclient")]
    WindowsDnsClient,
    /// Nothing this build can drive. The transaction ends at `Ready`.
    #[default]
    #[serde(rename = "unsupported")]
    Unsupported,
}

impl DnsBackendKind {
    /// The stable string this backend is stored and logged as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MacOsNetworksetup => "macos-networksetup",
            Self::SystemdResolved => "systemd-resolved",
            Self::WindowsDnsClient => "windows-dnsclient",
            Self::Unsupported => "unsupported",
        }
    }

    /// Whether this build can actually point the system resolver at us.
    #[must_use]
    pub const fn is_supported(self) -> bool {
        !matches!(self, Self::Unsupported)
    }
}

/// Why the subsystem is not `On` (or has left it). The reason a modal is opened, and the reason the
/// guard's rollback ran.
///
/// Kept apart rather than folded into a message because the *diagnosis* is what the user acts on: a
/// provider forging answers, a Docker daemon that is off, and a port another process holds are three
/// different next steps, and one string would flatten them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsIncidentReason {
    /// The container runtime is not reachable at all.
    DockerDown,
    /// The runtime answers but the resolver container is not running.
    EngineDown,
    /// The canary failed against the resolver itself — the engine is up but not answering usefully.
    CanaryFailed,
    /// `NXDOMAIN` with the authoritative-answer flag for a name that must resolve: the signature of a
    /// provider forging the answer, and the one diagnosis worth naming in words.
    UpstreamBlocked,
    /// The port could not be bound or was lost; the holder is named in the detail.
    PortLost,
    /// The system resolver no longer points at us — another VPN client rewrote it. **Not** fought.
    SystemDrift,
    /// Applying or rolling back the system resolver failed.
    ApplyFailed,
    /// The transaction reached its last step and could not be **recorded**. The machine is put back,
    /// because a change nothing can explain is a change the next launch cannot act on.
    JournalFailed,
    /// This platform has no supported backend.
    NotSupported,
}

impl DnsIncidentReason {
    /// The stable string this reason is stored and logged as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DockerDown => "docker_down",
            Self::EngineDown => "engine_down",
            Self::CanaryFailed => "canary_failed",
            Self::UpstreamBlocked => "upstream_blocked",
            Self::PortLost => "port_lost",
            Self::SystemDrift => "system_drift",
            Self::ApplyFailed => "apply_failed",
            Self::JournalFailed => "journal_failed",
            Self::NotSupported => "not_supported",
        }
    }
}

/// One thing that went wrong, with when and enough detail to act on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsIncident {
    pub reason: DnsIncidentReason,
    /// A sentence the user can read: what failed, and what to check.
    pub detail: String,
    pub at_ms: i64,
}

/// The number of interfaces whose resolver was changed out of the number that were eligible.
///
/// Shown as `покрытие N/M` (§D3's "known limitations"): a new network service that appeared after the
/// apply is not covered, and saying so is the difference between "this is not working" and "this was
/// never going to cover that".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsCoverage {
    pub applied: u32,
    pub total: u32,
}

impl DnsCoverage {
    /// Whether every eligible interface was covered.
    #[must_use]
    pub const fn is_complete(self) -> bool {
        self.applied == self.total
    }
}

/// The whole of what the interface knows about the DNS subsystem.
///
/// The DNS counterpart of [`crate::SystemProxySnapshot`], and it lives beside it for the same reason:
/// it is small, machine-wide, and read on every status refresh. It is **not** a `RuntimeSlot` — see
/// the module docs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsSnapshot {
    pub state: DnsState,
    pub backend: DnsBackendKind,
    /// The endpoint the system resolver points at while `On`, or `None` when it does not.
    pub endpoint: Option<SocketAddr>,
    /// The upstreams the resolver is currently configured with, in the order they were written.
    pub upstreams: Vec<String>,
    /// Which eligible interfaces were covered, or `None` when nothing was applied.
    pub coverage: Option<DnsCoverage>,
    /// Whether the canary passed on the last check.
    pub canary_ok: bool,
    /// When the canary last ran, in Unix milliseconds.
    pub checked_at_ms: Option<i64>,
    /// A sentence for the header and the modal, when there is something to say.
    pub message: Option<String>,
    /// The last thing that went wrong, kept across a rollback so the next launch can explain itself.
    pub last_incident: Option<DnsIncident>,
}

impl Default for DnsSnapshot {
    fn default() -> Self {
        Self {
            state: DnsState::Off,
            backend: DnsBackendKind::Unsupported,
            endpoint: None,
            upstreams: Vec::new(),
            coverage: None,
            canary_ok: false,
            checked_at_ms: None,
            message: None,
            last_incident: None,
        }
    }
}

impl DnsSnapshot {
    /// Whether the snapshot describes the system resolver as pointing at `endpoint`.
    ///
    /// The expected endpoint is an argument rather than a constant, because where the resolver is
    /// reachable is a property of the container runtime and not of this program (ADR-0071): it is
    /// `127.0.0.1:53` on a machine whose runtime binds the published port itself, and the runtime's
    /// own address on a machine whose runtime is a virtual machine. A method that compared against a
    /// constant would answer "not us" on the second kind of machine while the machine was in fact
    /// pointed straight at us.
    #[must_use]
    pub fn is_pointed_at(&self, endpoint: SocketAddr) -> bool {
        self.endpoint == Some(endpoint)
    }
}

/// One encrypted upstream, validated at construction.
///
/// The newtype exists so that "is this upstream acceptable" has exactly one answer. §D2 allows
/// `tls://<ip>` and `https://<ip>/dns-query` and nothing else: no `udp://` (the channel a provider
/// forges), no bare IP (a scheme is required so the transport is never implicit), and no host name (a
/// name would need a bootstrap resolver, which is the very plain-UDP channel being avoided).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DnsUpstream(String);

impl DnsUpstream {
    /// Parse and validate one upstream string.
    ///
    /// # Errors
    ///
    /// A `&'static str` naming the rule that was broken. It is a static string rather than a
    /// [`crate::PublicError`] because this is a *policy* check used by a lint test and by the seed
    /// generator, both of which want the sentence, not an error code.
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        let value = value.trim();
        let (scheme, rest) = value
            .split_once("://")
            .ok_or("an upstream must name a scheme (tls:// or https://)")?;
        match scheme {
            "tls" | "https" => {}
            "udp" | "tcp" | "quic" | "sdns" | "h3" => {
                return Err("only encrypted upstreams are allowed (tls://, https://)");
            }
            _ => return Err("unknown upstream scheme (only tls:// and https:// are allowed)"),
        }
        if rest.is_empty() {
            return Err("an upstream must name a host");
        }
        let (host, tail) = split_host(rest);
        if host.is_empty() {
            return Err("an upstream must name a host");
        }
        if host.parse::<IpAddr>().is_err() {
            return Err("an upstream host must be an IP literal, never a name");
        }
        if scheme == "https" && !tail.contains('/') {
            return Err("an https upstream must carry a path (…/dns-query)");
        }
        Ok(Self(value.to_owned()))
    }

    /// The upstream as it is written in a config file.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The scheme, which is never `udp`.
    #[must_use]
    pub fn scheme(&self) -> &str {
        self.0.split_once("://").map_or("", |(scheme, _)| scheme)
    }

    /// The upstream's host: the IP literal, unbracketed and without the port.
    ///
    /// Unbracketed on purpose, because the caller that wants it is going to
    /// [`str::parse`] it as an [`IpAddr`] and hand it to [`SocketAddr::new`] — the two steps that
    /// keep an `IPv6` literal working, where splicing the text back together as `host:port` would
    /// produce something only an `IPv4` address can be parsed from.
    #[must_use]
    pub fn host(&self) -> &str {
        let rest = self.0.split_once("://").map_or("", |(_, rest)| rest);
        split_host(rest).0
    }

    /// The port the upstream is reached on: the one written, or the scheme's default.
    ///
    /// A default rather than a requirement, because `tls://1.1.1.1` and `tls://1.1.1.1:853` are the
    /// same server, and making the port mandatory would put noise in the preset that carries no
    /// decision. 853 for DoT and 443 for DoH are the registered ports of those transports.
    #[must_use]
    pub fn port(&self) -> u16 {
        let rest = self.0.split_once("://").map_or("", |(_, rest)| rest);
        let (_, tail) = split_host(rest);
        if let Some(after_colon) = tail.strip_prefix(':') {
            let end = after_colon.find('/').unwrap_or(after_colon.len());
            if let Ok(port) = after_colon[..end].parse() {
                return port;
            }
        }
        match self.scheme() {
            "https" => 443,
            _ => 853,
        }
    }

    /// The path an `https` upstream is queried at, defaulting to `/dns-query`.
    ///
    /// Only meaningful for DoH: [`DnsUpstream::parse`] requires an `https` upstream to carry a path,
    /// and a `tls` one has no path at all, so this returns the registered DoH path for a transport
    /// that never asks for one. Defaulting rather than returning an `Option` because a DoH request to
    /// a URL with no path would be a request for the server's home page, which is never what is meant.
    #[must_use]
    pub fn path(&self) -> &str {
        let rest = self.0.split_once("://").map_or("", |(_, rest)| rest);
        let (_, tail) = split_host(rest);
        match tail.find('/') {
            Some(index) => &tail[index..],
            None => "/dns-query",
        }
    }
}

impl fmt::Display for DnsUpstream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Split an authority into its host and everything after it, handling a bracketed `IPv6` literal.
fn split_host(rest: &str) -> (&str, &str) {
    if let Some(inner) = rest.strip_prefix('[')
        && let Some(close) = inner.find(']')
    {
        return (&inner[..close], &inner[close + 1..]);
    }
    let end = rest.find([':', '/']).unwrap_or(rest.len());
    (&rest[..end], &rest[end..])
}

/// A named set of candidate upstreams — **data**, not a constant (§D2: "пресет — данные").
///
/// The sweep starts from a preset and keeps only the candidates its own canary proves reachable, so a
/// provider that blocks `8.8.8.8` (the 03.07.2026 incident) costs one failed probe rather than a
/// broken installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsUpstreamPreset {
    pub name: String,
    pub upstreams: Vec<DnsUpstream>,
}

impl DnsUpstreamPreset {
    /// Build a preset, validating every member.
    ///
    /// # Errors
    ///
    /// The rule the first offending member broke.
    pub fn new(name: impl Into<String>, upstreams: &[&str]) -> Result<Self, &'static str> {
        let parsed = upstreams
            .iter()
            .map(|value| DnsUpstream::parse(value))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            name: name.into(),
            upstreams: parsed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_encrypted_ip_literal_upstream_is_accepted() {
        for value in [
            "tls://1.1.1.1",
            "tls://9.9.9.9:853",
            "https://1.1.1.1/dns-query",
            "tls://[2606:4700:4700::1111]",
            "https://[2606:4700:4700::1111]/dns-query",
        ] {
            let upstream = DnsUpstream::parse(value).unwrap_or_else(|e| panic!("{value}: {e}"));
            assert_eq!(upstream.as_str(), value);
        }
    }

    #[test]
    fn a_plain_or_named_upstream_is_refused() {
        // The three refusals §D2 names, each with the rule it broke.
        assert_eq!(
            DnsUpstream::parse("udp://1.1.1.1"),
            Err("only encrypted upstreams are allowed (tls://, https://)")
        );
        assert_eq!(
            DnsUpstream::parse("1.1.1.1"),
            Err("an upstream must name a scheme (tls:// or https://)")
        );
        assert_eq!(
            DnsUpstream::parse("tls://dns.google"),
            Err("an upstream host must be an IP literal, never a name")
        );
        assert_eq!(
            DnsUpstream::parse("https://1.1.1.1"),
            Err("an https upstream must carry a path (…/dns-query)")
        );
        assert_eq!(
            DnsUpstream::parse("quic://1.1.1.1"),
            Err("only encrypted upstreams are allowed (tls://, https://)")
        );
    }

    #[test]
    fn the_scheme_of_an_accepted_upstream_is_never_plain() {
        let tls = DnsUpstream::parse("tls://1.1.1.1").expect("valid");
        assert_eq!(tls.scheme(), "tls");
        let https = DnsUpstream::parse("https://9.9.9.9/dns-query").expect("valid");
        assert_eq!(https.scheme(), "https");
    }

    #[test]
    fn only_on_and_degraded_count_as_engaged() {
        assert!(DnsState::On.is_engaged());
        assert!(DnsState::Degraded.is_engaged());
        assert!(!DnsState::Off.is_engaged());
        assert!(!DnsState::Ready.is_engaged());
        assert!(!DnsState::Busy.is_engaged());
    }

    #[test]
    fn the_snapshot_defaults_to_off_and_points_at_nobody() {
        let snapshot = DnsSnapshot::default();
        assert_eq!(snapshot.state, DnsState::Off);
        assert!(!snapshot.is_pointed_at(loopback_endpoint()));
        assert!(!snapshot.backend.is_supported());
        assert!(snapshot.upstreams.is_empty());
    }

    #[test]
    fn a_snapshot_is_pointed_at_the_endpoint_it_was_given() {
        // Not "at loopback": where the resolver is reachable belongs to the container runtime
        // (ADR-0071), so the comparison is against the endpoint the caller asked about. A method that
        // answered against a constant would report "not us" on a machine that is pointed at us.
        let pointed = DnsSnapshot {
            endpoint: Some(loopback_endpoint()),
            ..DnsSnapshot::default()
        };
        assert!(pointed.is_pointed_at(loopback_endpoint()));
        // A runtime that publishes on its own address is the case that made this an argument.
        let runtime_address: IpAddr = "192.168.64.2".parse().expect("addr");
        let elsewhere = DnsSnapshot {
            endpoint: Some(endpoint_at(runtime_address)),
            ..DnsSnapshot::default()
        };
        assert!(elsewhere.is_pointed_at(endpoint_at(runtime_address)));
        assert!(
            !elsewhere.is_pointed_at(loopback_endpoint()),
            "the two endpoints are different machines' answers and must not compare equal"
        );
        let at_another_port = DnsSnapshot {
            endpoint: Some("127.0.0.1:5353".parse().expect("addr")),
            ..DnsSnapshot::default()
        };
        assert!(!at_another_port.is_pointed_at(loopback_endpoint()));
    }

    #[test]
    fn only_a_specific_address_may_carry_the_resolver() {
        // The policy behind `is_publishable_endpoint`, as the two halves that matter: a wildcard is
        // the open resolver, and a specific address — loopback or a runtime's own — is not.
        for wildcard in ["0.0.0.0", "::", "224.0.0.1", "255.255.255.255", "ff02::1"] {
            let addr: IpAddr = wildcard.parse().expect("addr");
            assert!(
                !is_publishable_endpoint(addr),
                "{wildcard} would make this machine an open resolver"
            );
        }
        for specific in ["127.0.0.1", "::1", "192.168.64.2", "10.0.0.5"] {
            let addr: IpAddr = specific.parse().expect("addr");
            assert!(
                is_publishable_endpoint(addr),
                "{specific} is a specific address a resolver can be reached at"
            );
        }
    }

    #[test]
    fn the_endpoint_is_always_on_the_dns_port() {
        // The port is the protocol's, never a choice: macOS and Windows name an address and nothing
        // else, so an endpoint on another port would be unexpressible on two of three platforms.
        let addr: IpAddr = "192.168.64.2".parse().expect("addr");
        assert_eq!(endpoint_at(addr), SocketAddr::new(addr, DNS_PORT));
        assert_eq!(endpoint_at(DNS_LOOPBACK), loopback_endpoint());
        assert_eq!(loopback_endpoint().port(), DNS_PORT);
    }

    #[test]
    fn a_preset_validates_every_member() {
        let preset = DnsUpstreamPreset::new(
            "cloudflare",
            &["tls://1.1.1.1", "https://1.1.1.1/dns-query"],
        )
        .expect("valid preset");
        assert_eq!(preset.upstreams.len(), 2);
        assert!(DnsUpstreamPreset::new("bad", &["tls://1.1.1.1", "udp://9.9.9.9"]).is_err());
    }

    #[test]
    fn coverage_is_complete_only_when_nothing_was_missed() {
        assert!(
            DnsCoverage {
                applied: 2,
                total: 2
            }
            .is_complete()
        );
        assert!(
            !DnsCoverage {
                applied: 1,
                total: 2
            }
            .is_complete()
        );
    }

    #[test]
    fn states_backends_and_reasons_round_trip_through_serde() {
        for state in [
            DnsState::Off,
            DnsState::Busy,
            DnsState::Ready,
            DnsState::On,
            DnsState::Degraded,
        ] {
            let json = serde_json::to_string(&state).expect("serialize");
            assert_eq!(
                serde_json::from_str::<DnsState>(&json).expect("round"),
                state
            );
            assert_eq!(json, format!("\"{}\"", state.as_str()));
        }
        for backend in [
            DnsBackendKind::MacOsNetworksetup,
            DnsBackendKind::SystemdResolved,
            DnsBackendKind::WindowsDnsClient,
            DnsBackendKind::Unsupported,
        ] {
            let json = serde_json::to_string(&backend).expect("serialize");
            assert_eq!(
                serde_json::from_str::<DnsBackendKind>(&json).expect("round"),
                backend
            );
            assert_eq!(json, format!("\"{}\"", backend.as_str()));
        }
        for reason in [
            DnsIncidentReason::DockerDown,
            DnsIncidentReason::EngineDown,
            DnsIncidentReason::CanaryFailed,
            DnsIncidentReason::UpstreamBlocked,
            DnsIncidentReason::PortLost,
            DnsIncidentReason::SystemDrift,
            DnsIncidentReason::ApplyFailed,
            DnsIncidentReason::JournalFailed,
            DnsIncidentReason::NotSupported,
        ] {
            let json = serde_json::to_string(&reason).expect("serialize");
            assert_eq!(
                serde_json::from_str::<DnsIncidentReason>(&json).expect("round"),
                reason
            );
        }
    }

    #[test]
    fn an_upstream_serializes_as_the_bare_string() {
        let upstream = DnsUpstream::parse("tls://1.1.1.1").expect("valid");
        assert_eq!(
            serde_json::to_string(&upstream).expect("serialize"),
            "\"tls://1.1.1.1\""
        );
    }

    #[test]
    fn the_host_is_unbracketed_and_the_port_is_the_written_one_or_the_scheme_default() {
        // The host is what a caller parses as an `IpAddr` and passes to `SocketAddr::new`, so an
        // IPv6 literal has to come back without its brackets — splicing `host:port` back together
        // would produce a string only an IPv4 address can be parsed from.
        let tls = DnsUpstream::parse("tls://1.1.1.1").expect("valid");
        assert_eq!(tls.host(), "1.1.1.1");
        assert_eq!(
            tls.host().parse::<IpAddr>().expect("an address"),
            "1.1.1.1".parse::<IpAddr>().expect("an address")
        );
        // No port written means the transport's registered port, not "none".
        assert_eq!(tls.port(), 853);

        let explicit = DnsUpstream::parse("tls://9.9.9.9:8853").expect("valid");
        assert_eq!(explicit.host(), "9.9.9.9");
        assert_eq!(explicit.port(), 8853);

        // DoH defaults to 443 and carries a path, which must not be mistaken for a port.
        let https = DnsUpstream::parse("https://1.1.1.1/dns-query").expect("valid");
        assert_eq!(https.host(), "1.1.1.1");
        assert_eq!(https.port(), 443);

        let https_port = DnsUpstream::parse("https://1.1.1.1:8443/dns-query").expect("valid");
        assert_eq!(https_port.port(), 8443);

        let v6 = DnsUpstream::parse("tls://[2606:4700:4700::1111]").expect("valid");
        assert_eq!(v6.host(), "2606:4700:4700::1111");
        assert!(v6.host().parse::<IpAddr>().is_ok());
        assert_eq!(v6.port(), 853);
    }

    #[test]
    fn the_path_is_the_one_written_or_the_registered_doh_path() {
        // A DoH request to a URL with no path would be a request for the server's home page, so the
        // default is the registered one rather than an empty string.
        let https = DnsUpstream::parse("https://1.1.1.1/dns-query").expect("valid");
        assert_eq!(https.path(), "/dns-query");
        let tls = DnsUpstream::parse("tls://1.1.1.1").expect("valid");
        assert_eq!(tls.path(), "/dns-query");
        let custom = DnsUpstream::parse("https://9.9.9.9:8443/resolve").expect("valid");
        assert_eq!(custom.path(), "/resolve");
        assert_eq!(custom.port(), 8443);
    }
}
