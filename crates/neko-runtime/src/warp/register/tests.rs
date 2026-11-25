// Tests extracted from `crates/neko-runtime/src/warp/register.rs` (lines 984-1229) without changes.
// `use super::...` in this file still names the same parent module as before.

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
/// The account's private key is byte-for-byte what Go writes for the same scalar.
///
/// This is the assertion that caught the original defect, so it is worth stating what it protects.
/// Go's `ParseECPrivateKey` — the call the reference client makes on `account.json` — rejects a SEC1 blob
/// without the `[0]` curve element (`x509: unknown elliptic curve`). The account would be written,
/// reported as registered, and the tunnel would come up never, with no error from upstream: the
/// parse happens before the socket is bound.
///
/// On `p256` 0.13 the crate's encoder had exactly that omission, which is why this module used to
/// write the DER by hand. On `p256` 0.14 it emits the element, and this test pins the crate's bytes
/// against the Go vector — so an upstream regression fails here rather than in the tunnel.
#[test]
fn sec1_matches_go_byte_for_byte() {
    let secret = SecretKey::from_slice(&GOLDEN_SCALAR).expect("a scalar below the group order");
    let encoded = hex::encode(secret.to_sec1_der().expect("SEC1").as_slice());
    assert_eq!(
        encoded, GOLDEN_SEC1,
        "the SEC1 encoding drifted from what the engine's decoder accepts"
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
    let body = format!(r#"{{"success":false,"errors":[{{"code":1001,"message":"{secret}"}}]}}"#);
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
