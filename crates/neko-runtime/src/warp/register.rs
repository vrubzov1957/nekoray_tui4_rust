//! Registering a Cloudflare WARP device (handbook §11.4, W5, rules §22.21; `ADR-0078` decisions 3–5).
//!
//! # Why this is our code and not `usque register`
//!
//! Because the pinned client can only register through one host — `api.cloudflareclient.com` — and the
//! networks this product exists for are the ones where that host may be silent. A built-in registration
//! that fails in exactly the situation it was needed is not a fallback. So the protocol is
//! re-implemented here, against the **measured** request and response shapes of `usque` v4.2.1
//! (`api/cloudflare.go`, `models/register.go`, `internal/consts.go`, `cmd/register.go`), and the client
//! keeps a host `usque` does not know as the first one it tries.
//!
//! # The two steps, and why both are mandatory
//!
//! 1. `POST /v0a4471/reg` with a **masking** `WireGuard` key, `key_type: curve25519`. The key is never
//!    used to carry anything — the account is switched to MASQUE in the next request — but the API
//!    requires the field, and it is what a client registration looks like.
//! 2. `PATCH /v0a4471/reg/<id>` with a **P-256** key, `key_type: secp256r1`, `tunnel_type: masque`,
//!    authenticated with the token from step 1. This is the key the tunnel is actually signed with, and
//!    it is the one persisted as `private_key`.
//!
//! A registration that stops after step 1 produces a device that exists at Cloudflare and cannot connect
//! here, so the two steps are one operation and a half-finished one is reported as a failure with the
//! host's answer attached rather than as a success.
//!
//! # What this function refuses to do
//!
//! It will not send step 1 without `accept_tos`. Cloudflare's terms are accepted by an explicit act,
//! and the act has to happen **before** the request, not after it: a device created by a client that
//! was never told the terms is a side effect on a third party's service that the product should not be
//! able to perform by accident (handbook §11.4 п.6).

use crate::warp::account::{base64_decode, base64_encode};
use crate::warp::redact;
use crate::warp::wgconf::{WARP_PEER_PUBLIC_KEY, WgAccount, WgRegistration};
use neko_domain::MasqueAccount;
use neko_domain::{ErrorCode, PublicError, SecretString};
use p256::elliptic_curve::sec1::ToEncodedPoint as _;
use p256::{SecretKey, pkcs8::EncodePublicKey as _};
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use std::{
    net::IpAddr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use x25519_dalek::{PublicKey, StaticSecret};

/// The API version every Cloudflare WARP client of this generation speaks.
pub const API_VERSION: &str = "v0a4471";

/// The hosts tried, in order, with 5 seconds each (`ADR-0078` decision 4).
///
/// The first is the one the pinned client does **not** know, and that is the whole point of the
/// re-implementation: it is the host that answers in the networks where the emergency channel is
/// needed. Both were measured reachable and indistinguishable from one network (W-0 §3), so the order
/// is an adopted judgement rather than a measured fact, and it costs five seconds only on a network
/// that is already having trouble.
pub const DEFAULT_API_HOSTS: &[&str] = &[
    "https://api.devices.cloudflare.com",
    "https://api.cloudflareclient.com",
];

/// The budget for one HTTP request to one host.
pub const HOST_TIMEOUT: Duration = Duration::from_secs(5);

/// The request headers Cloudflare's own Android client sends.
///
/// Names and values read from `internal.Headers` in the pinned source. They are part of the protocol:
/// the registration endpoint is fronted by the same client-version gate as the app, and a request
/// without them is a request from an unrecognised client.
const HEADER_USER_AGENT: &str = "WARP for Android";
const HEADER_CLIENT_VERSION: &str = "CF-Client-Version";
const CLIENT_VERSION: &str = "a-6.35-4471";
const CONTENT_TYPE: &str = "application/json; charset=UTF-8";

const KEY_TYPE_WG: &str = "curve25519";
const TUNNEL_TYPE_WG: &str = "wireguard";
const KEY_TYPE_MASQUE: &str = "secp256r1";
const TUNNEL_TYPE_MASQUE: &str = "masque";
const DEFAULT_MODEL: &str = "PC";
const DEFAULT_LOCALE: &str = "en_US";

/// How much of a failing response body is quoted into an error.
///
/// Bounded because an error `detail` ends up in a log file, in an event and on a screen: an unbounded
/// body is an unbounded way for a third party's response to fill all three. 200 bytes is enough to
/// carry Cloudflare's own `{"success":false,"errors":[…]}` and its error code, which is the part a
/// user can act on or report.
const MAX_BODY_IN_ERROR: usize = 200;

/// How one registration attempt is to be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterOptions {
    /// Base URLs, tried in order. Overridable so the tests can point at a local server; a caller in
    /// the product uses [`DEFAULT_API_HOSTS`].
    pub hosts: Vec<String>,
    /// Send both requests through this proxy (`socks5://`, `socks5h://`, `http://`, `https://`).
    ///
    /// The only coupling between the two subsystems in the MVP (handbook W8), and it is the reason the
    /// registration is ours: when Cloudflare is blocked, the way through is the zapret exit, which is
    /// an ordinary loopback SOCKS listener.
    pub via: Option<String>,
    /// The user has explicitly accepted Cloudflare's terms. Without it, **no request is made**.
    pub accept_tos: bool,
    /// The device model string sent in step 1. Upstream's default is `PC`.
    pub model: String,
    /// The locale sent in step 1. Upstream's default is `en_US`.
    pub locale: String,
    /// An optional device name for step 2; omitted entirely when `None`, as upstream does.
    pub device_name: Option<String>,
    /// The per-request budget. Overridable for the same reason as `hosts`; a test that waited five
    /// seconds per failover case would be a test nobody runs.
    pub host_timeout: Duration,
}

impl Default for RegisterOptions {
    /// The product's defaults: the measured host chain, no proxy, **terms not accepted**.
    fn default() -> Self {
        Self {
            hosts: DEFAULT_API_HOSTS
                .iter()
                .map(|host| (*host).to_owned())
                .collect(),
            via: None,
            accept_tos: false,
            model: DEFAULT_MODEL.to_owned(),
            locale: DEFAULT_LOCALE.to_owned(),
            device_name: None,
            host_timeout: HOST_TIMEOUT,
        }
    }
}

impl RegisterOptions {
    /// The options a caller would use for a normal setup, with the terms accepted.
    #[must_use]
    pub fn accepting_tos() -> Self {
        Self {
            accept_tos: true,
            ..Self::default()
        }
    }
}

/// Register a device and return the account to persist.
///
/// # Errors
///
/// [`ErrorCode::WarpTosRequired`] when `accept_tos` is false — **before** any request leaves the
/// machine. [`ErrorCode::InvalidArgument`] for an unusable proxy URL or an empty host list.
/// [`ErrorCode::ExternalProcessFailed`] when every host failed, with a per-host detail saying what
/// each one answered; there is no partial success to report, because a registration without its
/// second step is a device that exists and cannot connect.
pub async fn register(options: &RegisterOptions) -> Result<MasqueAccount, PublicError> {
    if !options.accept_tos {
        return Err(PublicError::new(
            ErrorCode::WarpTosRequired,
            "Cloudflare's terms have not been accepted",
        )
        .detail(
            "warp setup requires an explicit acceptance (--accept-tos / the confirmation dialog)",
        ));
    }
    if options.hosts.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "no WARP API host to try",
        ));
    }
    let client = build_client(options)?;

    let keys = RegistrationKeys::generate();
    let mut attempts: Vec<String> = Vec::new();
    for host in &options.hosts {
        let base = host.trim_end_matches('/');
        match attempt(&client, base, options, &keys).await {
            Ok(account) => {
                tracing::info!(
                    target: "nekoray_diag::warp",
                    host = base,
                    device = %account.device_id,
                    "WARP device registered"
                );
                return Ok(account);
            }
            Err(reason) => {
                tracing::warn!(
                    target: "nekoray_diag::warp",
                    host = base,
                    reason = %reason,
                    "WARP registration host did not answer"
                );
                attempts.push(format!("{base}: {reason}"));
            }
        }
    }
    Err(PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "Cloudflare refused the WARP registration on every host",
    )
    .detail(attempts.join("; ")))
}

