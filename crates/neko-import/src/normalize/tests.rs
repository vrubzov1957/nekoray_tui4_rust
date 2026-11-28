// Tests extracted from `crates/neko-import/src/normalize.rs` (lines 1463-2001) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

/// An AnyTLS duration the engine cannot parse is dropped with a warning; a valid one is trimmed.
/// Keeping the bad value would stop the whole sing-box config from loading (`ADR-0258`).
#[test]
fn anytls_durations_are_kept_only_when_the_runtime_can_read_them() {
    let mut warnings = Vec::new();
    let mut good = Some(" 30s ".to_owned());
    normalize_duration_field(&mut good, "idle_session_timeout", &mut warnings);
    assert_eq!(good.as_deref(), Some("30s"));
    assert!(warnings.is_empty());

    let mut compound = Some("1m30s".to_owned());
    normalize_duration_field(&mut compound, "idle_session_timeout", &mut warnings);
    assert_eq!(compound, None);
    assert_eq!(
        warnings.last().map(|w| w.code.as_str()),
        Some("warn_anytls_duration")
    );

    let mut negative = Some("-5s".to_owned());
    normalize_duration_field(&mut negative, "idle_session_timeout", &mut warnings);
    assert_eq!(negative, None);
}

#[test]
fn strips_terminal_and_bidi_controls() {
    assert_eq!(terminal_safe_single_line("a\u{1b}[31m b\u{202e}c"), "a bc");
}

#[test]
fn strips_osc_and_c1_terminal_sequences() {
    assert_eq!(
        terminal_safe_single_line("safe\u{1b}]0;owned\u{7} text\u{009b}31m!"),
        "safe text!"
    );
}

#[test]
fn finish_draft_keeps_optional_canonical_uri() {
    let spec = ServerSpec::Socks(neko_domain::SocksSpec {
        endpoint: neko_domain::Endpoint {
            host: "127.0.0.1".into(),
            port: 1080,
        },
        version: SocksVersion::V5,
        username: None,
        password: None,
        source: neko_domain::SourceMeta {
            source_kind: neko_domain::SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: neko_domain::ImportFormat::Uri,
        },
    });
    let (draft, warnings) = finish_draft("local", spec).expect("finish draft");
    assert!(warnings.is_empty());
    assert_eq!(
        draft.canonical_uri.as_deref(),
        Some("socks5://127.0.0.1:1080#local")
    );
}

fn ss_spec(method: &str, plugin: Option<&str>, plugin_opts: Option<&str>) -> ServerSpec {
    ServerSpec::Shadowsocks(neko_domain::ShadowsocksSpec {
        endpoint: neko_domain::Endpoint {
            host: "ss.example".into(),
            port: 8388,
        },
        method: method.into(),
        password: neko_domain::SecretString::new("secret"),
        plugin: plugin.map(str::to_owned),
        plugin_opts: plugin_opts.map(str::to_owned),
        source: neko_domain::SourceMeta {
            source_kind: neko_domain::SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: neko_domain::ImportFormat::Uri,
        },
    })
}

#[test]
fn supported_sip003_plugin_is_normalized_without_runtime_rejection() {
    let mapped = normalize_for_sing_box(
        "ss",
        ss_spec(
            "aes-128-gcm",
            Some(" ObFs-LoCaL;obfs=http;obfs-host=cdn.example "),
            None,
        ),
    )
    .expect("normalize supported plugin");
    assert!(matches!(
        mapped.compatibility,
        RuntimeCompatibility::Supported
    ));
    let ServerSpec::Shadowsocks(spec) = mapped.spec else {
        panic!("expected Shadowsocks");
    };
    assert_eq!(spec.plugin.as_deref(), Some("obfs-local"));
    assert_eq!(
        spec.plugin_opts.as_deref(),
        Some("obfs=http;obfs-host=cdn.example")
    );
}

