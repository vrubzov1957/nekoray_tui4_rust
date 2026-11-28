// Tests extracted from `crates/neko-import/src/protocols/uri.rs` (lines 1727-2818) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
fn source() -> SourceMeta {
    SourceMeta {
        source_kind: neko_domain::SourceKind::Manual,
        source_name: None,
        imported_at_ms: 0,
        original_format: ImportFormat::Uri,
    }
}
#[test]
fn repairs_missing_vless_tls_port() {
    let parsed = parse_uri_with_warnings(
        "vless://00000000-0000-0000-0000-000000000001@example.com?security=tls#x",
        source(),
    )
    .expect("parse");
    assert_eq!(parsed.draft.spec.endpoint().port, 443);
}
#[test]
fn rejects_unknown_transport() {
    assert!(transport_from_parts("quic", None, None, None, None).is_err());
}

/// Cloudflare's email protection replaces `credential@address` with a literal placeholder. The
/// URL parser then reports the stray `[` as an invalid `IPv6` address, which names the symptom
/// rather than the cause.
#[test]
fn email_protection_placeholder_is_reported_with_its_actual_cause() {
    for placeholder in [
        "[email\u{a0}protected]",
        "[email protected]",
        "[emailprotected]",
    ] {
        let uri = format!("vless://{placeholder}:443?security=reality#node");
        let error = parse_uri_with_warnings(&uri, source()).expect_err("must be rejected");
        assert_eq!(
            error, EMAIL_PROTECTION_PLACEHOLDER_MESSAGE,
            "for {placeholder}"
        );
        assert!(!error.contains("IPv6"));
    }
}

/// The placeholder check must stay narrow: an unclosed `IPv6` bracket is the same parser failure
/// shape it intercepts, and it must still carry the parser's own message.
#[test]
fn an_ordinary_invalid_authority_keeps_the_parser_message() {
    let error = parse_uri_with_warnings("vless://[2001:db8::1:443?security=tls#x", source())
        .expect_err("must be rejected");
    assert!(
        error.starts_with("invalid URI:") && error.contains("IPv6"),
        "unexpected message: {error}"
    );
    assert!(!error.contains("email-protection"));
}

#[test]
fn transport_kind_token_drops_provider_noise() {
    assert_eq!(transport_kind_token("tcp#1\u{26d1}\u{fe0f}@channel"), "tcp");
    assert_eq!(transport_kind_token("tcp@channel"), "tcp");
    assert_eq!(transport_kind_token("tcp,"), "tcp");
    assert_eq!(transport_kind_token("tcp\u{ac}e=volt____network"), "tcp");
    assert_eq!(transport_kind_token("ws#\u{1f4ea}66@channel"), "ws");
    assert_eq!(transport_kind_token("  WebSocket  "), "websocket");
    assert_eq!(transport_kind_token("http_upgrade"), "http_upgrade");
    assert_eq!(transport_kind_token("#only-a-tag"), "");
}

#[test]
fn xhttp_transport_is_preserved_as_a_typed_canonical_transport() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=reality&pbk=PublicKey&type=xhttp&path=%2Fassets%2Fv1%2Fsync&host=cdn.example.com&mode=packet-up",
        source(),
    )
    .expect("parse xhttp");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(
        spec.transport,
        Transport::Xhttp {
            path: "/assets/v1/sync".into(),
            host: Some("cdn.example.com".into()),
            mode: XhttpMode::PacketUp,
            extra: None,
        }
    );
    // XHTTP cannot run on stock sing-box; since `ADR-0212` it is the `sing-box-lx` sidecar.
    assert_eq!(
        parsed.draft.spec.required_backend(),
        neko_domain::RequiredBackend::SingBoxLx
    );
}

#[test]
fn xhttp_extra_is_preserved_for_export_and_the_lx_fields() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=reality&pbk=PublicKey&type=xhttp&mode=stream-up&extra=%7B%22xPaddingBytes%22%3A100%7D",
        source(),
    )
    .expect("parse xhttp extra");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    let Transport::Xhttp { extra, .. } = &spec.transport else {
        panic!("expected XHTTP");
    };
    assert_eq!(extra.as_deref(), Some(r#"{"xPaddingBytes":100}"#));
}

#[test]
fn xhttp_defaults_to_the_documented_auto_mode_and_root_path() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=reality&pbk=PublicKey&type=splithttp",
        source(),
    )
    .expect("parse splithttp alias");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(
        spec.transport,
        Transport::Xhttp {
            path: "/".into(),
            host: None,
            mode: XhttpMode::Auto,
            extra: None,
        }
    );
}

#[test]
fn xhttp_mode_parses_the_wire_spellings() {
    assert_eq!(XhttpMode::parse(Some("auto")), Some(XhttpMode::Auto));
    assert_eq!(
        XhttpMode::parse(Some("packet-up")),
        Some(XhttpMode::PacketUp)
    );
    assert_eq!(
        XhttpMode::parse(Some("stream_up")),
        Some(XhttpMode::StreamUp)
    );
    assert_eq!(
        XhttpMode::parse(Some(" STREAM-ONE ")),
        Some(XhttpMode::StreamOne)
    );
    assert_eq!(XhttpMode::parse(Some("")), None);
    assert_eq!(XhttpMode::parse(None), None);
    assert_eq!(XhttpMode::parse(Some("bogus")), None);
    assert_eq!(XhttpMode::Auto.as_str(), "auto");
    assert_eq!(XhttpMode::PacketUp.as_str(), "packet-up");
    assert_eq!(XhttpMode::StreamUp.as_str(), "stream-up");
    assert_eq!(XhttpMode::StreamOne.as_str(), "stream-one");
}