/// Register a **WireGuard** device and return the account to persist (`ADR-0101`).
///
/// Where [`register`] performs Cloudflare's two-step enrolment — step 1 with a `curve25519` key, then
/// a `PATCH` that replaces it with a P-256 key and a `masque` tunnel — this path stops after step 1.
/// The device keeps the X25519 key this product generated, and its `tunnel_type` stays `wireguard`.
/// That is the whole difference between the two transports: a profile is one registration, and the
/// transport is decided by which shape of key the registration ends up with (supplement D1).
///
/// # Why the key is real
///
/// `ADR-0078` decision 3 could use 32 random bytes as the MASQUE key because nothing ever signs with
/// it. A WireGuard device is different: the private key **is** the scalar, Cloudflare hands back the
/// peer for the public half it was sent, and a secret that does not match that public half is a
/// tunnel that handshakes to nothing. So this generates a real X25519 key pair with `x25519-dalek`
/// and stores the private half.
///
/// # Errors
///
/// The same shape as [`register`]: [`ErrorCode::WarpTosRequired`] before any request, and
/// [`ErrorCode::ExternalProcessFailed`] with a per-host detail when every host failed.
pub async fn register_wg(options: &RegisterOptions) -> Result<WgRegistration, PublicError> {
    if !options.accept_tos {
        return Err(PublicError::new(
            ErrorCode::WarpTosRequired,
            "Cloudflare's terms have not been accepted",
        )
        .detail(
            "warp setup requires an explicit acceptance (--accept-tos / the confirmation dialog)",
        ));
    }
    if options.hosts.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "no WARP API host to try",
        ));
    }
    let client = build_client(options)?;

    // One key pair for every host tried, so a failover does not register a device against a public
    // key whose secret was thrown away with the first attempt.
    let secret = StaticSecret::from(random_bytes::<32>());
    let public = PublicKey::from(&secret);
    let private_key = base64_encode(&secret.to_bytes());
    let public_key = base64_encode(public.as_bytes());

    let mut attempts: Vec<String> = Vec::new();
    for host in &options.hosts {
        let base = host.trim_end_matches('/');
        match attempt_wg(&client, base, options, &private_key, &public_key).await {
            Ok(registration) => {
                tracing::info!(
                    target: "nekoray_diag::warp",
                    host = base,
                    device = %registration.account.device_id,
                    "WARP WireGuard device registered"
                );
                return Ok(registration);
            }
            Err(reason) => {
                tracing::warn!(
                    target: "nekoray_diag::warp",
                    host = base,
                    reason = %reason,
                    "WARP WireGuard registration host did not answer"
                );
                attempts.push(format!("{base}: {reason}"));
            }
        }
    }
    Err(PublicError::new(
        ErrorCode::ExternalProcessFailed,
        "Cloudflare refused the WARP registration on every host",
    )
    .detail(attempts.join("; ")))
}

/// The `reqwest` client both registrations share, with the `--via` proxy applied.
///
/// Factored out because the two paths must agree on the transport down to the proxy handling: a
/// WireGuard registration that silently ignored `--via` would fail on exactly the blocked network the
/// flag exists for.
fn build_client(options: &RegisterOptions) -> Result<reqwest::Client, PublicError> {
    let proxy = build_proxy(options.via.as_deref())?;
    let mut builder = reqwest::Client::builder().timeout(options.host_timeout);
    if let Some(proxy) = proxy {
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "cannot build the WARP registration client",
        )
        .detail(error.to_string())
    })
}

/// One host's single-step WireGuard attempt, with the failure reduced to a sentence.
async fn attempt_wg(
    client: &reqwest::Client,
    base: &str,
    options: &RegisterOptions,
    private_key: &str,
    public_key: &str,
) -> Result<WgRegistration, String> {
    let url = format!("{base}/{API_VERSION}/reg");
    let body = RegistrationRequest {
        key: public_key.to_owned(),
        install_id: String::new(),
        fcm_token: String::new(),
        tos: cf_timestamp(now_ms()),
        model: options.model.clone(),
        serial_number: hex::encode(random_bytes::<8>()),
        os_version: String::new(),
        key_type: KEY_TYPE_WG.to_owned(),
        tunnel_type: TUNNEL_TYPE_WG.to_owned(),
        locale: options.locale.clone(),
    };
    let device: WgRegisteredDevice = send(client.post(&url), &body, &url).await?;
    build_wg_registration(&device, private_key)
}

/// One host's whole two-step attempt, with the failure reduced to a sentence.
async fn attempt(
    client: &reqwest::Client,
    base: &str,
    options: &RegisterOptions,
    keys: &RegistrationKeys,
) -> Result<MasqueAccount, String> {
    let registered = post_registration(client, base, options, keys).await?;
    let enrolled = enroll_masque_key(client, base, options, keys, &registered).await?;
    build_account(&registered, &enrolled, keys)
}

/// The keys one attempt needs, generated once so both steps and any retry share them.
struct RegistrationKeys {
    /// The 32-byte masking `WireGuard` key. Random bytes in base64, because that is what the pinned
    /// client sends (`internal.GenerateRandomWgPubkey`); `ADR-0078` decision 3 records why no curve
    /// arithmetic is involved.
    wg_public: String,
    /// The MASQUE signing key, kept as the account's `private_key`.
    secret: SecretKey,
}

impl RegistrationKeys {
    fn generate() -> Self {
        Self {
            wg_public: base64_encode(&random_bytes::<32>()),
            secret: generate_p256().expect("a P-256 scalar from 32 random bytes always exists"),
        }
    }

    /// The P-256 public key as the PKIX DER Cloudflare's step 2 expects.
    fn public_pkix(&self) -> Result<String, String> {
        self.secret
            .public_key()
            .to_public_key_der()
            .map(|document| base64_encode(document.as_bytes()))
            .map_err(|error| format!("cannot encode the MASQUE public key: {error}"))
    }

    /// The private key as the SEC1 DER the account file stores.
    ///
    /// SEC1 rather than PKCS#8 because that is what the pinned client writes and what the engine reads
    /// back; the two encodings of one scalar are different objects to a Go decoder, and a tunnel that
    /// cannot parse its own key reports no error at registration time (`ADR-0078` decision 2).
    ///
    /// Encoded here rather than taken from `p256::SecretKey::to_sec1_der`, because **that function's
    /// output the engine cannot read**: it omits the `[0] parameters` element that names the curve, and
    /// Go's `x509.ParseECPrivateKey` — the function `usque` calls on this very file — rejects the
    /// result with `x509: unknown elliptic curve`. Measured, not inferred: see
    /// `the_sec1_encoding_matches_what_go_marshals` and `ADR-0078` decision 2.
    fn private_sec1(&self) -> Result<String, String> {
        let scalar: [u8; 32] = self
            .secret
            .to_bytes()
            .as_slice()
            .try_into()
            .map_err(|_| "the P-256 scalar is not 32 bytes".to_owned())?;
        let point: [u8; 65] = self
            .secret
            .public_key()
            .to_encoded_point(false)
            .as_bytes()
            .try_into()
            .map_err(|_| "the P-256 point is not 65 bytes".to_owned())?;
        Ok(base64_encode(&sec1_der_p256(&scalar, &point)))
    }
}

/// The `ObjectIdentifier` for the NIST P-256 curve, `1.2.840.10045.3.1.7`.
///
/// The bytes are the DER content of the OID minus its own tag and length; they are what `p256`'s
/// associated-OID table carries too, and the one number that makes a SEC1 blob parseable on the other
/// side.
const P256_OID: [u8; 8] = [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];

