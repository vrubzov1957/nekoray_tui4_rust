//! Is the **upstream** of an applied plan still carrying traffic?
//!
//! The WARP watchdog (`ADR-0144`) asks this of a sidecar's own SOCKS port and requires a
//! `warp=on|plus` answer. That question is deliberately protocol-specific. This module asks the
//! question every node kind has in common: *does an HTTPS request sent through the applied
//! Primary's local SOCKS listener reach a real endpoint?*
//!
//! # Why a request and not a connect
//!
//! A TCP connect to the local SOCKS port succeeds whenever `sing-box` is alive, even when the
//! remote server has been unreachable for hours. The request has to leave through the tunnel, which
//! is why the proxy is spelled `socks5h://` (remote DNS) and why a redirect is not followed: a
//! local resolver would prove the local resolver works, and a redirect would prove only that
//! something answered.
//!
//! # Why any HTTP response is success
//!
//! The endpoint is fixed and is fetched over TLS through the tunnel. Once a response exists, the
//! path from the local listener to a real server carried bytes in both directions; the status code
//! is then a fact about the endpoint, not about the link. Treating `403` as "the link is down"
//! would reconnect a working tunnel because a CDN disliked the exit address. Transport failures,
//! TLS failures and timeouts are the only failure verdicts.
//!
//! # Why two endpoints
//!
//! A single host can be blocked on a network where the tunnel itself works (the product's own
//! users are frequently behind DPI). Two independent endpoints mean one blocked host does not turn
//! into a reconnect loop. The second is only tried when the first fails at the transport layer, so
//! the ordinary cost is one request.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};

/// The per-attempt budget. Two attempts therefore cost at most twice this.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// The endpoints tried in order. Both answer a small body over TLS.
///
/// `generate_204` is the captive-portal convention and is deliberately not a Cloudflare host, so a
/// Cloudflare-specific outage does not look like a dead link. `cdn-cgi/trace` is the endpoint the
/// WARP probe already uses, and it is a second, independent path to a large edge.
pub const PROBE_URLS: &[&str] = &[
    "https://www.gstatic.com/generate_204",
    "https://www.cloudflare.com/cdn-cgi/trace",
];

/// What one probe learned.
///
/// No URL, no header and no credential is carried: this value is logged, and a proxy error can
/// quote a URL. `detail` is built from a URL-stripped error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamProbeReport {
    /// Whether an HTTP response came back through the tunnel.
    pub reachable: bool,
    /// Wall time of the attempt that answered, or of the last attempt that did not.
    pub latency_ms: Option<u64>,
    /// A redacted reason for a failure, and `None` on success.
    pub detail: Option<String>,
}

impl UpstreamProbeReport {
    #[must_use]
    pub const fn is_reachable(&self) -> bool {
        self.reachable
    }
}

/// The address to dial for a listener that may be bound to a wildcard.
///
/// A plan with LAN sharing binds `0.0.0.0`; connecting to that address is not portable (on Linux it
/// is the local host, on other systems it may be rejected). The loopback of the same family is the
/// listener's own local door and is what the probe means.
#[must_use]
pub fn dial_address(address: SocketAddr) -> SocketAddr {
    let ip = match address.ip() {
        IpAddr::V4(v4) if v4.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(v6) if v6.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        other => other,
    };
    SocketAddr::new(ip, address.port())
}

/// Ask whether `socks` still carries an HTTPS request.
///
/// Never returns `Err`: "the probe could not be performed" is a verdict the supervisor acts on
/// exactly like "nothing answered", and a caller that had to handle a third shape would eventually
/// treat one of them as healthy.
pub async fn probe(socks: SocketAddr) -> UpstreamProbeReport {
    let target = dial_address(socks);
    let Ok(proxy) = reqwest::Proxy::all(format!("socks5h://{target}")) else {
        return failure(Some(format!("{target} is not a usable SOCKS address")));
    };
    let client = match reqwest::Client::builder()
        .proxy(proxy)
        // A redirect is not an answer about the link, and following one would let a captive portal
        // count as a tunnel.
        .redirect(reqwest::redirect::Policy::none())
        .timeout(PROBE_TIMEOUT)
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            return failure(Some(format!(
                "cannot build the probe client: {}",
                error.without_url()
            )));
        }
    };

    let mut last_detail = None;
    for url in PROBE_URLS {
        let started = Instant::now();
        match client.get(*url).send().await {
            // Any status is an answer. See the module note: the status is about the endpoint, the
            // fact that a response exists is about the link.
            Ok(_response) => {
                return UpstreamProbeReport {
                    reachable: true,
                    latency_ms: Some(elapsed_ms(started)),
                    detail: None,
                };
            }
            Err(error) => {
                last_detail = Some(format!(
                    "{} after {} ms",
                    error.without_url(),
                    elapsed_ms(started)
                ));
            }
        }
    }
    failure(last_detail)
}

fn failure(detail: Option<String>) -> UpstreamProbeReport {
    UpstreamProbeReport {
        reachable: false,
        latency_ms: None,
        detail,
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wildcard_listener_is_probed_on_its_own_loopback() {
        assert_eq!(
            dial_address(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 2080))),
            SocketAddr::from((Ipv4Addr::LOCALHOST, 2080)),
            "LAN sharing binds 0.0.0.0, and the probe must still use the local door"
        );
        assert_eq!(
            dial_address(SocketAddr::from((Ipv6Addr::UNSPECIFIED, 2080))),
            SocketAddr::from((Ipv6Addr::LOCALHOST, 2080))
        );
        // A concrete address is not rewritten: a listener explicitly bound to a LAN address is
        // still reachable there, and silently moving it to loopback would be a different question.
        let concrete = SocketAddr::from(([192, 0, 2, 10], 2080));
        assert_eq!(dial_address(concrete), concrete);
    }

    #[test]
    fn a_failure_report_is_unreachable_and_keeps_its_redacted_detail() {
        let report = failure(Some("error sending request".into()));
        assert!(!report.is_reachable());
        assert_eq!(report.detail.as_deref(), Some("error sending request"));
        assert_eq!(report.latency_ms, None);
    }
}
