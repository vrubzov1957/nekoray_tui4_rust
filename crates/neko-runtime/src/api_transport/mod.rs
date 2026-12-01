#![allow(clippy::doc_markdown)]

//! One way to reach an HTTPS API host when the local network lies about DNS or cuts an SNI.
//!
//! # The problem this module exists for
//!
//! Proton's API (`vpn-api.proton.me`) and, on a worse day, Cloudflare's registration hosts are
//! ordinary HTTPS origins that a hostile network can stop in two independent places:
//!
//! 1. **DNS** — the local resolver is poisoned or filtered, so the name does not produce the real
//!    address;
//! 2. **TLS SNI** — the ClientHello names the host and a middlebox cuts the connection.
//!
//! Solving only one is not enough, and solving neither is what made iteration 104 use the user's
//! already-connected node (`Via`) for Proton. This module is the direct path that does not need a
//! node: it resolves the name over **DoH/DoT** — IP-literal providers, so the local resolver is
//! never consulted — and lets the existing Xray engine make the TLS connection **without SNI**,
//! verifying the certificate by the real host name instead.
//!
//! # Why Xray, and not a TLS client here
//!
//! `ADR-0004` and the implementation handbook §25.1 split the product into a Rust control plane and
//! an engine data plane. A TLS client that can omit SNI is exactly a transport, so it belongs to the
//! engine. `reqwest`/`native-tls` cannot omit SNI; Xray's `freedom` outbound with a
//! `streamSettings.tls` block can, and the project already ships and starts it (`ADR-0203`,
//! `ADR-0117`). The measurement in `tmp/proton-api-transport-assessment.md` §2.2 confirmed that the
//! project's Xray sends `SNI=None` when `serverName` is absent and still verifies
//! `verifyPeerCertByName`.
//!
//! # The three routes
//!
//! [`ApiTarget::prepare`] answers one of three shapes, and the caller only has to consume
//! `base_url`/`host_header`/`proxy`:
//!
//! | Shape | `base_url` | `host_header` | `proxy` |
//! |---|---|---|---|
//! | direct, no manipulation | `https://host` | none | none / the caller's `via` |
//! | through a `via` | `https://host` | none | the `via` |
//! | no-SNI / fake-SNI | `http://<resolved ip>:443` | `host` | the ephemeral loopback SOCKS |
//!
//! The no-SNI shape is `http://` **on purpose**: the Xray process terminates TLS, so the bytes on
//! the loopback SOCKS connection are plain HTTP with a `Host` header. Using `https://<ip>` here would
//! ask `reqwest` for a second TLS handshake against the IP and fail the certificate check.
//!
//! # One process per acquire, not per request
//!
//! Starting Xray costs about a second. [`ApiTarget`] owns the process, so a Proton acquire pays that
//! once across account + certificate + catalogue instead of once per request. [`ApiTarget::shutdown`]
//! stops it on every result path; the `Drop` implementation is a best-effort second net for a caller
//! that returns early.
//!
//! # Direct versus `via`, and why manipulation is direct-only
//!
//! A selected `Via` is already a tunnel: the local network sees the tunnel, not the target's SNI. So
//! the SNI manipulation has nothing to hide there. Applying it on top would mean chaining the
//! ephemeral Xray through the `via`'s SOCKS port — an extra process and an extra hop for no measured
//! benefit, and one more way for a working path to break. [`ApiTarget::prepare`] therefore treats a
//! `via` as pass-through even when the caller asks for manipulation, and reports that in
//! [`ApiRoute::Via`]. If a future network shows that a provider's **exit** cuts the target SNI, the
//! change is to give the ephemeral Xray a `dialerProxy` to the `via`; it is not a redesign.
//!
//! # Reuse
//!
//! Nothing here is Proton-specific. Proton and Cloudflare registration both call it; the caller
//! picks the [`Manipulation`] and supplies the Xray binary and a runtime directory:
//!
//! ```text
//! let target = ApiTarget::prepare(
//!     TransportSpec { scheme: "https", host, port: 443, manipulation, via },
//!     &TransportSettings::new(xray_path, runtime_root),
//! ).await?;
//! let response = client
//!     .get(format!("{}{path}", target.base_url()))
//!     .header(reqwest::header::HOST, target.host_header().unwrap_or(host))
//!     .send().await?;
//! target.shutdown().await;
//! ```
//!
//! Cloudflare is deliberately wired with [`Manipulation::None`] today: that keeps the measured,
//! working registration path exactly as it is, while sharing the code that a future blocked network
//! can flip on with a single value.

