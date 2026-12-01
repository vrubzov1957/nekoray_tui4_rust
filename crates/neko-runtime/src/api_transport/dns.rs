#![allow(clippy::doc_markdown)]

//! DNS over HTTPS and DNS over TLS, with a provider chain and no system resolver.
//!
//! # Why both, and why IP literals
//!
//! The local resolver is one of the things this transport exists to avoid: a poisoned answer sends
//! the encrypted request to the wrong address, and no amount of SNI shaping fixes that. Both protocols
//! below dial an **IP literal**, so `getaddrinfo` is never consulted; the certificate is validated
//! against the provider's DNS name, which is why the provider type carries both.
//!
//! DoH is tried first because it is one ordinary HTTPS request and the product already has the client.
//! DoT is the fallback: it is a length-prefixed DNS message on a TLS stream, which `reqwest` cannot
//! speak, so [`native_tls`] carries it. Both are already in the dependency graph through `reqwest`'s
//! `native-tls` feature (`ADR-0050` chose that stack for the probe).
//!
//! # The list is data, and the fallback is the point
//!
//! Measured on the reference network (2026-12-01): Cloudflare's DoH answers `SERVFAIL` for
//! `vpn-api.proton.me`, while Google and Quad9 answer `NOERROR` with an `A` record. A resolver with
//! one provider would report "Proton is down". [`resolve`] therefore walks every DoH provider and then
//! every DoT provider, and accepts only `NOERROR` with at least one `A` record; the error names each
//! provider's answer.
//!
//! # What it deliberately does not do
//!
//! It does not cache. A stale answer on a poisoned network is how a transport keeps failing after the
//! path recovered, and an acquire is a handful of requests, not a browser. It also does not follow
//! redirects (`reqwest` policy `none`): a DoH redirect is not a DNS answer.

use neko_domain::{ErrorCode, PublicError};
use neko_platform::dns_probe::{DnsRecord, RCODE_NOERROR, TYPE_A, build_query, parse_response};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// One DNS provider, addressed by literal and validated by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DohProvider {
    /// The word an error and a route description use.
    pub label: &'static str,
    /// The request URL, whose host is `tls_name`.
    pub url: &'static str,
    /// The certificate name.
    pub tls_name: &'static str,
    /// The address `tls_name` is pinned to for this request.
    pub address: &'static str,
}

/// One DNS-over-TLS provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DotProvider {
    pub label: &'static str,
    pub tls_name: &'static str,
    pub address: &'static str,
    pub port: u16,
}

/// The providers tried, in order, before DoT. Three is the product's floor: one provider that lies or
/// is blocked must not make the direct path unusable.
pub const DOH_PROVIDERS: &[DohProvider] = &[
    DohProvider {
        label: "cloudflare",
        url: "https://cloudflare-dns.com/dns-query",
        tls_name: "cloudflare-dns.com",
        address: "1.1.1.1",
    },
    DohProvider {
        label: "google",
        url: "https://dns.google/dns-query",
        tls_name: "dns.google",
        address: "8.8.8.8",
    },
    DohProvider {
        label: "quad9",
        url: "https://dns.quad9.net/dns-query",
        tls_name: "dns.quad9.net",
        address: "9.9.9.9",
    },
];

/// The DoT providers, in the same order and for the same reason.
pub const DOT_PROVIDERS: &[DotProvider] = &[
    DotProvider {
        label: "cloudflare",
        tls_name: "cloudflare-dns.com",
        address: "1.1.1.1",
        port: 853,
    },
    DotProvider {
        label: "google",
        tls_name: "dns.google",
        address: "8.8.8.8",
        port: 853,
    },
    DotProvider {
        label: "quad9",
        tls_name: "dns.quad9.net",
        address: "9.9.9.9",
        port: 853,
    },
];

/// One provider's budget. Six providers × four seconds is the worst case before the acquire's own
/// 45-second request timeout, which is short enough that a blocked DoH path fails while the modal is
/// still open.
pub const DEFAULT_RESOLVE_TIMEOUT: Duration = Duration::from_secs(4);

/// A successful resolution: the addresses, and which provider answered (for the status line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub addresses: Vec<IpAddr>,
    pub provider: String,
}

impl Resolved {
    /// The first address, when there is one.
    #[must_use]
    pub fn first(&self) -> Option<IpAddr> {
        self.addresses.first().copied()
    }
}

