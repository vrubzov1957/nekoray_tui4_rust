#![allow(clippy::doc_markdown)]

//! The official ProtonVPN guest API, over `reqwest` and a caller-supplied SOCKS proxy.
//!
//! # Why the transport is a `via`, not a bespoke client
//!
//! Proton's API is a normal HTTPS origin, and this product already has one way to reach a blocked
//! origin: the user's applied node, exposed as a loopback SOCKS port. `socks5h` sends the **name** to
//! the proxy, so the local (poisoned) resolver is not consulted; the request is then the same TLS
//! request Proton expects. The research tool's fake-SNI Xray bootstrap is a later, additive path
//! (research doc §7.4.4) — not a second network stack in this crate.
//!
//! # What is asserted, and what is not
//!
//! The client version and headers below are the Android guest flow the research doc measured
//! (§6.1–§6.7). They are `const` with their provenance at the declaration, and the only test this
//! module can honestly run without the network is a shape one: the request bodies and the response
//! mapping. A live call is behind `tests/proton_live.rs` and `#[ignore]`.
//!
//! # Human verification
//!
//! Proton answers `9001`/`12087` when it wants a CAPTCHA. That is a **terminal** state for an
//! automatic acquire: the error names the state and never retries, because a loop against a human
//! check is the one failure that can turn a refused guest into a refused IP.

use crate::api_transport::{ApiRoute, ApiTarget};
use neko_domain::{
    ErrorCode, ProtonAccountSummary, ProtonCatalog, ProtonServerSummary, PublicError, SecretString,
};
use serde_json::{Value, json};
use std::time::Duration;

use super::ProtonKeys;

/// The official API origin. Never configurable from a node or a profile (research doc §9).
pub const API_BASE: &str = "https://vpn-api.proton.me";

/// The host and port the transport resolves and shapes TLS for. Spelled apart from [`API_BASE`] so a
/// caller that needs a `TransportSpec` does not have to parse a URL it already knows.
pub const API_HOST: &str = "vpn-api.proton.me";
pub const API_PORT: u16 = 443;

/// The Android client string this flow authenticates as.
///
/// Provenance: research doc §6.1, measured 2026-12-01. It may age; when it does, the refusal is an
/// API error and this line is the first place to change. The Linux client signs in with SRP, so it is
/// not a substitute for the guest challenge.
pub const CLIENT_USER_AGENT: &str = "PVPN/5.18.75.1 (Android 12; Google Pixel 6)";
pub const CLIENT_APP_VERSION: &str = "android-vpn@5.18.75.1-dev+play";
pub const API_VERSION: &str = "4";

/// The device certificate lifetime Proton grants a guest account.
const PERSISTENT_CERTIFICATE_MINUTES: &str = "525600 min";

/// The default request timeout. The catalog is 1.6 MB on a cold link (research doc §7.4.4), so this
/// is generous enough for one slow route and short enough that a blocked one fails while the modal is
/// still open.
pub const API_TIMEOUT: Duration = Duration::from_secs(45);

/// A reusable API client. One per acquire attempt; no background task owns it.
pub struct ProtonApi {
    client: reqwest::Client,
    base: String,
    /// The name to send when `base` is an IP literal served by the ephemeral no-SNI Xray.
    host_header: Option<String>,
    /// How the request was routed, for the error detail and the panel's status line.
    route: ApiRoute,
}

impl std::fmt::Debug for ProtonApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProtonApi")
            .field("base", &self.base)
            .field("host_header", &self.host_header)
            .field("route", &self.route)
            .finish_non_exhaustive()
    }
}

/// One authenticated guest session.
pub struct ProtonSession {
    pub access_token: SecretString,
    pub refresh_token: SecretString,
    pub uid: String,
    pub user_id: String,
}

impl std::fmt::Debug for ProtonSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProtonSession")
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .field("uid", &self.uid)
            .field("user_id", &self.user_id)
            .finish()
    }
}

/// `/vpn/v2`'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtonPlan {
    pub name: String,
    pub max_connect: u32,
    pub max_tier: u32,
}