#[test]
fn html_entities_are_decoded_before_query_parsing() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=reality&amp;pbk=PublicKeyValue&amp;sid=0e&amp;type=tcp&amp;sni=example.com",
        source(),
    )
    .expect("parse html-escaped query");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(spec.tls.mode, TlsMode::Reality);
    assert_eq!(
        spec.tls.reality.as_ref().map(|r| r.public_key.as_str()),
        Some("PublicKeyValue")
    );
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_html_entities")
    );
}

#[test]
fn a_plain_ampersand_does_not_trigger_the_entity_repair() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=tls&sni=example.com&type=ws&path=%2Fws",
        source(),
    )
    .expect("parse plain query");
    assert!(
        !parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_html_entities")
    );
}

#[test]
fn shadowsocks_credentials_tolerate_percent_encoded_padding() {
    let parsed = parse_uri_with_warnings(
        "ss://Y2hhY2hhMjAtaWV0Zi1wb2x5MTMwNTpTeW50aGV0aWNQYXNzMQ%3D%3D@192.0.2.20:8388#NL",
        source(),
    )
    .expect("parse percent-padded ss credentials");
    let ServerSpec::Shadowsocks(spec) = &parsed.draft.spec else {
        panic!("expected Shadowsocks");
    };
    assert_eq!(spec.method, "chacha20-ietf-poly1305");
    assert_eq!(spec.password.expose(), "SyntheticPass1");
}

#[test]
fn wrapped_shadowsocks_uri_tolerates_a_trailing_query_separator() {
    // The whole authority is base64 and the payload ends `:8080?` — the provider lost the
    // delimiter between the endpoint and the query.
    let parsed = parse_uri_with_warnings(
        "ss://Y2hhY2hhMjAtaWV0Zi1wb2x5MTMwNTpTeW50aGV0aWNQYXNzMlhAMTkyLjAuMi4zMDo4MDgwPw==#NL",
        source(),
    )
    .expect("parse wrapped ss credentials");
    let ServerSpec::Shadowsocks(spec) = &parsed.draft.spec else {
        panic!("expected Shadowsocks");
    };
    assert_eq!(spec.endpoint.host, "192.0.2.30");
    assert_eq!(spec.endpoint.port, 8080);
}

#[test]
fn shadowsocks_scheme_carrying_vless_fields_is_reparsed() {
    let parsed = parse_uri_with_warnings(
        "ss://33333333-3333-4333-8333-333333333333@192.0.2.12:80?path=%2Fvless&security=none&encryption=none&host=cdn.example.com&type=ws#SE-1893",
        source(),
    )
    .expect("parse relabeled link");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS after relabel repair");
    };
    assert_eq!(spec.uuid.expose(), "33333333-3333-4333-8333-333333333333");
    assert_eq!(
        spec.transport,
        Transport::WebSocket {
            path: "/vless".into(),
            host: Some("cdn.example.com".into()),
        }
    );
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_scheme_mislabel")
    );
}

#[test]
fn vmess_scheme_carrying_vless_fields_is_reparsed() {
    let parsed = parse_uri_with_warnings(
        "vmess://44444444-4444-4444-8444-444444444444@192.0.2.13:4433?encryption=auto&security=none&type=tcp%23tag@channel#RU",
        source(),
    )
    .expect("parse relabeled vmess link");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS after relabel repair");
    };
    assert_eq!(spec.transport, Transport::Tcp);
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_scheme_mislabel")
    );
}

#[test]
fn genuine_shadowsocks_and_vmess_links_are_left_alone() {
    let ss = parse_uri_with_warnings(
        "ss://Y2hhY2hhMjAtaWV0Zi1wb2x5MTMwNTpTeW50aGV0aWNQYXNzMQ%3D%3D@192.0.2.20:8388#NL",
        source(),
    )
    .expect("parse genuine ss");
    assert!(matches!(ss.draft.spec, ServerSpec::Shadowsocks(_)));

    // A real VMess link is base64 JSON, so it can never look like a hierarchical VLESS URI.
    let vmess = parse_uri_with_warnings(
        "vmess://eyJ2IjoiMiIsInBzIjoibm9kZSIsImFkZCI6ImV4YW1wbGUuY29tIiwicG9ydCI6NDQzLCJpZCI6IjAwMDAwMDAwLTAwMDAtMDAwMC0wMDAwLTAwMDAwMDAwMDAwMSIsImFpZCI6MCwibmV0IjoidGNwIiwidHlwZSI6Im5vbmUiLCJ0bHMiOiIifQ==",
        source(),
    )
    .expect("parse genuine vmess");
    assert!(matches!(vmess.draft.spec, ServerSpec::Vmess(_)));
    assert!(
        !vmess
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_scheme_mislabel")
    );
}

