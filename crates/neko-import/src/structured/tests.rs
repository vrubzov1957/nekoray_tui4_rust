// Tests extracted from `crates/neko-import/src/structured.rs` (lines 1647-1998) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
fn source() -> SourceMeta {
    SourceMeta {
        source_kind: neko_domain::SourceKind::Manual,
        source_name: None,
        imported_at_ms: 0,
        original_format: neko_domain::ImportFormat::SingBoxJson,
    }
}
#[test]
fn maps_singbox_vless() {
    let v = serde_json::json!({"outbounds":[{"type":"vless","tag":"x","server":"example.com","server_port":443,"uuid":"00000000-0000-0000-0000-000000000001","tls":{"enabled":true}}]});
    let items = parse_singbox(&v, &source()).expect("recognized");
    assert_eq!(items.len(), 1);
}

#[test]
fn xray_tcp_http_header_is_the_typed_transport() {
    let value = serde_json::json!({
        "protocol":"vless",
        "tag":"xray-http",
        "settings":{
            "vnext":[{
                "address":"example.com",
                "port":443,
                "users":[{"id":"11111111-1111-1111-1111-111111111111"}]
            }]
        },
        "streamSettings":{
            "network":"tcp",
            "security":"tls",
            "tcpSettings":{
                "header":{
                    "type":"http",
                    "request":{
                        "path":["/probe"],
                        "headers":{"Host":["cdn.example.com"]}
                    }
                }
            }
        }
    });
    let parsed = xray_outbound(&value, source()).expect("xray mapping");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(
        spec.transport,
        neko_domain::Transport::TcpHttpHeader {
            path: Some("/probe".into()),
            host: Some("cdn.example.com".into()),
        }
    );
    assert!(
        !parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_xray_tcp_http")
    );
}

/// A VLESS + Reality outbound carries every client field in the Reality block. The export shape
/// this was checked against (an Amnezia client config) keeps them all inside `streamSettings`.
#[test]
fn xray_reality_outbound_keeps_every_client_field() {
    let value = serde_json::json!({
        "protocol":"vless",
        "settings":{
            "vnext":[{
                "address":"example.com",
                "port":443,
                "users":[{
                    "id":"00000000-0000-4000-8000-000000000001",
                    "flow":"xtls-rprx-vision",
                    "encryption":"none"
                }]
            }]
        },
        "streamSettings":{
            "network":"tcp",
            "security":"reality",
            "realitySettings":{
                "fingerprint":"chrome",
                "publicKey":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                "serverName":"example.com",
                "shortId":"0123456789abcdef",
                "spiderX":""
            }
        }
    });
    let parsed = xray_outbound(&value, source()).expect("xray mapping");
    let ServerSpec::Vless(spec) = &parsed.draft.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(spec.tls.mode, neko_domain::TlsMode::Reality);
    assert_eq!(spec.tls.server_name.as_deref(), Some("example.com"));
    assert_eq!(spec.tls.utls_fingerprint.as_deref(), Some("chrome"));
    let reality = spec.tls.reality.as_ref().expect("reality options");
    assert_eq!(
        reality.public_key,
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
    );
    assert_eq!(reality.short_id.as_deref(), Some("0123456789abcdef"));
    assert_eq!(spec.flow.as_deref(), Some("xtls-rprx-vision"));
    assert_eq!(spec.transport, neko_domain::Transport::Tcp);
    assert_eq!(spec.endpoint.host, "example.com");
    assert_eq!(spec.endpoint.port, 443);
}

#[test]
fn clash_obfs_plugin_options_map_to_sip003_syntax() {
    let value = serde_json::json!({
        "proxies":[{
            "name":"ss-obfs",
            "type":"ss",
            "server":"ss.example",
            "port":8388,
            "cipher":"aes-128-gcm",
            "password":"secret",
            "plugin":"obfs-local",
            "plugin-opts":{"mode":"http","host":"cdn.example"}
        }]
    });
    let items = parse_clash(&value, &source()).expect("recognized clash");
    let StructuredItem::Server(parsed) = &items[0] else {
        panic!("expected server");
    };
    let ServerSpec::Shadowsocks(spec) = &parsed.draft.spec else {
        panic!("expected Shadowsocks");
    };
    assert_eq!(spec.plugin.as_deref(), Some("obfs-local"));
    assert_eq!(
        spec.plugin_opts.as_deref(),
        Some("obfs-host=cdn.example;obfs=http")
    );
}

