//! The resolver's own HTTP interface, as far as this product needs it.
//!
//! # Why there is a client here at all
//!
//! The resolver owns its configuration file and rewrites it, so the file is an *input* to it rather
//! than a live control surface: changing the upstream set on a running instance is the interface's
//! job, and §D7 step 3 names the endpoint for it. Two calls are needed and no more — "is it up", for
//! the start sequence, and "how many queries", for the status line. Everything else this product
//! knows about the resolver comes from observing it from the outside (a DNS query, a container
//! inspection), which is deliberate: a fact read out of the resolver's own opinion is a fact the
//! resolver can be wrong about.
//!
//! # The shape of the surface is pinned by the digest, not by trust
//!
//! [`crate::dns::spec`] pins the image by digest, so the API this file speaks to cannot change under
//! the product — an upgrade is a deliberate bump that re-runs the golden test and the gate that
//! verified the schema. That is what makes it acceptable to write a client against a shape that gate
//! G1 has not yet confirmed on this machine: the shape is *fixed* and *reviewable*, not guessed at
//! each run.

use neko_domain::{ErrorCode, PublicError};
use serde::Deserialize;
use std::time::Duration;

/// How long one call may take before it is reported as a timeout.
///
/// Short, because every caller is either waiting for a container that should already be up or
/// refreshing a status line: a resolver that takes longer than this to answer a control call is not
/// one whose answer is worth waiting for, and the guard's own interval is measured against the same
/// order of magnitude.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// What the resolver says about itself.
#[derive(Debug, Clone, Deserialize)]
pub struct AghStatus {
    /// The version string the resolver reports.
    #[serde(default)]
    pub version: String,
    /// Whether the DNS server is serving.
    #[serde(default)]
    pub running: bool,
    /// The addresses the DNS server is bound to, as the resolver spells them.
    #[serde(default)]
    pub dns_addresses: Vec<String>,
    /// The port the DNS server listens on.
    #[serde(default)]
    pub dns_port: u16,
}

/// The counters the resolver keeps, as far as the status line shows them.
///
/// Only the total is read: §D9 keeps the query log in memory and out of the product's storage, so a
/// per-name breakdown is deliberately not something this product asks for.
#[derive(Debug, Clone, Deserialize)]
pub struct AghStats {
    /// Every query the resolver has answered since it started.
    #[serde(default)]
    pub num_dns_queries: u64,
    /// How many of them a filter blocked. Zero by construction while filtering is off, and read
    /// anyway so that turning filtering on later does not need a second field here.
    #[serde(default)]
    pub num_blocked_filtering: u64,
}

/// A client for one resolver's control interface.
#[derive(Debug, Clone)]
pub struct AghApi {
    /// `http://127.0.0.1:<port>`, with no trailing slash.
    base: String,
    /// The account the control interface is protected with.
    user: String,
    /// Its password. Held in memory for the life of the client and never logged.
    password: String,
    /// The shared client, so a call does not pay for a connection pool of its own.
    client: reqwest::Client,
}

impl AghApi {
    /// A client for the resolver published on `host_port`.
    ///
    /// The address is loopback by construction — the caller passes the port the *container* mapping
    /// publishes, and [`crate::dns::spec`] publishes every port on `127.0.0.1` — so this type cannot
    /// be pointed at a remote resolver by mistake.
    #[must_use]
    pub fn loopback(host_port: u16, user: &str, password: &str) -> Self {
        Self {
            base: format!("http://127.0.0.1:{host_port}"),
            user: user.to_owned(),
            password: password.to_owned(),
            client: reqwest::Client::new(),
        }
    }

    /// The address this client talks to, for a diagnostic.
    #[must_use]
    pub fn base(&self) -> &str {
        &self.base
    }

    /// What the resolver says about itself.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::ExternalProcessFailed`] when the interface refuses — including the `401` an
    /// unauthenticated call gets, which is the one refusal that means the password is wrong rather
    /// than the resolver being absent — and [`ErrorCode::Timeout`] when it does not answer.
    pub async fn status(&self) -> Result<AghStatus, PublicError> {
        self.get_json("/control/status").await
    }

    /// The resolver's query counters.
    ///
    /// # Errors
    ///
    /// As [`Self::status`].
    pub async fn stats(&self) -> Result<AghStats, PublicError> {
        self.get_json("/control/stats").await
    }

    /// One authenticated `GET` whose body is JSON.
    async fn get_json<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T, PublicError> {
        let url = format!("{}{path}", self.base);
        let response = self
            .client
            .get(&url)
            .basic_auth(&self.user, Some(&self.password))
            .timeout(CALL_TIMEOUT)
            .send()
            .await
            .map_err(|error| transport_error(&url, &error))?;
        let status = response.status();
        if !status.is_success() {
            // The body is read even on a refusal: the resolver puts its own sentence there, and it is
            // the sentence that says whether this is a wrong password or a broken config.
            let body = response.text().await.unwrap_or_default();
            return Err(PublicError::new(
                ErrorCode::ExternalProcessFailed,
                format!("the resolver refused {path}"),
            )
            .detail(format!("HTTP {status}: {}", body.trim())));
        }
        response.json::<T>().await.map_err(|error| {
            PublicError::new(
                ErrorCode::ParseFailed,
                format!("the resolver's answer to {path} was not the expected shape"),
            )
            .detail(error.to_string())
        })
    }
}

/// A refusal that never reached the interface.
///
/// A free function rather than a method, because it reads nothing from the client: a timeout is a
/// timeout whoever asked. `error` is borrowed rather than taken because `reqwest::Error` is large and
/// nothing here needs to own it — only its two predicates and its `Display`.
fn transport_error(url: &str, error: &reqwest::Error) -> PublicError {
    let code = if error.is_timeout() {
        ErrorCode::Timeout
    } else {
        ErrorCode::ExternalProcessFailed
    };
    PublicError::new(code, "the resolver's control interface did not answer")
        .detail(format!("{url}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_is_loopback_by_construction() {
        // The type cannot be pointed at a remote resolver: the only constructor takes a port, and the
        // host is written here. That is what keeps "the control interface is local" a property of the
        // code rather than of the caller's memory.
        let api = AghApi::loopback(3000, "nekotui", "secret");
        assert_eq!(api.base(), "http://127.0.0.1:3000");
        assert!(api.base().starts_with("http://127.0.0.1:"));
    }

    #[test]
    fn a_status_body_of_the_expected_shape_deserializes() {
        // The fields the start sequence reads. `serde(default)` on every one of them means a resolver
        // that omits a field reads as "absent" rather than as a parse failure — a version bump that
        // drops a field must not turn a working resolver into an unreadable one.
        let status: AghStatus = serde_json::from_str(
            r#"{"version":"v0.107.79","running":true,"dns_addresses":["0.0.0.0:53"],"dns_port":53}"#,
        )
        .expect("a status body");
        assert_eq!(status.version, "v0.107.79");
        assert!(status.running);
        assert_eq!(status.dns_port, 53);

        let sparse: AghStatus = serde_json::from_str("{}").expect("an empty body");
        assert!(!sparse.running);
        assert_eq!(sparse.dns_port, 0);
    }

    #[test]
    fn a_stats_body_of_the_expected_shape_deserializes() {
        let stats: AghStats =
            serde_json::from_str(r#"{"num_dns_queries":1234,"num_blocked_filtering":0}"#)
                .expect("a stats body");
        assert_eq!(stats.num_dns_queries, 1234);
        assert_eq!(stats.num_blocked_filtering, 0);
    }
}