/// Xray's `requiresTransportSecurity`, pinned against the engine's own two matchers
/// (`infra/conf/xray.go`, `common/geodata/consts.go`).
#[test]
fn xray_needs_transport_security_outside_its_private_set() {
    for host in [
        "10.0.0.5",
        "172.16.4.2",
        "192.168.1.2",
        "127.0.0.1",
        "169.254.1.1",
        "::1",
        "fd00::1",
        "localhost",
        "myserver",
        "foo.local",
        "home.arpa",
        "printer.internal",
    ] {
        assert!(
            !super::xray_refuses_without_transport_security(host),
            "{host} is private on Xray and needs no TLS"
        );
    }
    for host in [
        "203.0.113.10",
        "8.8.8.8",
        "2001:4860:4860::8888",
        "cdn.example.com",
        "a.b",
        "my_server",
    ] {
        assert!(
            super::xray_refuses_without_transport_security(host),
            "{host} is outside Xray's private set and needs TLS"
        );
    }
    // The engine lowercases and strips a trailing dot before matching.
    assert!(!super::xray_refuses_without_transport_security(
        "LOCALHOST."
    ));
    assert!(super::xray_refuses_without_transport_security(
        "CDN.Example.COM."
    ));
}

/// No pinned engine runs an unknown SIP003 plugin, and Xray has no SIP003 field at all, so the
/// node is dropped at import rather than stored as a row that can only fail (`ADR-0244`).
#[test]
fn an_unknown_sip003_plugin_is_dropped_at_import() {
    let error = normalize_for_sing_box(
        "ss",
        ss_spec("aes-128-gcm", Some("mystery-plugin;mode=test"), None),
    )
    .expect_err("no pinned engine runs this plugin");
    assert!(error.contains("mystery-plugin"), "{error}");
}

/// The reported link: `plugin=simple-obfs;obfs=http;obfs-host=…`.
///
/// `simple-obfs` is the *project* whose SIP003 executable is `obfs-local`, so this is an ordinary
/// server — and it was being reported as `sing-box • unsupported • shadowsocks_sip003_plugin`,
/// which is a claim about the runtime made on the strength of a spelling.
#[test]
fn a_simple_obfs_alias_is_translated_rather_than_rejected() {
    for alias in ["simple-obfs", "Simple-Obfs", "obfs", "obfs-local"] {
        let mapped = normalize_for_sing_box(
            "ss",
            ss_spec(
                "aes-128-gcm",
                Some(&format!("{alias};obfs=http;obfs-host=cdn.example")),
                None,
            ),
        )
        .expect("normalize alias");
        assert!(
            matches!(mapped.compatibility, RuntimeCompatibility::Supported),
            "{alias} must be runnable, not reported as unsupported"
        );
        let ServerSpec::Shadowsocks(spec) = mapped.spec else {
            panic!("expected Shadowsocks");
        };
        assert_eq!(
            spec.plugin.as_deref(),
            Some("obfs-local"),
            "{alias} is the same binary and must be stored under its SIP003 name"
        );
        assert_eq!(
            spec.plugin_opts.as_deref(),
            Some("obfs=http;obfs-host=cdn.example")
        );
    }
}

/// The other half of the report: a value that is percent-encoded **twice**, so its separators are
/// still `%3b` after the one decode `parse_ss` performs. Without the second decode the whole option
/// string became the plugin name and the server was rejected.
#[test]
fn a_double_encoded_sip003_value_is_split_after_decoding() {
    let mapped = normalize_for_sing_box(
        "ss",
        ss_spec(
            "aes-128-gcm",
            Some("v2ray-plugin%3bmode%3dwebsocket%3bpath%3d%2Fws%3bhost%3Dcdn.example%3btls"),
            None,
        ),
    )
    .expect("normalize double-encoded value");
    assert!(matches!(
        mapped.compatibility,
        RuntimeCompatibility::Supported
    ));
    let ServerSpec::Shadowsocks(spec) = mapped.spec else {
        panic!("expected Shadowsocks");
    };
    assert_eq!(spec.plugin.as_deref(), Some("v2ray-plugin"));
    assert_eq!(
        spec.plugin_opts.as_deref(),
        Some("mode=websocket;path=/ws;host=cdn.example;tls")
    );
}

