// Tests extracted from `crates/neko-import/src/lib.rs` (lines 581-1227) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
fn source() -> SourceMeta {
    SourceMeta {
        source_kind: neko_domain::SourceKind::Manual,
        source_name: None,
        imported_at_ms: 0,
        original_format: ImportFormat::Mixed,
    }
}

/// The wire form Amnezia writes for a `vpn://` export: base64url(4-byte length + zlib JSON).
fn vpn_payload(value: &Value) -> String {
    use base64::{Engine as _, engine::general_purpose};
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write as _;

    let text = serde_json::to_vec(value).expect("JSON");
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&text).expect("zlib");
    let compressed = encoder.finish().expect("zlib finish");
    let mut raw = u32::try_from(text.len())
        .expect("a small fixture")
        .to_be_bytes()
        .to_vec();
    raw.extend(compressed);
    format!("vpn://{}", general_purpose::URL_SAFE_NO_PAD.encode(raw))
}
#[test]
fn mixed_text_extracts_embedded_uri() {
    let p = preview_text(
        "prefix vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#x suffix",
        source(),
        SourceLimits::default(),
    )
    .expect("preview");
    assert_eq!(p.servers.len(), 1);
}

/// `mierus://` is a normal URI, not the opaque protobuf `mieru://` form. The detector knew
/// the scheme but the candidate scanner did not, so a line the detector named `Uri` was
/// dropped as "no supported proxy entries found" before the URI parser ever saw it.
#[test]
fn mierus_share_link_reaches_the_uri_parser() {
    let input = "mierus://primary:HNOfSCJDgjBrKWpGWnyZuBC6UFqM0EX4vOVBTVzqR1w=@203.0.113.10:24443?mtu=1280&port=24443&profile=mu1&protocol=UDP#mu1";
    let p = preview_text(input, source(), SourceLimits::default()).expect("preview");
    assert_eq!(p.servers.len(), 1, "invalid={:?}", p.invalid);
    assert!(p.invalid.is_empty(), "invalid={:?}", p.invalid);
}

/// A `.conf` is a file the smart importer understands as well as JSON or a URI list. The preview
/// names the format, produces one `Wg` draft and keeps the parser's warnings.
#[test]
fn an_amneziawg_conf_previews_as_one_wgx_node() {
    let conf = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 10.99.0.2, fd00:1234:5678:9abc::2
MTU = 1280
S1 = 0
Jc = 4
Jmin = 40
Jmax = 70
H1 = 1
H2 = 2
H3 = 3
H4 = 4
I1 = <b 0xc0ffee00a1b2c3d4e5f6>

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.7:51820
";
    let preview = preview_text(conf, source(), SourceLimits::default()).expect("preview");
    assert_eq!(preview.detected_format, ImportFormat::AmneziaWg);
    assert_eq!(preview.servers.len(), 1, "{:?}", preview.invalid);
    let draft = &preview.servers[0];
    assert!(matches!(draft.spec, neko_domain::ServerSpec::Wg(_)));
    assert_eq!(
        draft.spec.endpoint().port,
        51820,
        "the node is the tunnel, not a loopback sidecar"
    );
}

/// A `.conf` whose `S` is non-zero is `AmneziaWG`, not a `WireGuard` node with junk. It imports as
/// an `Awg` draft with the field preserved — refusing it, or silently de-obfuscating it into a
/// `Wg`, would be a tunnel that looks configured and never completes a handshake (`ADR-0209`).
#[test]
fn an_awg_server_conf_previews_as_an_awg_node_with_its_obfuscation() {
    let conf = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.99.0.2
S1 = 32
H1 = 7
I1 = <b 0x00ff>

[Peer]
PublicKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
Endpoint = 192.0.2.1:51820
";
    let preview = preview_text(conf, source(), SourceLimits::default()).expect("preview");
    assert_eq!(preview.servers.len(), 1, "{:?}", preview.invalid);
    assert!(preview.invalid.is_empty(), "{:?}", preview.invalid);
    let draft = &preview.servers[0];
    match &draft.spec {
        neko_domain::ServerSpec::Awg(node) => {
            assert_eq!(node.obfuscation.s1, Some(32));
            assert_eq!(
                node.obfuscation
                    .h1
                    .as_ref()
                    .map(neko_domain::WgRange::as_str),
                Some("7")
            );
            assert_eq!(node.obfuscation.i1.as_deref(), Some("<b 0x00ff>"));
        }
        other => panic!("expected an AmneziaWG spec, got {other:?}"),
    }
}

