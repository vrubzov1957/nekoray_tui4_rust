// Tests extracted from `crates/neko-domain/src/wgconf.rs` (lines 627-1006) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

/// The real `WARP4501618.conf`, with the private key replaced by a placeholder.
///
/// The corpus carries live keys (`warp-w0-findings.md` §1.2), so no fixture in this repository
/// may hold one — and the placeholder is deliberately *not* a valid key, so a test that started
/// passing because it had become real would fail instead.
const FIXTURE: &str = "\
[Interface]
PrivateKey = <placeholder-not-a-real-key>
Address = 10.99.0.2, fd00:1234:5678:9abc::2
DNS = 1.1.1.1, 1.0.0.1
MTU = 1280
S1 = 0
S2 = 0
Jc = 4
Jmin = 40
Jmax = 70
H1 = 1
H2 = 2
H3 = 3
H4 = 4
I1 = <b 0xc10000000114367096>

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.195.1:500
";

#[test]
fn a_warp_conf_becomes_an_account_and_a_decoy() {
    let import = parse(FIXTURE).expect("a WARP profile");
    assert_eq!(import.account.address_v4, "10.99.0.2");
    assert_eq!(import.account.address_v6, "fd00:1234:5678:9abc::2");
    assert_eq!(import.account.mtu, 1280);
    assert_eq!(import.account.peer_public_key, WARP_PEER_PUBLIC_KEY);
    assert_eq!(import.endpoint.as_deref(), Some("162.159.195.1:500"));
    assert_eq!(
        import.account.endpoint_ports,
        vec![500],
        "the file names one endpoint port; losing it sent the node to Cloudflare's 2408 sweep"
    );
    assert_eq!(import.decoy.jc, 4);
    assert_eq!(import.decoy.chain.len(), 1);
    assert!(matches!(import.decoy.chain[0], DecoyPart::Bytes(_)));
    assert!(
        import.notes.is_empty(),
        "nothing to report: {:?}",
        import.notes
    );
    assert!(import.account.is_usable());
}

/// The fixture's key is a placeholder, so the test that a real key is *not* required is
/// deliberate: `is_usable` checks presence, and the engine is what rejects a malformed key.
#[test]
fn the_fixture_key_is_a_placeholder_and_not_a_real_key() {
    let import = parse(FIXTURE).expect("parse");
    assert!(
        import.account.private_key.expose().contains("placeholder"),
        "a fixture must not carry a live key"
    );
}