/// Resolve `host` over DoH, then DoT.
///
/// # Errors
///
/// [`ErrorCode::ExternalProcessFailed`] when every provider failed or answered without an `A`
/// record. The detail carries the per-provider reason, so "the network blocks DNS" is readable apart
/// from "the name does not exist".
pub async fn resolve(host: &str, timeout: Duration) -> Result<Resolved, PublicError> {
    let host = host.trim().trim_end_matches('.');
    if host.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "cannot resolve an empty host",
        ));
    }
    // An IP literal needs no DNS and, more importantly, must not be sent to a provider: the caller
    // already named the address it wants.
    if let Ok(address) = host.parse::<IpAddr>() {
        return Ok(Resolved {
            addresses: vec![address],
            provider: "ip literal".to_owned(),
        });
    }

    let mut failures = Vec::new();
    for provider in DOH_PROVIDERS {
        match doh(provider, host, timeout).await {
            Ok(addresses) if !addresses.is_empty() => {
                return Ok(Resolved {
                    addresses,
                    provider: format!("DoH {}", provider.label),
                });
            }
            Ok(_) => failures.push(format!("DoH {}: no A record", provider.label)),
            Err(reason) => failures.push(format!("DoH {}: {reason}", provider.label)),
        }
    }
    for provider in DOT_PROVIDERS {
        match dot(provider, host, timeout).await {
            Ok(addresses) if !addresses.is_empty() => {
                return Ok(Resolved {
                    addresses,
                    provider: format!("DoT {}", provider.label),
                });
            }
            Ok(_) => failures.push(format!("DoT {}: no A record", provider.label)),
            Err(reason) => failures.push(format!("DoT {}: {reason}", provider.label)),
        }
    }
    Err(PublicError::new(
        ErrorCode::ExternalProcessFailed,
        format!("cannot resolve {host} over DoH or DoT"),
    )
    .retryable(true)
    .detail(failures.join("; ")))
}

/// One DoH query. Returns the `A` addresses in a `NOERROR` answer.
async fn doh(provider: &DohProvider, host: &str, timeout: Duration) -> Result<Vec<IpAddr>, String> {
    let address: IpAddr = provider
        .address
        .parse()
        .map_err(|error| format!("provider address {}: {error}", provider.address))?;
    let client = reqwest::Client::builder()
        .timeout(timeout)
        // The whole point is to choose the resolver; an ambient proxy would silently choose another.
        // `no_proxy` is called before the (absent) proxy so the environment cannot add one.
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        // Keeps the system resolver out of the provider's own lookup: the name still rides in the
        // TLS SNI, so the certificate is validated against the provider, not against a bare IP.
        .resolve(provider.tls_name, SocketAddr::new(address, 443))
        .build()
        .map_err(|error| error.to_string())?;
    let (id, query) = query(host)?;
    let response = client
        .post(provider.url)
        .header(reqwest::header::CONTENT_TYPE, "application/dns-message")
        .header(reqwest::header::ACCEPT, "application/dns-message")
        .body(query)
        .send()
        .await
        .map_err(transport_reason)?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    let bytes = response.bytes().await.map_err(transport_reason)?;
    addresses_from(&bytes, id)
}

/// One DoT query: a two-byte length prefix and the DNS message on a TLS stream.
async fn dot(provider: &DotProvider, host: &str, timeout: Duration) -> Result<Vec<IpAddr>, String> {
    let address: IpAddr = provider
        .address
        .parse()
        .map_err(|error| format!("provider address {}: {error}", provider.address))?;
    let target = SocketAddr::new(address, provider.port);
    let tcp = tokio::time::timeout(timeout, tokio::net::TcpStream::connect(target))
        .await
        .map_err(|_| "connect timed out".to_owned())?
        .map_err(|error| error.to_string())?;
    let connector = native_tls::TlsConnector::builder()
        .build()
        .map_err(|error| error.to_string())?;
    let connector = tokio_native_tls::TlsConnector::from(connector);
    let mut stream = tokio::time::timeout(timeout, connector.connect(provider.tls_name, tcp))
        .await
        .map_err(|_| "TLS handshake timed out".to_owned())?
        .map_err(|error| error.to_string())?;
    let (id, query) = query(host)?;
    let length = u16::try_from(query.len()).map_err(|_| "the DNS query is too long".to_owned())?;
    let bytes = tokio::time::timeout(timeout, async {
        stream.write_all(&length.to_be_bytes()).await?;
        stream.write_all(&query).await?;
        let mut size = [0_u8; 2];
        stream.read_exact(&mut size).await?;
        let mut body = vec![0_u8; usize::from(u16::from_be_bytes(size))];
        stream.read_exact(&mut body).await?;
        Ok::<Vec<u8>, std::io::Error>(body)
    })
    .await
    .map_err(|_| "the DNS answer timed out".to_owned())?
    .map_err(|error| error.to_string())?;
    addresses_from(&bytes, id)
}

/// One query with a random ID. The ID is checked on the answer, because a stale or crossed response
/// on a shared stream is exactly the kind of silent wrong answer this resolver is meant to avoid.
fn query(host: &str) -> Result<(u16, Vec<u8>), String> {
    let id = rand::random::<u16>();
    let bytes = build_query(id, host, TYPE_A).map_err(str::to_owned)?;
    Ok((id, bytes))
}