#[test]
fn vmess_fragment_is_not_part_of_the_base64_payload() {
    // v2rayN writes `vmess://<base64>#<name>`; decoding the fragment as payload used to fail
    // with "VMess payload is not valid base64".
    let object = serde_json::json!({
        "v": "2",
        "ps": "from-payload",
        "add": "example.com",
        "port": "443",
        "id": "00000000-0000-0000-0000-000000000001",
        "aid": "0",
        "net": "tcp"
    });
    let payload = general_purpose::STANDARD.encode(serde_json::to_vec(&object).expect("encode"));
    let parsed = parse_uri_with_warnings(&format!("vmess://{payload}#from-fragment"), source())
        .expect("parse vmess with fragment");
    assert_eq!(parsed.draft.name, "from-payload");
    let ServerSpec::Vmess(spec) = &parsed.draft.spec else {
        panic!("expected VMess");
    };
    assert_eq!(spec.endpoint.host, "example.com");
    assert_eq!(spec.endpoint.port, 443);
}

#[test]
fn vmess_fragment_supplies_the_name_when_the_payload_has_none() {
    let object = serde_json::json!({
        "v": "2",
        "add": "example.com",
        "port": "443",
        "id": "00000000-0000-0000-0000-000000000001",
        "aid": "0",
        "net": "tcp"
    });
    let payload = general_purpose::STANDARD.encode(serde_json::to_vec(&object).expect("encode"));
    let parsed = parse_uri_with_warnings(&format!("vmess://{payload}#OnlyFragment"), source())
        .expect("parse vmess with fragment-only name");
    assert_eq!(parsed.draft.name, "OnlyFragment");
}

#[test]
fn a_channel_handle_in_the_credential_slot_explains_what_was_expected() {
    let error = parse_uri_with_warnings(
        "vless://t.me.SomeChannel@192.0.2.18:443?security=tls&type=ws",
        source(),
    )
    .expect_err("a channel handle is not a VLESS credential");
    assert!(error.contains("must be a UUID"));
}

#[test]
fn repairs_malformed_percent_escape() {
    let parsed = parse_uri_with_warnings(
        "trojan://secret@example.com:443?security=tls#bad%name",
        source(),
    )
    .expect("parse");
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_uri_percent")
    );
}

#[test]
fn repairs_unescaped_hysteria_credentials_before_url_parsing() {
    let parsed = parse_uri_with_warnings(
        "hysteria2://pa/ss@example.com:443?sni=example.com#hy2",
        source(),
    )
    .expect("parse repaired hysteria2");
    let ServerSpec::Hysteria2(spec) = &parsed.draft.spec else {
        panic!("expected Hysteria2");
    };
    assert_eq!(spec.password.expose(), "pa/ss");
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_uri_credentials")
    );
}

#[test]
fn xray_tcp_http_header_is_a_typed_transport_not_http2() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-1111-1111-111111111111@example.com:443?type=tcp&headerType=http&host=cdn.example.com&path=%2Fprobe&security=tls",
        source(),
    )
    .expect("parse xray tcp http transport");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(
        spec.transport,
        Transport::TcpHttpHeader {
            path: Some("/probe".into()),
            host: Some("cdn.example.com".into()),
        }
    );
    assert_eq!(
        parsed.draft.spec.required_backend(),
        neko_domain::RequiredBackend::Xray
    );
    assert!(
        !parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_xray_tcp_http")
    );
}

#[test]
fn vless_packet_encoding_repairs_match_sing_box_semantics() {
    let disabled = parse_uri_with_warnings(
        "vless://11111111-1111-1111-1111-111111111111@example.com:443?security=tls&packetEncoding=none",
        source(),
    )
    .expect("parse packetEncoding=none");
    let ServerSpec::Vless(disabled) = &disabled.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(disabled.packet_encoding.as_deref(), Some(""));

    let packetaddr = parse_uri_with_warnings(
        "vless://11111111-1111-1111-1111-111111111111@example.com:443?security=tls&packetEncoding=packetaddr",
        source(),
    )
    .expect("parse packetEncoding=packetaddr");
    let ServerSpec::Vless(packetaddr) = &packetaddr.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(packetaddr.packet_encoding.as_deref(), Some("packetaddr"));
}

#[test]
fn compact_uuid_is_preserved_for_identity_but_marked_for_runtime_repair() {
    let parsed = parse_uri_with_warnings(
        "vless://f23bb427c1f94373876c2f43e9f790f3@example.com:443?security=tls",
        source(),
    )
    .expect("parse compact uuid");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(spec.uuid.expose(), "f23bb427c1f94373876c2f43e9f790f3");
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_uuid_compact_runtime")
    );
}

#[test]
fn reports_xtls_repair_and_unsupported_finalmask_extension() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-1111-1111-111111111111@example.com:443?security=xtls&fm=mask",
        source(),
    )
    .expect("parse mapper diagnostics");
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_security_xtls")
    );
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "warn_finalmask_unsupported")
    );
}

