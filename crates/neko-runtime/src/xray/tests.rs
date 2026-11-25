// Tests extracted from `crates/neko-runtime/src/xray/mod.rs` (lines 763-988) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::{
    EchConfig, ImportFormat, SecretString, SourceKind, SourceMeta, TlsOptions, VlessSpec,
};

fn source() -> SourceMeta {
    SourceMeta {
        source_kind: SourceKind::Manual,
        source_name: None,
        imported_at_ms: 0,
        original_format: ImportFormat::Uri,
    }
}

#[test]
fn xray_vless_config_uses_loopback_socks_sidecar() {
    let spec = ServerSpec::Vless(VlessSpec {
        endpoint: Endpoint {
            host: "example.com".into(),
            port: 443,
        },
        uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
        flow: Some("xtls-rprx-vision-udp443".into()),
        encryption: None,
        transport: Transport::Tcp,
        tls: TlsOptions::default(),
        packet_encoding: None,
        source: source(),
    });
    let config = generate_config(&spec, 10809, None).unwrap();
    assert_eq!(config["inbounds"][0]["listen"], "127.0.0.1");
    assert_eq!(config["inbounds"][0]["port"], 10809);
    assert_eq!(config["outbounds"][0]["protocol"], "vless");
    assert_eq!(
        config["outbounds"][0]["settings"]["flow"],
        "xtls-rprx-vision-udp443"
    );
}

/// A TLS VLESS node, with the two knobs that decide the TLS block.
fn tls_vless(allow_insecure: bool) -> ServerSpec {
    ServerSpec::Vless(VlessSpec {
        endpoint: Endpoint {
            host: "example.com".into(),
            port: 443,
        },
        uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
        flow: None,
        encryption: None,
        transport: Transport::Tcp,
        tls: TlsOptions {
            mode: TlsMode::Tls,
            server_name: Some("example.com".into()),
            alpn: vec!["h2".into(), "http/1.1".into()],
            allow_insecure,
            ..TlsOptions::default()
        },
        packet_encoding: None,
        source: source(),
    })
}

/// The key Xray 26 removed must never be written — **not even as `false`**. Measured on the
/// pinned 26.3.27: `allowInsecure: true` fails `xray run -test` with
/// `The feature "allowInsecure" has been removed and migrated to "pinnedPeerCertSha256"`, while
/// the key's absence is accepted. A `false` is tolerated today, but it is still a removed key,
/// and the engine is the authority on which spellings it will take.
#[test]
fn an_xray_tls_block_never_carries_the_removed_allow_insecure_key() {
    let config =
        generate_config(&tls_vless(false), 10809, None).expect("a verifiable node renders");
    let settings = &config["outbounds"][0]["streamSettings"];
    assert_eq!(settings["security"], "tls");
    let tls = &settings["tlsSettings"];
    assert!(
        tls.get("allowInsecure").is_none(),
        "a removed key must not be written: {tls}"
    );
    // The keys that *are* still Xray's are unaffected by the removal.
    assert_eq!(tls["serverName"], "example.com");
    assert_eq!(tls["alpn"], json!(["h2", "http/1.1"]));
}

/// A chained Xray sidecar must name its hop credentials the way Xray does — `servers[].users[]`.
///
/// This is the regression that made every `vlessx`/`trojanx` chain test fail in 0–1 ms: the hop
/// was written as `settings.auth.{user,pass}`, which Xray ignores, so its SOCKS client reached
/// the Primary's `chain-in` unauthenticated and the handshake was rejected before `test_server`
/// ran. The assertion is on the shape rather than on a rendered string, so a second spelling
/// cannot creep back in unnoticed.
#[test]
fn a_chained_xray_sidecar_names_its_hop_credentials_as_servers_users() {
    let hop = ChainHop {
        port: 7799,
        password: SecretString::new("session-secret"),
        epoch: 1,
    };
    let config =
        generate_config(&tls_vless(false), 10809, Some(&hop)).expect("a chained TLS node renders");
    // The proxy outbound dials through the hop tag, and the hop is the second outbound.
    assert_eq!(
        config["outbounds"][0]["streamSettings"]["sockopt"]["dialerProxy"],
        json!(CHAIN_HOP_TAG)
    );
    let hop_outbound = &config["outbounds"][1];
    assert_eq!(hop_outbound["protocol"], "socks");
    let server = &hop_outbound["settings"]["servers"][0];
    assert_eq!(server["address"], "127.0.0.1");
    assert_eq!(server["port"], 7799);
    assert_eq!(server["users"][0]["user"], neko_domain::CHAIN_USER);
    assert_eq!(server["users"][0]["pass"], "session-secret");
    // The ignored spelling must be absent: an `auth` object here is an unauthenticated hop.
    assert!(
        hop_outbound["settings"].get("auth").is_none(),
        "Xray does not read `settings.auth`: {hop_outbound}"
    );
}