pub mod dns;
pub mod xray;

use crate::sidecar::process::{RunningSidecar, SidecarRuntimePaths, ephemeral_loopback_port};
use neko_domain::{ErrorCode, PublicError};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub use dns::{DEFAULT_RESOLVE_TIMEOUT, DOH_PROVIDERS, DOT_PROVIDERS, DohProvider, DotProvider};

/// How the caller wants the TLS origin reached.
///
/// [`Manipulation::None`] is not "turn TLS off": it is "make the ordinary request". It exists as a
/// value so Cloudflare can share the transport without changing its measured behaviour, and so the
/// switch that one day turns manipulation on is a value rather than a second code path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Manipulation {
    /// Ordinary HTTPS with the host's real SNI.
    #[default]
    None,
    /// Resolve over DoH/DoT and open TLS without SNI, verifying the certificate by `host`.
    NoSni,
    /// Resolve over DoH/DoT and send a different SNI while still verifying the certificate by
    /// `host`. Kept as a reserve: true no-SNI measured working, and fake-SNI is closer to domain
    /// fronting, so the product does not enable it by default.
    FakeSni(String),
}

impl Manipulation {
    /// Whether this asks for the ephemeral Xray engine at all.
    #[must_use]
    pub const fn is_manipulated(&self) -> bool {
        !matches!(self, Self::None)
    }
}

/// The origin to reach and how.
#[derive(Debug, Clone)]
pub struct TransportSpec<'a> {
    /// `https` in production. `http` is accepted for the local registration tests, which answer on
    /// loopback; manipulation refuses it because there is no TLS to manipulate.
    pub scheme: &'a str,
    /// The name the certificate is verified against. A name, not an address.
    pub host: &'a str,
    pub port: u16,
    pub manipulation: Manipulation,
    /// The caller's already-connected SOCKS proxy, if any. Takes precedence over manipulation.
    pub via: Option<&'a str>,
}

/// What the transport needs that is not the request itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportSettings {
    /// The Xray binary. `None` is a valid value for [`Manipulation::None`] and a named refusal for a
    /// manipulated route.
    pub xray: Option<PathBuf>,
    /// A directory the ephemeral run creates one unique subdirectory under. The config holds no
    /// long-lived secret, but it is written `0600` and removed by [`RunningSidecar`] on every exit.
    pub runtime_root: PathBuf,
    /// Budget for one DNS provider. Six providers × this is the worst case before the error.
    pub resolve_timeout: Duration,
}

impl TransportSettings {
    /// The product's defaults: the stated Xray binary and runtime root, a four-second DNS budget.
    #[must_use]
    pub fn new(xray: Option<PathBuf>, runtime_root: impl Into<PathBuf>) -> Self {
        Self {
            xray,
            runtime_root: runtime_root.into(),
            resolve_timeout: DEFAULT_RESOLVE_TIMEOUT,
        }
    }
}

/// How the target was reached, for a status line and an error detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiRoute {
    /// Ordinary HTTPS, resolved by the system.
    Direct,
    /// Ordinary HTTPS through the caller's already-connected node.
    Via { proxy: String },
    /// DoH/DoT resolution and TLS without SNI, served by the ephemeral Xray.
    NoSni { address: IpAddr, dns: String },
    /// DoH/DoT resolution and a different SNI, still verified by the real host.
    FakeSni {
        address: IpAddr,
        name: String,
        dns: String,
    },
}

impl ApiRoute {
    /// A sentence a status line or an error can carry.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Direct => "direct".to_owned(),
            Self::Via { proxy } => format!("via {proxy}"),
            Self::NoSni { address, dns } => {
                format!("direct, no SNI to {address} (resolved via {dns})")
            }
            Self::FakeSni { address, name, dns } => {
                format!("direct, SNI {name} to {address} (resolved via {dns})")
            }
        }
    }

    /// Whether the route used no `via`. The Proton error uses this to offer the selector only when
    /// the selector is actually the remedy.
    #[must_use]
    pub const fn is_direct(&self) -> bool {
        matches!(
            self,
            Self::Direct | Self::NoSni { .. } | Self::FakeSni { .. }
        )
    }
}