/// The WARP acquisition path stays stricter than the importer: a node it writes into the WARP
/// group must be a Cloudflare device, so an AWG profile is refused **there** by name.
#[test]
fn the_warp_acquisition_path_still_refuses_awg_parameters() {
    let conf = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.99.0.2
S1 = 32

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
Endpoint = 198.51.100.7:2408
";
    let error = neko_domain::wgconf::parse(conf).expect_err("WARP acquisition refuses AWG");
    assert!(
        error.message.contains("AmneziaWG") || error.message.contains("S1"),
        "{error:?}"
    );
}

/// A 3.1 `vpn://` export writes its AWG client config as a JSON object under `last_config`,
/// whose `config` member is the `wg-quick` text. The buffer path must reach the same parser and
/// the same backend the `.conf` path does (`ADR-0209`).
#[test]
fn a_vpn_export_with_a_json_awg_last_config_previews_as_awg_on_lx() {
    let conf = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 10.8.1.7/32
S1 = 105
S2 = 23
S3 = 40
S4 = 12
H1 = 7
HeaderProtectionKey = <placeholder-header-protection-key>

[Peer]
PublicKey = AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.9:37330
";
    let text = vpn_payload(&serde_json::json!({
        "format_version": 2,
        "description": "awg-3.1",
        "defaultContainer": "amnezia-awg2",
        "containers": [{
            "container": "amnezia-awg2",
            "awg": {
                "port": "37330",
                "last_config": serde_json::json!({
                    "config": conf,
                    "client_ip": "10.8.1.7"
                })
                .to_string()
            }
        }]
    }));
    let preview = preview_text(&text, source(), SourceLimits::default()).expect("preview");
    assert_eq!(preview.detected_format, ImportFormat::Amnezia);
    assert_eq!(preview.servers.len(), 1, "{:?}", preview.invalid);
    let draft = &preview.servers[0];
    assert_eq!(
        draft.spec.required_backend(),
        neko_domain::RequiredBackend::SingBoxLx
    );
    let neko_domain::ServerSpec::Awg(node) = &draft.spec else {
        panic!("expected AWG");
    };
    assert_eq!(node.obfuscation.s1, Some(105));
    assert_eq!(
        node.obfuscation
            .h1
            .as_ref()
            .map(neko_domain::WgRange::as_str),
        Some("7")
    );
}

/// The same container shape with **vanilla** `WireGuard` (`S = 0`, `H = 1..4`) is a `Wg` on
/// Xray, not an AWG node on lx: the two exports differ by their fields, not by their extension.
#[test]
fn a_vpn_export_with_a_vanilla_wireguard_last_config_previews_as_wgx() {
    let conf = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 172.16.0.2/32
S1 = 0
H1 = 1
H2 = 2
H3 = 3
H4 = 4
Jc = 4

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.7:51820
";
    let text = vpn_payload(&serde_json::json!({
        "format_version": 1,
        "defaultContainer": "amnezia-awg2",
        "containers": [{
            "container": "amnezia-awg2",
            "awg": { "port": "51820", "last_config": conf }
        }]
    }));
    let preview = preview_text(&text, source(), SourceLimits::default()).expect("preview");
    assert_eq!(preview.servers.len(), 1, "{:?}", preview.invalid);
    let draft = &preview.servers[0];
    assert!(matches!(draft.spec, neko_domain::ServerSpec::Wg(_)));
    assert_ne!(
        draft.spec.required_backend(),
        neko_domain::RequiredBackend::SingBoxLx
    );
}

