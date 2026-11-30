// Tests extracted from `crates/neko-runtime/src/dns/engine.rs` (lines 692-961) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

/// A refused publish is reported as a port conflict with the platform repair, not as the raw
/// Docker sentence. The raw text is still quoted, because it is the only evidence of what the
/// runtime actually saw.
#[tokio::test]
async fn a_refused_port_53_names_the_port_and_the_repair() {
    let endpoint: SocketAddr = "192.168.64.2:53".parse().expect("an address");
    let raw = PublicError::new(ErrorCode::ExternalProcessFailed, "docker run failed").detail(
        "docker: Error response from daemon: driver failed programming external connectivity: \
         failed to bind host port 192.168.64.2:53/tcp: address already in use",
    );
    let refused = publish_failure(endpoint, raw).await;
    assert_eq!(refused.code, ErrorCode::PortBusy);
    let detail = refused.detail.unwrap_or_default();
    assert!(refused.message.contains("port 53"), "{}", refused.message);
    assert!(detail.contains("192.168.64.2:53"), "{detail}");
    assert!(detail.contains("address already in use"), "{detail}");
    #[cfg(target_os = "macos")]
    assert!(
        detail.contains("colima ssh") && detail.contains("dnsmasq"),
        "the macOS repair must name the holder and the command: {detail}"
    );
}

/// A loopback publish on macOS is the discovery fallback (ADR-0071), not the dnsmasq story: the
/// advice must send the user to Colima first.
#[tokio::test]
async fn a_loopback_refusal_points_at_colima_discovery() {
    let endpoint: SocketAddr = "127.0.0.1:53".parse().expect("an address");
    let raw = PublicError::new(ErrorCode::ExternalProcessFailed, "docker run failed")
        .detail("failed to bind host port 127.0.0.1:53/tcp: address already in use");
    let refused = publish_failure(endpoint, raw).await;
    assert_eq!(refused.code, ErrorCode::PortBusy);
    let _detail = refused.detail.unwrap_or_default();
    #[cfg(target_os = "macos")]
    assert!(
        _detail.contains("did not discover Colima") && _detail.contains("docker context show"),
        "{_detail}"
    );
}

/// A failure that is not about a busy port keeps its own sentence: rewriting every `docker run`
/// error into a port story would send a user to the wrong repair.
#[tokio::test]
async fn another_runtime_failure_is_not_relabelled() {
    let endpoint: SocketAddr = "127.0.0.1:53".parse().expect("an address");
    let raw = PublicError::new(ErrorCode::ExternalProcessFailed, "docker run failed")
        .detail("no such image: adguard/adguardhome");
    let untouched = publish_failure(endpoint, raw).await;
    assert_eq!(untouched.code, ErrorCode::ExternalProcessFailed);
    assert!(
        untouched
            .detail
            .unwrap_or_default()
            .contains("no such image")
    );
}
use std::sync::atomic::{AtomicU32, Ordering};

#[test]
fn health_claims_serving_only_when_it_is_serving() {
    // ADR-0037/0052: the interface may not paint an intent. `Unanswered` is not `Serving`, and the
    // predicate the UI reads has to agree.
    assert!(DnsHealth::Serving.is_serving());
    assert!(!DnsHealth::Absent.is_serving());
    assert!(!DnsHealth::Stopped.is_serving());
    assert!(
        !DnsHealth::Unanswered {
            detail: "NXDOMAIN+aa for example.com".to_owned()
        }
        .is_serving()
    );
}

#[test]
fn a_container_state_knows_whether_it_exists() {
    // The guard's branch: `Stopped` is started where it is, `Absent` has to be created, and
    // collapsing them is what makes a guard recreate a container it could have started.
    assert!(ContainerState::Stopped.exists());
    assert!(ContainerState::Running.exists());
    assert!(!ContainerState::Absent.exists());
}

#[tokio::test]
async fn a_first_question_that_was_lost_is_not_the_answer() {
    // ADR-0071's measured case: the first datagram through a published UDP mapping the host has not
    // seen before is lost while the runtime brings its own forwarder up, and the next query answers
    // in ~100 ms. A health observation that took that first silence as its answer would report a
    // healthy resolver as `Unanswered` — and `Unanswered` is what the guard rolls a working resolver
    // back for.
    let questions = AtomicU32::new(0);
    let outcome = probe_until_answered(
        Duration::from_millis(1500),
        Duration::from_millis(1000),
        Duration::from_millis(1),
        |_| {
            let question = questions.fetch_add(1, Ordering::SeqCst) + 1;
            async move {
                if question == 1 {
                    Err("example.com/A -> Timeout (the first datagram was dropped)".to_owned())
                } else {
                    Ok(())
                }
            }
        },
    )
    .await;
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(questions.load(Ordering::SeqCst), 2, "one retry, not more");

    // The slice is what the caller's budget is divided into, and the budget is what ends the loop:
    // a resolver that never answers costs the budget and not more, and the sentence reported is the
    // **last** observation rather than the first.
    let started = tokio::time::Instant::now();
    let outcome = probe_until_answered(
        Duration::from_millis(300),
        Duration::from_millis(100),
        Duration::from_millis(50),
        |_| async { Err("example.com/A -> Timeout".to_owned()) },
    )
    .await;
    let spent = started.elapsed();
    assert_eq!(outcome, Err("example.com/A -> Timeout".to_owned()));
    assert!(
        spent >= Duration::from_millis(300) && spent < Duration::from_millis(700),
        "a silent resolver must cost its budget ({spent:?} against 300 ms)"
    );

    // And a budget smaller than one slice still buys a question rather than silence that was never
    // listened for (ADR-0037).
    let questions = AtomicU32::new(0);
    let outcome = probe_until_answered(
        Duration::from_millis(1),
        Duration::from_millis(1000),
        Duration::from_millis(50),
        |_| {
            questions.fetch_add(1, Ordering::SeqCst);
            async { Ok(()) }
        },
    )
    .await;
    assert!(outcome.is_ok());
    assert_eq!(questions.load(Ordering::SeqCst), 1);
}