#[test]
fn decodes_opaque_base64_vless_payload() {
    let payload = general_purpose::STANDARD_NO_PAD
        .encode("00000000-0000-0000-0000-000000000001@example.com:443?security=tls");
    let input = format!("vless://{payload}#opaque");
    let parsed = parse_uri_with_warnings(&input, source()).expect("parse");
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_vless_opaque_base64")
    );
    assert_eq!(parsed.draft.name, "opaque");
}

/// The credential is the part a colon-bearing userinfo can lose: the generic pre-pass treats
/// the whole `user:password` as one component unless the scheme is known to carry both.
#[test]
fn naive_https_link_keeps_basic_credentials_tls_and_sni() {
    let parsed = parse_uri_with_warnings(
        "naive+https://alice:s3cr%3At@naive.example:8443?sni=cdn.example#Tokyo",
        source(),
    )
    .expect("parse naive link");
    let ServerSpec::Naive(spec) = &parsed.draft.spec else {
        panic!("expected Naive");
    };
    assert_eq!(spec.endpoint.host, "naive.example");
    assert_eq!(spec.endpoint.port, 8443);
    assert_eq!(
        spec.username.as_ref().map(SecretString::expose),
        Some("alice")
    );
    assert_eq!(
        spec.password.as_ref().map(SecretString::expose),
        Some("s3cr:t")
    );
    assert!(!spec.quic);
    assert_eq!(spec.tls.mode, TlsMode::Tls);
    assert_eq!(spec.tls.server_name.as_deref(), Some("cdn.example"));
    let canonical = parsed.draft.canonical_uri.expect("canonical uri");
    assert!(canonical.starts_with("naive+https://alice:s3cr%3At@naive.example:8443?"));
    assert!(canonical.ends_with("#Tokyo"));
}

#[test]
fn naive_quic_scheme_sets_quic_and_the_default_port_is_443() {
    let parsed =
        parse_uri_with_warnings("naive+quic://bob:pw@naive.example#q", source()).expect("parse");
    let ServerSpec::Naive(spec) = &parsed.draft.spec else {
        panic!("expected Naive");
    };
    assert!(spec.quic);
    assert_eq!(spec.endpoint.port, 443);
    assert_eq!(spec.tls.mode, TlsMode::Tls);
    assert!(
        parsed
            .draft
            .canonical_uri
            .is_some_and(|uri| uri.starts_with("naive+quic://"))
    );
}

#[test]
fn naive_credentials_must_be_a_pair() {
    let missing_password = parse_uri_with_warnings("naive+https://alice@naive.example", source())
        .expect_err("username without password");
    assert!(missing_password.contains("password is missing"));
    let missing_username = parse_uri_with_warnings("naive+https://:secret@naive.example", source())
        .expect_err("password without username");
    assert!(missing_username.contains("without a username"));
}

/// A profile the pinned runtimes cannot run is refused by name, not packed and failed later.
/// `mieru` is no longer in this list: it is carried by its own sidecar (`ADR-0251`).
#[test]
fn juicity_is_refused_by_name() {
    let error = parse_uri_with_warnings("juicity://secret@example.com:443#x", source())
        .expect_err("must be refused");
    assert!(error.contains("Juicity"), "unexpected message: {error}");
    assert!(error.contains("not supported"));
}

#[test]
fn anytls_link_keeps_password_and_forces_tls() {
    let parsed = parse_uri_with_warnings(
        "anytls://secret@anytls.example:8443?security=none&sni=cdn.example&allowInsecure=1&type=tcp&udp=1#Tokyo",
        source(),
    )
    .expect("parse anytls link");
    let ServerSpec::AnyTls(spec) = &parsed.draft.spec else {
        panic!("expected AnyTLS");
    };
    assert_eq!(spec.endpoint.host, "anytls.example");
    assert_eq!(spec.endpoint.port, 8443);
    assert_eq!(spec.password.expose(), "secret");
    assert_eq!(spec.tls.mode, TlsMode::Tls);
    assert_eq!(spec.tls.server_name.as_deref(), Some("cdn.example"));
    assert!(spec.tls.allow_insecure);
    let canonical = parsed.draft.canonical_uri.expect("canonical uri");
    assert!(canonical.starts_with("anytls://secret@anytls.example:8443?"));
    assert!(canonical.contains("security=tls"));
    assert!(canonical.contains("sni=cdn%2Eexample"));
    assert!(canonical.ends_with("#Tokyo"));
}

#[test]
fn anytls_without_a_password_is_refused() {
    let error = parse_uri_with_warnings("anytls://anytls.example:443#x", source())
        .expect_err("password is required");
    assert!(error.contains("password is missing"), "{error}");
}