/// A `vpn://` export may carry an **Xray** connection instead of a `WireGuard` one. The container
/// is selected by which side has a `last_config`, not by the file's extension: a VLESS/REALITY
/// outbound must preview as a `Vless` node (the backend then follows its own fields).
#[test]
fn a_vpn_export_with_an_xray_last_config_previews_as_its_outbound() {
    let xray = serde_json::json!({
        "outbounds": [{
            "protocol": "vless",
            "settings": { "vnext": [{
                "address": "example.com",
                "port": 443,
                "users": [{ "id": "00000000-0000-4000-8000-000000000001" }]
            }]},
            "streamSettings": {
                "network": "tcp",
                "security": "reality",
                "realitySettings": {
                    "fingerprint": "chrome",
                    "publicKey": "cHVibGljLWtleS1wbGFjZWhvbGRlcg",
                    "serverName": "www.example.com",
                    "shortId": "5e8d7042c78a8a41"
                }
            }
        }]
    });
    let text = vpn_payload(&serde_json::json!({
        "format_version": 1,
        "description": "xray-export",
        "defaultContainer": "amnezia-xray",
        "containers": [{
            "container": "amnezia-xray",
            "xray": { "port": "443", "last_config": xray.to_string() }
        }]
    }));
    let preview = preview_text(&text, source(), SourceLimits::default()).expect("preview");
    assert_eq!(preview.detected_format, ImportFormat::Amnezia);
    assert_eq!(preview.servers.len(), 1, "{:?}", preview.invalid);
    assert!(matches!(
        preview.servers[0].spec,
        neko_domain::ServerSpec::Vless(_)
    ));
    assert_ne!(
        preview.servers[0].spec.required_backend(),
        neko_domain::RequiredBackend::SingBoxLx
    );
}

/// A `zapret://` link handed to the *server* importer is routed out with a warning rather than
/// a parse error: the caller picked the wrong pipeline, and saying so plainly is more useful
/// than a complaint about a missing proxy scheme (handbook §14.1).
#[test]
fn a_zapret_link_is_reported_as_a_strategy_rather_than_a_broken_proxy() {
    let link =
        crate::zapret::codec::encode(&crate::zapret::test_support::spec_fixture()).expect("encode");
    let preview = preview_text(&link, source(), SourceLimits::default()).expect("preview");
    assert!(preview.servers.is_empty());
    assert_eq!(preview.detected_format, ImportFormat::Zapret);
    assert!(
        preview
            .warnings
            .iter()
            .any(|warning| warning.code == "zapret_strategy_not_a_server")
    );
    assert!(
        preview.invalid.is_empty(),
        "a strategy is not an invalid proxy entry"
    );
}

#[test]
fn malformed_json_falls_back_to_embedded_uri_recovery() {
    let input = r#"{"broken": [ prefix vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#x suffix"#;
    let preview = preview_text(input, source(), SourceLimits::default()).expect("preview");
    assert_eq!(preview.servers.len(), 1);
    assert!(
        preview
            .warnings
            .iter()
            .any(|warning| warning.code == "json_parse_fallback")
    );
}

#[test]
fn xray_required_vless_semantics_survive_import_classification() {
    let preview = preview_text(
            "vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls&flow=xtls-rprx-vision-udp443#xray-flow",
            source(),
            SourceLimits::default(),
        )
        .expect("xray preview");
    assert_eq!(preview.servers.len(), 1);
    assert_eq!(
        preview.servers[0].spec.required_backend(),
        neko_domain::RequiredBackend::Xray
    );
    assert!(preview.servers[0].compatibility.is_supported());
}

#[test]
fn leading_uri_line_preserves_spaces_in_fragment_name() {
    let uri =
        "vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#Field Node Name";
    let candidates = extract_candidates(uri);
    assert_eq!(candidates, vec![uri.to_owned()]);
}

#[test]
fn leading_uri_line_trims_trailing_wrapper_punctuation() {
    let candidates = extract_candidates(
        "  vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#Node Name;  ",
    );
    assert_eq!(
        candidates,
        vec![
            "vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#Node Name"
                .to_owned(),
        ]
    );
}

#[test]
fn vless_candidate_is_not_split_by_embedded_ss_scheme_suffix() {
    let candidates = extract_candidates(
        "prefix vless://00000000-0000-0000-0000-000000000001@example.com:443?security=tls#x suffix",
    );
    assert_eq!(candidates.len(), 1);
    assert!(candidates[0].starts_with("vless://"));
}