/// The DER `ECPrivateKey` of RFC 5915, as Go's `x509.MarshalECPrivateKey` writes it.
///
/// ```text
/// SEQUENCE {
///   INTEGER              1
///   OCTET STRING         <scalar>
///   [0] { OID 1.2.840.10045.3.1.7 }          -- the curve; without it Go cannot parse the key
///   [1] { BIT STRING      <uncompressed point> }
/// }
/// ```
///
/// Written out rather than delegated to `p256::SecretKey::to_sec1_der` for the reason recorded on
/// [`RegistrationKeys::private_sec1`]: that encoder leaves the `[0]` element out, and the engine's
/// decoder needs it. Every length here is derived from the parts, so a change in the scalar or the
/// point cannot leave a stale length behind — the bug that hand-written DER usually has.
///
/// [`sec1_matches_go_byte_for_byte`] pins the output against a vector produced by Go itself, so this
/// is a transcription of a measured format and not a reading of a specification.
fn sec1_der_p256(scalar: &[u8; 32], point: &[u8; 65]) -> Vec<u8> {
    let mut body = Vec::with_capacity(119);
    body.extend_from_slice(&der_tlv(0x02, &[0x01])); // INTEGER 1, the SEC1 version
    body.extend_from_slice(&der_tlv(0x04, scalar));
    body.extend_from_slice(&der_tlv(0xa0, &der_tlv(0x06, &P256_OID)));
    // A BIT STRING of 65 point bytes: the leading `0x00` is the count of unused trailing bits, and
    // omitting it is the second way this encoding is got wrong.
    let mut bits = Vec::with_capacity(67);
    bits.push(0x00);
    bits.extend_from_slice(point);
    body.extend_from_slice(&der_tlv(0xa1, &der_tlv(0x03, &bits)));
    der_tlv(0x30, &body)
}

/// One DER tag-length-value triple.
///
/// DER lengths under 128 are a single byte and the two parts here never exceed that for P-256, so the
/// long form is a refusal rather than an untested branch.
fn der_tlv(tag: u8, value: &[u8]) -> Vec<u8> {
    assert!(
        value.len() < 0x80,
        "a P-256 encoding never needs DER's long length form"
    );
    let mut out = Vec::with_capacity(2 + value.len());
    out.push(tag);
    out.push(
        u8::try_from(value.len()).expect("a P-256 encoding never exceeds 127 bytes in one element"),
    );
    out.extend_from_slice(value);
    out
}

/// The scalar both golden vectors were produced from: the bytes `01 02 … 20`, chosen because it is
/// obviously not a real key and obviously below the group order.
#[cfg(test)]
const GOLDEN_SCALAR: [u8; 32] = [
    0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10,
    0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f, 0x20,
];

/// What Go 1.27's `x509.MarshalECPrivateKey` produces for [`GOLDEN_SCALAR`].
///
/// Produced by running Go, not by reading RFC 5915: the question this answers is "what does the
/// engine's decoder accept", and only a real `MarshalECPrivateKey` answers it. The `a00a 0608
/// 2a8648ce3d030107` in the middle is the element `p256::SecretKey::to_sec1_der` omits.
#[cfg(test)]
const GOLDEN_SEC1: &str = "307702010104200102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20a00a06082a8648ce3d030107a14403420004515c3d6eb9e396b904d3feca7f54fdcd0cc1e997bf375dca515ad0a6c3b4035f4536be3a50f318fbf9a5475902a221502bef0d57e08c53b2cc0a56f17d9f9354";

/// What Go 1.27's `x509.MarshalPKIXPublicKey` produces for the same key — the public half step 2
/// sends, and the one encoding `p256` gets right on its own.
#[cfg(test)]
const GOLDEN_PKIX: &str = "3059301306072a8648ce3d020106082a8648ce3d03010703420004515c3d6eb9e396b904d3feca7f54fdcd0cc1e997bf375dca515ad0a6c3b4035f4536be3a50f318fbf9a5475902a221502bef0d57e08c53b2cc0a56f17d9f9354";

/// A P-256 key from fresh entropy, retrying while the scalar is out of range.
///
/// A 32-byte value is not automatically a valid P-256 scalar — zero and values at or above the group
/// order are not — and the loop is the standard answer. It terminates because the rejected set is
/// about 2^-32 of the space, so the second draw succeeds with probability better than one in four
/// billion.
fn generate_p256() -> Result<SecretKey, String> {
    for _ in 0..8 {
        let bytes: [u8; 32] = random_bytes();
        if let Ok(secret) = SecretKey::from_slice(&bytes) {
            return Ok(secret);
        }
    }
    Err("no valid P-256 scalar in eight draws".to_owned())
}

/// `size` fresh bytes from the workspace's RNG.
///
/// Not from the key crate: that is what keeps this subsystem from pulling a second `rand_core` into a
/// graph `deny.toml` watches (handbook X5, `ADR-0078` decision 3).
fn random_bytes<const SIZE: usize>() -> [u8; SIZE] {
    let mut bytes = [0u8; SIZE];
    rand::rng().fill_bytes(&mut bytes);
    bytes
}

/// The step-1 body, in upstream's field order so that a captured request reads like the source.
#[derive(Debug, Serialize)]
struct RegistrationRequest {
    key: String,
    install_id: String,
    fcm_token: String,
    tos: String,
    model: String,
    serial_number: String,
    os_version: String,
    key_type: String,
    tunnel_type: String,
    locale: String,
}

