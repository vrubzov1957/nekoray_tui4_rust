//! A live Proton guest API check, behind `#[ignore]` and an explicit environment flag.
//!
//! The unit suite has no network: this file is the only place a real guest account is made, and it
//! only runs when `NEKOTUI_PROTON_LIVE=1`. It goes through the user's applied SOCKS port
//! (`NEKOTUI_PROTON_VIA`, default `2081`) because Proton's API is blocked directly on the reference
//! network. No token or key is printed — the assertions are about counts and plan facts.
//!
//! Run it with:
//!
//! ```text
//! NEKOTUI_PROTON_LIVE=1 NEKOTUI_PROTON_VIA=2081 \
//!   cargo test -p neko-runtime --test proton_live -- --ignored --nocapture
//! ```

use neko_runtime::proton::{create_account, fetch_catalog, now_ms, now_secs};

fn enabled() -> Option<String> {
    if std::env::var("NEKOTUI_PROTON_LIVE").ok().as_deref() != Some("1") {
        eprintln!("skipping: set NEKOTUI_PROTON_LIVE=1 to run the live Proton check");
        return None;
    }
    let port = std::env::var("NEKOTUI_PROTON_VIA").unwrap_or_else(|_| "2081".to_owned());
    Some(format!("socks5h://127.0.0.1:{port}"))
}

#[tokio::test]
#[ignore = "creates a real Proton guest account; requires NEKOTUI_PROTON_LIVE=1"]
async fn a_guest_account_and_its_free_catalogue() {
    let Some(via) = enabled() else {
        return;
    };
    let (account, plan) = create_account(Some(&via), now_secs())
        .await
        .expect("the guest account is created");
    assert_eq!(plan.name, "free", "the reference account is a free one");
    assert!(
        account.keys().expect("keys").wg_private.len() > 30,
        "the WireGuard key is derived"
    );
    assert!(
        !account.certificate.trim().is_empty(),
        "a certificate is issued"
    );

    let catalog = fetch_catalog(&account, Some(&via), now_ms())
        .await
        .expect("the free catalogue is fetched");
    assert!(
        !catalog.servers.is_empty(),
        "the API returns at least one free server"
    );
    assert!(
        catalog.servers.iter().all(|server| server.tier == 0),
        "only Tier 0 rows are kept"
    );
    assert!(
        catalog
            .servers
            .iter()
            .all(|server| server.entry_ip.parse::<std::net::IpAddr>().is_ok()),
        "every row dials a literal address"
    );
    eprintln!(
        "proton live: {} free servers in {} countries, plan {} max_connect {}",
        catalog.servers.len(),
        catalog.countries().len(),
        plan.name,
        plan.max_connect
    );
}