#[test]
fn maps_singbox_naive_outbound() {
    let value = serde_json::json!({
        "type":"naive",
        "tag":"naive-1",
        "server":"naive.example",
        "server_port":8443,
        "username":"alice",
        "password":"secret",
        "quic":true,
        "tls":{"enabled":true,"server_name":"cdn.example"}
    });
    let parsed = singbox_outbound(&value, source()).expect("naive mapping");
    let ServerSpec::Naive(spec) = &parsed.draft.spec else {
        panic!("expected Naive");
    };
    assert_eq!(spec.endpoint.port, 8443);
    assert_eq!(
        spec.username.as_ref().map(SecretString::expose),
        Some("alice")
    );
    assert_eq!(
        spec.password.as_ref().map(SecretString::expose),
        Some("secret")
    );
    assert!(spec.quic);
    assert_eq!(spec.tls.mode, TlsMode::Tls);
    assert_eq!(spec.tls.server_name.as_deref(), Some("cdn.example"));
}

#[test]
fn maps_singbox_anytls_outbound_and_forces_tls() {
    let value = serde_json::json!({
        "outbounds":[{
            "type":"anytls",
            "tag":"anytls-1",
            "server":"anytls.example",
            "server_port":8443,
            "password":"secret",
            "idle_session_check_interval":"30s",
            "idle_session_timeout":"45s",
            "min_idle_session":2,
            "tls":{"enabled":true,"server_name":"cdn.example"}
        }]
    });
    let items = parse_singbox(&value, &source()).expect("recognized");
    let StructuredItem::Server(parsed) = &items[0] else {
        panic!("expected server");
    };
    let ServerSpec::AnyTls(spec) = &parsed.draft.spec else {
        panic!("expected AnyTLS");
    };
    assert_eq!(spec.password.expose(), "secret");
    assert_eq!(spec.tls.mode, TlsMode::Tls);
    assert_eq!(spec.tls.server_name.as_deref(), Some("cdn.example"));
    // The authoritative `sing-box.json` artifact carries the same tuning as the link (`ADR-0257`).
    assert_eq!(spec.idle_session_check_interval.as_deref(), Some("30s"));
    assert_eq!(spec.idle_session_timeout.as_deref(), Some("45s"));
    assert_eq!(spec.min_idle_session, Some(2));
}

#[test]
fn maps_singbox_wireguard_endpoint_onto_wgx() {
    let value = serde_json::json!({
        "endpoints":[{
            "type":"wireguard",
            "tag":"wg-1",
            "address":["172.16.0.2/32","2001:db8::1/128"],
            "private_key":"cHJpdmF0ZQ==",
            "mtu":1280,
            "peers":[{
                "address":"162.159.195.6",
                "port":908,
                "public_key":"cHVibGlj",
                "pre_shared_key":"cHNr",
                "persistent_keepalive_interval":5,
                "reserved":[243,37,62]
            }]
        }]
    });
    let items = parse_singbox(&value, &source()).expect("recognized");
    let StructuredItem::Server(parsed) = &items[0] else {
        panic!("expected server");
    };
    let ServerSpec::Wg(spec) = &parsed.draft.spec else {
        panic!("expected WGx");
    };
    assert_eq!(spec.tunnel.host, "162.159.195.6");
    assert_eq!(spec.tunnel.port, 908);
    assert_eq!(spec.account.address_v4, "172.16.0.2");
    assert_eq!(spec.account.address_v6, "2001:db8::1");
    assert_eq!(spec.account.private_key.expose(), "cHJpdmF0ZQ==");
    assert_eq!(spec.account.peer_public_key, "cHVibGlj");
    assert_eq!(spec.account.keepalive, Some(5));
    assert_eq!(spec.account.reserved.as_deref(), Some(&[243, 37, 62][..]));
}