/// The certificate `/vpn/v1/certificate` issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtonCertificate {
    pub certificate: String,
    pub serial: String,
    pub mode: String,
    pub expires_at: Option<i64>,
    pub refresh_at: Option<i64>,
    pub device_name: String,
}

impl ProtonApi {
    /// Build a client for the ordinary path: direct, or through the caller's `via`.
    ///
    /// `via` is a `socks5://`/`socks5h://` proxy URL, or `None` for a direct request. This is the
    /// legacy constructor; the acquire path builds an [`ApiTarget`] so the direct request can use
    /// DoH/DoT and no-SNI.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`] when the proxy URL is not one `reqwest` accepts, and
    /// [`ErrorCode::Internal`] when the client itself cannot be built.
    pub fn new(via: Option<&str>) -> Result<Self, PublicError> {
        Self::from_target(&ApiTarget::passthrough("https", API_HOST, API_PORT, via))
    }

    /// Build a client around a prepared route: an ordinary origin, or a loopback SOCKS with a `Host`
    /// header for the ephemeral no-SNI Xray.
    ///
    /// # Errors
    ///
    /// The same as [`Self::new`].
    pub fn from_target(target: &ApiTarget) -> Result<Self, PublicError> {
        let mut builder = reqwest::Client::builder()
            .timeout(API_TIMEOUT)
            // A redirect is not a Proton answer, and following one would send the bearer token to
            // whatever the redirect named.
            .redirect(reqwest::redirect::Policy::none());
        if let Some(via) = target.proxy() {
            // The transport chose the route. `no_proxy` disables the ambient proxy and, critically,
            // the environment's `NO_PROXY=127.0.0.1` rule that would otherwise bypass the loopback
            // SOCKS the no-SNI route needs. It is called before the explicit proxy is added.
            builder = builder.no_proxy();
            let parsed = url::Url::parse(via).map_err(|error| {
                PublicError::new(
                    ErrorCode::InvalidArgument,
                    "the Proton API proxy is not a usable address",
                )
                .detail(format!("{via}: {error}"))
            })?;
            if !matches!(parsed.scheme(), "socks5" | "socks5h" | "http" | "https") {
                return Err(PublicError::new(
                    ErrorCode::InvalidArgument,
                    "the Proton API proxy must be socks5, socks5h, http or https",
                )
                .detail(format!("{via}: unsupported scheme `{}`", parsed.scheme())));
            }
            let proxy = reqwest::Proxy::all(via).map_err(|error| {
                PublicError::new(
                    ErrorCode::InvalidArgument,
                    "the Proton API proxy is not a usable address",
                )
                .detail(format!("{via}: {error}"))
            })?;
            builder = builder.proxy(proxy);
        }
        let client = builder.build().map_err(|error| {
            PublicError::new(ErrorCode::Internal, "cannot build the Proton API client")
                .detail(error.to_string())
        })?;
        Ok(Self {
            client,
            base: target.base_url().to_owned(),
            host_header: target.host_header().map(str::to_owned),
            route: target.route().clone(),
        })
    }

    /// Add the name the ephemeral Xray needs when the URL is an IP literal.
    fn with_host(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.host_header {
            Some(host) => request.header(reqwest::header::HOST, host),
            None => request,
        }
    }

    /// `POST /auth/v4/sessions` — the anonymous session, step 0.
    ///
    /// # Errors
    ///
    /// The API's refusal; `ProtonHumanVerification` when the answer is a CAPTCHA.
    pub async fn anonymous_session(&self) -> Result<ProtonSession, PublicError> {
        let body = challenge_body();
        let value = self.post("/auth/v4/sessions", &body, None).await?;
        let reply = auth_reply(value)?;
        reply.into_session(None)
    }

    /// `POST /auth/v4/credentialless` — the guest session, step 1.
    ///
    /// # Errors
    ///
    /// The API's refusal; `ProtonHumanVerification` when the answer is a CAPTCHA.
    pub async fn guest_session(
        &self,
        anonymous: &ProtonSession,
    ) -> Result<ProtonSession, PublicError> {
        let body = challenge_body();
        let value = self
            .post(
                "/auth/v4/credentialless",
                &body,
                Some((anonymous.access_token.expose(), &anonymous.uid)),
            )
            .await?;
        let reply = auth_reply(value)?;
        reply.into_session(Some(anonymous))
    }