#[test]
fn malformed_wireguard_is_reported_instead_of_silently_ignored() {
    // WireGuard is imported as `Wg` now (badge `WGx`), so the refusal is about the missing device
    // material, not about the scheme.
    let preview = preview_text(
        "wireguard://example.invalid/config",
        source(),
        SourceLimits::default(),
    )
    .expect("preview");
    assert_eq!(preview.servers.len(), 0);
    assert_eq!(preview.invalid.len(), 1);
    assert!(
        preview.invalid[0]
            .message
            .contains("private key is missing"),
        "{}",
        preview.invalid[0].message
    );
}
#[test]
fn legacy_nekotui_json_server_is_mapped() {
    let input = r#"{"app":"nekotui","schema":"nekotui.config","version":1,"groups":[{"name":"legacy","servers":[{"name":"old","type":"vless","address":"example.com","port":443,"uuid":"00000000-0000-0000-0000-000000000001","network":"websocket","security":"tls","sni":"example.com","path":"/ws"}]}]}"#;
    let preview = preview_text(input, source(), SourceLimits::default()).expect("legacy preview");
    assert_eq!(preview.servers.len(), 1);
    assert!(
        preview
            .warnings
            .iter()
            .any(|warning| warning.code == "legacy_nekotui_json_mapped")
    );
    assert_eq!(preview.servers[0].name, "old");
}

fn fixture(name: &str) -> String {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/import")
        .join(name)
        .join("input.txt");
    std::fs::read_to_string(root).expect("fixture")
}

#[test]
fn compatibility_fixture_corpus_maps_supported_shapes() {
    let cases = [
        ("vless-reality-ws", 1usize, 0usize),
        ("clash-mihomo", 2, 0),
        ("singbox-json", 2, 0),
        ("xray-json", 1, 0),
        ("nested-base64", 1, 0),
        ("vless-opaque-base64", 1, 0),
        ("malformed-partial", 2, 1),
        ("aggregator-artifacts", 11, 2),
        ("latin1-mojibake", 40, 0),
    ];
    for (name, valid, invalid) in cases {
        let preview = preview_text(&fixture(name), source(), SourceLimits::default())
            .unwrap_or_else(|error| panic!("{name}: {}", error.message));
        assert_eq!(preview.servers.len(), valid, "valid count for {name}");
        assert_eq!(preview.invalid.len(), invalid, "invalid count for {name}");
    }
}