/// The classification is the gate the supplement asks for, and each refusal names its field.
#[test]
fn a_non_warp_profile_is_refused_by_name() {
    // A different peer key: a WireGuard server profile.
    let other_peer = FIXTURE.replace(
        WARP_PEER_PUBLIC_KEY,
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    let error = parse(&other_peer).expect_err("not a WARP peer");
    assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
    assert!(error.message.contains("peer"), "{}", error.message);

    // Header protection set: an AmneziaWG server profile.
    let awg = FIXTURE.replace("S1 = 0", "S1 = 32");
    let error = parse(&awg).expect_err("S1 is set");
    assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
    assert!(error.message.contains("S1 = 32"), "{}", error.message);

    // A non-default header type.
    let headers = FIXTURE.replace("H2 = 2", "H2 = 9");
    let error = parse(&headers).expect_err("H2 is off");
    assert!(error.message.contains("H2 = 9"), "{}", error.message);
}

/// The absence of `S`/`H` is Cloudflare's own default, not a missing value to complain about.
#[test]
fn absent_obfuscation_parameters_are_the_defaults() {
    let bare = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.99.0.2/32, fd00:1234:5678:9abc::3/128
MTU = 1280
Jc = 4
Jmin = 40
Jmax = 70
I1 = <b 0x00ff>

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.192.6:955
";
    let import = parse(bare).expect("defaults are fine");
    assert_eq!(import.account.address_v4, "10.99.0.2", "the /32 is dropped");
    assert_eq!(import.account.address_v6, "fd00:1234:5678:9abc::3");
}

/// The measured trap: `engage.cloudflareclient.com` is not dialable, so it is dropped **and
/// reported** — a silent substitution would hide the reason a profile suddenly uses another
/// address.
#[test]
fn an_undiallable_endpoint_host_is_dropped_and_reported() {
    let named = FIXTURE.replace(
        "Endpoint = 162.159.195.1:500",
        "Endpoint = engage.cloudflareclient.com:8742",
    );
    let import = parse(&named).expect("parse");
    assert_eq!(import.endpoint, None, "the host name is not an endpoint");
    assert_eq!(
        import.notes.len(),
        1,
        "and the user is told: {:?}",
        import.notes
    );
    assert!(import.notes[0].contains("engage.cloudflareclient.com"));
}

/// WireSock's masking has no equivalent, and the import says so rather than pretending.
#[test]
fn wiresock_masking_is_reported_as_not_carried_over() {
    let wiresock = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.99.0.2, fd00:1234:5678:9abc::4
MTU = 1280
Jc = 4
Jmin = 40
Jmax = 70
Id = otr-online.ru
Ip = quic
Ib = curl

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.195.7:3581
";
    let import = parse(wiresock).expect("parse");
    assert!(
        import.notes.iter().any(|note| note.contains("WireSock")),
        "{:?}",
        import.notes
    );
    // This file still carries `Jc = 4`, so it *is* a decoy — a weak one. The missing-chain
    // warning is for a profile with neither half, and it is asserted separately below.
    assert_eq!(
        import.decoy.jc, 4,
        "the junk parameters survive an import that cannot carry the mask"
    );
    assert!(!import.decoy.is_effectively_empty());
    assert!(
        !import
            .notes
            .iter()
            .any(|note| note.contains("unlikely to come up")),
        "a junk-only decoy is weak, not absent: {:?}",
        import.notes
    );
}

/// A profile with neither an `I` chain nor junk gets the honest warning: this is the shape that
/// measured 0 of 8.
#[test]
fn a_profile_with_no_decoy_at_all_is_reported_as_unlikely_to_connect() {
    let bare = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.99.0.2
MTU = 1280

[Peer]
PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 162.159.192.5:891
";
    let import = parse(bare).expect("parse");
    assert!(import.decoy.is_effectively_empty());
    assert!(
        import
            .notes
            .iter()
            .any(|note| note.contains("unlikely to come up")),
        "{:?}",
        import.notes
    );
}

/// The 3.x shape, read through the smart importer's entry point: `WgConf` says which engine, and
/// every obfuscation field is carried rather than dropped (`ADR-0209`).
#[test]
fn an_awg_profile_is_read_as_an_awg_import_with_every_field() {
    let awg = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.8.1.7/32
MTU = 1420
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
RekeyTimeout = 3-7
RandomTrailers = on
DisableCookies = on

[Peer]
PublicKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.9:37330
PersistentKeepalive = 25-35
";
    let WgConf::Amnezia(import) = parse_wireguard(awg).expect("an AWG profile") else {
        panic!("the file carries AWG parameters");
    };
    assert_eq!(import.tunnel.host, "198.51.100.9");
    assert_eq!(import.tunnel.port, 37330);
    assert_eq!(import.account.mtu, 1420);
    assert_eq!(import.obfuscation.s1, Some(105));
    assert!(import.obfuscation.header_protection_key.is_some());
    assert_eq!(
        import
            .obfuscation
            .rekey_timeout
            .as_ref()
            .map(WgRange::as_str),
        Some("3-7")
    );
    assert!(import.obfuscation.validate().is_ok());
    let spec = import.into_spec(SourceMeta {
        source_kind: crate::SourceKind::File,
        source_name: Some("awg.conf".into()),
        imported_at_ms: 0,
        original_format: crate::ImportFormat::AmneziaWg,
    });
    assert_eq!(spec.source.source_name.as_deref(), Some("awg.conf"));
    // The export writes the obfuscation back, so a `.conf` survives a round trip.
    let exported = spec.to_awg_conf();
    assert!(exported.contains("S1 = 105"), "{exported}");
    assert!(exported.contains("HeaderProtectionKey = <placeholder-header-key>"));
    assert!(exported.contains("PersistentKeepalive = 25-35"));
}

/// The 3.x rule is enforced at import, where the reason is readable: with a header key, every `S`
/// field carries the cipher's nonce and must be at least 12.
#[test]
fn a_header_key_with_a_short_nonce_carrier_is_refused() {
    let awg = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.8.1.7/32
S1 = 11
S2 = 23
S3 = 40
S4 = 12
HeaderProtectionKey = <placeholder-header-key>

[Peer]
PublicKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
Endpoint = 198.51.100.9:37330
";
    let error = parse_wireguard(awg).expect_err("S1 is too short");
    assert!(error.detail.unwrap_or_default().contains("S1 = 11"));
}

/// A missing endpoint is a **plain WireGuard** fact the acquisition path may fill from the WARP
/// pool, but an AWG node has no pool: the peer address is the tunnel itself.
#[test]
fn an_awg_profile_without_an_endpoint_is_refused() {
    let awg = "\
[Interface]
PrivateKey = <placeholder>
Address = 10.8.1.7/32
S1 = 105

[Peer]
PublicKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
";
    let error = parse_wireguard(awg).expect_err("no endpoint");
    assert!(
        error.message.contains("literal address"),
        "{}",
        error.message
    );
}

/// A file that is not a WireGuard config at all is a different error from one that is a
/// WireGuard config for the wrong server: the two have different next steps.
#[test]
fn a_non_config_file_is_a_parse_failure_and_not_an_import_rejection() {
    let error = parse("hello\nworld\n").expect_err("not a config");
    assert_eq!(error.code, ErrorCode::ParseFailed);
    assert!(
        error.message.contains("WireGuard"),
        "the message says what it expected: {}",
        error.message
    );

    let no_peer = "[Interface]\nPrivateKey = <placeholder>\nAddress = 10.99.0.2\n";
    assert_eq!(
        parse(no_peer).expect_err("no peer").code,
        ErrorCode::ParseFailed
    );
}

/// A profile with neither family is refused: there is nothing to carry traffic.
#[test]
fn a_profile_without_an_address_is_refused() {
    let no_address = FIXTURE.replace("Address = 10.99.0.2, fd00:1234:5678:9abc::2", "Address = ");
    let error = parse(&no_address).expect_err("no address");
    assert_eq!(error.code, ErrorCode::WarpProfileImportRejected);
    assert!(error.message.contains("address"), "{}", error.message);
}

/// Repeated `Address` lines accumulate, and a `#` comment is not a field.
#[test]
fn repeated_address_lines_accumulate_and_comments_are_dropped() {
    let text = FIXTURE.replace(
        "Address = 10.99.0.2, fd00:1234:5678:9abc::2",
        "Address = 10.99.0.2\n# Address = fd00:1234:5678:9abc::2\nAddress = fd00:1234:5678:9abc::2",
    );
    let import = parse(&text).expect("parse");
    assert_eq!(import.account.address_v4, "10.99.0.2");
    assert_eq!(import.account.address_v6, "fd00:1234:5678:9abc::2");
}

/// Two `I` lines become two chain packets (`WARPm3_49` is the corpus's example).
#[test]
fn two_i_lines_are_both_carried_into_the_decoy() {
    let two = FIXTURE.replace(
        "I1 = <b 0xc10000000114367096>",
        "I1 = <b 0x494e5649544520>\nI2 = <b 0x5349502f322e30>",
    );
    let import = parse(&two).expect("parse");
    assert_eq!(import.decoy.chain.len(), 2);
    assert_eq!(import.decoy.label(), "sip");
}

/// A `Reserved` line is carried into `reserved`, because it is the same field Xray reads.
#[test]
fn a_reserved_line_becomes_the_client_id() {
    let reserved = FIXTURE.replace("MTU = 1280", "MTU = 1280\nReserved = 1,2,3");
    let import = parse(&reserved).expect("parse");
    assert_eq!(import.account.reserved, Some(vec![1, 2, 3]));
}

/// The two redaction surfaces: `describe` and `Debug` must not print either secret.
#[test]
fn neither_debug_nor_describe_prints_a_secret() {
    let import = parse(FIXTURE).expect("parse");
    let debug = format!("{:?}", import.account);
    let describe = import.account.describe();
    for text in [&debug, &describe] {
        assert!(!text.contains("placeholder"), "leaked the key: {text}");
        assert!(text.contains("redacted") || !text.contains("private_key"));
    }
    assert!(describe.contains("10.99.0.2"));
}