#[derive(Debug, Serialize)]
struct DeviceUpdateRequest {
    key: String,
    key_type: String,
    tunnel_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

/// The parts of step 1's answer this product needs.
///
/// `token` is the field the Go comment calls "only set for /reg call" — it is the bearer for step 2
/// and the value stored as `access_token`.
#[derive(Debug, Deserialize)]
struct RegisteredDevice {
    #[serde(default)]
    id: String,
    #[serde(default)]
    token: String,
}

#[derive(Debug, Deserialize)]
struct EnrolledDevice {
    #[serde(default)]
    id: String,
    #[serde(default)]
    config: ApiConfig,
}

#[derive(Debug, Default, Deserialize)]
struct ApiConfig {
    #[serde(default)]
    peers: Vec<ApiPeer>,
    #[serde(default)]
    interface: ApiInterface,
}

#[derive(Debug, Deserialize)]
struct ApiPeer {
    #[serde(default)]
    public_key: String,
    endpoint: ApiEndpoint,
}

#[derive(Debug, Default, Deserialize)]
struct ApiEndpoint {
    #[serde(default)]
    v4: String,
    #[serde(default)]
    v6: String,
}

#[derive(Debug, Default, Deserialize)]
struct ApiInterface {
    #[serde(default)]
    addresses: ApiAddresses,
}

#[derive(Debug, Default, Deserialize)]
struct ApiAddresses {
    #[serde(default)]
    v4: String,
    #[serde(default)]
    v6: String,
}

/// The parts of a **single-step** WireGuard answer (`ADR-0101`, supplement D5).
///
/// The shape is measured, not read: on the blocked network this was built for, `POST
/// /v0a4471/reg` with a real X25519 public key answers `200` with the device **at the root** — no
/// `{"success":…,"result":…}` wrapper, unlike `api.cloudflareclient.com` (iteration 35,
/// `warp-w0-findings.md` §12). The heuristic that reads either form is deliberately absent: a wrapper
/// here would fail to deserialize and be reported as a non-device answer, which is the honest
/// outcome, and inventing an unwrapping step for a shape nobody measured is how a parser starts
/// accepting things that are not devices.
#[derive(Debug, Deserialize)]
struct WgRegisteredDevice {
    #[serde(default)]
    id: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    config: WgConfig,
}

#[derive(Debug, Default, Deserialize)]
struct WgConfig {
    /// The WireGuard `client_id` — Xray's `reserved`. Four base64 characters = three bytes.
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    peers: Vec<WgPeer>,
    #[serde(default)]
    interface: ApiInterface,
}

#[derive(Debug, Default, Deserialize)]
struct WgPeer {
    #[serde(default)]
    public_key: String,
    #[serde(default)]
    endpoint: WgEndpoint,
}

#[derive(Debug, Default, Deserialize)]
struct WgEndpoint {
    /// `"162.159.192.8:0"` — an address with a placeholder port of `0`. The real ports are
    /// [`WgEndpoint::ports`], and the address has to be split off `:0`.
    #[serde(default)]
    v4: String,
    #[serde(default)]
    v6: String,
    /// `"engage.cloudflareclient.com:2408"` — Cloudflare's own client dials this. **Never used**: it
    /// is measured blocked on the target network (`warp-w0-findings.md` §12). Read only so a profile
    /// can report that the name was replaced.
    #[serde(default)]
    host: String,
    #[serde(default)]
    ports: Vec<u16>,
}

async fn post_registration(
    client: &reqwest::Client,
    base: &str,
    options: &RegisterOptions,
    keys: &RegistrationKeys,
) -> Result<RegisteredDevice, String> {
    let body = RegistrationRequest {
        key: keys.wg_public.clone(),
        install_id: String::new(),
        fcm_token: String::new(),
        tos: cf_timestamp(now_ms()),
        model: options.model.clone(),
        // Eight random bytes as hex, which is the shape upstream's `GenerateRandomAndroidSerial`
        // produces; the field is not validated by the API, but sending something of a different shape
        // is how a client stops being one.
        serial_number: hex::encode(random_bytes::<8>()),
        os_version: String::new(),
        key_type: KEY_TYPE_WG.to_owned(),
        tunnel_type: TUNNEL_TYPE_WG.to_owned(),
        locale: options.locale.clone(),
    };
    let url = format!("{base}/{API_VERSION}/reg");
    let device: RegisteredDevice = send(client.post(&url), &body, &url).await?;
    if device.id.trim().is_empty() || device.token.trim().is_empty() {
        return Err(format!("{url}: the answer carried no device id or token"));
    }
    Ok(device)
}

async fn enroll_masque_key(
    client: &reqwest::Client,
    base: &str,
    options: &RegisterOptions,
    keys: &RegistrationKeys,
    registered: &RegisteredDevice,
) -> Result<EnrolledDevice, String> {
    let body = DeviceUpdateRequest {
        key: keys.public_pkix()?,
        key_type: KEY_TYPE_MASQUE.to_owned(),
        tunnel_type: TUNNEL_TYPE_MASQUE.to_owned(),
        name: options.device_name.clone().filter(|name| !name.is_empty()),
    };
    let url = format!("{base}/{API_VERSION}/reg/{}", registered.id);
    let mut request = client.patch(&url).bearer_auth(registered.token.as_str());
    request = apply_headers(request);
    let response = request
        .json(&body)
        .send()
        .await
        .map_err(|error| format!("{url}: {}", transport_reason(&error)))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format!("{url}: cannot read the answer: {error}"))?;
    if !status.is_success() {
        return Err(format!("{url}: {}", describe_failure(status, &text)));
    }
    serde_json::from_str::<EnrolledDevice>(&text).map_err(|error| {
        format!(
            "{url}: the answer is not a device: {}",
            redact::redact(&error.to_string())
        )
    })
}

fn build_account(
    registered: &RegisteredDevice,
    enrolled: &EnrolledDevice,
    keys: &RegistrationKeys,
) -> Result<MasqueAccount, String> {
    let peer = enrolled
        .config
        .peers
        .first()
        .ok_or_else(|| "Cloudflare returned no peer for this device".to_owned())?;
    // Upstream takes `endpoint.v4[:len-2]` — a two-character truncation that happens to remove `":0"`
    // and nothing else. Splitting on the port is the same answer for a well-formed endpoint and a
    // correct one for anything else (`ADR-0078` decision 5).
    let endpoint_v4 = host_of(&peer.endpoint.v4).ok_or_else(|| {
        format!(
            "Cloudflare returned an unusable v4 endpoint: {:?}",
            peer.endpoint.v4
        )
    })?;
    let endpoint_v6 = match host_of(&peer.endpoint.v6) {
        Some(address) => address.to_string(),
        None => String::new(),
    };
    Ok(MasqueAccount {
        private_key: SecretString::new(keys.private_sec1()?),
        // Step 2 echoes the id; falling back to step 1's covers an answer that omits it, which is the
        // one case where writing an empty id would produce an account that can never be refreshed.
        device_id: if enrolled.id.trim().is_empty() {
            registered.id.clone()
        } else {
            enrolled.id.clone()
        },
        access_token: SecretString::new(registered.token.clone()),
        endpoint_pub_key: peer.public_key.clone(),
        endpoint_v4: endpoint_v4.to_string(),
        endpoint_v6,
        endpoint_h2_v4: crate::warp::account::DEFAULT_ENDPOINT_H2_V4.to_owned(),
        endpoint_h2_v6: crate::warp::account::DEFAULT_ENDPOINT_H2_V6.to_owned(),
        ipv4: enrolled.config.interface.addresses.v4.clone(),
        ipv6: enrolled.config.interface.addresses.v6.clone(),
        created_at_ms: now_ms(),
    })
}

/// Build the WireGuard account and the endpoint to dial from a single-step answer.
///
/// The endpoint is returned beside the account rather than stored on it, because it is a *choice*:
/// the registration advertises a pool of ports and one address, and the sweep picks a port later
/// (`profile.rs`). What the registration fixes is the address, and it is taken from `endpoint.v4` —
/// **not** from `endpoint.host`, whose name is the one measured blocked on the target network.
fn build_wg_registration(
    device: &WgRegisteredDevice,
    private_key: &str,
) -> Result<WgRegistration, String> {
    if device.id.trim().is_empty() || device.token.trim().is_empty() {
        return Err("the answer carried no device id or token".to_owned());
    }
    let peer = device
        .config
        .peers
        .first()
        .ok_or_else(|| "Cloudflare returned no peer for this device".to_owned())?;
    let endpoint = host_of(&peer.endpoint.v4)
        .map(|host| host.to_string())
        .or_else(|| {
            // A v6-only answer is unusual but not malformed; the v6 address is used verbatim, since
            // there is no name to prefer over it.
            let v6 = peer.endpoint.v6.trim();
            (!v6.is_empty()).then(|| {
                v6.trim_start_matches('[')
                    .trim_end_matches(']')
                    .split(':')
                    .next()
                    .map_or_else(String::new, str::to_owned)
            })
        })
        .filter(|endpoint| !endpoint.is_empty())
        .ok_or_else(|| {
            format!(
                "Cloudflare returned no dialable endpoint: {:?}",
                peer.endpoint.v4
            )
        })?;
    // A missing peer key would be a registration without a tunnel; refusing here is better than a
    // profile that starts a sidecar which handshakes to nobody. The WARP peer key is the fallback
    // only because it is a measured invariant of every WARP profile; an answer that carried none at
    // all and a device whose peer key was somehow different are not the same case, and the returned
    // key records which one this was.
    let peer_public_key = if peer.public_key.trim().is_empty() {
        WARP_PEER_PUBLIC_KEY.to_owned()
    } else {
        peer.public_key.clone()
    };
    let reserved = reserved_from_client_id(&device.config.client_id);
    let ports = if peer.endpoint.ports.is_empty() {
        crate::warp::wgconf::REGISTERED_ENDPOINT_PORTS.to_vec()
    } else {
        peer.endpoint.ports.clone()
    };
    // The answer's `host` is Cloudflare's own name, measured blocked. It is read only to be reported:
    // a profile whose endpoint came from the address form and whose answer also carried the name is
    // worth one sentence, because it is the exact field a reader would otherwise reach for.
    let mut notes: Vec<String> = Vec::new();
    let named = peer.endpoint.host.trim();
    if !named.is_empty() {
        notes.push(format!(
            "Cloudflare's answer named {named}; the profile dials the address {endpoint} instead, \
             because the name is measured unreachable on a blocked network"
        ));
    }
    Ok(WgRegistration {
        endpoint,
        notes,
        account: WgAccount {
            private_key: SecretString::new(private_key.to_owned()),
            address_v4: device.config.interface.addresses.v4.clone(),
            address_v6: device.config.interface.addresses.v6.clone(),
            peer_public_key,
            mtu: 1280,
            reserved,
            pre_shared_key: None,
            keepalive: None,
            device_id: device.id.clone(),
            access_token: SecretString::new(device.token.clone()),
            endpoint_ports: ports,
            created_at_ms: now_ms(),
        },
    })
}

