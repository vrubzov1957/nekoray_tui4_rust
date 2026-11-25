// Tests extracted from `crates/neko-domain/src/server.rs` (lines 1380-1580) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::{
    Endpoint, Hysteria2Spec, ImportFormat, RequiredBackend, SecretString, ServerSpec,
    ShadowsocksSpec, SourceKind, SourceMeta, TestStatus, TlsMode, TlsOptions, Transport, VlessSpec,
    VmessSpec, XhttpMode,
};

#[test]
fn reachable_is_a_first_class_non_destructive_status() {
    assert!(!TestStatus::Reachable.is_definitively_unavailable());
    assert!(!TestStatus::Error.is_definitively_unavailable());
    assert!(TestStatus::Unavailable.is_definitively_unavailable());
}

fn source() -> SourceMeta {
    SourceMeta {
        source_kind: SourceKind::Manual,
        source_name: None,
        imported_at_ms: 0,
        original_format: ImportFormat::Uri,
    }
}

#[test]
fn xray_classifier_is_semantic_and_defaults_to_sing_box() {
    let ordinary = ServerSpec::Vless(VlessSpec {
        endpoint: Endpoint {
            host: "example.com".into(),
            port: 443,
        },
        uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
        flow: Some("xtls-rprx-vision".into()),
        encryption: None,
        transport: Transport::Tcp,
        tls: TlsOptions {
            mode: TlsMode::Reality,
            ..TlsOptions::default()
        },
        packet_encoding: None,
        source: source(),
    });
    assert_eq!(ordinary.required_backend(), RequiredBackend::SingBox);

    let mut xray = ordinary.clone();
    let ServerSpec::Vless(vless) = &mut xray else {
        unreachable!()
    };
    vless.flow = Some("xtls-rprx-vision-udp443".into());
    assert_eq!(xray.required_backend(), RequiredBackend::Xray);

    // XHTTP has no stock sing-box equivalent. Since `ADR-0212` it selects `sing-box-lx`, which
    // renders every mode over TLS, REALITY and h2c — the engine that can start the no-TLS rows
    // Xray 26 refuses.
    let mut xhttp = ordinary.clone();
    let ServerSpec::Vless(vless) = &mut xhttp else {
        unreachable!()
    };
    vless.transport = Transport::Xhttp {
        path: "/assets/v1/sync".into(),
        host: None,
        mode: XhttpMode::Auto,
        extra: None,
    };
    assert_eq!(xhttp.required_backend(), RequiredBackend::SingBoxLx);
    // The classifier keys off the transport, not off the protocol, so a VMess or Trojan node
    // carrying XHTTP is routed the same way.
    let vmess_xhttp = ServerSpec::Vmess(VmessSpec {
        endpoint: Endpoint {
            host: "example.com".into(),
            port: 443,
        },
        uuid: SecretString::new("00000000-0000-0000-0000-000000000002"),
        alter_id: 0,
        security: None,
        transport: Transport::Xhttp {
            path: "/".into(),
            host: Some("cdn.example.com".into()),
            mode: XhttpMode::StreamOne,
            extra: None,
        },
        tls: TlsOptions {
            mode: TlsMode::Tls,
            ..TlsOptions::default()
        },
        source: source(),
    });
    assert_eq!(vmess_xhttp.required_backend(), RequiredBackend::SingBoxLx);

    // An Xray-only feature outranks the transport: lx has no `vision-udp443` flow and no
    // `unsafe` ClientHello, so those rows keep Xray even when they also carry XHTTP.
    let mut vision = xhttp.clone();
    let ServerSpec::Vless(vless) = &mut vision else {
        unreachable!()
    };
    vless.flow = Some("xtls-rprx-vision-udp443".into());
    assert_eq!(vision.required_backend(), RequiredBackend::Xray);
    let mut unsafe_hello = xhttp.clone();
    let ServerSpec::Vless(vless) = &mut unsafe_hello else {
        unreachable!()
    };
    vless.tls.utls_fingerprint = Some("unsafe".into());
    assert_eq!(unsafe_hello.required_backend(), RequiredBackend::Xray);

    // The `chacha20-poly1305` spelling is the `-ietf-` AEAD under Xray's name for it, so a
    // Shadowsocks node never needs the Xray sidecar (`ADR-0210`).
    let chacha_ss = ServerSpec::Shadowsocks(ShadowsocksSpec {
        endpoint: Endpoint {
            host: "example.com".into(),
            port: 8388,
        },
        method: "chacha20-poly1305".into(),
        password: SecretString::new("secret"),
        plugin: None,
        plugin_opts: None,
        source: source(),
    });
    assert_eq!(chacha_ss.required_backend(), RequiredBackend::SingBox);
    assert_eq!(
        crate::sing_box_shadowsocks_method("chacha20-poly1305").as_deref(),
        Some("chacha20-ietf-poly1305")
    );

    let plain_hy2 = ServerSpec::Hysteria2(Hysteria2Spec {
        endpoint: Endpoint {
            host: "example.com".into(),
            port: 443,
        },
        password: SecretString::new("secret"),
        tls: TlsOptions {
            mode: TlsMode::Tls,
            utls_fingerprint: Some("unsafe".into()),
            ..TlsOptions::default()
        },
        obfs: None,
        obfs_password: None,
        up_mbps: None,
        down_mbps: None,
        server_ports: Vec::new(),
        hop_interval: None,
        source: source(),
    });
    assert_eq!(plain_hy2.required_backend(), RequiredBackend::SingBox);
}

/// The migration predicate is the engine's own refusal, not a second classifier (`ADR-0213`).
///
/// Xray 26.10.31 refuses a VLESS outbound with no TLS layer; the same shape on `VMess` validates.
/// A row's stored engine only changes when this answers `false`.
#[test]
fn xray_can_render_refuses_only_the_measured_vless_no_tls_case() {
    let vless = |mode: TlsMode| {
        ServerSpec::Vless(VlessSpec {
            endpoint: Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            uuid: SecretString::new("00000000-0000-0000-0000-000000000001"),
            flow: None,
            encryption: None,
            transport: Transport::Xhttp {
                path: "/".into(),
                host: None,
                mode: XhttpMode::Auto,
                extra: None,
            },
            tls: TlsOptions {
                mode,
                ..TlsOptions::default()
            },
            packet_encoding: None,
            source: source(),
        })
    };
    assert!(!vless(TlsMode::Disabled).xray_can_render());
    assert!(vless(TlsMode::Tls).xray_can_render());
    assert!(vless(TlsMode::Reality).xray_can_render());

    let vmess_node = ServerSpec::Vmess(VmessSpec {
        endpoint: Endpoint {
            host: "example.com".into(),
            port: 443,
        },
        uuid: SecretString::new("00000000-0000-0000-0000-000000000002"),
        alter_id: 0,
        security: None,
        transport: Transport::Xhttp {
            path: "/".into(),
            host: None,
            mode: XhttpMode::Auto,
            extra: None,
        },
        tls: TlsOptions::default(),
        source: source(),
    });
    assert!(
        vmess_node.xray_can_render(),
        "VMess without TLS validates on Xray"
    );
}