#[test]
fn the_engine_points_its_control_client_at_the_port_it_publishes() {
    // The client is built from the *run*, so a resolver moved to a different UI port is reached at
    // the new one without a second place to keep in step.
    let engine = ContainerDnsEngine::new(
        Carrier::described_for_tests("adguard/adguardhome:v0.107.79"),
        DnsRun {
            conf_dir: std::path::PathBuf::from("/state/dns/conf"),
            work_dir: std::path::PathBuf::from("/state/dns/work"),
            ui_host_port: 3333,
            dns_host: neko_domain::DNS_LOOPBACK,
        },
        "pw",
    );
    assert_eq!(engine.api().base(), "http://127.0.0.1:3333");
    assert_eq!(engine.run().ui_host_port, 3333);
    assert_eq!(
        engine.endpoint(),
        neko_domain::loopback_endpoint(),
        "the endpoint the readiness wait probes is the one the run publishes on"
    );
    // And the carrier it was given is the one it will run containers with.
    assert_eq!(engine.carrier().image(), "adguard/adguardhome:v0.107.79");
}

#[tokio::test]
async fn starting_without_upstreams_is_refused_by_name() {
    // A resolver with no upstream answers `SERVFAIL` to everything, which reads as "the subsystem
    // is broken" to every user and every other subsystem — so the refusal is here, before a
    // container exists and before any file is written.
    let engine = ContainerDnsEngine::new(
        Carrier::described_for_tests("img"),
        DnsRun {
            conf_dir: std::path::PathBuf::from("/nonexistent/nekotui-dns/conf"),
            work_dir: std::path::PathBuf::from("/nonexistent/nekotui-dns/work"),
            ui_host_port: 3000,
            dns_host: neko_domain::DNS_LOOPBACK,
        },
        "pw",
    );
    let error = engine
        .start(&[])
        .await
        .expect_err("an empty upstream set must be refused");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
}

/// The two silences are told apart, and the absent one carries this platform's own repair.
///
/// This is the whole point of the host-port check (ADR-0070). The sentence a user actually saw —
/// "the resolver started but did not answer a DNS query in time" — was true on a machine whose
/// container runtime had never created the published mapping, and it pointed at the resolver
/// instead of at the runtime. The test pins the branch that removes that ambiguity.
///
/// It also pins the address. On a machine whose runtime is a virtual machine the endpoint is that
/// machine's address and not loopback (ADR-0071), and a diagnosis that named loopback would send
/// the user to check a port nothing was ever published on — so every branch has to carry the
/// endpoint it was actually given.
#[test]
fn an_absent_host_port_is_reported_as_a_runtime_problem_not_a_resolver_one() {
    // `detail` is optional on the type, so it is read once through a helper rather than
    // unwrapped at every assertion — a missing detail here is a failure of the branch under
    // test, and an empty string makes the `contains` assertions say so.
    let detail = |error: &PublicError| error.detail.clone().unwrap_or_default();
    // A runtime's own address, which is the case loopback-only wording got wrong.
    let endpoint: SocketAddr = "192.168.64.2:53".parse().expect("an address");

    let absent = readiness_failure(endpoint, HostPortState::Absent, "example.com/A -> Timeout");
    assert_eq!(absent.code, ErrorCode::Timeout);
    assert!(
        absent.message.contains("published port"),
        "the message must name the port, not the resolver: {}",
        absent.message
    );
    assert!(
        detail(&absent).contains(absent_hint()),
        "the absent branch must carry this platform's repair"
    );
    assert!(
        detail(&absent).contains("example.com/A -> Timeout"),
        "the canary's own observation must survive into the diagnosis"
    );
    assert!(
        detail(&absent).contains(&endpoint.to_string()),
        "the diagnosis must name the address it actually used: {}",
        detail(&absent)
    );

    // A port that exists is a different repair: the mapping is there, so the resolver — or the
    // transport — is what to look at, and the sentence must not claim the port is missing.
    let listening = readiness_failure(
        endpoint,
        HostPortState::Listening,
        "example.com/A -> Timeout",
    );
    assert_eq!(listening.code, ErrorCode::Timeout);
    assert!(
        !detail(&listening).contains(absent_hint()),
        "a port that accepts a connection must not be reported as absent"
    );
    assert!(
        detail(&listening).contains("UDP"),
        "the TCP-carried-but-UDP-dropped case is the thing worth saying here"
    );
    assert!(
        detail(&listening).contains(udp_hint()),
        "and it must carry this platform's own repair, not just the observation"
    );
    assert!(
        !detail(&listening).contains("the container is reachable"),
        "a connection being accepted is not proof the container is the thing behind it: on macOS \
         the system's own mDNSResponder holds a wildcard listener on port 53, so this sentence \
         was true and pointed at the wrong component (ADR-0071)"
    );

    // And "no evidence" must not be dressed up as evidence either way.
    let unknown = readiness_failure(endpoint, HostPortState::Unknown, "example.com/A -> Timeout");
    assert!(!detail(&unknown).contains(absent_hint()));
    assert_ne!(detail(&unknown), detail(&listening));
}
