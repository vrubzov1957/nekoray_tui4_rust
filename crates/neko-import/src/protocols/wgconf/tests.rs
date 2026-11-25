// Tests extracted from `crates/neko-import/src/protocols/wgconf.rs` (lines 159-441) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::{ImportFormat, SourceKind, SourceMeta};

fn source(name: Option<&str>) -> SourceMeta {
    SourceMeta {
        source_kind: SourceKind::File,
        source_name: name.map(ToOwned::to_owned),
        imported_at_ms: 0,
        original_format: ImportFormat::AmneziaWg,
    }
}

/// A real WARP `.conf` shape, with a placeholder key: no live key enters the repository.
const CONF: &str = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 10.99.0.2, fd00:1234:5678:9abc::2
DNS = 1.1.1.1, 1.0.0.1
MTU = 1280
S1 = 0
S2 = 0
S3 = 0
S4 = 0
Jc = 4
Jmin = 40
Jmax = 70
H1 = 1
H2 = 2
H3 = 3
H4 = 4
I1 = <b 0xc0ffee00a1b2c3d4e5f60718293a4b5c>

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.7:51820
";

#[test]
fn a_conf_becomes_a_wgx_draft_with_its_tunnel_and_decoy() {
    let parsed = parse_amnezia_wg(CONF, &source(Some("sample-awg.conf"))).expect("a WARP conf");
    assert_eq!(parsed.draft.name, "sample-awg");
    let ServerSpec::Wg(node) = &parsed.draft.spec else {
        panic!("a `.conf` is a WGx node");
    };
    assert_eq!(node.tunnel.host, "198.51.100.7");
    assert_eq!(node.tunnel.port, 51820);
    assert_eq!(node.account.address_v4, "10.99.0.2");
    assert_eq!(node.account.peer_public_key, WARP_PEER_PUBLIC_KEY);
    assert_eq!(node.decoy.jc, 4);
    assert_eq!(node.decoy.jmin, 40);
    assert_eq!(node.decoy.jmax, 70);
    assert!(!node.decoy.is_effectively_empty());
    assert_eq!(node.source.original_format, ImportFormat::AmneziaWg);
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
}

/// A destination name is a label, not the format: a clipboard paste has none and still gets a
/// name a user can find in the table.
#[test]
fn a_nameless_source_gets_the_format_name() {
    let parsed = parse_amnezia_wg(CONF, &source(None)).expect("parse");
    assert_eq!(parsed.draft.name, "AmneziaWG");
}

/// A file with no endpoint is refused rather than pointed at a guessed pool address: this path
/// has no acquisition context to draw one from, and a silent substitution is a different tunnel.
#[test]
fn a_missing_endpoint_is_refused() {
    let text = CONF.replace("Endpoint = 198.51.100.7:51820", "Endpoint = ");
    let error = parse_amnezia_wg(&text, &source(None)).expect_err("no endpoint");
    assert!(error.contains("Endpoint"), "{error}");
}