    /// `GET /vpn/v2` — the account's plan and connection limit.
    ///
    /// # Errors
    ///
    /// The API's refusal. A 401/403 is [`ErrorCode::AuthRequired`], which the caller treats as
    /// "recreate the guest account" rather than retrying with the same token.
    pub async fn plan(
        &self,
        access_token: &str,
        uid: &str,
    ) -> Result<(ProtonAccountSummary, ProtonPlan), PublicError> {
        let value = self.get("/vpn/v2", access_token, uid).await?;
        let vpn = value.get("VPN").cloned().unwrap_or(Value::Null);
        let name = vpn
            .get("PlanName")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let max_connect = u32::try_from(
            vpn.get("MaxConnect")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
        )
        .unwrap_or_default();
        let max_tier = u32::try_from(
            vpn.get("MaxTier")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
        )
        .unwrap_or_default();
        let summary = ProtonAccountSummary {
            plan: name.clone(),
            max_connect,
            // The current Free plan reports no volume; an absent field is unlimited, not zero.
            data_limit: None,
            cert_mode: String::new(),
            cert_expires_at: None,
            refresh_at: None,
            device_name: String::new(),
        };
        Ok((
            summary,
            ProtonPlan {
                name,
                max_connect,
                max_tier,
            },
        ))
    }

