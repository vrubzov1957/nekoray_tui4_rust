//! The live WARP spike, as a test (handbook §18.3, `just warp-live`).
//!
//! This file is the executable half of W-0 and W-5 acceptance: it registers a **real** device on
//! Cloudflare using this product's own `warp::register` (rule §22.21) and then measures each
//! transport by starting the sidecar and asking `cdn-cgi/trace` for `warp=` through it. The result
//! is what `ADR-0083` records: whether a transport tunnels is a property of the **network**, so a
//! failure here is not a defect in the table; `VARIANTS` lists the transports and the probe is what
//! turns a bound sidecar into `Up` (rule §22.18).
//!
//! It is `#[ignore]`d on purpose. It creates a device on a third party's service and needs the
//! network, which are exactly the two things handbook §18 forbids an ordinary `cargo test` from
//! doing; the recipe `just warp-live` is how a human asks for it.
//!
//! Run it with:
//!
//! ```text
//! cargo test -p neko-runtime --test warp_live -- --ignored --nocapture
//! ```
//!
//! The pins it reads are the ones the product reads: the Xray sidecar at `dist/darwin-arm64/bin/xray`
//! (or `NEKOTUI_XRAY`) renders the MASQUE account (`ADR-0203`), the TLS server name is
//! `NEKOTUI_WARP_MASQUE_SNI` when set and the documented default otherwise, and the registration goes
//! through `DEFAULT_API_HOSTS` in the order the findings measured.
//!
//! Compiled only with the subsystem it exercises: `ADR-0084` puts `neko_runtime::warp` behind the
//! `warp` feature, which `ADR-0105` turned **on** by default — so an ordinary `cargo test` now
//! *builds* this file, though it still runs nothing here: the test below is `#[ignore]`d and
//! `just warp-live` is what opts in.

#![cfg(feature = "warp")]

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use neko_domain::warp::WarpVerdict;
use neko_runtime::warp::account::AccountStore;
use neko_runtime::warp::engine::{RunningWarp, WarpRuntimePaths};
use neko_runtime::warp::probe::probe;
use neko_runtime::warp::profile::{WarpAttempt, WarpSecrets};
use neko_runtime::warp::register::{RegisterOptions, register};
use neko_runtime::warp::spec::render_for;
use neko_runtime::warp::variants::{WarpTransport, WarpVariant};
use tokio_util::sync::CancellationToken;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The binary under test: `NEKOTUI_XRAY`, else the release bundle's own `bin/xray`.
///
/// A **relative** name is resolved against the workspace root, because `cargo test` runs an
/// integration test with the *package* directory as its cwd — `crates/neko-runtime`, not the repo
/// root — so the recipe's own `dist/darwin-arm64/bin/xray` would otherwise resolve to a path that
/// does not exist. That failure is invisible if it is only recorded as a verdict: the spike would
/// measure "no such file" and report it as though the network had refused.
fn xray_binary() -> PathBuf {
    let named = std::env::var_os("NEKOTUI_XRAY").map(PathBuf::from);
    let path = named
        .clone()
        .unwrap_or_else(|| PathBuf::from("dist/darwin-arm64/bin/xray"));
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")));
    let candidates = if path.is_absolute() {
        vec![path.clone()]
    } else {
        vec![path.clone(), workspace_root.join(&path)]
    };
    candidates
        .iter()
        .find(|candidate| candidate.is_file())
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "no xray binary: tried {}, set NEKOTUI_XRAY to an absolute path",
                candidates
                    .iter()
                    .map(|c| c.display().to_string())
                    .collect::<Vec<_>>()
                    .join(" and ")
            )
        })
}

/// One transport's outcome.
///
/// "Did not start" is its own case on purpose. A spawn failure is a **product** defect (the argv
/// contract, `warp-w0-findings.md` §9.5); a started-and-blocked sidecar is a **network** fact. The
/// first version of this file told them apart by searching the error text for `"exited during
/// startup"`, which does not match a missing binary — so it counted two spawn failures as two
/// started sidecars and passed. Carrying the distinction in the type is what keeps a green run
/// meaning something.
#[derive(Debug)]
enum Attempt {
    Started {
        verdict: WarpVerdict,
        latency_ms: Option<u32>,
        detail: Option<String>,
    },
    DidNotStart {
        message: String,
    },
}

impl Attempt {
    /// Whether the sidecar process was created at all. A `false` here is a product defect.
    fn started(&self) -> bool {
        matches!(self, Self::Started { .. })
    }