/// A decoy-less profile is importable but gets the measured recipe and says so.
#[test]
fn a_profile_without_a_decoy_gets_the_built_in_recipe_and_a_warning() {
    let text = CONF
        .lines()
        .filter(|line| {
            let line = line.trim();
            !line.starts_with("Jc")
                && !line.starts_with("Jmin")
                && !line.starts_with("Jmax")
                && !line.starts_with("I1")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let parsed = parse_amnezia_wg(&text, &source(None)).expect("parse");
    let ServerSpec::Wg(node) = &parsed.draft.spec else {
        panic!("WGx");
    };
    assert!(!node.decoy.is_effectively_empty());
    assert!(parsed.warnings.iter().any(|warning| {
        warning.code == "amnezia_wg_default_decoy" && warning.message.contains("built-in QUIC")
    }));
}

/// A plain WireGuard server with no decoy stays without one: the built-in WARP recipe is a
/// Cloudflare-shaped tunnel, and attaching it to a server that never asked for masking would be
/// a different connection.
#[test]
fn a_plain_wireguard_profile_without_a_decoy_keeps_it_empty() {
    let text = CONF
        .replace(
            WARP_PEER_PUBLIC_KEY,
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        )
        .lines()
        .filter(|line| {
            let line = line.trim();
            !line.starts_with("Jc")
                && !line.starts_with("Jmin")
                && !line.starts_with("Jmax")
                && !line.starts_with("I1")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let parsed = parse_amnezia_wg(&text, &source(None)).expect("parse");
    let ServerSpec::Wg(node) = &parsed.draft.spec else {
        panic!("WGx");
    };
    assert!(node.decoy.is_effectively_empty());
    assert!(
        !parsed
            .warnings
            .iter()
            .any(|warning| warning.code == "amnezia_wg_default_decoy")
    );
}

/// A plain WireGuard server (any peer key, no `S`/`H`) is the same node a `wireguard://` link
/// already makes. Only the WARP acquisition path insists on Cloudflare's peer.
#[test]
fn a_plain_wireguard_peer_is_accepted_without_the_warp_peer_key() {
    let text = CONF.replace(
        WARP_PEER_PUBLIC_KEY,
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    let parsed = parse_amnezia_wg(&text, &source(None)).expect("a plain WireGuard profile");
    let ServerSpec::Wg(node) = &parsed.draft.spec else {
        panic!("WGx");
    };
    assert_eq!(
        node.account.peer_public_key,
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
    );
}

/// The shape AmneziaWG 3.x exports: `S ≠ 0`, a header key, padding and timing ranges. It is one
/// node — an `Awg` — and every value survives into the spec, because the engine (not the parser)
/// is what acts on them (`ADR-0209`). Values are placeholders; no live key enters the repository.
const AWG_CONF: &str = "\
[Interface]
Address = 10.8.1.7/32
DNS = 8.8.8.8, 9.9.9.9
PrivateKey = <placeholder-not-a-real-key>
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
HeaderProtectionKey = <placeholder-header-key>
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
PresharedKey = <placeholder-preshared-key>
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.9:37330
PersistentKeepalive = 25-35
";

/// A profile for a real AmneziaWG server becomes an `Awg` node rather than a refusal: the engine
/// that speaks it is the `sing-box-lx` sidecar (`ADR-0209`).
#[test]
fn an_awg_server_profile_becomes_an_awg_node() {
    let parsed = parse_amnezia_wg(AWG_CONF, &source(Some("amnezia.conf"))).expect("an AWG conf");
    let ServerSpec::Awg(node) = &parsed.draft.spec else {
        panic!("an AWG profile is an Awg node");
    };
    assert_eq!(node.tunnel.host, "198.51.100.9");
    assert_eq!(node.tunnel.port, 37330);
    assert_eq!(node.account.address_v4, "10.8.1.7");
    assert_eq!(node.account.mtu, neko_domain::DEFAULT_WG_MTU);
    assert_eq!(node.obfuscation.jc, Some(6));
    assert_eq!(node.obfuscation.s4, Some(12));
    assert_eq!(
        node.obfuscation
            .h1
            .as_ref()
            .map(neko_domain::WgRange::as_str),
        Some("1")
    );
    assert!(node.obfuscation.header_protection_key.is_some());
    assert_eq!(
        node.obfuscation
            .content_padding_addition
            .as_ref()
            .map(neko_domain::WgRange::as_str),
        Some("10-100")
    );
    assert_eq!(node.obfuscation.random_trailers, Some(true));
    assert_eq!(node.obfuscation.disable_cookies, Some(true));
    assert_eq!(
        node.keepalive.as_ref().map(neko_domain::WgRange::as_str),
        Some("25-35")
    );
    assert_eq!(node.allowed_ips, vec!["0.0.0.0/0", "::/0"]);
    assert_eq!(node.source.original_format, ImportFormat::AmneziaWg);
    assert_eq!(parsed.draft.name, "amnezia");
}

/// A name is not dialable before the tunnel exists, so an AWG endpoint must be an address. The
/// refusal names the reason rather than letting every connect time out (`ADR-0209`).
#[test]
fn an_awg_endpoint_that_is_a_name_is_refused_by_name() {
    let text = AWG_CONF.replace(
        "Endpoint = 198.51.100.9:37330",
        "Endpoint = awg.example.com:37330",
    );
    let error = parse_amnezia_wg(&text, &source(None)).expect_err("not an address");
    assert!(error.contains("literal address"), "{error}");
}

/// A 3.x field alone is enough to classify the file, even with `S = 0`: the engine that renders
/// padding and header protection is the same one that renders `S` (`ADR-0209`).
#[test]
fn a_three_x_field_alone_makes_the_file_an_awg_node() {
    let text = CONF.replace(
        "I1 = <b 0xc0ffee00a1b2c3d4e5f60718293a4b5c>",
        "RandomTrailers = on",
    );
    let parsed = parse_amnezia_wg(&text, &source(None)).expect("a 3.x profile");
    assert!(matches!(parsed.draft.spec, ServerSpec::Awg(_)));
}

#[test]
fn structural_detection_needs_an_interface_and_a_private_key() {
    assert!(looks_like_wg_quick(CONF));
    assert!(looks_like_wg_quick(
        "# a comment\n\n[Interface]\nPrivateKey = x\n[Peer]\nPublicKey = y\n"
    ));
    assert!(!looks_like_wg_quick("[Interface]\nAddress = 10.99.0.2\n"));
    assert!(!looks_like_wg_quick(
        "vless://id@example.com:443#name\nvless://other@example.com:443"
    ));
}

#[test]
fn split_endpoint_keeps_names_addresses_and_bracketed_v6() {
    assert_eq!(
        split_endpoint(Some("198.51.100.7:51820")),
        Some(("198.51.100.7".into(), 51820))
    );
    assert_eq!(
        split_endpoint(Some("engage.example.com:500")),
        Some(("engage.example.com".into(), 500))
    );
    assert_eq!(
        split_endpoint(Some("[2606:4700::1]:2408")),
        Some(("2606:4700::1".into(), 2408))
    );
    assert_eq!(split_endpoint(Some("host")), None);
    assert_eq!(split_endpoint(Some("host:0")), None);
}