/// The precision that keeps the fix from being a new bug: an option value that legitimately
/// contains a `%xx` escape is not decoded, because the value already has its `;` separator.
#[test]
fn an_ordinary_option_escape_is_left_alone() {
    let (plugin, opts) = split_shadowsocks_plugin("obfs-local;obfs=http;obfs-host=a%2Fb");
    assert_eq!(plugin, "obfs-local");
    assert_eq!(opts.as_deref(), Some("obfs=http;obfs-host=a%2Fb"));
}

/// Iteration 78 retired the one backend conflict this normalizer could report (`ADR-0210`): a
/// `chacha20-poly1305` node is the `-ietf-` AEAD under another name, so both it and its SIP003
/// plugin run on stock sing-box — and the two no longer need different engines.
#[test]
fn a_chacha_alias_with_a_sip003_plugin_is_supported() {
    let mapped = normalize_for_sing_box(
        "ss",
        ss_spec("chacha20-poly1305", Some("obfs-local"), Some("obfs=http")),
    )
    .expect("chacha alias with a plugin is an ordinary node");
    assert!(matches!(
        mapped.compatibility,
        RuntimeCompatibility::Supported
    ));
    let ServerSpec::Shadowsocks(spec) = mapped.spec else {
        panic!("expected Shadowsocks");
    };
    assert_eq!(spec.method, "chacha20-poly1305");
    assert_eq!(spec.plugin.as_deref(), Some("obfs-local"));
}

#[test]
fn stable_display_name_converts_flags_and_strips_emoji() {
    assert_eq!(
        stable_display_name("🇩🇪 Germany | 🌐 | [BL]"),
        "[DE] Germany | [BL]"
    );
    assert_eq!(
        stable_display_name("👨‍💻 Dev Server ⚡ fast"),
        "Dev Server fast"
    );
}

#[test]
fn stable_display_name_strips_rtl_runs_and_keeps_ascii() {
    assert_eq!(
        stable_display_name("🇸🇦 node مرحبا \u{202e}hidden"),
        "[SA] node hidden"
    );
    assert_eq!(normalize_name("🌐⚡"), "noname");
    assert_eq!(normalize_name("🇯🇵 🌐 ⚡"), "[JP]");
}

fn naive_spec(tls: neko_domain::TlsOptions) -> ServerSpec {
    ServerSpec::Naive(neko_domain::NaiveSpec {
        endpoint: neko_domain::Endpoint {
            host: "naive.example".into(),
            port: 443,
        },
        username: Some(neko_domain::SecretString::new("alice")),
        password: Some(neko_domain::SecretString::new("secret")),
        quic: false,
        tls,
        source: neko_domain::SourceMeta {
            source_kind: neko_domain::SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: neko_domain::ImportFormat::Uri,
        },
    })
}

#[test]
fn naive_tls_is_enabled_and_a_plain_profile_is_supported() {
    let mapped = normalize_for_sing_box("naive", naive_spec(neko_domain::TlsOptions::default()))
        .expect("normalize naive");
    assert!(matches!(
        mapped.compatibility,
        RuntimeCompatibility::Supported
    ));
    let ServerSpec::Naive(spec) = mapped.spec else {
        panic!("expected Naive");
    };
    assert_eq!(spec.tls.mode, TlsMode::Tls);
    assert!(
        mapped
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_naive_tls")
    );
}