/// Subscription aggregators mangle share links in a handful of repeatable ways. Every shape in
/// this fixture was observed in a real multi-megabyte subscription dump, and each one must be
/// repaired rather than rejected — except the two whose intent is genuinely unrecoverable.
#[test]
fn aggregator_artifacts_are_repaired_instead_of_rejected() {
    let preview = preview_text(
        &fixture("aggregator-artifacts"),
        source(),
        SourceLimits::default(),
    )
    .expect("aggregator preview");
    assert_eq!(preview.found, 13);
    assert_eq!(preview.servers.len(), 11);
    assert_eq!(preview.invalid.len(), 2);

    for code in ["repair_html_entities", "repair_scheme_mislabel"] {
        assert!(
            preview.warnings.iter().any(|warning| warning.code == code),
            "missing warning {code}"
        );
    }

    // A channel tag glued onto the transport value must not change the transport.
    assert_eq!(
        transport_of(&preview, "CA-29052"),
        Some(neko_domain::Transport::Tcp)
    );
    assert_eq!(
        transport_of(&preview, "AM-17"),
        Some(neko_domain::Transport::Tcp)
    );
    assert_eq!(
        transport_of(&preview, "CO-116"),
        Some(neko_domain::Transport::Tcp)
    );
    assert!(matches!(
        transport_of(&preview, "EE-589"),
        Some(neko_domain::Transport::WebSocket { .. })
    ));

    // XHTTP is preserved as a typed transport and classified onto the `sing-box-lx` sidecar
    // instead of being rejected, because stock sing-box cannot carry it.
    let xhttp = preview
        .servers
        .iter()
        .find(|server| server.name.ends_with("LV-1247"))
        .expect("xhttp node");
    let neko_domain::ServerSpec::Vless(spec) = &xhttp.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(
        spec.transport,
        neko_domain::Transport::Xhttp {
            path: "/SecondPart".into(),
            host: None,
            mode: neko_domain::XhttpMode::Auto,
            extra: None,
        }
    );
    assert_eq!(
        xhttp.spec.required_backend(),
        neko_domain::RequiredBackend::SingBoxLx
    );

    // `&amp;` hides `pbk=`, which used to be reported as a missing Reality public key.
    let reality = preview
        .servers
        .iter()
        .find(|server| server.name.ends_with("LV-1332"))
        .expect("reality node");
    let neko_domain::ServerSpec::Vless(spec) = &reality.spec else {
        panic!("expected VLESS");
    };
    assert_eq!(spec.tls.mode, neko_domain::TlsMode::Reality);
    assert!(
        spec.tls
            .reality
            .as_ref()
            .is_some_and(|reality| !reality.public_key.is_empty())
    );

    // A VLESS link mislabeled `ss://` must come back as VLESS, not as a Shadowsocks node.
    let relabeled = preview
        .servers
        .iter()
        .find(|server| server.name.ends_with("SE-1893"))
        .expect("relabeled node");
    assert!(matches!(relabeled.spec, neko_domain::ServerSpec::Vless(_)));

    let reasons: Vec<&str> = preview
        .invalid
        .iter()
        .map(|entry| entry.message.as_str())
        .collect();
    assert!(
        reasons
            .iter()
            .any(|reason| reason.contains("must be a UUID"))
    );
    assert!(
        reasons
            .iter()
            .any(|reason| reason.contains("Reality public key is missing"))
    );
}

/// A provider that pipes UTF-8 through a single-byte decoder bakes the damage into the file:
/// every byte of a multi-byte sequence survives as a `U+00xx` character. A real 1.32 M character
/// subscription arrived this way with 2,366 C1 controls inside its display names and was refused
/// as binary. The fixture reproduces the shape end to end: the decode stage must restore the
/// runs, the sanitizer must still catch the one run that cannot be restored, and every entry
/// must survive.
#[test]
fn latin1_mojibake_is_restored_before_the_control_census() {
    let raw = fixture("latin1-mojibake");
    let decoded = crate::source::decode_text_bytes(raw.as_bytes(), SourceLimits::default())
        .expect("the mojibake fixture must decode instead of being refused as binary");
    assert_eq!(decoded.encoding, "utf-8");
    assert!(decoded.repaired_mojibake > 0);
    assert_eq!(decoded.sanitized_controls, 1);

    let preview = preview_text(&decoded.text, source(), SourceLimits::default())
        .expect("the restored fixture must preview");
    assert_eq!(preview.found, 40);
    assert_eq!(preview.servers.len(), 40);
    assert!(preview.invalid.is_empty());

    // The flag emoji that a single-byte decoder had turned into eight latin-1 characters is
    // restored to the two regional-indicator code points it was written as. `normalize_name`
    // collapses such a pair into `[RU]`, which is only reachable if the repair ran first —
    // the mojibake characters are not regional indicators and would have passed through as
    // literal `ð`/C1 noise instead.
    let restored = preview
        .servers
        .iter()
        .find(|server| server.name.contains("synthetic-00"))
        .expect("first fixture node");
    assert!(
        restored.name.starts_with("[RU]"),
        "unexpected restored name: {:?}",
        restored.name
    );

    // The one run that does not re-validate as UTF-8 is left to the sanitizer rather than
    // guessed at, and the node is still importable.
    let damaged = preview
        .servers
        .iter()
        .find(|server| server.name.contains("synthetic-38"))
        .expect("damaged fixture node");
    assert!(damaged.name.contains('\u{FFFD}'));
}

fn transport_of(preview: &ImportPreview, name_suffix: &str) -> Option<neko_domain::Transport> {
    let server = preview
        .servers
        .iter()
        .find(|server| server.name.ends_with(name_suffix))?;
    match &server.spec {
        neko_domain::ServerSpec::Vless(spec) => Some(spec.transport.clone()),
        neko_domain::ServerSpec::Vmess(spec) => Some(spec.transport.clone()),
        neko_domain::ServerSpec::Trojan(spec) => Some(spec.transport.clone()),
        _ => None,
    }
}