#[test]
fn maps_clash_wireguard_proxy_onto_wgx() {
    let value = serde_json::json!({
        "proxies":[{
            "name":"wg-1",
            "type":"wireguard",
            "server":"162.159.195.6",
            "port":908,
            "private-key":"cHJpdmF0ZQ==",
            "public-key":"cHVibGlj",
            "ip":"172.16.0.2",
            "ipv6":"2001:db8::1",
            "pre-shared-key":"cHNr",
            "reserved":[243,37,62],
            "mtu":1280,
            "persistent-keepalive":5
        }]
    });
    let items = parse_clash(&value, &source()).expect("recognized");
    let StructuredItem::Server(parsed) = &items[0] else {
        panic!("expected server");
    };
    let ServerSpec::Wg(spec) = &parsed.draft.spec else {
        panic!("expected WGx");
    };
    assert_eq!(spec.account.address_v4, "172.16.0.2");
    assert_eq!(spec.account.address_v6, "2001:db8::1");
    assert_eq!(
        spec.account
            .pre_shared_key
            .as_ref()
            .map(SecretString::expose),
        Some("cHNr")
    );
    assert_eq!(spec.account.keepalive, Some(5));
}

#[test]
fn ssr_is_refused_by_name_in_every_structured_parser() {
    let singbox = serde_json::json!({
        "type":"ssr","tag":"ssr","server":"example.com","server_port":443
    });
    let error = singbox_outbound(&singbox, source()).expect_err("must be refused");
    assert!(error.contains("ShadowsocksR"), "{error}");

    let clash = serde_json::json!({
        "proxies":[{"name":"ssr","type":"ssr","server":"example.com","port":443}]
    });
    let items = parse_clash(&clash, &source()).expect("recognized");
    let StructuredItem::Invalid(error) = &items[0] else {
        panic!("expected refusal");
    };
    assert!(error.contains("ShadowsocksR"), "{error}");
}

#[test]
fn maps_clash_naive_proxy_and_forces_tls() {
    let value = serde_json::json!({
        "name":"naive-1",
        "type":"naive",
        "server":"naive.example",
        "port":443,
        "username":"alice",
        "password":"secret",
        "quic":true,
        "sni":"cdn.example"
    });
    let parsed = clash_proxy(&value, source()).expect("clash naive mapping");
    let ServerSpec::Naive(spec) = &parsed.draft.spec else {
        panic!("expected Naive");
    };
    assert!(spec.quic);
    assert_eq!(spec.tls.mode, TlsMode::Tls);
    assert_eq!(spec.tls.server_name.as_deref(), Some("cdn.example"));
}

#[test]
fn mieru_and_juicity_structured_outbounds_are_refused_by_name() {
    for (kind, name) in [("mieru", "Mieru"), ("juicity", "Juicity")] {
        let value = serde_json::json!({
            "type":kind,
            "tag":kind,
            "server":"example.com",
            "server_port":443
        });
        let error = singbox_outbound(&value, source()).expect_err("must be refused");
        assert!(
            error.contains(name) && error.contains("not supported"),
            "{error}"
        );
        let clash = serde_json::json!({
            "name":kind,
            "type":kind,
            "server":"example.com",
            "port":443
        });
        let error = clash_proxy(&clash, source()).expect_err("must be refused");
        assert!(
            error.contains(name) && error.contains("not supported"),
            "{error}"
        );
    }
}

#[test]
fn legacy_reality_without_port_infers_tls_default() {
    let value = serde_json::json!({
        "type":"vless",
        "address":"reality.example",
        "uuid":"00000000-0000-0000-0000-000000000001",
        "public_key":"0123456789abcdef0123456789abcdef0123456789a",
        "short_id":"A1B2"
    });
    let parsed = parse_legacy_neko_server(&value, &source()).expect("legacy mapping");
    assert_eq!(parsed.draft.spec.endpoint().port, 443);
    assert!(
        parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_reality_inferred")
    );
}