    /// Whether this attempt carried traffic, which is the `Up` rule's second half (§22.18).
    fn tunnelled(&self) -> bool {
        matches!(
            self,
            Self::Started {
                verdict: WarpVerdict::On | WarpVerdict::Plus,
                ..
            }
        )
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: creates a device on Cloudflare and needs the network"]
async fn register_a_device_and_measure_every_transport() {
    let dir = std::env::temp_dir().join("nekotui-warp-live");
    std::fs::create_dir_all(&dir).expect("a scratch directory");

    // A device is created once and reused, so re-running the recipe does not pile up devices on the
    // account. Delete the directory to force a fresh registration.
    let store = AccountStore::new(dir.join("account.json"));
    let account = if store.exists() {
        let account = store.load().expect("the stored account must read back");
        println!("reusing registered device {}", account.device_id);
        account
    } else {
        let account = register(&RegisterOptions::accepting_tos())
            .await
            .expect("the device registration must succeed from the target network");
        store.store(&account).expect("the account must persist");
        println!(
            "registered device {} (ipv4={}, ipv6={}, endpoint_v4={})",
            account.device_id, account.ipv4, account.ipv6, account.endpoint_v4
        );
        account
    };

    let binary = xray_binary();
    println!("warp-live: engine {}", binary.display());
    let sni = std::env::var("NEKOTUI_WARP_MASQUE_SNI")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| neko_runtime::warp::sni::DEFAULT_MASQUE_SNI.to_owned());
    let mut measurements: Vec<(&str, Attempt)> = Vec::new();
    for (index, (id, transport)) in [("h3", WarpTransport::H3), ("h2", WarpTransport::H2)]
        .into_iter()
        .enumerate()
    {
        let variant = WarpVariant {
            id,
            transport,
            note: "live measurement",
        };
        // One port per attempt, away from the product's `base + 16`: this test must not collide with
        // a real sidecar a user has running.
        let port = 20_996 + u16::try_from(index).unwrap_or(0);
        let paths = WarpRuntimePaths::under(dir.join(id));
        let cancellation = CancellationToken::new();
        let launch = match render_for(
            &WarpSecrets::Masque(account.clone()),
            &WarpAttempt::Transport(variant),
            port,
            &paths.config,
            None,
            &sni,
            neko_domain::warp::WarpEngineKind::Xray,
        ) {
            Ok(launch) => launch,
            Err(error) => {
                println!("{id}: the launch could not be rendered: {}", error.message);
                measurements.push((
                    id,
                    Attempt::DidNotStart {
                        message: error.message,
                    },
                ));
                continue;
            }
        };
        let running =
            match RunningWarp::start(&binary, &launch, port, paths, cancellation.clone()).await {
                Ok(running) => running,
                Err(error) => {
                    println!("{id}: sidecar did not start: {}", error.message);
                    measurements.push((
                        id,
                        Attempt::DidNotStart {
                            message: error.message,
                        },
                    ));
                    continue;
                }
            };
        let socks = format!("127.0.0.1:{port}")
            .parse()
            .expect("a socket address");
        let report = probe(id, socks, now_ms()).await;
        println!(
            "{id}: {:?} latency={:?} detail={:?}",
            report.verdict, report.latency_ms, report.detail
        );
        measurements.push((
            id,
            Attempt::Started {
                verdict: report.verdict,
                latency_ms: report.latency_ms,
                detail: report.detail,
            },
        ));
        running.stop().await.expect("the sidecar must stop cleanly");
    }

    // The regression this guards is the argv defect: a sidecar that does not even start means the
    // product's launch contract is broken, and that must fail the recipe. A sidecar that starts and
    // is then blocked mid-stream is a property of the **network**, and the recipe records it rather
    // than failing: W-0's rule is that reachability is a property of the network, so a negative
    // result is a finding, not a broken build (see `warp-w0-findings.md` §9).
    let started = measurements.iter().filter(|(_, m)| m.started()).count();
    // The per-transport table, so a recorded run says what it measured rather than only what it
    // concluded — this is the artifact `warp-w0-findings.md` §9 cites.
    for (id, measurement) in &measurements {
        match measurement {
            Attempt::Started {
                verdict,
                latency_ms,
                detail,
            } => println!(
                "warp-live: {id} started, verdict={verdict:?}, latency={latency_ms:?}, detail={detail:?}"
            ),
            Attempt::DidNotStart { message } => {
                println!("warp-live: {id} did not start: {message}");
            }
        }
    }
    assert!(
        started > 0,
        "no transport's sidecar started at all; the launch contract is broken, not the network: \
         {measurements:#?}"
    );
    match measurements.iter().find(|(_, m)| m.tunnelled()) {
        Some((id, _)) => println!("warp-live: {id} tunnelled (warp=on|plus)"),
        None => println!(
            "warp-live: {started} of {} sidecar(s) started but none tunnelled — the network blocks \
             the MASQUE endpoint here; this is a finding, not a failure (warp-w0-findings.md §9)",
            measurements.len()
        ),
    }
    // The account directory is deliberately kept: a re-run reuses the device rather than creating
    // another one. Remove it by hand to register afresh.
}