    /// `GET /vpn/v1/logicals` — the free catalogue, filtered to online `Tier == 0` servers.
    ///
    /// # Errors
    ///
    /// The API's refusal or a body that is not the documented envelope.
    pub async fn catalog(
        &self,
        access_token: &str,
        uid: &str,
        fetched_at_ms: i64,
    ) -> Result<ProtonCatalog, PublicError> {
        let value = self
            .get(
                "/vpn/v1/logicals?SecureCoreFilter=all&WithState=true",
                access_token,
                uid,
            )
            .await?;
        let logicals = value
            .get("LogicalServers")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                PublicError::new(
                    ErrorCode::ParseFailed,
                    "Proton's catalogue response has no LogicalServers",
                )
            })?;
        let mut servers = Vec::new();
        for logical in logicals {
            if logical.get("Tier").and_then(Value::as_u64).unwrap_or(1) != 0
                || logical.get("Status").and_then(Value::as_u64).unwrap_or(0) != 1
            {
                continue;
            }
            let logical_id = logical
                .get("ID")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let name = logical
                .get("Name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let country = logical
                .get("ExitCountry")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let city = logical
                .get("City")
                .and_then(Value::as_str)
                .filter(|city| !city.is_empty())
                .map(str::to_owned);
            let tier = u32::try_from(logical.get("Tier").and_then(Value::as_u64).unwrap_or(0))
                .unwrap_or_default();
            let load = u32::try_from(logical.get("Load").and_then(Value::as_u64).unwrap_or(0))
                .unwrap_or_default();
            let score = logical
                .get("Score")
                .and_then(Value::as_f64)
                .unwrap_or(f64::MAX);
            let Some(physicals) = logical.get("Servers").and_then(Value::as_array) else {
                continue;
            };
            // One row per **logical** server, not per physical endpoint: the API's list is one entry
            // per city/server name (score/load are logical facts), and 600 physical rows would make
            // the panel a list of addresses rather than of servers. The first online physical with a
            // literal entry address is the endpoint the node dials.
            let Some((entry_ip, exit_ip, public_key)) = physicals.iter().find_map(|physical| {
                if physical.get("Status").and_then(Value::as_u64).unwrap_or(0) != 1 {
                    return None;
                }
                let entry_ip = physical
                    .get("EntryIP")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let public_key = physical
                    .get("X25519PublicKey")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if entry_ip.parse::<std::net::IpAddr>().is_err() || public_key.is_empty() {
                    return None;
                }
                let exit_ip = physical
                    .get("ExitIP")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                Some((
                    entry_ip.to_owned(),
                    exit_ip.to_owned(),
                    public_key.to_owned(),
                ))
            }) else {
                continue;
            };
            servers.push(ProtonServerSummary {
                id: format!("{logical_id}:{entry_ip}"),
                name: name.to_owned(),
                country: country.to_owned(),
                city: city.clone(),
                tier,
                load,
                score,
                entry_ip,
                exit_ip,
                public_key,
                status: 1,
            });
        }
        Ok(ProtonCatalog {
            fetched_at_ms,
            servers,
        })
    }

    /// `POST /vpn/v1/certificate` — the persistent device certificate.
    ///
    /// # Errors
    ///
    /// The API's refusal; `ProtonHumanVerification` for a CAPTCHA.
    pub async fn certificate(
        &self,
        access_token: &str,
        uid: &str,
        keys: &ProtonKeys,
        device_name: &str,
    ) -> Result<ProtonCertificate, PublicError> {
        let body = json!({
            "ClientPublicKey": &keys.client_public_key,
            "Duration": PERSISTENT_CERTIFICATE_MINUTES,
            "Features": [],
            "Mode": "persistent",
            "DeviceName": device_name,
        });
        let value = self
            .post("/vpn/v1/certificate", &body, Some((access_token, uid)))
            .await?;
        let certificate = value
            .get("Certificate")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if certificate.trim().is_empty() {
            return Err(PublicError::new(
                ErrorCode::ParseFailed,
                "Proton returned no certificate",
            ));
        }
        Ok(ProtonCertificate {
            certificate,
            serial: value
                .get("SerialNumber")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            mode: value
                .get("Mode")
                .and_then(Value::as_str)
                .unwrap_or("persistent")
                .to_owned(),
            expires_at: value.get("ExpirationTime").and_then(Value::as_i64),
            refresh_at: value.get("RefreshTime").and_then(Value::as_i64),
            device_name: value
                .get("DeviceName")
                .and_then(Value::as_str)
                .unwrap_or(device_name)
                .to_owned(),
        })
    }

    async fn get(&self, path: &str, access_token: &str, uid: &str) -> Result<Value, PublicError> {
        let url = format!("{}{path}", self.base);
        let request = self
            .client
            .get(&url)
            .header("User-Agent", CLIENT_USER_AGENT)
            .header("x-pm-appversion", CLIENT_APP_VERSION)
            .header("x-pm-apiversion", API_VERSION)
            .header("Accept", "application/vnd.protonmail.v1+json")
            .header("Authorization", format!("Bearer {access_token}"))
            .header("x-pm-uid", uid);
        let response = self
            .with_host(request)
            .send()
            .await
            .map_err(|error| transport_error(&self.route, error))?;
        Self::decode(response, &url, false).await
    }

    async fn post<T: serde::Serialize + ?Sized>(
        &self,
        path: &str,
        body: &T,
        auth: Option<(&str, &str)>,
    ) -> Result<Value, PublicError> {
        let url = format!("{}{path}", self.base);
        let mut request = self
            .client
            .post(&url)
            .header("User-Agent", CLIENT_USER_AGENT)
            .header("x-pm-appversion", CLIENT_APP_VERSION)
            .header("x-pm-apiversion", API_VERSION)
            .header("Accept", "application/vnd.protonmail.v1+json")
            .header("Content-Type", "application/json")
            .json(body);
        if let Some((token, uid)) = auth {
            request = request
                .header("Authorization", format!("Bearer {token}"))
                .header("x-pm-uid", uid);
        }
        let response = self
            .with_host(request)
            .send()
            .await
            .map_err(|error| transport_error(&self.route, error))?;
        Self::decode(response, &url, true).await
    }

    async fn decode(
        response: reqwest::Response,
        url: &str,
        auth_request: bool,
    ) -> Result<Value, PublicError> {
        let status = response.status();
        let text = response.text().await.map_err(|error| {
            PublicError::new(
                ErrorCode::ExternalProcessFailed,
                "cannot read Proton's API response",
            )
            .detail(format!("{url}: {error}"))
        })?;
        let value: Value = serde_json::from_str(&text).map_err(|error| {
            PublicError::new(
                ErrorCode::ParseFailed,
                "Proton's API answered with a body that is not JSON",
            )
            .detail(format!(
                "{url}: HTTP {status}; {error}; body starts {:?}",
                text.chars().take(120).collect::<String>()
            ))
        })?;
        let code = value.get("Code").and_then(Value::as_u64).unwrap_or(0);
        if code == 1000 && status.is_success() {
            return Ok(value);
        }
        Err(api_error(&value, status, url, code, auth_request))
    }
}

