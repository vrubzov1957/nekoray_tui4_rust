// Tests extracted from `crates/neko-runtime/src/warp/register.rs` (lines 1235-1641) without changes.
// `use super::...` in this file still names the same parent module as before.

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

/// A registration answer, with the measured response shape (`ADR-0078`).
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

async fn post(State(state): State<Recorder>, headers: HeaderMap, body: Bytes) -> impl IntoResponse {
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
    let dir = std::env::temp_dir().join(format!("nekotui-warp-protocol-{}", std::process::id()));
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