/// `WireGuard` is not refused: the product already runs it as `WGx` through the Xray sidecar.
#[test]
fn wireguard_link_maps_onto_the_existing_wgx_node() {
    let parsed = parse_uri_with_warnings(
        "wireguard://cHJpdmF0ZS1rZXktcGxhY2Vob2xkZXI=@162.159.195.6:908?address=172.16.0.2%2F32%2C2001%3Adb8%3A%3A1%2F128&presharedkey=cHNrLXBsYWNlaG9sZGVy&reserved=243%2C37%2C62&publickey=cHVibGljLWtleS1wbGFjZWhvbGRlcg%3D%3D&mtu=1280&keepalive=5#wg",
        source(),
    )
    .expect("parse wireguard link");
    let ServerSpec::Wg(spec) = &parsed.draft.spec else {
        panic!("expected WGx");
    };
    assert_eq!(spec.tunnel.host, "162.159.195.6");
    assert_eq!(spec.tunnel.port, 908);
    assert_eq!(
        spec.account.private_key.expose(),
        "cHJpdmF0ZS1rZXktcGxhY2Vob2xkZXI="
    );
    assert_eq!(
        spec.account.peer_public_key,
        "cHVibGljLWtleS1wbGFjZWhvbGRlcg=="
    );
    assert_eq!(spec.account.address_v4, "172.16.0.2");
    assert_eq!(spec.account.address_v6, "2001:db8::1");
    assert_eq!(
        spec.account
            .pre_shared_key
            .as_ref()
            .map(SecretString::expose),
        Some("cHNrLXBsYWNlaG9sZGVy")
    );
    assert_eq!(spec.account.reserved.as_deref(), Some(&[243, 37, 62][..]));
    assert_eq!(spec.account.keepalive, Some(5));
    assert_eq!(spec.account.mtu, 1280);
    assert_eq!(spec.account.endpoint_ports, vec![908]);
    assert!(spec.decoy.is_effectively_empty());
    let canonical = parsed.draft.canonical_uri.expect("canonical wireguard uri");
    assert!(canonical.starts_with("wireguard://"));
    assert!(canonical.contains("address=172%2E16%2E0%2E2%2F32%2C2001%3Adb8%3A%3A1%2F128"));
    assert!(canonical.contains("presharedkey=cHNrLXBsYWNlaG9sZGVy"));
    assert!(canonical.contains("keepalive=5"));
    assert!(canonical.ends_with("#wg"));
    // The canonical form is itself importable and keeps the device material.
    let again = parse_uri_with_warnings(&canonical, source()).expect("reparse canonical");
    let ServerSpec::Wg(again) = again.draft.spec else {
        panic!("expected WGx");
    };
    assert_eq!(
        again.account.private_key.expose(),
        spec.account.private_key.expose()
    );
    assert_eq!(again.account.peer_public_key, spec.account.peer_public_key);
}

/// Base64 keys contain `/`, `+` and `=`. The userinfo pre-pass must encode them without turning
/// a raw `+` into a space, which is the classic share-link corruption.
#[test]
fn wireguard_private_key_with_base64_specials_round_trips() {
    let key = "wDjpZ65lv00Y/kR+UDYyu3VAadkD+Rtp2vvi5dJIcXI=";
    let uri =
        format!("wireguard://{key}@162.159.195.6:908?address=172.16.0.2%2F32&publickey=cHVibGlj");
    let parsed = parse_uri_with_warnings(&uri, source()).expect("parse special key");
    let ServerSpec::Wg(spec) = &parsed.draft.spec else {
        panic!("expected WGx");
    };
    assert_eq!(spec.account.private_key.expose(), key);
    let canonical = parsed.draft.canonical_uri.expect("canonical");
    let again = parse_uri_with_warnings(&canonical, source()).expect("reparse canonical");
    let ServerSpec::Wg(again) = again.draft.spec else {
        panic!("expected WGx");
    };
    assert_eq!(again.account.private_key.expose(), key);
}

#[test]
fn amneziawg_noise_is_refused_instead_of_silently_dropped() {
    let error = parse_uri_with_warnings(
        "wireguard://cHJpdmF0ZQ==@162.159.195.6:908?address=172.16.0.2%2F32&publickey=cHVibGlj&wnoise=random&wnoisecount=5#wg",
        source(),
    )
    .expect_err("noise is not representable");
    assert!(error.contains("AmneziaWG"), "{error}");
}

/// The current AWG field names are refused too, and the message names the import that can carry
/// them. Silently dropping `S1`/`H1` would connect as plain `WireGuard` and never handshake
/// (`ADR-0209`).
#[test]
fn amneziawg_header_parameters_are_refused_in_a_wireguard_link() {
    for key in ["s1=105", "h1=7", "i1=dc", "headerprotectionkey=AAAA"] {
        let uri = format!(
            "wireguard://cHJpdmF0ZQ==@162.159.195.6:908?address=172.16.0.2%2F32&publickey=cHVibGlj&{key}#wg"
        );
        let error = parse_uri_with_warnings(&uri, source()).expect_err("not representable");
        assert!(error.contains("AmneziaWG"), "{key}: {error}");
        assert!(
            error.contains("vpn://") || error.contains(".conf"),
            "{key}: the refusal must name an import that works: {error}"
        );
    }
}

#[test]
fn ssr_and_tg_are_refused_by_name() {
    for (uri, expected) in [
        (
            "ssr://MTE2LjE2Mi4xMjAuNTk6NTY2OmF1dGhfYWVzMTI4X21kNTpjaGFjaGEyMC1pZXRmOnBsYWluOmJXSnNZVzVyTVhCdmNuUT0vP2dyb3VwPQ==",
            "ShadowsocksR",
        ),
        (
            "tg://proxy?server=example.com&port=443&secret=secret",
            "Telegram MTProto",
        ),
    ] {
        let error = parse_uri_with_warnings(uri, source()).expect_err("must be refused");
        assert!(error.contains(expected), "{uri}: {error}");
    }
}