/// A prepared way to reach one API host: the URL prefix, the headers, the proxy, and the process
/// that carries the manipulated route when there is one.
pub struct ApiTarget {
    base_url: String,
    host_header: Option<String>,
    proxy: Option<String>,
    route: ApiRoute,
    guard: Option<RunningSidecar>,
}

impl std::fmt::Debug for ApiTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiTarget")
            .field("base_url", &self.base_url)
            .field("host_header", &self.host_header)
            .field("proxy", &self.proxy)
            .field("route", &self.route)
            .field("has_guard", &self.guard.is_some())
            .finish()
    }
}

impl ApiTarget {
    /// The ordinary path, with no DNS or TLS manipulation. Used by the legacy Proton signatures and
    /// by every Cloudflare registration today.
    #[must_use]
    pub fn passthrough(scheme: &str, host: &str, port: u16, via: Option<&str>) -> Self {
        let proxy = via.map(str::trim).filter(|value| !value.is_empty());
        Self {
            base_url: base_url(scheme, host, port),
            host_header: None,
            proxy: proxy.map(str::to_owned),
            route: proxy.map_or(ApiRoute::Direct, |proxy| ApiRoute::Via {
                proxy: proxy_label(proxy),
            }),
            guard: None,
        }
    }

    /// Prepare the route the spec and settings allow.
    ///
    /// A `via` wins over the requested manipulation: see the module docs. A manipulated route needs
    /// `https`, a resolved address and an Xray binary; each missing input is a named refusal rather
    /// than a silent fallback to a path that would fail with a timeout three layers away.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`] for an empty host, an unsupported scheme, or a fake-SNI name
    /// that is not a DNS name; [`ErrorCode::ExternalProcessFailed`] when DoH and DoT all fail;
    /// [`ErrorCode::SidecarEngineUnavailable`] when manipulation was asked for and no Xray was given;
    /// plus whatever starting the ephemeral sidecar reports.
    pub async fn prepare(
        spec: TransportSpec<'_>,
        settings: &TransportSettings,
    ) -> Result<Self, PublicError> {
        let host = spec.host.trim();
        if host.is_empty() {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "the API host is empty",
            ));
        }
        if !matches!(spec.scheme, "http" | "https") {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "the API transport supports only http and https",
            )
            .detail(format!("got `{}` for {host}", spec.scheme)));
        }
        if let Some(via) = spec.via.map(str::trim).filter(|value| !value.is_empty()) {
            return Ok(Self::passthrough(spec.scheme, host, spec.port, Some(via)));
        }
        match &spec.manipulation {
            Manipulation::None => Ok(Self::passthrough(spec.scheme, host, spec.port, None)),
            Manipulation::NoSni | Manipulation::FakeSni(_) => {
                if spec.scheme != "https" {
                    return Err(PublicError::new(
                        ErrorCode::InvalidArgument,
                        "SNI manipulation needs an https origin",
                    )
                    .detail(format!(
                        "{}://{host} has no TLS handshake to shape",
                        spec.scheme
                    )));
                }
                Self::manipulated(host, spec.port, &spec.manipulation, settings).await
            }
        }
    }

    /// The URL prefix a request appends its path to.
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// The `Host` header to send when the URL names an IP literal instead of the host.
    #[must_use]
    pub fn host_header(&self) -> Option<&str> {
        self.host_header.as_deref()
    }

    /// The proxy a `reqwest` client must use, if any.
    #[must_use]
    pub fn proxy(&self) -> Option<&str> {
        self.proxy.as_deref()
    }

    /// How this target was reached.
    #[must_use]
    pub const fn route(&self) -> &ApiRoute {
        &self.route
    }

    /// Stop the ephemeral engine, if one is running. Idempotent: `Drop` will not start a second stop.
    pub async fn shutdown(mut self) {
        if let Some(sidecar) = self.guard.take() {
            let _ = sidecar.stop().await;
        }
    }

    /// The manipulated constructor. Split out so the policy (`prepare`) reads as policy and the
    /// mechanics of one ephemeral run stay together.
    async fn manipulated(
        host: &str,
        port: u16,
        manipulation: &Manipulation,
        settings: &TransportSettings,
    ) -> Result<Self, PublicError> {
        let resolved = dns::resolve(host, settings.resolve_timeout).await?;
        let address = resolved.addresses.first().copied().ok_or_else(|| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                format!("{host} resolved to no address"),
            )
            .detail(format!("the resolver answered via {}", resolved.provider))
        })?;
        let xray = settings.xray.as_deref().ok_or_else(|| {
            PublicError::new(
                ErrorCode::SidecarEngineUnavailable,
                format!("cannot reach {host} without SNI: the xray engine is not installed"),
            )
            .detail(
                "SNI manipulation runs in the sidecar engine (`ADR-0004`); install the bundled \
                 xray, or select a Via node so the request uses the existing tunnel instead",
            )
        })?;
        let fake_sni = match manipulation {
            Manipulation::FakeSni(name) => Some(name.as_str()),
            _ => None,
        };
        let socks_port = ephemeral_loopback_port()?;
        let dir = settings
            .runtime_root
            .join(format!("attempt-{}", uuid::Uuid::now_v7()));
        let paths = SidecarRuntimePaths::under(dir);
        let config_path = paths.config.clone();
        // The destination port is not a config field: the SOCKS request carries it, and the freedom
        // outbound dials exactly what the request named.
        let launch = xray::render(host, address, socks_port, fake_sni, &config_path)?;
        let sidecar =
            RunningSidecar::start(xray, &launch, socks_port, paths, CancellationToken::new())
                .await
                .map_err(|error| start_error(host, error))?;
        let route = match fake_sni {
            Some(name) => ApiRoute::FakeSni {
                address,
                name: name.to_owned(),
                dns: resolved.provider,
            },
            None => ApiRoute::NoSni {
                address,
                dns: resolved.provider,
            },
        };
        Ok(Self {
            // `SocketAddr` brackets IPv6, which a bare `format!("{address}:{port}")` would not.
            base_url: format!("http://{}", SocketAddr::new(address, port)),
            host_header: Some(host.to_owned()),
            proxy: Some(format!("socks5h://127.0.0.1:{socks_port}")),
            route,
            guard: Some(sidecar),
        })
    }
}