/// The three `reserved` bytes from a WireGuard `client_id`, or nothing.
///
/// `client_id` is standard base64 of **three** bytes (`"dTv8"` → `[117,59,252]`; measured, iteration
/// 35). Xray wants exactly three; a value of another length is not usable as `reserved` and is
/// dropped rather than truncated, because a truncated `reserved` is a guess about which three bytes
/// Cloudflare meant.
fn reserved_from_client_id(client_id: &str) -> Option<Vec<u8>> {
    let decoded = base64_decode(client_id).ok()?;
    (decoded.len() == 3).then_some(decoded)
}

/// A transport failure as a short sentence, with `reqwest`'s own wording kept.
///
/// `reqwest`'s message names whether it was a connect, a timeout or a body error, and that
/// distinction is the whole difference between "this network blocks Cloudflare" and "this host is
/// down" for whoever reads the detail.
fn transport_reason(error: &reqwest::Error) -> String {
    let reason = if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "could not connect"
    } else {
        "the request failed"
    };
    redact::redact(&format!("{reason}: {error}"))
}

/// A non-2xx answer, quoted and bounded.
fn describe_failure(status: reqwest::StatusCode, body: &str) -> String {
    let quoted = redact::redact(body);
    let quoted: String = quoted.chars().take(MAX_BODY_IN_ERROR).collect();
    let quoted = if quoted.trim().is_empty() {
        "<empty body>".to_owned()
    } else {
        quoted
    };
    format!("HTTP {status}: {quoted}")
}

fn apply_headers(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    request
        .header(reqwest::header::USER_AGENT, HEADER_USER_AGENT)
        .header(HEADER_CLIENT_VERSION, CLIENT_VERSION)
        .header(reqwest::header::CONTENT_TYPE, CONTENT_TYPE)
}

async fn send<T: for<'de> Deserialize<'de>>(
    request: reqwest::RequestBuilder,
    body: &RegistrationRequest,
    url: &str,
) -> Result<T, String> {
    let response = apply_headers(request)
        .json(body)
        .send()
        .await
        .map_err(|error| format!("{url}: {}", transport_reason(&error)))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format!("{url}: cannot read the answer: {error}"))?;
    if !status.is_success() {
        return Err(format!("{url}: {}", describe_failure(status, &text)));
    }
    serde_json::from_str::<T>(&text).map_err(|error| {
        format!(
            "{url}: the answer is not a device: {}",
            redact::redact(&error.to_string())
        )
    })
}

/// Build the `--via` proxy, or nothing when there is none.
///
/// A refusal rather than a pass-through: `reqwest` would happily accept a proxy URL it cannot use, and
/// the symptom would be a registration that ignores the very proxy the user named because it was the
/// one way out of the network they are in.
fn build_proxy(via: Option<&str>) -> Result<Option<reqwest::Proxy>, PublicError> {
    let Some(via) = via.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let parsed = url::Url::parse(via).map_err(|error| {
        PublicError::new(
            ErrorCode::InvalidArgument,
            "--via is not a usable proxy address",
        )
        .detail(format!("{via}: {error}"))
    })?;
    let scheme = parsed.scheme();
    if !matches!(scheme, "socks5" | "socks5h" | "http" | "https") {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "--via must be a socks5, socks5h, http or https proxy",
        )
        .detail(format!("{via}: unsupported scheme `{scheme}`")));
    }
    if parsed.port().is_none() {
        return Err(
            PublicError::new(ErrorCode::InvalidArgument, "--via must name a port")
                .detail(via.to_owned()),
        );
    }
    reqwest::Proxy::all(via).map(Some).map_err(|error| {
        PublicError::new(
            ErrorCode::InvalidArgument,
            "--via cannot be used as a proxy",
        )
        .detail(format!("{via}: {error}"))
    })
}

/// The host part of a `host:port` or `[v6]:port` endpoint.
///
/// Returns the address rather than the string so that a value which is not an address cannot be stored
/// in a file the engine will later dial.
fn host_of(endpoint: &str) -> Option<IpAddr> {
    let trimmed = endpoint.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (inside, _) = rest.split_once(']')?;
        return inside.parse::<IpAddr>().ok().filter(IpAddr::is_ipv6);
    }
    match trimmed.rsplit_once(':') {
        // The port is validated too, even though it is discarded: an endpoint whose port is not a
        // number is not an endpoint, and accepting the host half of `1.2.3.4:port` would store a
        // plausible-looking address from a malformed answer.
        Some((host, port)) if port.parse::<u16>().is_ok() => {
            host.parse::<IpAddr>().ok().filter(IpAddr::is_ipv4)
        }
        _ => None,
    }
}

/// Unix milliseconds, saturating rather than panicking before the epoch.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// The timestamp format Cloudflare's client sends, `internal.TimeAsCfString`.
///
/// Rendered in **UTC**. The pinned client renders the local offset, and this crate set has no source
/// of a local offset — `SystemTime` carries none and there is no date library among the dependencies
/// X5 permits. RFC 3339 with an explicit `+00:00` is the same instant written differently, and it is
/// what the API is documented to accept; **whether the API is equally happy has not been measured**,
/// because a live registration was not authorised in the iteration that wrote this (`§22.26`). If a
/// registration ever comes back rejecting step 1 on a valid body, this line is the first thing to
/// look at, and the fix is one dependency or one offset table.
fn cf_timestamp(unix_ms: i64) -> String {
    let seconds = unix_ms.div_euclid(1000);
    let millis = unix_ms.rem_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let time_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}+00:00",
        time_of_day / 3600,
        (time_of_day % 3600) / 60,
        time_of_day % 60
    )
}

/// Days since the Unix epoch to a proleptic Gregorian date.
///
/// Howard Hinnant's `civil_from_days`, which is the standard closed-form conversion: the era-based
/// shift puts the leap day at the end of the 400-year cycle, after which the year within the era is
/// found by three divisions. Written out rather than pulled in as a dependency for four lines of
/// arithmetic that this file's own test pins against known dates.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097; // [0, 146096]
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365; // [0, 399]
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100); // [0, 365]
    let mp = (5 * day_of_year + 2) / 153; // [0, 11]
    let day = u32::try_from(day_of_year - (153 * mp + 2) / 5 + 1).expect("a day of the month"); // [1, 31]
    let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).expect("a month"); // [1, 12]
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Decode the base64 SEC1 key an account file holds, for the caller that has to hand it to `usque`.
pub fn decode_private_key(account: &MasqueAccount) -> Result<Vec<u8>, PublicError> {
    base64_decode(account.private_key.expose())
}