#[test]
fn hysteria_v1_is_a_first_class_node() {
    let parsed = parse_uri_with_warnings(
        "hysteria://example.com:443?auth=secret&peer=example.com&insecure=1&upmbps=100&downmbps=100&alpn=h3&mport=6000-6100",
        source(),
    )
    .expect("parse hysteria v1");
    let ServerSpec::Hysteria(spec) = &parsed.draft.spec else {
        panic!("expected Hysteria v1");
    };
    assert_eq!(spec.auth.expose(), "secret");
    assert_eq!(spec.tls.mode, TlsMode::Tls);
    assert_eq!(spec.tls.server_name.as_deref(), Some("example.com"));
    assert_eq!(spec.server_ports, vec!["6000:6100"]);
    assert_eq!(spec.up_mbps, Some(100));
    assert_eq!(
        parsed.draft.spec.required_backend(),
        neko_domain::RequiredBackend::SingBox
    );
}

fn vmess_profile(ps: &str) -> String {
    let object = serde_json::json!({
        "v": "2",
        "ps": ps,
        "add": "vmess.example.com",
        "port": "443",
        "id": "00000000-0000-0000-0000-000000000001",
        "aid": "0",
        "net": "ws",
        "path": "/ws",
        "host": "cdn.example.com",
        "tls": "tls",
        "sni": "cdn.example.com"
    });
    general_purpose::STANDARD.encode(serde_json::to_vec(&object).expect("json"))
}

#[test]
fn an_ss_envelope_carrying_a_vmess_profile_is_parsed_as_vmess() {
    let payload = vmess_profile("Channel @news");
    let parsed = parse_uri_with_warnings(&format!("ss://{payload}#NL"), source())
        .expect("parse ss-wrapped vmess");
    let ServerSpec::Vmess(spec) = &parsed.draft.spec else {
        panic!("expected VMess");
    };
    assert_eq!(spec.endpoint.host, "vmess.example.com");
    assert_eq!(spec.endpoint.port, 443);
    assert_eq!(spec.tls.mode, TlsMode::Tls);
    assert_eq!(
        spec.transport,
        Transport::WebSocket {
            path: "/ws".into(),
            host: Some("cdn.example.com".into()),
        }
    );
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_ss_vmess_payload")
    );
}

#[test]
fn an_ss_envelope_carrying_a_vmess_profile_and_a_redundant_endpoint_is_still_vmess() {
    let payload = vmess_profile("Channel @news");
    let parsed = parse_uri_with_warnings(&format!("ss://{payload}@192.0.2.1:8388#NL"), source())
        .expect("parse wrapped vmess with endpoint");
    let ServerSpec::Vmess(spec) = &parsed.draft.spec else {
        panic!("expected VMess");
    };
    assert_eq!(spec.endpoint.host, "vmess.example.com");
}

#[test]
fn an_ss_label_with_a_uuid_credential_is_a_vless_link_even_without_a_query() {
    let parsed = parse_uri_with_warnings(
        "ss://33333333-3333-4333-8333-333333333333@192.0.2.12:80#SE-1893",
        source(),
    )
    .expect("parse ss-labelled vless");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(spec.uuid.expose(), "33333333-3333-4333-8333-333333333333");
    assert_eq!(spec.transport, Transport::Tcp);
    assert_eq!(spec.tls.mode, TlsMode::Disabled);
}

#[test]
fn provider_prefixes_are_repaired_through_the_explicit_table() {
    let payload = vmess_profile("prefixed");
    let vmess = parse_uri_with_warnings(&format!("germanyvmess://{payload}"), source())
        .expect("parse prefixed vmess");
    assert!(matches!(vmess.draft.spec, ServerSpec::Vmess(_)));

    let vless_link = parse_uri_with_warnings(
        "ar-vless://33333333-3333-4333-8333-333333333333@192.0.2.12:443?security=tls&type=ws&path=%2Fws",
        source(),
    )
    .expect("parse prefixed vless");
    assert!(matches!(vless_link.draft.spec, ServerSpec::Vless(_)));

    // A truncated `vless://` must not be mistaken for Shadowsocks because it ends in `ss`.
    let truncated = parse_uri_with_warnings(
        "less://33333333-3333-4333-8333-333333333333@192.0.2.12:443?security=tls&type=ws",
        source(),
    )
    .expect("parse truncated vless");
    assert!(matches!(truncated.draft.spec, ServerSpec::Vless(_)));
}

#[test]
fn a_vmess_payload_survives_a_query_percent_encoding_and_a_display_token() {
    let payload = vmess_profile("envelope");
    for input in [
        format!("vmess://{payload}?remarks=hello"),
        format!("vmess://{}", payload.replace('=', "%3D")),
        format!("vmess://{payload} DisplayName"),
    ] {
        let parsed = parse_uri_with_warnings(&input, source()).expect("parse repaired vmess");
        assert!(matches!(parsed.draft.spec, ServerSpec::Vmess(_)), "{input}");
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_vmess_payload_envelope"),
            "{input}"
        );
    }
}

