#![allow(clippy::doc_markdown)]

//! ProtonVPN acquisition over the existing WireGuard sidecar.
//!
//! # What is Proton-specific, and what is not
//!
//! Only three things here are Proton's: the **API flow** ([`api`]), the **seed** both key halves
//! come from ([`keys`]) and the **account file** ([`account`]). Everything a node then needs — the
//! Xray `wireguard` renderer, `finalmask`, `noKernelTun`, the SOCKS bridge and the DoH resolution the
//! bridge already gets (`ADR-0164`) — is the existing WARP machinery, and is reused rather than
//! copied. A Proton node is an ordinary `Wg` row in the labelled group; that it came from Proton is
//! `SourceKind::Proton`, not a second runtime.
//!
//! # Direct or `via`
//!
//! [`ProtonApi`] is handed a prepared [`ApiTarget`] by the caller. With a `via` it is the user's
//! applied SOCKS node, exactly as iteration 104 shipped it. Without one the acquire layer prepares
//! the direct route: DoH/DoT resolution plus an ephemeral Xray that connects without SNI and verifies
//! the certificate by name (`api_transport`, `ADR-0261`). That is what makes `Via = —` usable on a
//! network that cuts the Proton SNI instead of requiring a node first.
//!
//! There is still no silent fallback. If the direct route cannot be prepared — no Xray, every DoH/DoT
//! provider failed — the error says which half is missing, and the remedy is the `Via` selector.

pub mod account;
pub mod api;
pub mod keys;

pub use account::{ProtonAccountFile, ProtonAccountStore};
pub use api::{ProtonApi, ProtonCertificate, ProtonPlan, ProtonSession};
pub use keys::ProtonKeys;

use crate::api_transport::ApiTarget;
use neko_domain::{ProtonCatalog, PublicError};

/// Now in Unix seconds, the unit every Proton API timestamp uses.
#[must_use]
pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

/// Now in Unix milliseconds, for the catalogue's `fetched_at_ms`.
#[must_use]
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// Create one guest account and its persistent certificate.
///
/// The account is returned **not yet written**: the caller owns the store so a failed node write
/// cannot leave a half-made installation behind without the control layer noticing.
///
/// # Errors
///
/// Whatever the API reports, plus [`ErrorCode::ProtonHumanVerification`] when Proton wants a CAPTCHA.
pub async fn create_account(
    via: Option<&str>,
    now: i64,
) -> Result<(ProtonAccountFile, ProtonPlan), PublicError> {
    let target = ApiTarget::passthrough("https", api::API_HOST, api::API_PORT, via);
    create_account_on(&target, now).await
}

/// Create one guest account through an already-prepared route.
///
/// The acquire layer prepares the route once (DoH/DoT + no-SNI, or a `via`) and reuses it for the
/// account, the certificate and the catalogue. This is that entry point; [`create_account`] is the
/// ordinary-path wrapper the live test and older callers use.
///
/// # Errors
///
/// The same as [`create_account`].
pub async fn create_account_on(
    target: &ApiTarget,
    now: i64,
) -> Result<(ProtonAccountFile, ProtonPlan), PublicError> {
    let api = ProtonApi::from_target(target)?;
    let anonymous = api.anonymous_session().await?;
    let guest = api.guest_session(&anonymous).await?;
    let keys = ProtonKeys::generate();
    let (summary, plan) = api.plan(guest.access_token.expose(), &guest.uid).await?;
    let device_name = device_name();
    let certificate = api
        .certificate(guest.access_token.expose(), &guest.uid, &keys, &device_name)
        .await?;
    let account = ProtonAccountFile {
        seed: keys.seed,
        access_token: guest.access_token,
        refresh_token: guest.refresh_token,
        uid: guest.uid,
        user_id: guest.user_id,
        certificate: certificate.certificate,
        serial: certificate.serial,
        mode: certificate.mode,
        expires_at: certificate.expires_at,
        refresh_at: certificate.refresh_at,
        device_name: certificate.device_name,
        plan: summary.plan,
        max_connect: summary.max_connect,
        data_limit: summary.data_limit,
        created_at_ms: now * 1_000,
    };
    Ok((account, plan))
}

