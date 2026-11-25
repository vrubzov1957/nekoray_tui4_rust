// Tests extracted from `crates/neko-import/src/structured.rs` (lines 2002-2252) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use flate2::{Compression, write::ZlibEncoder};
use neko_domain::{ImportFormat, ServerSpec, SourceKind};
use std::io::Write as _;

fn source() -> SourceMeta {
    SourceMeta {
        source_kind: SourceKind::File,
        source_name: Some("amnezia_config.vpn".into()),
        imported_at_ms: 0,
        original_format: ImportFormat::Amnezia,
    }
}

/// The wire form Amnezia writes: `vpn://` + base64url(4-byte big-endian length + zlib JSON).
fn payload(value: &Value) -> String {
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

const CONF: &str = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 172.16.0.2, fd00:1234:5678:9abc::2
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

/// A container whose `last_config` is **vanilla** `WireGuard` is the node a `.conf` import
/// produces: `S = 0` and `H = 1..4`, so it is a `Wg` on Xray, not an `Awg` on lx.
#[test]
fn a_vanilla_wireguard_container_carries_its_client_config_into_the_same_parser() {
    let text = payload(&serde_json::json!({
        "format_version": 1,
        "description": "host-knz",
        "defaultContainer": "amnezia-awg2",
        "containers": [{
            "container": "amnezia-awg2",
            "awg": { "port": "37330", "last_config": CONF }
        }]
    }));
    let items = decode_amnezia(&text, &source()).expect("a client config");
    assert_eq!(items.len(), 1);
    let StructuredItem::Server(parsed) = &items[0] else {
        panic!("one server");
    };
    assert_eq!(parsed.draft.name, "host-knz");
    let ServerSpec::Wg(node) = &parsed.draft.spec else {
        panic!("WGx");
    };
    assert_eq!(node.tunnel.host, "198.51.100.7");
    assert_eq!(node.tunnel.port, 51820);
    assert!(!node.decoy.is_effectively_empty());
}

const AWG_CONF: &str = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 10.8.1.7/32
MTU = 1376
Jc = 6
Jmin = 10
Jmax = 50
S1 = 105
S2 = 23
S3 = 40
S4 = 12
H1 = 1
H2 = 2
H3 = 3
H4 = 4
HeaderProtectionKey = <placeholder-header-protection-key>
ContentPaddingAddition = 10-100
RekeyAfterTime = 100-120
RekeyTimeout = 3-7
RejectAfterTime = 150-180
KeepaliveTimeout = 5-15
MaxHandshakeAttempts = 15-20
RandomTrailers = on
DisableCookies = on

[Peer]
PublicKey = AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.9:37330
PersistentKeepalive = 25-35
";

/// The 3.1 client export writes `last_config` as a **JSON string** holding an object whose
/// `config` member is the `wg-quick` text beside structured duplicates. It must import as `Awg`
/// on lx, not fail as "not a `WireGuard` configuration" (`ADR-0209`).
#[test]
fn a_json_string_last_config_reads_its_config_text_and_imports_as_awg() {
    let text = payload(&serde_json::json!({
        "format_version": 2,
        "description": "awg-3.1",
        "defaultContainer": "amnezia-awg2",
        "containers": [{
            "container": "amnezia-awg2",
            "awg": {
                "port": "37330",
                "S1": "105",
                "last_config": serde_json::json!({
                    "client_ip": "10.8.1.7",
                    "hostName": "198.51.100.9",
                    "port": 37330,
                    "config": AWG_CONF
                })
                .to_string()
            }
        }]
    }));
    let items = decode_amnezia(&text, &source()).expect("an AWG client config");
    assert_eq!(items.len(), 1);
    let StructuredItem::Server(parsed) = &items[0] else {
        panic!("one server");
    };
    assert_eq!(parsed.draft.name, "awg-3.1");
    let ServerSpec::Awg(node) = &parsed.draft.spec else {
        panic!("AWG, not a de-obfuscated WGx");
    };
    assert_eq!(node.tunnel.host, "198.51.100.9");
    assert_eq!(node.tunnel.port, 37330);
    assert_eq!(node.obfuscation.s1, Some(105));
    assert_eq!(
        node.obfuscation
            .h1
            .as_ref()
            .map(neko_domain::WgRange::as_str),
        Some("1")
    );
}

/// The older shape — `last_config` already a `wg-quick` string — reaches the same parser.
#[test]
fn an_awg_container_with_a_wireguard_text_last_config_imports_as_awg() {
    let text = payload(&serde_json::json!({
        "format_version": 1,
        "defaultContainer": "amnezia-awg2",
        "containers": [{
            "container": "amnezia-awg2",
            "awg": { "port": "37330", "last_config": AWG_CONF }
        }]
    }));
    let items = decode_amnezia(&text, &source()).expect("an AWG client config");
    let StructuredItem::Server(parsed) = &items[0] else {
        panic!("one server");
    };
    assert!(matches!(parsed.draft.spec, ServerSpec::Awg(_)));
}

/// A JSON `last_config` with no `config` text is not silently de-obfuscated from its sibling
/// fields: a partially-read obfuscation block would be a tunnel that never handshakes.
#[test]
fn a_json_last_config_without_config_is_refused_rather_than_partly_read() {
    let text = payload(&serde_json::json!({
        "format_version": 2,
        "defaultContainer": "amnezia-awg2",
        "containers": [{
            "container": "amnezia-awg2",
            "awg": {
                "port": "37330",
                "S1": "105",
                "last_config": serde_json::json!({ "client_ip": "10.8.1.7" })
            }
        }]
    }));
    let error = decode_amnezia(&text, &source()).expect_err("no wg-quick text");
    assert!(error.contains("no client configuration"), "{error}");
}

/// The Xray path is unchanged: a container with an Xray `last_config` still becomes its
/// outbounds, even when an AWG container is listed beside it.
#[test]
fn an_xray_container_still_wins_when_it_has_the_client_config() {
    let xray = serde_json::json!({
        "outbounds": [{
            "protocol": "vless",
            "settings": { "vnext": [{
                "address": "example.com",
                "port": 443,
                "users": [{ "id": "00000000-0000-4000-8000-000000000001" }]
            }]},
            "streamSettings": { "network": "tcp" }
        }]
    });
    let text = payload(&serde_json::json!({
        "format_version": 1,
        "defaultContainer": "amnezia-xray",
        "containers": [
            { "container": "amnezia-awg2", "awg": { "port": "37330" } },
            { "container": "amnezia-xray", "xray": { "last_config": xray.to_string() } }
        ]
    }));
    let items = decode_amnezia(&text, &source()).expect("an Xray client config");
    assert_eq!(items.len(), 1);
    let StructuredItem::Server(parsed) = &items[0] else {
        panic!("one server");
    };
    assert!(matches!(parsed.draft.spec, ServerSpec::Vless(_)));
}

/// The maintainer's sample is a **server installation** token: no `last_config`, no keys. The
/// refusal names the containers and the thing to export instead, rather than "nothing found".
#[test]
fn a_server_only_export_is_refused_with_the_reason_and_the_containers() {
    let text = payload(&serde_json::json!({
        "format_version": 1,
        "hostName": "203.0.113.9",
        "port": 22,
        "userName": "root",
        "password": "not-a-real-password",
        "defaultContainer": "amnezia-xray",
        "containers": [
            { "container": "amnezia-awg2", "awg": { "port": "37330", "Jc": "6" } },
            { "container": "amnezia-xray", "xray": { "port": "443", "xray_sni": "example.com" } }
        ]
    }));
    let error = decode_amnezia(&text, &source()).expect_err("no client config");
    assert!(error.contains("no client configuration"), "{error}");
    assert!(error.contains("amnezia-awg2"), "{error}");
    assert!(error.contains("amnezia-xray"), "{error}");
    assert!(
        error.contains("Export the connection from a client"),
        "{error}"
    );
}