#[test]
fn vless_encryption_is_a_security_layer_and_routes_to_lx() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=none&type=tcp&encryption=mlkem768x25519plus.random.0rtt.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        source(),
    )
    .expect("parse encrypted vless");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(
        spec.encryption_layer(),
        Some("mlkem768x25519plus.random.0rtt.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
    );
    assert!(parsed.draft.spec.is_encrypted());
    assert_eq!(
        parsed.draft.spec.required_backend(),
        neko_domain::RequiredBackend::SingBoxLx
    );
}

#[test]
fn provider_noise_after_encryption_none_is_dropped_instead_of_handed_to_lx() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=tls&encryption=none=%2F%40channel",
        source(),
    )
    .expect("parse noisy vless");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert!(spec.encryption_layer().is_none());
    assert_eq!(
        parsed.draft.spec.required_backend(),
        neko_domain::RequiredBackend::SingBox
    );
}

#[test]
fn ech_is_preserved_and_tls_only() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=tls&ech=AHn%2BDQB1AA==",
        source(),
    )
    .expect("parse ech");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(
        spec.tls
            .ech
            .as_ref()
            .and_then(|ech| ech.config_list.as_deref()),
        Some("AHn+DQB1AA==")
    );

    let reality = parse_uri_with_warnings(
        "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=reality&pbk=PublicKey&ech=AHn%2BDQB1AA==",
        source(),
    )
    .expect("parse reality ech");
    let ServerSpec::Vless(spec) = &reality.draft.spec else {
        panic!("expected VLESS");
    };
    assert!(spec.tls.ech.is_none());
    assert!(
        reality
            .warnings
            .iter()
            .any(|warning| warning.code == "warn_ech_requires_tls")
    );
}

#[test]
fn hysteria2_mport_becomes_server_ports() {
    let parsed = parse_uri_with_warnings(
        "hysteria2://secret@example.com:443?sni=example.com&mport=9000-20000,46160&hopinterval=30s",
        source(),
    )
    .expect("parse hysteria2 mport");
    let ServerSpec::Hysteria2(spec) = &parsed.draft.spec else {
        panic!("expected Hysteria2");
    };
    assert_eq!(spec.server_ports, vec!["9000:20000", "46160:46160"]);
    assert_eq!(spec.hop_interval.as_deref(), Some("30s"));
}

#[test]
fn an_https_link_with_credentials_is_an_http_proxy() {
    for (scheme, tls) in [("http", TlsMode::Disabled), ("https", TlsMode::Tls)] {
        let parsed = parse_uri_with_warnings(
            &format!("{scheme}://alice:s3cr%3At@proxy.example:8443#proxy"),
            source(),
        )
        .expect("parse http proxy");
        let ServerSpec::Http(spec) = &parsed.draft.spec else {
            panic!("expected HTTP proxy");
        };
        assert_eq!(
            spec.username.as_ref().map(SecretString::expose),
            Some("alice")
        );
        assert_eq!(
            spec.password.as_ref().map(SecretString::expose),
            Some("s3cr:t")
        );
        assert_eq!(spec.tls.mode, tls);
        assert_eq!(
            parsed.draft.spec.is_encrypted(),
            tls != TlsMode::Disabled,
            "{scheme}"
        );
    }
}

/// The scheme probe is a byte compare, not a slice: an entry can begin with any character, and
/// `raw[..9]` cuts through a multi-byte one. The live `All_Configs_Sub.txt` contains such a
/// line, and the old probe panicked the importer on it instead of reporting the entry invalid.
#[test]
fn a_line_that_starts_with_a_multibyte_character_is_refused_not_panicked() {
    let error = parse_uri_with_warnings("👉❤❤not a link", source())
        .expect_err("no scheme is a parse error, not a panic");
    assert!(error.contains("URI"), "{error}");
}

#[test]
fn a_web_url_without_a_port_is_not_an_http_proxy() {
    let error = parse_uri_with_warnings("https://example.com/path", source())
        .expect_err("a web URL is not a node");
    assert!(error.contains("explicit port"), "{error}");
}

/// Xray's rule, mirrored: a **private** endpoint (a private/loopback IP, `localhost`, or a
/// dotless/private domain such as `myserver`) is accepted without transport security, so the node
/// is an ordinary Xray row and must be measurable (`ADR-0233`, amended).
///
/// The engine's private-domain matcher is the source
/// (`Xray-core/common/geodata/consts.go`); `xray run -test` confirms each case below.
#[test]
fn an_xray_tcp_http_header_without_vless_security_runs_on_a_private_address() {
    let link = |host: &str| {
        format!(
            "vless://11111111-1111-4111-8111-111111111111@{host}:80?type=tcp&headerType=http&host=cdn.example.com"
        )
    };
    for host in [
        "10.0.0.5",
        "127.0.0.1",
        "localhost",
        "myserver",
        "foo.local",
    ] {
        let parsed = parse_uri_with_warnings(&link(host), source()).expect("the link is imported");
        assert!(matches!(
            parsed.draft.spec.required_backend(),
            neko_domain::RequiredBackend::Xray
        ));
        assert!(
            matches!(
                parsed.draft.compatibility,
                neko_domain::RuntimeCompatibility::Supported
            ),
            "{host} is in Xray's private set: {:?}",
            parsed.draft.compatibility
        );
    }
}