impl Drop for ApiTarget {
    /// A best-effort stop for a caller that returned early without `shutdown()`.
    ///
    /// `Drop` cannot await. If a Tokio runtime is current, the stop is spawned; if it is not, the
    /// sidecar's own `Drop` still removes the config, and the next start-up sweep is the backstop.
    /// Control paths call [`Self::shutdown`] explicitly, so this is a net rather than the mechanism.
    fn drop(&mut self) {
        if let Some(sidecar) = self.guard.take()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(async move {
                let _ = sidecar.stop().await;
            });
        }
    }
}

/// The scheme/host/port of a proxy, without credentials.
///
/// A `Via` may be a URL a user typed, and the route description ends up in an error detail and a
/// support log. The product's own selector supplies a loopback port with no credentials, but the
/// transport must not rely on every caller doing that.
fn proxy_label(proxy: &str) -> String {
    let Ok(url) = url::Url::parse(proxy) else {
        return proxy.to_owned();
    };
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    }
}

/// Re-word the sidecar's own start failure, which says "WARP sidecar" because the process owner was
/// written for that subsystem. The code and the engine's detail are kept; only the sentence that
/// names the wrong feature changes.
fn start_error(host: &str, error: PublicError) -> PublicError {
    let detail = match &error.detail {
        Some(detail) => format!("{}: {detail}", error.message),
        None => error.message.clone(),
    };
    PublicError::new(
        error.code,
        format!("cannot start the API transport for {host}"),
    )
    .detail(detail)
    .retryable(error.retryable)
}

/// Test-only: a target with an explicit header and proxy, without starting an engine. Used where the
/// test is about how a consumer (the Proton or Cloudflare client) applies the target, not about the
/// route that produced it.
#[cfg(test)]
pub(crate) fn test_target(
    base_url: &str,
    host_header: Option<&str>,
    proxy: Option<&str>,
) -> ApiTarget {
    ApiTarget {
        base_url: base_url.to_owned(),
        host_header: host_header.map(str::to_owned),
        proxy: proxy.map(str::to_owned),
        route: ApiRoute::NoSni {
            address: "203.0.113.10".parse().expect("test address"),
            dns: "test".to_owned(),
        },
        guard: None,
    }
}