/// `ADR-0244`: a naive node must be **made runnable**, not stored as a row that can only fail.
///
/// A client preference cronet has no field for (`allowInsecure`, `alpn`, a uTLS fingerprint) is
/// dropped with a warning and the node runs. The two that are security decisions with no
/// expression in any pinned engine — REALITY and a certificate pin — are refused at import.
#[test]
fn naive_tls_preferences_are_dropped_and_the_node_stays_runnable() {
    for tls in [
        neko_domain::TlsOptions {
            mode: TlsMode::Tls,
            allow_insecure: true,
            ..neko_domain::TlsOptions::default()
        },
        neko_domain::TlsOptions {
            mode: TlsMode::Tls,
            alpn: vec!["h2".into()],
            ..neko_domain::TlsOptions::default()
        },
        neko_domain::TlsOptions {
            mode: TlsMode::Tls,
            utls_fingerprint: Some("chrome".into()),
            ..neko_domain::TlsOptions::default()
        },
    ] {
        let mapped = normalize_for_sing_box("naive", naive_spec(tls.clone()))
            .expect("a droppable preference still yields a node");
        assert!(
            matches!(mapped.compatibility, RuntimeCompatibility::Supported),
            "expected a runnable node for {tls:?}"
        );
        assert!(
            mapped
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_naive_tls_fields"),
            "the drop is reported: {tls:?}"
        );
        let ServerSpec::Naive(spec) = mapped.spec else {
            panic!("expected Naive");
        };
        assert!(!spec.tls.allow_insecure);
        assert!(spec.tls.alpn.is_empty());
        assert!(spec.tls.utls_fingerprint.is_none());
    }
}

#[test]
fn naive_reality_and_a_certificate_pin_are_dropped_at_import() {
    for tls in [
        neko_domain::TlsOptions {
            mode: TlsMode::Reality,
            reality: Some(neko_domain::RealityOptions {
                public_key: "0123456789abcdef".into(),
                short_id: None,
            }),
            ..neko_domain::TlsOptions::default()
        },
        neko_domain::TlsOptions {
            mode: TlsMode::Tls,
            certificate_pin_sha256: Some("AAAA".into()),
            ..neko_domain::TlsOptions::default()
        },
    ] {
        assert!(
            normalize_for_sing_box("naive", naive_spec(tls.clone())).is_err(),
            "no pinned engine can express {tls:?}"
        );
    }
}

#[test]
fn naive_credentials_must_be_present_together() {
    let mut spec = naive_spec(neko_domain::TlsOptions::default());
    let ServerSpec::Naive(naive) = &mut spec else {
        unreachable!()
    };
    naive.password = None;
    assert!(normalize_for_sing_box("naive", spec).is_err());
}

#[test]
fn trims_endpoint_brackets_and_whitespace() {
    let mut spec = ServerSpec::Socks(neko_domain::SocksSpec {
        endpoint: neko_domain::Endpoint {
            host: "  [2001:db8::1]  ".into(),
            port: 1080,
        },
        version: SocksVersion::V5,
        username: None,
        password: None,
        source: neko_domain::SourceMeta {
            source_kind: neko_domain::SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: neko_domain::ImportFormat::Uri,
        },
    });
    let mapped = normalize_for_sing_box("x", spec.clone()).expect("normalize");
    assert_eq!(mapped.spec.endpoint().host, "2001:db8::1");
    if let ServerSpec::Socks(v) = &mut spec {
        v.endpoint.host.clear();
    }
    assert!(normalize_for_sing_box("x", spec).is_err());
}

fn vless_spec(flow: Option<&str>, transport: Transport, tls: TlsMode) -> ServerSpec {
    ServerSpec::Vless(neko_domain::VlessSpec {
        endpoint: neko_domain::Endpoint {
            host: "example.com".into(),
            port: 443,
        },
        uuid: neko_domain::SecretString::new("00000000-0000-0000-0000-000000000001"),
        flow: flow.map(str::to_owned),
        encryption: None,
        transport,
        tls: neko_domain::TlsOptions {
            mode: tls,
            reality: (tls == TlsMode::Reality).then_some(neko_domain::RealityOptions {
                public_key: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into(),
                short_id: None,
            }),
            ..neko_domain::TlsOptions::default()
        },
        packet_encoding: None,
        source: neko_domain::SourceMeta {
            source_kind: neko_domain::SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: neko_domain::ImportFormat::Uri,
        },
    })
}