/// The subset no pinned engine can run: no TLS, no VLESS encryption, and an endpoint **outside**
/// Xray's private set — a public IP or a normal provider domain. Xray refuses the config by policy
/// and neither sing-box build has the transport, so the link is **dropped at import** with the
/// reason rather than stored as a row that can only fail (`ADR-0244`).
///
/// The domain half is measured, not read off the refusal message: `xray run -test` refuses
/// `cdn.example.com` exactly as it refuses `203.0.113.10` (the message's wording, "private IP or
/// domain", describes the matcher rather than every domain).
#[test]
fn an_xray_tcp_http_header_without_vless_security_outside_the_private_set_is_dropped() {
    let link = |host: &str| {
        format!(
            "vless://11111111-1111-4111-8111-111111111111@{host}:80?type=tcp&headerType=http&host=cdn.example.com"
        )
    };
    for host in ["203.0.113.10", "cdn.example.com", "a.b"] {
        let error = parse_uri_with_warnings(&link(host), source())
            .expect_err("no pinned engine can run this node");
        assert!(error.contains("Xray-only transport"), "{host}: {error}");
    }
}

#[test]
fn mkcp_is_typed_and_routed_to_xray() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-4111-8111-111111111111@example.com:443?type=kcp&headerType=srtp&seed=seed&security=tls&sni=example.com",
        source(),
    )
    .expect("parse mkcp");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(
        spec.transport,
        Transport::Mkcp {
            header_type: Some("srtp".into()),
            seed: Some("seed".into()),
        }
    );
    assert_eq!(
        parsed.draft.spec.required_backend(),
        neko_domain::RequiredBackend::Xray
    );
}

#[test]
fn a_truncated_fingerprint_and_a_duplicated_flow_suffix_are_repaired() {
    let parsed = parse_uri_with_warnings(
        "vless://11111111-1111-4111-8111-111111111111@example.com:443?security=tls&fp=chr...&flow=xtls-rprx-vision-udp443-udp443",
        source(),
    )
    .expect("parse repaired values");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(spec.tls.utls_fingerprint.as_deref(), Some("chrome"));
    assert_eq!(spec.flow.as_deref(), Some("xtls-rprx-vision-udp443"));
}

#[test]
fn a_vmess_security_the_engine_refuses_is_mapped_to_auto() {
    let payload = {
        let object = serde_json::json!({
            "v": "2", "ps": "x", "add": "example.com", "port": "443",
            "id": "00000000-0000-0000-0000-000000000001", "aid": "0",
            "net": "tcp", "scy": "null"
        });
        general_purpose::STANDARD.encode(serde_json::to_vec(&object).expect("json"))
    };
    let parsed =
        parse_uri_with_warnings(&format!("vmess://{payload}"), source()).expect("parse vmess");
    let ServerSpec::Vmess(spec) = &parsed.draft.spec else {
        panic!("expected VMess");
    };
    assert_eq!(spec.security.as_deref(), Some("auto"));
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_vmess_security")
    );
}

/// The vpnctl exporter's AnyTLS-over-Reality shape (`ADR-0257`): the Reality public key and short
/// id ride the de-facto `pbk`/`sid` extension, the fingerprint is a browser name, and the client
/// session tuning is part of the same link. Canonicalisation must keep all of it.
#[test]
fn anytls_reality_link_keeps_the_extension_and_session_tuning() {
    let parsed = parse_uri_with_warnings(
        "anytls://c2VjcmV0LXBhc3N3b3Jk@203.0.113.10:10443?security=reality&sni=cdn.example&fp=firefox&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=0123456789abcdef&min_idle_session=2&idle_session_check_interval=30s&idle_session_timeout=45s#atls1",
        source(),
    )
    .expect("parse anytls reality link");
    let ServerSpec::AnyTls(spec) = &parsed.draft.spec else {
        panic!("expected AnyTLS");
    };
    assert_eq!(spec.tls.mode, TlsMode::Reality);
    assert_eq!(spec.tls.server_name.as_deref(), Some("cdn.example"));
    assert_eq!(spec.tls.utls_fingerprint.as_deref(), Some("firefox"));
    let reality = spec.tls.reality.as_ref().expect("reality block");
    assert_eq!(
        reality.public_key,
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
    );
    assert_eq!(reality.short_id.as_deref(), Some("0123456789abcdef"));
    assert_eq!(spec.min_idle_session, Some(2));
    assert_eq!(spec.idle_session_check_interval.as_deref(), Some("30s"));
    assert_eq!(spec.idle_session_timeout.as_deref(), Some("45s"));
    let canonical = parsed.draft.canonical_uri.expect("canonical uri");
    assert!(canonical.contains("security=reality"));
    assert!(canonical.contains("sid=0123456789abcdef"));
    assert!(canonical.contains("fp=firefox"));
    assert!(canonical.contains("min_idle_session=2"));
    assert!(canonical.contains("idle_session_check_interval=30s"));
    assert!(canonical.contains("idle_session_timeout=45s"));
}