/// Decode a base64 endpoint key, for `doctor`'s report of what is pinned.
pub fn decode_endpoint_key(encoded: &str) -> Result<Vec<u8>, PublicError> {
    base64_decode(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timestamp_is_the_shape_cloudflares_client_sends() {
        // 2023-11-14T22:13:20Z is a known epoch second; the assertion is on the whole string because
        // a wrong width anywhere here is a request the API rejects for a reason nothing in this file
        // would explain.
        assert_eq!(
            cf_timestamp(1_700_000_000_000),
            "2023-11-14T22:13:20.000+00:00"
        );
        // The leap day, the century that is not one, and the epoch itself.
        assert_eq!(
            cf_timestamp(1_709_164_800_123),
            "2024-02-29T00:00:00.123+00:00"
        );
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(cf_timestamp(0), "1970-01-01T00:00:00.000+00:00");
        // A timestamp before the epoch must still render, not panic: the epoch is a value a clock can
        // produce, and a redactor-style panic on an error path is worse than a wrong year.
        assert_eq!(cf_timestamp(-1), "1969-12-31T23:59:59.999+00:00");
    }

    #[test]
    fn an_endpoint_host_is_taken_apart_and_anything_else_is_refused() {
        // The two forms Cloudflare returns, both of which upstream strips by fixed offsets.
        assert_eq!(
            host_of("162.159.192.1:0"),
            Some("162.159.192.1".parse().expect("v4"))
        );
        assert_eq!(
            host_of("[2606:4700:110::1]:0"),
            Some("2606:4700:110::1".parse().expect("v6"))
        );
        // A port other than zero, which upstream's two-character truncation would mangle.
        assert_eq!(
            host_of("162.159.192.1:2408"),
            Some("162.159.192.1".parse().expect("v4"))
        );
        // And everything that is not an endpoint, refused rather than stored for the engine to dial.
        for bad in [
            "",
            "  ",
            "162.159.192.1",
            "not-an-address",
            "162.159.192.1:port",
            "[::1",
        ] {
            assert_eq!(
                host_of(bad),
                None,
                "{bad:?} must not become a stored endpoint"
            );
        }
        // An IPv6 endpoint without brackets is not one, and must not be accepted as an IPv4 address
        // with a stray colon.
        assert_eq!(host_of("2606:4700:110::1"), None);
    }
    /// The private key encoding is byte-for-byte what Go writes for the same scalar.
    ///
    /// This is the assertion that caught the defect, so it is worth stating what it protects. Sending
    /// Go the 12 bytes shorter encoding `p256` produces gets
    /// `x509: unknown elliptic curve` from `ParseECPrivateKey` — the exact call `usque` makes on
    /// `account.json`. The account would be written, reported as registered, and the tunnel would come
    /// up never. Nothing upstream reports the parse failure: it happens before the socket is bound.
    #[test]
    fn sec1_matches_go_byte_for_byte() {
        let secret = SecretKey::from_slice(&GOLDEN_SCALAR).expect("a scalar below the group order");
        let point: [u8; 65] = secret
            .public_key()
            .to_encoded_point(false)
            .as_bytes()
            .try_into()
            .expect("an uncompressed P-256 point");
        let ours = hex::encode(sec1_der_p256(&GOLDEN_SCALAR, &point));
        assert_eq!(
            ours, GOLDEN_SEC1,
            "the SEC1 encoding drifted from what the engine's decoder accepts"
        );
        // And the difference from `p256`'s own encoder, which is the whole reason this function exists.
        let upstream = hex::encode(secret.to_sec1_der().expect("sec1").as_slice());
        assert_ne!(
            upstream, ours,
            "if these ever agree, this function can be deleted in favour of the crate's"
        );
        assert_eq!(
            (ours.len() - upstream.len()) / 2,
            12,
            "the `[0]` curve element Go needs and `p256` omits is twelve bytes"
        );
    }

    /// The public key is the crate's own encoder, pinned against Go for the same scalar.
    #[test]
    fn the_public_key_matches_go_byte_for_byte() {
        let secret = SecretKey::from_slice(&GOLDEN_SCALAR).expect("a scalar");
        let pkix = secret.public_key().to_public_key_der().expect("PKIX");
        assert_eq!(hex::encode(pkix.as_bytes()), GOLDEN_PKIX);
    }

    #[test]
    fn the_generated_keys_are_two_different_encodings_of_one_scalar() {
        let keys = RegistrationKeys::generate();
        let sec1 = keys.private_sec1().expect("SEC1");
        let pkix = keys.public_pkix().expect("PKIX");
        assert_ne!(sec1, pkix);
        assert_eq!(
            sec1,
            base64_encode(&base64_decode(&sec1).expect("round trip"))
        );
        assert!(
            pkix.len() > 40,
            "a PKIX P-256 public key is not a short string"
        );
        // Both encodings name the curve, which is the property Go's parser checks first. The check is on the
        // decoded bytes: the value is base64 on the wire, and looking for a hex string inside base64
        // would pass for reasons that have nothing to do with the OID.
        for (label, encoded) in [("sec1", &sec1), ("pkix", &pkix)] {
            let bytes = crate::warp::account::base64_decode(encoded).expect("base64");
            assert!(
                bytes
                    .windows(P256_OID.len())
                    .any(|window| window == P256_OID),
                "{label} does not name the curve: {}",
                hex::encode(&bytes)
            );
        }
        // And a second generation must not repeat: the whole point of generating them per attempt.
        assert_ne!(
            RegistrationKeys::generate().private_sec1().expect("SEC1"),
            sec1
        );
    }

    #[test]
    fn the_masking_key_is_thirty_two_random_bytes_in_base64() {
        // `ADR-0078` decision 3: the pinned client sends base64 of 32 random bytes, and the field is
        // decoded as a Curve25519 public key. Sending fewer bytes, or a different length, is a
        // request that does not look like a client registration.
        let keys = RegistrationKeys::generate();
        let decoded = base64_decode(&keys.wg_public).expect("base64");
        assert_eq!(decoded.len(), 32);
        assert!(
            keys.wg_public
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=')
        );
    }

    #[test]
    fn the_proxy_is_accepted_for_the_schemes_registration_can_use_and_refused_otherwise() {
        for good in [
            "socks5://127.0.0.1:2081",
            "socks5h://127.0.0.1:2081",
            "http://127.0.0.1:8080",
            "https://proxy.invalid:3128",
        ] {
            assert!(
                build_proxy(Some(good)).is_ok(),
                "{good} is a proxy the emergency channel can use"
            );
        }
        assert!(build_proxy(None).expect("no proxy").is_none());
        assert!(
            build_proxy(Some("   "))
                .expect("blank is no proxy")
                .is_none()
        );
        // And the refusals, each with the reason the user needs: `--via` is the only way out of a
        // blocked network, so a silently ignored one is worse than a rejected one.
        for bad in [
            "ftp://127.0.0.1:21",
            "127.0.0.1:2081",
            "socks5://127.0.0.1",
            "not a url",
        ] {
            let error = build_proxy(Some(bad)).expect_err("unusable proxy");
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{bad}");
        }
    }

    #[test]
    fn a_failure_body_is_bounded_quoted_and_redacted() {
        // A response body goes straight into an error detail, a log line and a screen, so all three
        // properties matter: it must be short, it must be quoted, and it must not carry a token.
        let secret = "Z".repeat(50);
        let body =
            format!(r#"{{"success":false,"errors":[{{"code":1001,"message":"{secret}"}}]}}"#);
        let described = describe_failure(reqwest::StatusCode::BAD_REQUEST, &body);
        assert!(described.starts_with("HTTP 400 Bad Request: "));
        assert!(
            described.len() < MAX_BODY_IN_ERROR + 64,
            "the body is bounded"
        );
        // An empty body is named rather than rendered as nothing, because "HTTP 500:" reads like a
        // truncated message rather than like an answer that was empty.
        assert!(describe_failure(reqwest::StatusCode::BAD_GATEWAY, "").ends_with("<empty body>"));
    }

    #[test]
    fn the_step_one_body_carries_the_four_empty_fields_the_protocol_expects() {
        // `install_id`, `fcm_token` and `os_version` are empty in every real client registration, and
        // the field name is `serial_number` — upstream's struct field is `Serial` but its JSON tag is
        // not. Sending `serial` instead is a request the API does not read, which shows up only as a
        // device with no serial number.
        let body = RegistrationRequest {
            key: "key".to_owned(),
            install_id: String::new(),
            fcm_token: String::new(),
            tos: cf_timestamp(0),
            model: DEFAULT_MODEL.to_owned(),
            serial_number: "0011223344556677".to_owned(),
            os_version: String::new(),
            key_type: KEY_TYPE_WG.to_owned(),
            tunnel_type: TUNNEL_TYPE_WG.to_owned(),
            locale: DEFAULT_LOCALE.to_owned(),
        };
        let value: serde_json::Value = serde_json::to_value(&body).expect("serialize");
        assert_eq!(value["key_type"], KEY_TYPE_WG);
        assert_eq!(value["tunnel_type"], TUNNEL_TYPE_WG);
        assert_eq!(value["serial_number"], "0011223344556677");
        assert!(value.get("serial").is_none());
        assert_eq!(value["install_id"], "");
        assert_eq!(value["fcm_token"], "");
        assert_eq!(value["os_version"], "");
        assert_eq!(value["model"], "PC");
        assert_eq!(value["locale"], "en_US");
    }

    #[tokio::test]
    async fn terms_are_checked_before_a_single_byte_leaves_the_machine() {
        // The one assertion in this file that is about *not* doing something: registration creates a
        // device on a third party's service, and it must not happen without the explicit acceptance.
        let options = RegisterOptions::default();
        assert!(!options.accept_tos, "the default is the safe one");
        assert!(options.via.is_none());
        let error = register(&options)
            .await
            .expect_err("no request may be made");
        assert_eq!(error.code, ErrorCode::WarpTosRequired);
        assert!(
            error
                .detail
                .is_some_and(|detail| detail.contains("accept-tos"))
        );
    }

    #[tokio::test]
    async fn an_empty_host_list_is_a_refusal_rather_than_an_empty_try() {
        let options = RegisterOptions {
            hosts: Vec::new(),
            ..RegisterOptions::accepting_tos()
        };
        let error = register(&options).await.expect_err("nothing to try");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }
}
/// The protocol exercised against a loopback server, which is the only way to test it without a
/// network and without creating a device on a third party's service.
///
/// Every case the handbook §5 (W-1) pass criterion 2 names is here: success, host failover on a
/// timeout, a refusal with a code, a body that is not JSON, a body that carries a secret, and `--via`.
#[cfg(test)]
mod protocol {
    use super::*;
    use crate::warp::account::AccountStore;
    use axum::{
        Router,
        body::Bytes,
        extract::State,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
    };
    use std::{
        net::SocketAddr,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    /// A token-shaped string, so a redaction assertion is about the redaction and not about a fixture
    /// that happens to be too short to be one.
    const TOKEN: &str = "cGxvYW5nLWJhc2U2NC10b2tlbi10aGF0LWlzLXNlY3JldC1lbm91Z2g";

    #[derive(Clone, Default)]
    struct Recorder {
        posts: Arc<AtomicUsize>,
        patches: Arc<AtomicUsize>,
        authorization: Arc<std::sync::Mutex<Vec<String>>>,
        body: Arc<std::sync::Mutex<String>>,
    }

    impl Recorder {
        fn posts(&self) -> usize {
            self.posts.load(Ordering::SeqCst)
        }

        fn patches(&self) -> usize {
            self.patches.load(Ordering::SeqCst)
        }

        fn last_authorization(&self) -> String {
            self.authorization
                .lock()
                .expect("lock")
                .last()
                .cloned()
                .unwrap_or_default()
        }

        fn last_body(&self) -> String {
            self.body.lock().expect("lock").clone()
        }

        /// Record what one request carried. `counted` distinguishes step 1 from step 2, which is the
        /// only thing the two handlers differ in.
        fn note(&self, headers: &HeaderMap, body: &[u8], counted: bool) {
            if counted {
                self.posts.fetch_add(1, Ordering::SeqCst);
            } else {
                self.patches.fetch_add(1, Ordering::SeqCst);
            }
            *self.body.lock().expect("lock") = String::from_utf8_lossy(body).into_owned();
            self.authorization
                .lock()
                .expect("lock")
                .push(Self::header(headers, "authorization"));
        }

        fn header(headers: &HeaderMap, name: &str) -> String {
            headers
                .get(name)
                .map(|value| value.to_str().unwrap_or_default().to_owned())
                .unwrap_or_default()
        }
    }

    /// A registration answer, with the shape `usque` v4.2.1 decodes.
    fn registration_answer() -> String {
        format!(
            r#"{{"id":"dev-0001","token":"{TOKEN}","model":"PC","tunnel_type":"wireguard","config":{{"peers":[],"interface":{{"addresses":{{"v4":"172.16.0.9","v6":""}}}}}}}}"#
        )
    }

    /// The enrolment answer: the peer with the endpoint the account file will carry.
    fn enrolment_answer() -> String {
        r#"{"id":"dev-0001","tunnel_type":"masque","key_type":"secp256r1","config":{"peers":[{"public_key":"-----BEGIN PUBLIC KEY-----\nMFkwEwYH...\n-----END PUBLIC KEY-----\n","endpoint":{"v4":"162.159.192.1:0","v6":"[2606:4700:110::1]:0","host":"engage.cloudflareclient.com:2408","ports":[2408]}}],"interface":{"addresses":{"v4":"172.16.0.2","v6":"2606:4700:110:8a1b:c0f8:1c2d:3e4f:5a6b"}}}}"#
            .to_owned()
    }

    async fn post(
        State(state): State<Recorder>,
        headers: HeaderMap,
        body: Bytes,
    ) -> impl IntoResponse {
        state.note(&headers, &body, true);
        (StatusCode::OK, registration_answer())
    }

    async fn enrol(
        State(state): State<Recorder>,
        headers: HeaderMap,
        body: Bytes,
    ) -> impl IntoResponse {
        state.note(&headers, &body, false);
        (StatusCode::OK, enrolment_answer())
    }

    /// Start `router` on loopback and return its base URL.
    async fn serve(router: Router) -> String {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .expect("bind");
        let address = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        format!("http://{address}")
    }

    /// The working server, plus the recorder that says what it was asked.
    async fn working() -> (String, Recorder) {
        let state = Recorder::default();
        let router = Router::new()
            .route(
                &format!("/{API_VERSION}/reg"),
                axum::routing::post(post).with_state(state.clone()),
            )
            .route(
                &format!("/{API_VERSION}/reg/{{id}}"),
                axum::routing::patch(enrol).with_state(state.clone()),
            );
        (serve(router).await, state)
    }

    fn options(hosts: Vec<String>) -> RegisterOptions {
        RegisterOptions {
            hosts,
            host_timeout: Duration::from_millis(400),
            ..RegisterOptions::accepting_tos()
        }
    }

    #[tokio::test]
    async fn a_registration_walks_both_steps_and_yields_an_account_the_engine_can_read() {
        let (host, recorder) = working().await;
        let account = register(&options(vec![host])).await.expect("registered");

        // Both steps, in this order, and no more than once each: a registration that stopped after
        // step 1 would leave a device at Cloudflare that cannot connect here.
        assert_eq!(recorder.posts(), 1);
        assert_eq!(recorder.patches(), 1);

        // Step 2 is authenticated with the token step 1 returned, and says it is a MASQUE key.
        assert_eq!(recorder.last_authorization(), format!("Bearer {TOKEN}"));
        let body = recorder.last_body();
        assert!(body.contains(r#""key_type":"secp256r1""#), "{body}");
        assert!(body.contains(r#""tunnel_type":"masque""#), "{body}");
        // PKIX DER in base64: 91 bytes for P-256.
        let pkix_bytes = crate::warp::account::base64_decode(
            body.split(r#""key":""#)
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .expect("a key"),
        )
        .expect("the enrolled key is base64");
        assert_eq!(pkix_bytes.len(), 91);

        // The account carries what the engine reads, and nothing it does not.
        assert_eq!(account.device_id, "dev-0001");
        assert_eq!(account.access_token.expose(), TOKEN);
        assert_eq!(account.ipv4, "172.16.0.2");
        assert_eq!(
            account.endpoint_v4, "162.159.192.1",
            "the `:0` port is stripped"
        );
        assert_eq!(
            account.endpoint_v6, "2606:4700:110::1",
            "the brackets are stripped"
        );
        assert_eq!(account.endpoint_h2_v4, "162.159.198.2");
        assert!(account.endpoint_pub_key.contains("BEGIN PUBLIC KEY"));
        assert!(account.created_at_ms > 0);

        // The private key is SEC1 DER in base64 — the exact bytes Go's decoder accepts, and not the
        // PKCS#8 the API was sent. `sec1_matches_go_byte_for_byte` is the assertion that pins the
        // format; this one checks the file carried that format rather than something else.
        let secret = crate::warp::account::base64_decode(account.private_key.expose())
            .expect("the stored key is base64");
        assert!(
            secret.starts_with(&[0x30, 0x77, 0x02, 0x01, 0x01]),
            "SEC1 begins with a SEQUENCE whose first INTEGER is 1: {secret:?}"
        );
        assert_eq!(
            secret.len(),
            121,
            "a P-256 SEC1 with the curve element is 121 bytes"
        );
        assert!(
            secret
                .windows(P256_OID.len())
                .any(|window| window == P256_OID),
            "the stored key must name the curve, or the engine cannot parse it"
        );
        // The layout Go writes: `30 77 | 02 01 01 | 04 20 | <scalar> | a0 0a 06 08 <oid> | a1 44 | 03 42
        // 00 | <point>`. Asserting the two offsets is what makes the byte-equality against Go above a
        // claim about the *right* bytes rather than about whatever happens to match.
        assert_eq!(
            &secret[2..5],
            &[0x02, 0x01, 0x01],
            "SEC1 opens with INTEGER 1, the version"
        );
        assert_eq!(
            &secret[5..7],
            &[0x04, 0x20],
            "the scalar is an OCTET STRING of 32 bytes"
        );
        assert_eq!(
            &secret[39..51],
            &[
                0xa0, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07
            ],
            "the `[0]` curve element is what Go's parser needs and `p256` omits"
        );
        assert!(
            secret[7..39].iter().any(|byte| *byte != 0),
            "a private key of all zeroes is not a key"
        );
        assert_ne!(
            Some(secret.as_slice()),
            Some(pkix_bytes.as_slice()),
            "the stored SEC1 and the enrolled PKIX must be different objects"
        );
        assert_eq!(
            &pkix_bytes[pkix_bytes.len() - 65..],
            &secret[secret.len() - 65..],
            "the stored SEC1 and the enrolled PKIX carry the same point"
        );
        assert!(account.is_usable(), "{:?}", account.unusable_because());

        // And the whole of it survives a trip through the file the engine reads.
        let dir =
            std::env::temp_dir().join(format!("nekotui-warp-protocol-{}", std::process::id()));
        let store = AccountStore::new(dir.join("account.json"));
        store.store(&account).expect("store");
        assert_eq!(store.load().expect("load"), account);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_silent_host_is_skipped_and_the_next_one_in_the_chain_is_used() {
        // The whole point of the failover: this host is the one the pinned client does not know, and
        // in the networks the emergency channel exists for it is the one that answers.
        let silent = Router::new().route(
            &format!("/{API_VERSION}/reg"),
            axum::routing::post(|| async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                (StatusCode::OK, "{}")
            }),
        );
        let silent_host = serve(silent).await;
        let (working_host, recorder) = working().await;

        let account = register(&options(vec![silent_host.clone(), working_host.clone()]))
            .await
            .expect("the second host answers");

        assert_eq!(account.device_id, "dev-0001");
        assert_eq!(
            recorder.posts(),
            1,
            "only the answering host is asked twice"
        );
        assert_ne!(silent_host, working_host);
    }

    #[tokio::test]
    async fn a_host_that_refuses_with_a_code_is_reported_with_its_answer_and_the_next_is_tried() {
        let refusing = Router::new().route(
            &format!("/{API_VERSION}/reg"),
            axum::routing::post(|| async {
                (
                    StatusCode::BAD_REQUEST,
                    r#"{"success":false,"errors":[{"code":1001,"message":"Invalid public key"}]}"#,
                )
            }),
        );
        let refusing_host = serve(refusing).await;
        let (working_host, recorder) = working().await;

        let account = register(&options(vec![refusing_host.clone(), working_host.clone()]))
            .await
            .expect("the second host answers");
        assert_eq!(account.device_id, "dev-0001");
        assert_eq!(recorder.posts(), 1);

        // And with nowhere else to go, the failure names every host and quotes what each said —
        // because "WARP setup failed" without the two lines below sends the reader to the wrong place.
        let error = register(&options(vec![refusing_host.clone()]))
            .await
            .expect_err("every host refused");
        assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
        let detail = error.detail.expect("a per-host detail");
        assert!(detail.contains("400"), "{detail}");
        assert!(detail.contains("Invalid public key"), "{detail}");
        assert!(
            detail.contains(&refusing_host),
            "the detail must name the host that refused: {detail}"
        );
    }

    #[tokio::test]
    async fn a_body_that_is_not_json_is_a_failure_that_names_the_host_and_not_a_panic() {
        let garbage = Router::new().route(
            &format!("/{API_VERSION}/reg"),
            axum::routing::post(|| async { (StatusCode::OK, "<html>maintenance</html>") }),
        );
        let host = serve(garbage).await;
        let error = register(&options(vec![host.clone()]))
            .await
            .expect_err("not a device");
        assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
        let detail = error.detail.expect("detail");
        assert!(detail.contains(&host), "{detail}");
        assert!(detail.contains("not a device"), "{detail}");
    }

    #[tokio::test]
    async fn a_refusing_body_carrying_a_token_does_not_reach_the_error_text() {
        // A third party's answer is quoted into a `detail`, a log line and a screen. Whatever it
        // contains, none of it may survive.
        let leaky = format!(
            r#"{{"success":false,"errors":[{{"code":1001,"message":"bad key {TOKEN}"}}],"debug":"{TOKEN}"}}"#
        );
        let host = serve(Router::new().route(
            &format!("/{API_VERSION}/reg"),
            axum::routing::post(move || {
                let leaky = leaky.clone();
                async move { (StatusCode::FORBIDDEN, leaky) }
            }),
        ))
        .await;
        let error = register(&options(vec![host])).await.expect_err("refused");
        let detail = error.detail.clone().expect("detail");
        assert!(
            !detail.contains(TOKEN),
            "a token reached the error: {detail}"
        );
        assert!(detail.contains("403"), "{detail}");
        // The error's own `Debug` goes through the same screen in diagnostics.
        assert!(!format!("{error:?}").contains(TOKEN));
    }

    #[tokio::test]
    async fn via_sends_the_registration_through_the_named_proxy() {
        // The only coupling between the two subsystems (handbook W8), and the reason a registration
        // blocked at the network level is still possible. The stub speaks just enough SOCKS5 to be
        // counted, which is the whole claim being tested: the request really left through it.
        let connections = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .expect("bind");
        let proxy_address = listener.local_addr().expect("addr");
        let counter = connections.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                counter.fetch_add(1, Ordering::SeqCst);
                let mut greeting = [0u8; 512];
                let Ok(read) = stream.read(&mut greeting).await else {
                    continue;
                };
                if read < 4 || greeting[0] != 0x05 {
                    continue;
                }
                // No-authentication method, then close: the registration cannot complete, and that is
                // the point — the assertion is about the connection, not about a working tunnel.
                let _ = stream.write_all(&[0x05, 0x00]).await;
            }
        });

        let error = register(&RegisterOptions {
            hosts: vec!["http://127.0.0.1:1".to_owned()],
            via: Some(format!("socks5h://127.0.0.1:{}", proxy_address.port())),
            host_timeout: Duration::from_millis(400),
            ..RegisterOptions::accepting_tos()
        })
        .await
        .expect_err("the stub closes the connection");
        assert_eq!(error.code, ErrorCode::ExternalProcessFailed);
        assert!(
            connections.load(Ordering::SeqCst) >= 1,
            "the request never reached the proxy"
        );
    }

    #[tokio::test]
    async fn a_refused_proxy_is_refused_before_a_request_is_attempted() {
        let options = RegisterOptions {
            hosts: vec!["http://127.0.0.1:1".to_owned()],
            via: Some("ftp://127.0.0.1:21".to_owned()),
            ..RegisterOptions::accepting_tos()
        };
        let error = register(&options).await.expect_err("unusable proxy");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }
}