/// The URL prefix, omitting a default port so a `Host` header derived by `reqwest` does not grow a
/// `:443` that Proton answers `421` to.
fn base_url(scheme: &str, host: &str, port: u16) -> String {
    let host = if host.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let default_port = (scheme == "https" && port == 443) || (scheme == "http" && port == 80);
    if default_port {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn settings(xray: Option<PathBuf>) -> TransportSettings {
        TransportSettings::new(
            xray,
            std::env::temp_dir().join("nekotui-api-transport-test"),
        )
        .with_timeout(Duration::from_millis(50))
    }

    impl TransportSettings {
        fn with_timeout(mut self, timeout: Duration) -> Self {
            self.resolve_timeout = timeout;
            self
        }
    }

    #[test]
    fn a_default_port_is_not_spelled_in_the_base_url() {
        assert_eq!(
            ApiTarget::passthrough("https", "vpn-api.proton.me", 443, None).base_url(),
            "https://vpn-api.proton.me"
        );
        assert_eq!(
            ApiTarget::passthrough("https", "vpn-api.proton.me", 8443, None).base_url(),
            "https://vpn-api.proton.me:8443"
        );
        assert_eq!(
            ApiTarget::passthrough("http", "127.0.0.1", 8080, None).base_url(),
            "http://127.0.0.1:8080"
        );
    }

    #[test]
    fn an_ipv6_literal_is_bracketed() {
        assert_eq!(
            ApiTarget::passthrough("https", "2001:db8::1", 443, None).base_url(),
            "https://[2001:db8::1]"
        );
    }

    #[tokio::test]
    async fn a_via_is_passthrough_even_when_manipulation_is_requested() {
        let target = ApiTarget::prepare(
            TransportSpec {
                scheme: "https",
                host: "203.0.113.10",
                port: 443,
                manipulation: Manipulation::NoSni,
                via: Some("socks5h://127.0.0.1:2081"),
            },
            &settings(None),
        )
        .await
        .expect("a via needs no engine");
        assert_eq!(target.proxy(), Some("socks5h://127.0.0.1:2081"));
        assert_eq!(
            target.route(),
            &ApiRoute::Via {
                proxy: "socks5h://127.0.0.1:2081".to_owned()
            }
        );
        assert!(target.host_header().is_none());
    }

    #[tokio::test]
    async fn manipulation_without_an_engine_is_a_named_refusal() {
        let error = ApiTarget::prepare(
            TransportSpec {
                scheme: "https",
                host: "203.0.113.10",
                port: 443,
                manipulation: Manipulation::NoSni,
                via: None,
            },
            &settings(None),
        )
        .await
        .expect_err("manipulation needs xray");
        assert_eq!(error.code, ErrorCode::SidecarEngineUnavailable);
        assert!(error.message.contains("without SNI"), "{}", error.message);
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("Via")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn manipulation_needs_https() {
        let error = ApiTarget::prepare(
            TransportSpec {
                scheme: "http",
                host: "203.0.113.10",
                port: 80,
                manipulation: Manipulation::NoSni,
                via: None,
            },
            &settings(None),
        )
        .await
        .expect_err("http has no TLS to shape");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn an_ordinary_target_records_direct() {
        let target = ApiTarget::passthrough("https", "example.com", 443, None);
        assert_eq!(target.route(), &ApiRoute::Direct);
        assert!(target.route().is_direct());
        assert_eq!(target.route().describe(), "direct");
    }

    #[test]
    fn a_proxy_label_drops_credentials() {
        assert_eq!(
            proxy_label("socks5h://user:pass@127.0.0.1:1080"),
            "socks5h://127.0.0.1:1080"
        );
        assert_eq!(
            proxy_label("http://127.0.0.1:8080"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(proxy_label("not a url"), "not a url");
    }

    #[test]
    fn a_sidecar_start_failure_names_the_transport_not_warp() {
        let error = PublicError::new(ErrorCode::Timeout, "the WARP sidecar did not bind")
            .detail("port 1234");
        let mapped = start_error("vpn-api.proton.me", error);
        assert_eq!(mapped.code, ErrorCode::Timeout);
        assert!(
            mapped
                .message
                .contains("API transport for vpn-api.proton.me"),
            "{}",
            mapped.message
        );
        assert!(
            mapped
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("WARP sidecar")),
            "{mapped:?}"
        );
    }
}