/// Vision needs the TLS conn itself, not a transport wrapper. Both engines reject the
/// combination at dial time, so the importer refuses the link instead of writing a row that can
/// never connect (`ADR-0226`).
#[test]
fn a_vision_flow_is_refused_on_a_transport_it_cannot_use() {
    let xhttp = vless_spec(
        Some("xtls-rprx-vision"),
        Transport::Xhttp {
            path: "/".into(),
            host: None,
            mode: neko_domain::XhttpMode::default(),
            extra: None,
        },
        TlsMode::Tls,
    );
    let error = normalize_for_sing_box("x", xhttp).expect_err("vision over xhttp cannot connect");
    assert!(error.contains("xhttp"), "{error}");

    let grpc = vless_spec(
        Some("xtls-rprx-vision"),
        Transport::Grpc {
            service_name: String::new(),
        },
        TlsMode::Reality,
    );
    let error = normalize_for_sing_box("x", grpc).expect_err("vision over gRPC cannot connect");
    assert!(error.contains("grpc"), "{error}");

    let http = vless_spec(
        Some("xtls-rprx-vision"),
        Transport::Http {
            path: Some("/".into()),
            host: None,
        },
        TlsMode::Disabled,
    );
    let error = normalize_for_sing_box("x", http).expect_err("vision over HTTP cannot connect");
    assert!(error.contains("http"), "{error}");
}

#[test]
fn a_vision_flow_also_needs_tls_or_reality_even_on_tcp() {
    let plain = vless_spec(Some("xtls-rprx-vision"), Transport::Tcp, TlsMode::Disabled);
    let error = normalize_for_sing_box("x", plain).expect_err("vision needs encryption");
    assert!(
        error.contains("TLS, REALITY or the VLESS encryption layer"),
        "{error}"
    );
}

#[test]
fn a_vision_flow_stays_on_tcp_with_tls_or_reality() {
    for mode in [TlsMode::Tls, TlsMode::Reality] {
        let mapped = normalize_for_sing_box(
            "x",
            vless_spec(Some("xtls-rprx-vision"), Transport::Tcp, mode),
        )
        .expect("vision over raw TLS is valid");
        assert!(
            matches!(&mapped.spec, ServerSpec::Vless(v) if v.flow.as_deref() == Some("xtls-rprx-vision"))
        );
    }
}

fn trojan_spec(host: &str, tls: TlsMode) -> ServerSpec {
    ServerSpec::Trojan(neko_domain::TrojanSpec {
        endpoint: neko_domain::Endpoint {
            host: host.into(),
            port: 80,
        },
        password: neko_domain::SecretString::new("secret"),
        transport: Transport::TcpHttpHeader {
            path: Some("/".into()),
            host: Some("cdn.example.com".into()),
        },
        tls: neko_domain::TlsOptions {
            mode: tls,
            ..neko_domain::TlsOptions::default()
        },
        source: neko_domain::SourceMeta {
            source_kind: neko_domain::SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: neko_domain::ImportFormat::Uri,
        },
    })
}

/// Xray refuses a plaintext Trojan on an address outside its private set, and neither sing-box
/// build speaks the Xray-only transport. A structured import (an Xray JSON profile) can still
/// produce this shape, so the same drop-at-import rule applies as for VLESS (`ADR-0244`).
#[test]
fn a_plaintext_trojan_with_an_xray_only_transport_is_dropped_outside_the_private_set() {
    assert!(
        normalize_for_sing_box("t", trojan_spec("cdn.example.com", TlsMode::Disabled)).is_err(),
        "Xray refuses a plaintext Trojan on a public domain, and no other engine has the transport"
    );
    assert!(
        normalize_for_sing_box("t", trojan_spec("10.0.0.5", TlsMode::Disabled)).is_ok(),
        "a private address is in Xray's set and runs"
    );
    assert!(
        normalize_for_sing_box("t", trojan_spec("cdn.example.com", TlsMode::Tls)).is_ok(),
        "Trojan over TLS is what the protocol expects"
    );
}