#[test]
fn vless_encryption_is_rendered_even_without_tls() {
    let spec = ServerSpec::Vless(VlessSpec {
        endpoint: Endpoint {
            host: "enc.example".into(),
            port: 443,
        },
        uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
        flow: None,
        encryption: Some("mlkem768x25519plus.random.0rtt.AAAA".into()),
        transport: Transport::Tcp,
        tls: TlsOptions::default(),
        packet_encoding: None,
        source: source(),
    });
    let config = generate_config(&spec, 10809, None).expect("Xray 26 accepts a VLESS layer");
    let outbound = &config["outbounds"][0];
    assert_eq!(
        outbound["settings"]["encryption"],
        "mlkem768x25519plus.random.0rtt.AAAA"
    );
    // The layer is the node's security; `security=none` is allowed beside it.
    assert_eq!(outbound["streamSettings"]["security"], "none");
}

#[test]
fn ech_is_the_base64_list_xray_reads() {
    let mut spec = tls_vless(false);
    let ServerSpec::Vless(v) = &mut spec else {
        unreachable!()
    };
    v.tls.ech = Some(EchConfig {
        config_list: Some("AHn+DQB1AA==".into()),
    });
    let config = generate_config(&spec, 10809, None).expect("Xray accepts echConfigList");
    assert_eq!(
        config["outbounds"][0]["streamSettings"]["tlsSettings"]["echConfigList"],
        "AHn+DQB1AA=="
    );
}

#[test]
fn a_tcp_http_header_is_raw_tcp_with_an_http_header_not_h2() {
    let mut spec = tls_vless(false);
    let ServerSpec::Vless(v) = &mut spec else {
        unreachable!()
    };
    v.transport = Transport::TcpHttpHeader {
        path: Some("/probe".into()),
        host: Some("cdn.example".into()),
    };
    let config = generate_config(&spec, 10809, None).expect("Xray renders the camouflage");
    let stream = &config["outbounds"][0]["streamSettings"];
    assert_eq!(stream["method"], "raw");
    assert_eq!(stream["rawSettings"]["header"]["type"], "http");
    assert_eq!(
        stream["rawSettings"]["header"]["request"]["path"],
        json!(["/probe"])
    );
    assert_eq!(
        stream["rawSettings"]["header"]["request"]["headers"]["Host"],
        json!(["cdn.example"])
    );
    // The distinct H2 transport must not appear: this node is a raw TCP stream.
    assert!(
        stream.get("network").is_none(),
        "the http transport is a different wire protocol: {stream}"
    );
}

#[test]
fn mkcp_renders_the_header_type_and_seed() {
    let mut spec = tls_vless(false);
    let ServerSpec::Vless(v) = &mut spec else {
        unreachable!()
    };
    v.transport = Transport::Mkcp {
        header_type: Some("srtp".into()),
        seed: Some("seed".into()),
    };
    let config = generate_config(&spec, 10809, None).expect("Xray renders mKCP");
    let stream = &config["outbounds"][0]["streamSettings"];
    assert_eq!(stream["method"], "kcp");
    assert_eq!(stream["kcpSettings"]["header"]["type"], "srtp");
    assert_eq!(stream["kcpSettings"]["seed"], "seed");
}

/// `allowInsecure` has no Xray equivalent, so it is **dropped** and the node still renders
/// (`ADR-0244`'s client-preference rule).
///
/// The alternative — refusing the node — made every `allowInsecure=1` row that only Xray can
/// speak (`tcp` + `headerType=http`) permanently red for a preference the engine removed. What
/// must survive is the part the engine cares about: the removed key is not written, so the
/// config starts, and verification is the engine's default.
#[test]
fn an_insecure_xray_node_renders_with_verification_on_and_without_the_removed_key() {
    let config = generate_config(&tls_vless(true), 10809, None)
        .expect("a node that asks to skip verification still renders");
    let tls = &config["outbounds"][0]["streamSettings"]["tlsSettings"];
    assert!(
        tls.get("allowInsecure").is_none(),
        "a removed key must not be written: {tls}"
    );
    assert_eq!(tls["serverName"], "example.com");
}