/// Parse a DNS message, insist on `NOERROR` and the expected ID, and return its `A` records.
fn addresses_from(bytes: &[u8], id: u16) -> Result<Vec<IpAddr>, String> {
    let answer = parse_response(bytes).map_err(str::to_owned)?;
    if answer.id != id {
        return Err(format!(
            "the answer id {} does not match the query {id}",
            answer.id
        ));
    }
    if answer.rcode != RCODE_NOERROR {
        return Err(format!("rcode {}", answer.rcode));
    }
    Ok(answer
        .answers
        .iter()
        .filter_map(DnsRecord::address)
        .collect())
}

/// `reqwest`'s own message names the phase (connect, body, timeout), which is the part a support log
/// needs; the URL is added by the caller.
fn transport_reason(error: reqwest::Error) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_platform::dns_probe::CLASS_IN;

    /// Build a response for `id` with one `A` record, from a query so the question section is real.
    fn answer_with(id: u16, address: [u8; 4], rcode: u8) -> Vec<u8> {
        let mut response = build_query(id, "vpn-api.proton.me", TYPE_A).expect("query");
        response[2] = 0x81; // QR set
        response[3] = 0x80 | rcode;
        response[6..8].copy_from_slice(&1_u16.to_be_bytes()); // ancount
        response.extend_from_slice(&[0xc0, 0x0c]); // pointer to the question name
        response.extend_from_slice(&TYPE_A.to_be_bytes());
        response.extend_from_slice(&CLASS_IN.to_be_bytes());
        response.extend_from_slice(&60_u32.to_be_bytes());
        response.extend_from_slice(&4_u16.to_be_bytes());
        response.extend_from_slice(&address);
        response
    }

    #[test]
    fn at_least_three_providers_of_each_kind_reach_different_addresses() {
        assert!(DOH_PROVIDERS.len() >= 3);
        assert!(DOT_PROVIDERS.len() >= 3);
        for provider in DOH_PROVIDERS {
            assert!(provider.url.starts_with("https://"), "{}", provider.url);
            assert!(
                provider.url.contains(provider.tls_name),
                "{} does not name {}",
                provider.url,
                provider.tls_name
            );
        }
        let doh: std::collections::HashSet<_> = DOH_PROVIDERS
            .iter()
            .map(|provider| provider.address)
            .collect();
        let dot: std::collections::HashSet<_> = DOT_PROVIDERS
            .iter()
            .map(|provider| provider.address)
            .collect();
        assert_eq!(doh.len(), DOH_PROVIDERS.len(), "providers must not repeat");
        assert_eq!(dot.len(), DOT_PROVIDERS.len(), "providers must not repeat");
    }

    #[test]
    fn a_noerror_answer_yields_its_a_record() {
        let id = 0x1234;
        let addresses = addresses_from(&answer_with(id, [203, 0, 113, 7], 0), id).expect("answer");
        assert_eq!(addresses, vec!["203.0.113.7".parse::<IpAddr>().unwrap()]);
    }

    #[test]
    fn a_servfail_answer_is_a_failure_not_an_empty_success() {
        let id = 0x1234;
        let mut response = build_query(id, "vpn-api.proton.me", TYPE_A).expect("query");
        response[2] = 0x81;
        response[3] = 0x82; // SERVFAIL
        let error = addresses_from(&response, id).expect_err("SERVFAIL");
        assert!(error.contains("rcode 2"), "{error}");
    }

    #[test]
    fn an_answer_for_another_query_is_refused() {
        let error =
            addresses_from(&answer_with(1, [203, 0, 113, 7], 0), 2).expect_err("crossed answer");
        assert!(error.contains("does not match"), "{error}");
    }

    #[tokio::test]
    async fn an_ip_literal_needs_no_provider() {
        let resolved = resolve("203.0.113.10", Duration::from_millis(1))
            .await
            .expect("an IP literal");
        assert_eq!(
            resolved.first(),
            Some("203.0.113.10".parse::<IpAddr>().unwrap())
        );
        assert_eq!(resolved.provider, "ip literal");
    }

    /// The DoT half has no local server: generating a certificate for one would be a test-only TLS
    /// fixture, and the question here is whether the real providers accept the framing and the
    /// pinned names. Behind an environment flag and `#[ignore]`, like the other live checks.
    #[tokio::test]
    #[ignore = "network; requires NEKOTUI_DNS_LIVE=1"]
    async fn every_dot_provider_answers_a_live_query() {
        if std::env::var("NEKOTUI_DNS_LIVE").ok().as_deref() != Some("1") {
            eprintln!("skipping: set NEKOTUI_DNS_LIVE=1 to run the live DoT check");
            return;
        }
        let mut answered = 0;
        for provider in DOT_PROVIDERS {
            match dot(provider, "vpn-api.proton.me", Duration::from_secs(5)).await {
                Ok(addresses) if !addresses.is_empty() => {
                    answered += 1;
                    eprintln!("DoT {}: {addresses:?}", provider.label);
                }
                Ok(_) => eprintln!("DoT {}: no A record", provider.label),
                Err(reason) => eprintln!("DoT {}: {reason}", provider.label),
            }
        }
        assert!(
            answered >= 2,
            "at least two of the three DoT providers must answer; got {answered}"
        );
    }
}
