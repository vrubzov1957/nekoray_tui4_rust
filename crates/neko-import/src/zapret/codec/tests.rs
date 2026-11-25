// Tests extracted from `crates/neko-import/src/zapret/codec.rs` (lines 216-417) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::zapret::test_support::{asset, port, spec_fixture};
use neko_domain::zapret::{
    FakePayload, FakePayloads, FilterSet, Fooling, IpIdMode, Proto, StrategyProvenance, Technique,
    WindowSpec, ZapretProfile,
};

#[test]
fn a_minimal_spec_round_trips_through_a_link() {
    let spec = spec_fixture();
    let link = encode(&spec).expect("encode");
    assert!(link.starts_with(ZAPRET_URI_PREFIX));
    assert!(is_zapret_uri(&link));
    let decoded = decode(&link).expect("decode");
    assert_eq!(decoded, spec);
}

#[test]
fn a_link_is_url_safe_and_has_no_padding() {
    let link = encode(&spec_fixture()).expect("encode");
    let payload = link
        .trim_start_matches(ZAPRET_URI_PREFIX)
        .split('#')
        .next()
        .expect("payload");
    assert!(!payload.contains('+') && !payload.contains('/') && !payload.contains('='));
    assert!(
        payload
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
}

/// The case §19 calls out explicitly: a profile that repeats the same flag must survive the
/// link unchanged, because the Windows argv backend has to emit every occurrence.
#[test]
fn duplicated_options_survive_the_round_trip() {
    let spec = ZapretStrategySpec {
        name: "duplicated".into(),
        window: WindowSpec {
            tcp: vec![port("443")],
            udp: Vec::new(),
            inbound: false,
        },
        profiles: vec![ZapretProfile {
            name: "p1-tcp-443".into(),
            filter: FilterSet {
                proto: Proto::Tcp,
                ports: vec![port("443")],
                l3: None,
                l7: Vec::new(),
                hostlist: Vec::new(),
                hostlist_exclude: Vec::new(),
                hostlist_domains: Vec::new(),
                hostlist_exclude_domains: Vec::new(),
                ipset: Vec::new(),
                ipset_exclude: Vec::new(),
            },
            ops: vec![Technique::Fake {
                repeats: Some(8),
                fooling: vec![Fooling::Timestamp],
                any_protocol: false,
                tls_mod: None,
                badseq_increment: None,
                fake: FakePayloads {
                    tls: vec![
                        FakePayload::Asset {
                            asset: asset("stun2.bin", 1),
                        },
                        FakePayload::Asset {
                            asset: asset("tls_clienthello_max_ru.bin", 2),
                        },
                    ],
                    ..FakePayloads::default()
                },
            }],
            cutoff: None,
        }],
        ..spec_fixture()
    };
    let decoded = decode(&encode(&spec).expect("encode")).expect("decode");
    assert_eq!(decoded, spec);
    let Technique::Fake { fake, .. } = &decoded.profiles[0].ops[0] else {
        panic!("expected a fake op");
    };
    assert_eq!(fake.tls.len(), 2, "both fake-tls blobs must survive");
    assert_eq!(
        fake.tls[1],
        FakePayload::Asset {
            asset: asset("tls_clienthello_max_ru.bin", 2)
        }
    );
}

/// Forward compatibility (§19): an option this build cannot interpret is preserved verbatim
/// rather than dropped, so a strategy authored by a newer build survives a round trip here.
#[test]
fn an_unknown_technique_round_trips_verbatim() {
    let spec = ZapretStrategySpec {
        name: "forward-compat".into(),
        window: WindowSpec::default(),
        profiles: vec![ZapretProfile {
            name: "p1-any".into(),
            filter: FilterSet {
                proto: Proto::Any,
                ports: Vec::new(),
                l3: None,
                l7: Vec::new(),
                hostlist: Vec::new(),
                hostlist_exclude: Vec::new(),
                hostlist_domains: Vec::new(),
                hostlist_exclude_domains: Vec::new(),
                ipset: Vec::new(),
                ipset_exclude: Vec::new(),
            },
            ops: vec![
                Technique::Unknown {
                    key: "--dpi-desync-something-new".into(),
                    value: "42".into(),
                },
                Technique::IpId {
                    mode: IpIdMode::Seq,
                },
            ],
            cutoff: Some("n4".into()),
        }],
        provenance: StrategyProvenance::Imported,
        engine: neko_domain::EngineFamily::Nfqws1,
        nfqws2: None,
        ..spec_fixture()
    };
    let decoded = decode(&encode(&spec).expect("encode")).expect("decode");
    assert_eq!(decoded, spec);
    assert_eq!(decoded.profiles[0].ops[0], spec.profiles[0].ops[0]);
    assert!(decoded.needs_raw_tier(), "an unknown op must stay raw-tier");
}

#[test]
fn the_fragment_is_advisory_and_the_payload_wins() {
    let spec = spec_fixture();
    let link = encode(&spec).expect("encode");
    let tampered = format!("{}#something-else", link.split('#').next().expect("body"));
    let decoded = decode(&tampered).expect("decode");
    assert_eq!(decoded.name, spec.name);
}

#[test]
fn malformed_links_are_refused_with_a_precise_reason() {
    let cases: &[(&str, ErrorCode)] = &[
        ("vless://x", ErrorCode::ParseFailed),
        ("zapret://", ErrorCode::ParseFailed),
        ("zapret://v1/", ErrorCode::ParseFailed),
        ("zapret://v1/!!!not-base64!!!", ErrorCode::ParseFailed),
        ("zapret://v1/aGVsbG8", ErrorCode::ParseFailed),
        ("zapret://v2/AAAA", ErrorCode::ApiIncompatible),
    ];
    for (input, expected) in cases {
        match decode(input) {
            Ok(_) => panic!("{input} must not decode"),
            Err(error) => assert_eq!(error.code, *expected, "for {input}"),
        }
    }
}

#[test]
fn a_link_declaring_a_newer_ir_schema_is_refused() {
    let mut spec = spec_fixture();
    spec.ir_schema_version = IR_SCHEMA_VERSION + 1;
    let link = encode(&spec).expect("encode");
    let error = decode(&link).expect_err("schema mismatch");
    assert_eq!(error.code, ErrorCode::ApiIncompatible);
}

/// A few kilobytes of deflate that inflate past the ceiling must be refused before the
/// allocation, not after.
#[test]
fn a_deflate_bomb_is_refused_by_the_output_ceiling() {
    let bomb = vec![b'0'; MAX_DECOMPRESSED_BYTES * 4];
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(9));
    encoder.write_all(&bomb).expect("write");
    let compressed = encoder.finish().expect("finish");
    assert!(
        compressed.len() < MAX_ENCODED_BYTES,
        "the bomb must fit the encoded ceiling to exercise the output ceiling"
    );
    let payload = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        &compressed,
    );
    let error = decode(&format!("{ZAPRET_URI_PREFIX}{payload}")).expect_err("bomb");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
}

#[test]
fn scheme_detection_is_case_insensitive_and_tolerates_surrounding_space() {
    assert!(is_zapret_uri("  ZAPRET://v1/AAAA"));
    assert!(!is_zapret_uri("vless://x"));
    assert!(!is_zapret_uri("zapret:/v1/AAAA"));
}