#[test]
fn reality_fixture_applies_alias_repairs_without_guessing_unknown_transport() {
    let preview = preview_text(
        &fixture("vless-reality-ws"),
        source(),
        SourceLimits::default(),
    )
    .expect("reality preview");
    assert!(
        preview
            .warnings
            .iter()
            .any(|warning| warning.code == "repair_fingerprint_randomized")
    );
    let neko_domain::ServerSpec::Vless(vless) = &preview.servers[0].spec else {
        panic!("expected VLESS");
    };
    assert_eq!(vless.endpoint.port, 443);
    assert_eq!(vless.tls.utls_fingerprint.as_deref(), Some("random"));
    assert_eq!(
        vless
            .tls
            .reality
            .as_ref()
            .and_then(|r| r.short_id.as_deref()),
        Some("0a0b")
    );
    assert!(matches!(
        vless.transport,
        neko_domain::Transport::WebSocket { .. }
    ));
}

#[test]
fn supported_shadowsocks_plugin_is_runtime_compatible() {
    let preview = preview_text(&fixture("clash-mihomo"), source(), SourceLimits::default())
        .expect("clash preview");
    let plugin = preview
        .servers
        .iter()
        .find(|server| server.name == "clash-ss-plugin")
        .expect("plugin server");
    assert!(matches!(
        plugin.compatibility,
        neko_domain::RuntimeCompatibility::Supported
    ));
    let neko_domain::ServerSpec::Shadowsocks(spec) = &plugin.spec else {
        panic!("expected Shadowsocks");
    };
    assert_eq!(spec.plugin.as_deref(), Some("v2ray-plugin"));
    assert_eq!(spec.plugin_opts.as_deref(), Some("mode=websocket"));
}

/// The drift that broke the AnyTLS import cannot come back silently: every scheme the detector
/// classifies as a URI must also be a candidate the scanner hands to the parser (`ADR-0257`).
#[test]
fn every_scheme_the_detector_knows_is_a_candidate() {
    for scheme in crate::detector::URI_SCHEMES {
        let line = format!("{scheme}example.invalid");
        assert!(
            super::has_known_scheme(&line),
            "the detector knows {scheme} but the candidate scanner does not"
        );
    }
}

/// A pasted vpnctl AnyTLS-over-Reality link reaches the URI parser through the candidate scanner.
/// On the base commit the scanner's private scheme list lacked `anytls://`, so the detector named
/// the paste `Uri` and the pipeline then reported "no supported proxy entries found" (`ADR-0257`).
#[test]
fn a_vpnctl_anytls_reality_link_survives_the_candidate_stage() {
    let link = "anytls://c2VjcmV0LXBhc3N3b3Jk@203.0.113.10:10443?security=reality&sni=cdn.example&fp=firefox&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=0123456789abcdef&min_idle_session=2&idle_session_check_interval=30s&idle_session_timeout=30s#atls1";
    let preview = preview_text(link, source(), SourceLimits::default()).expect("preview");
    assert!(
        preview.invalid.is_empty(),
        "the link was rejected: {:?}",
        preview.invalid
    );
    assert_eq!(preview.servers.len(), 1);
    let neko_domain::ServerSpec::AnyTls(spec) = &preview.servers[0].spec else {
        panic!("expected AnyTLS");
    };
    assert_eq!(spec.tls.mode, neko_domain::TlsMode::Reality);
    assert_eq!(spec.min_idle_session, Some(2));
}

/// The same single-list defect hid the `naive` family: the detector knew `naive+https://`, the
/// candidate scanner did not.
#[test]
fn a_naive_link_survives_the_candidate_stage() {
    let preview = preview_text(
        "naive+https://alice:secret@naive.example:443#n",
        source(),
        SourceLimits::default(),
    )
    .expect("preview");
    assert!(
        preview.invalid.is_empty(),
        "the link was rejected: {:?}",
        preview.invalid
    );
    assert_eq!(preview.servers.len(), 1);
}