fn transport_error(route: &ApiRoute, error: reqwest::Error) -> PublicError {
    // The direct path tries DoH/DoT and no-SNI, which fixes a poisoned resolver and a cut SNI but not
    // a blocked IP. When it fails the remedy is the `Via` selector; naming it here saves the user
    // reading a DNS timeout as "Proton is down". A request that already used a `Via` does not get the
    // advice, because it already did that.
    let hint = if route.is_direct() {
        "; select a Via node if the direct path is blocked (the direct route already resolves over \
         DoH/DoT and reaches the API without SNI)"
    } else {
        ""
    };
    PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "cannot reach the Proton API",
    )
    .retryable(true)
    .detail(format!("{error}; route: {}{hint}", route.describe()))
}

fn api_error(
    value: &Value,
    status: reqwest::StatusCode,
    url: &str,
    code: u64,
    auth_request: bool,
) -> PublicError {
    if matches!(code, 9001 | 12087) {
        let web = value
            .get("Details")
            .and_then(|details| details.get("WebUrl"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let detail = if web.is_empty() {
            "Proton requires human verification; open the ProtonVPN site, complete the check, and \
             create the account again. This is not retried automatically."
                .to_owned()
        } else {
            format!(
                "Proton requires human verification at {web}; complete it and create the account again. This is not retried automatically."
            )
        };
        return PublicError::new(
            ErrorCode::ProtonHumanVerification,
            "Proton requires human verification",
        )
        .detail(detail);
    }
    let message = if auth_request && matches!(status.as_u16(), 401 | 403) {
        "Proton refused the guest session"
    } else {
        "Proton's API refused the request"
    };
    let error = value
        .get("Error")
        .and_then(Value::as_str)
        .unwrap_or_default();
    PublicError::new(
        if matches!(status.as_u16(), 401 | 403) {
            ErrorCode::AuthRequired
        } else {
            ErrorCode::ExternalProcessFailed
        },
        message,
    )
    .retryable(status.is_server_error() || status.as_u16() == 429)
    .detail(format!(
        "{url}: HTTP {status}, Code {code}{}",
        if error.is_empty() {
            String::new()
        } else {
            format!(": {error}")
        }
    ))
}

/// The challenge body both auth steps send (research doc §6.2).
fn challenge_body() -> Value {
    json!({
        "Payload": {
            "vpn-android-v4-challenge-0": {
                "type": "me.proton.core.challenge.data.frame.ChallengeFrame.Device",
                "v": "5.18.75.1",
                "appLang": "en",
                "timezone": "UTC",
                "deviceName": 0,
                "regionCode": "US",
                "timezoneOffset": 0,
                "isJailbreak": false,
                "preferredContentSize": "1.0",
                "storageCapacity": 128.0,
                "isDarkmodeOn": false,
                "keyboards": ["com.google.android.inputmethod.latin"]
            }
        }
    })
}

fn auth_reply(value: Value) -> Result<AuthReply, PublicError> {
    serde_json::from_value(value).map_err(|error| {
        PublicError::new(
            ErrorCode::ParseFailed,
            "Proton's session reply has the wrong shape",
        )
        .detail(error.to_string())
    })
}

#[derive(serde::Deserialize)]
struct AuthReply {
    #[serde(rename = "AccessToken", default)]
    access_token: String,
    #[serde(rename = "UID", default)]
    uid: String,
    #[serde(rename = "RefreshToken", default)]
    refresh_token: String,
    #[serde(rename = "UserID", default)]
    user_id: String,
}

impl AuthReply {
    fn into_session(self, _previous: Option<&ProtonSession>) -> Result<ProtonSession, PublicError> {
        if self.access_token.trim().is_empty() || self.uid.trim().is_empty() {
            return Err(PublicError::new(
                ErrorCode::AuthRequired,
                "Proton returned an empty guest session",
            )
            .detail("the reply had no AccessToken or UID"));
        }
        Ok(ProtonSession {
            access_token: SecretString::new(self.access_token),
            refresh_token: SecretString::new(self.refresh_token),
            uid: self.uid,
            user_id: self.user_id,
        })
    }
}

/// Parse a response envelope in a test without a socket.
#[cfg(test)]
fn parse_envelope<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, PublicError> {
    let value: Value = serde_json::from_str(text).map_err(|error| {
        PublicError::new(ErrorCode::ParseFailed, "the fixture is not JSON")
            .detail(error.to_string())
    })?;
    serde_json::from_value(value).map_err(|error| {
        PublicError::new(ErrorCode::ParseFailed, "the fixture has the wrong shape")
            .detail(error.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_body_is_the_android_device_frame() {
        let body = challenge_body();
        let frame = &body["Payload"]["vpn-android-v4-challenge-0"];
        assert_eq!(
            frame["type"],
            "me.proton.core.challenge.data.frame.ChallengeFrame.Device"
        );
        assert_eq!(frame["v"], "5.18.75.1");
    }

    #[test]
    fn a_captcha_is_a_terminal_state_with_the_url_in_the_detail() {
        let value = json!({
            "Code": 9001,
            "Details": { "WebUrl": "https://verify.proton.me/abc" }
        });
        let error = api_error(
            &value,
            reqwest::StatusCode::UNPROCESSABLE_ENTITY,
            "https://vpn-api.proton.me/auth/v4/sessions",
            9001,
            false,
        );
        assert_eq!(error.code, ErrorCode::ProtonHumanVerification);
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("verify.proton.me")),
            "{:?}",
            error.detail
        );
        assert!(
            !error.retryable,
            "a CAPTCHA must never be retried automatically"
        );
    }

    #[test]
    fn a_401_is_an_auth_failure_and_a_500_is_retryable() {
        let auth = api_error(
            &json!({"Code": 401}),
            reqwest::StatusCode::UNAUTHORIZED,
            "https://vpn-api.proton.me/vpn/v2",
            401,
            false,
        );
        assert_eq!(auth.code, ErrorCode::AuthRequired);
        assert!(!auth.retryable);
        let server = api_error(
            &json!({"Code": 500}),
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            "https://vpn-api.proton.me/vpn/v2",
            500,
            false,
        );
        assert!(server.retryable);
    }

    #[test]
    fn the_auth_reply_requires_a_token_and_a_uid() {
        let reply: AuthReply =
            parse_envelope(r#"{"AccessToken":"a","UID":"u","RefreshToken":"r","UserID":"id"}"#)
                .expect("fixture");
        let session = reply.into_session(None).expect("session");
        assert_eq!(session.uid, "u");
        assert_eq!(session.user_id, "id");

        let empty: AuthReply = parse_envelope(r#"{"AccessToken":"","UID":""}"#).expect("fixture");
        assert_eq!(
            empty.into_session(None).expect_err("empty").code,
            ErrorCode::AuthRequired
        );
    }

    #[test]
    fn the_http_client_refuses_an_unknown_proxy_scheme_before_any_request() {
        let error = ProtonApi::new(Some("ftp://127.0.0.1:21")).expect_err("scheme");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn the_two_spellings_of_the_official_origin_agree() {
        assert_eq!(API_BASE, format!("https://{API_HOST}"));
        assert_eq!(API_PORT, 443);
        let api = ProtonApi::new(None).expect("client");
        assert_eq!(api.base, API_BASE);
        assert!(api.host_header.is_none());
        assert_eq!(api.route, ApiRoute::Direct);
    }

    #[test]
    fn a_no_sni_target_keeps_the_ip_base_and_sends_the_dns_name() {
        let target = crate::api_transport::test_target(
            "http://203.0.113.10:443",
            Some(API_HOST),
            Some("socks5h://127.0.0.1:18096"),
        );
        let api = ProtonApi::from_target(&target).expect("client");
        // The URL names the address the DoH resolver returned; the `Host` header is what makes it
        // Proton's virtual host, and it must not carry `:443` (Proton answers 421 to that).
        assert_eq!(api.base, "http://203.0.113.10:443");
        assert_eq!(api.host_header.as_deref(), Some(API_HOST));
        assert_eq!(api.route, target.route().clone());
    }
}