/// Re-read the plan and, when the certificate is due, renew it.
///
/// A `401`/`403` is returned as [`ErrorCode::AuthRequired`] rather than swallowed: the caller decides
/// whether to replace the account, and a refresh that silently minted a second guest account on every
/// hiccup would be the rate-limit failure the research doc warns about.
///
/// # Errors
///
/// The API's refusal; [`ErrorCode::AuthRequired`] when the stored token is no longer accepted.
pub async fn refresh_account(
    account: &mut ProtonAccountFile,
    via: Option<&str>,
    now: i64,
) -> Result<ProtonPlan, PublicError> {
    let target = ApiTarget::passthrough("https", api::API_HOST, api::API_PORT, via);
    refresh_account_on(account, &target, now).await
}

/// Refresh through an already-prepared route.
///
/// # Errors
///
/// The same as [`refresh_account`].
pub async fn refresh_account_on(
    account: &mut ProtonAccountFile,
    target: &ApiTarget,
    now: i64,
) -> Result<ProtonPlan, PublicError> {
    let api = ProtonApi::from_target(target)?;
    let (summary, plan) = api
        .plan(account.access_token.expose(), &account.uid)
        .await?;
    account.plan = summary.plan;
    account.max_connect = summary.max_connect;
    account.data_limit = summary.data_limit;
    if account.needs_certificate(now) {
        let keys = account.keys()?;
        let device_name = if account.device_name.trim().is_empty() {
            device_name()
        } else {
            account.device_name.clone()
        };
        let certificate = api
            .certificate(
                account.access_token.expose(),
                &account.uid,
                &keys,
                &device_name,
            )
            .await?;
        account.certificate = certificate.certificate;
        account.serial = certificate.serial;
        account.mode = certificate.mode;
        account.expires_at = certificate.expires_at;
        account.refresh_at = certificate.refresh_at;
        account.device_name = certificate.device_name;
    }
    Ok(plan)
}

/// Fetch the free catalogue through the same transport.
///
/// # Errors
///
/// The API's refusal.
pub async fn fetch_catalog(
    account: &ProtonAccountFile,
    via: Option<&str>,
    now: i64,
) -> Result<ProtonCatalog, PublicError> {
    let target = ApiTarget::passthrough("https", api::API_HOST, api::API_PORT, via);
    fetch_catalog_on(account, &target, now).await
}

/// Fetch the catalogue through an already-prepared route.
///
/// # Errors
///
/// The same as [`fetch_catalog`].
pub async fn fetch_catalog_on(
    account: &ProtonAccountFile,
    target: &ApiTarget,
    now: i64,
) -> Result<ProtonCatalog, PublicError> {
    let api = ProtonApi::from_target(target)?;
    api.catalog(account.access_token.expose(), &account.uid, now)
        .await
}

/// A device name Proton will show in its own dashboard, if the guest account ever has one.
fn device_name() -> String {
    use rand::RngCore as _;
    let mut bytes = [0u8; 4];
    rand::rng().fill_bytes(&mut bytes);
    format!("nekotui-{}", hex::encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::SecretString;

    #[test]
    fn a_stored_account_is_reissued_only_when_its_certificate_is_due() {
        let mut account = ProtonAccountFile {
            seed: ProtonKeys::generate().seed,
            access_token: SecretString::new("token"),
            refresh_token: SecretString::new("refresh"),
            uid: "uid".into(),
            user_id: "user".into(),
            certificate: "PEM".into(),
            serial: "serial".into(),
            mode: "persistent".into(),
            expires_at: Some(2_000_000_000),
            refresh_at: Some(1_900_000_000),
            device_name: "nekotui-test".into(),
            plan: "free".into(),
            max_connect: 2,
            data_limit: None,
            created_at_ms: 0,
        };
        assert!(!account.needs_certificate(1_800_000_000));
        assert!(account.needs_certificate(1_950_000_000));
        // The derived keys are the ones the certificate was issued for.
        let keys = account.keys().expect("keys");
        assert_eq!(
            ProtonKeys::seed_bytes(account.seed_base64())
                .expect("seed")
                .len(),
            32
        );
        assert!(keys.wg_private.len() > 30);
        account.certificate.clear();
        assert!(account.needs_certificate(0));
    }

    #[test]
    fn the_device_name_is_a_stable_nekotui_tag() {
        let name = device_name();
        assert!(name.starts_with("nekotui-"), "{name}");
        assert_eq!(name.len(), "nekotui-".len() + 8);
    }
}
